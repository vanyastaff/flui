//! How the fills of a frame are drawn: as the tiles they were recorded as, or
//! from triangles at four samples, decided for all of them at once when the
//! frame is recorded (ADR-0515).
//!
//! The two routes cost differently. Tiles cost what their pixels add up: the
//! pieces of contour their tiles list. A four-sample pass costs its area, once,
//! and next to nothing for one more fill in it. So a frame of icons is cheaper
//! as tiles, one with thousands of letters drawn as paths is cheaper from
//! triangles, and a frame that draws some of its fills each way pays for both.
//! No fill can tell by itself which frame it is in.

use super::{DrawBatcher, for_each_segment};
use crate::{
    pixel_space::AttachmentOrigin,
    record::{
        command_ir::{DrawItem, DrawSegment, PathFill},
        gpu_pages::PageUploads,
        ink::PixelBox,
        path_cache::{MeshLives, RESIDENT_MESH_VERTICES},
        stage_geometry::tight_attachment_bounds,
    },
    resources::{generation::Generation, recency::EntryId},
};

/// The pixels of a four-sample pass that cost what a piece in the tiles does.
///
/// On an Intel UHD 770 a listed piece takes 10 to 15 ns, whatever its shape and
/// its scale, and a four-sample pass over 1920 by 1080 pixels with its resolve
/// takes 1.35 ms in Direct3D 12 and 1.0 ms in Vulkan: as long as 108 and 87
/// thousand pieces, a piece for each 19 and 24 pixels.
const PIXELS_A_PIECE: f64 = 20.0;

/// The pieces the tiles of any frame may list. They take 0.2 ms on the same
/// GPU, which the finer edge of the tiles is worth.
const PIECES_AT_LEAST: f64 = 16_384.0;

/// The vertices of all copies of a fill, met again in a later frame, from which
/// it is drawn by instance. Below, a draw of its own costs more than writing the
/// vertices: a wedge or a rectangle joins the draw of its neighbours instead.
const REUSED_MESH_VERTICES: usize = 16;

/// How a frame draws the fills recorded as tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FillRoute {
    /// As tiles, at one sample.
    #[default]
    Tiles,
    /// From triangles, at four samples.
    Triangles,
}

/// What a four-sample pass costs, in pixels, by the box its edges lie in and the
/// size of its target.
pub(crate) type PassPrice<'a> = &'a dyn Fn(PixelBox, (u32, u32)) -> f64;

/// The fills of one target, whose first pixel is at `origin` in the pixels its
/// draws are recorded in: what their tiles cost, and where they lie.
struct Fills {
    origin: AttachmentOrigin,
    size: (u32, u32),
    /// The pieces the tiles list, once for each copy, a copy counted by the
    /// part of its box that is drawn.
    pieces: f64,
    /// The box of all that is drawn of them.
    reached: PixelBox,
}

impl Fills {
    const fn on(origin: AttachmentOrigin, size: (u32, u32)) -> Self {
        Self {
            origin,
            size,
            pieces: 0.0,
            reached: PixelBox::EMPTY,
        }
    }

    /// The pixels of the target.
    fn target(&self) -> PixelBox {
        PixelBox::of_size(self.size).offset(self.origin.x as f32, self.origin.y as f32)
    }

    /// The pieces that cost what the four-sample pass of these fills would.
    fn pass_in_pieces(&self, price: PassPrice<'_>) -> f64 {
        let reached = self
            .reached
            .offset(-self.origin.x as f32, -self.origin.y as f32);
        price(reached, self.size) / PIXELS_A_PIECE
    }
}

/// The copies of one fill in a frame.
#[derive(Debug)]
pub(super) struct FillCopies {
    fill: (EntryId, Generation),
    count: usize,
    /// Whether one of them is in a gradient.
    in_gradients: bool,
}

/// What the fills of a frame cost each way, in pieces.
#[derive(Default)]
struct Costs {
    tiles: f64,
    passes: f64,
}

impl DrawBatcher {
    /// Leaves the fills of `items` as tiles, or has them drawn from triangles:
    /// by `route` where the caller names one, else by what costs less for a
    /// frame of `size` pixels whose four-sample passes cost `price`. Answers which,
    /// and the bytes uploaded for it.
    ///
    /// Runs once the frame is recorded and before its runs are joined, so that
    /// a fill drawn from triangles joins the other meshes. The recordings kept
    /// for later frames were taken before and hold the tiles, so each frame
    /// decides anew.
    pub(crate) fn settle_fills(
        &mut self,
        items: &mut [DrawItem],
        route: Option<FillRoute>,
        size: (u32, u32),
        price: PassPrice<'_>,
        uploads: &mut PageUploads<'_>,
    ) -> (FillRoute, u64) {
        match route.unwrap_or_else(|| self.cheaper_route(items, size, price)) {
            FillRoute::Tiles => (FillRoute::Tiles, 0),
            FillRoute::Triangles => self.draw_fills_from_triangles(items, uploads),
        }
    }

    fn cheaper_route(
        &self,
        items: &mut [DrawItem],
        size: (u32, u32),
        price: PassPrice<'_>,
    ) -> FillRoute {
        let mut costs = Costs::default();
        let root = Fills::on(AttachmentOrigin::ROOT, size);
        self.weigh_target(items, None, root, price, &mut costs);
        if costs.tiles > costs.passes.max(PIECES_AT_LEAST) {
            FillRoute::Triangles
        } else {
            FillRoute::Tiles
        }
    }

    /// Adds to `costs` what the fills of `items` and `last`, which are drawn on
    /// the target of `fills`, cost, and those of the targets drawn into it: a
    /// layer, a filter's input and a surface of a 3D scene each open passes of
    /// their own.
    fn weigh_target(
        &self,
        items: &mut [DrawItem],
        last: Option<&DrawSegment>,
        mut fills: Fills,
        price: PassPrice<'_>,
        costs: &mut Costs,
    ) {
        for item in items {
            match item {
                DrawItem::Segment(segment) => self.weigh_segment(segment, &mut fills),
                DrawItem::OpacityLayer(layer) => {
                    let Some((origin, size)) =
                        tight_attachment_bounds(layer.bounds, fills.origin, fills.size)
                    else {
                        continue;
                    };
                    let last = Some(&*layer.final_segment);
                    let target = Fills::on(origin, size);
                    self.weigh_target(&mut layer.items, last, target, price, costs);
                }
                DrawItem::Filter(op) => {
                    let target = Fills::on(op.fb_origin, op.fb_dim);
                    self.weigh_target(&mut op.items, Some(&op.input), target, price, costs);
                }
                DrawItem::Spatial(op) => {
                    for surface in op.payload.surfaces_mut() {
                        let size = (surface.width, surface.height);
                        let target = Fills::on(AttachmentOrigin::ROOT, size);
                        let last = Some(&*surface.final_segment);
                        self.weigh_target(&mut surface.items, last, target, price, costs);
                    }
                }
                DrawItem::AdvancedShape(_)
                | DrawItem::Backdrop(_)
                | DrawItem::PathShadow(_)
                | DrawItem::ShaderFill(_) => {}
            }
        }
        if let Some(last) = last {
            self.weigh_segment(last, &mut fills);
        }
        costs.tiles += fills.pieces;
        costs.passes += fills.pass_in_pieces(price);
    }

    fn weigh_segment(&self, segment: &DrawSegment, fills: &mut Fills) {
        let target = fills.target();
        for batch in segment.tile_batches() {
            let pieces = f64::from(self.path_cache.tile_pieces(batch.slot, batch.generation));
            segment.visit_copies_on(batch, target, &mut |drawn, share| {
                fills.pieces += pieces * share;
                fills.reached = fills.reached.union(drawn);
            });
        }
    }

    /// Has every tile of `items` drawn from the triangles of its fill, unless
    /// one of them has none or the ledger has no room for them: a frame draws
    /// its fills one way. Answers the way, and the bytes uploaded.
    ///
    /// A fill whose copies come to [`RESIDENT_MESH_VERTICES`], or one in a
    /// gradient, which only an instance names, is drawn by instance from the GPU
    /// at once, and a fill an earlier frame cut from [`REUSED_MESH_VERTICES`] on.
    /// What is left is placed on the CPU.
    fn draw_fills_from_triangles(
        &mut self,
        items: &mut [DrawItem],
        uploads: &mut PageUploads<'_>,
    ) -> (FillRoute, u64) {
        let mut fills = std::mem::take(&mut self.fill_copies);
        fills.clear();
        for_each_segment(items, &mut |segment| {
            fills.extend(segment.tile_batches().map(|batch| FillCopies {
                fill: (batch.slot, batch.generation),
                count: batch.instance_count as usize,
                in_gradients: batch.fill == PathFill::Gradient,
            }));
        });
        fills.sort_unstable_by_key(|copies| copies.fill);
        fills.dedup_by(|next, first| {
            let is_same = next.fill == first.fill;
            if is_same {
                first.count += next.count;
                first.in_gradients |= next.in_gradients;
            }
            is_same
        });
        // What is left in `fills` is placed on the GPU in this frame.
        let mut all_cut = true;
        fills.retain(|copies| {
            let (slot, generation) = copies.fill;
            let cut = &mut self.tessellator;
            let Some(mesh) = self.path_cache.cut_tile_mesh(slot, generation, cut) else {
                all_cut = false;
                return false;
            };
            let kept_from = match mesh.lives {
                MeshLives::OnGpu => return false,
                MeshLives::InTheCache => std::env::var("ZZ").map_or(REUSED_MESH_VERTICES, |v| v.parse().unwrap()),
                MeshLives::SinceThisFrame => RESIDENT_MESH_VERTICES,
            };
            copies.in_gradients || mesh.vertices.saturating_mul(copies.count) >= kept_from
        });
        let slots = fills.iter().map(|copies| copies.fill.0);
        let uploaded = if all_cut {
            self.path_cache.keep_tile_meshes_on_gpu(slots, uploads)
        } else {
            None
        };
        self.fill_copies = fills;
        let Some(uploaded) = uploaded else {
            return (FillRoute::Tiles, 0);
        };
        for_each_segment(items, &mut |segment| segment.draw_tiles_as_meshes());
        (FillRoute::Triangles, uploaded)
    }
}
