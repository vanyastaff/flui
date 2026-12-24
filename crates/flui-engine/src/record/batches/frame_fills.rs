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

use rustc_hash::FxHashMap;

use super::{DrawBatcher, for_each_segment};
use crate::{
    record::{
        command_ir::{DrawItem, DrawSegment},
        ink::PixelBox,
        path_cache::RESIDENT_MESH_VERTICES,
    },
    replay::edge_rects::EdgePolicy,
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

/// How a frame draws the fills recorded as tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FillRoute {
    /// As tiles, at one sample.
    #[default]
    Tiles,
    /// From triangles, at four samples.
    Triangles,
}

/// The fills of one target: what their tiles cost, and where they lie.
struct Fills {
    size: (u32, u32),
    /// The pieces the tiles list, once for each copy, a copy counted by the
    /// part of its box that is drawn.
    pieces: f64,
    /// The box of all that is drawn of them.
    reached: PixelBox,
}

impl Fills {
    const fn on(size: (u32, u32)) -> Self {
        Self {
            size,
            pieces: 0.0,
            reached: PixelBox::EMPTY,
        }
    }
}

impl DrawBatcher {
    /// Leaves the fills of `items` as tiles, or has them drawn from triangles
    /// where that costs less for a frame of `size` pixels, whose passes are
    /// priced by `policy`; answers which.
    ///
    /// Runs once the frame is recorded and before its runs are joined, so that
    /// a fill drawn from triangles joins the other meshes. The recordings kept
    /// for later frames were taken before and hold the tiles, so each frame
    /// decides anew.
    pub(crate) fn settle_fills(
        &mut self,
        items: &mut [DrawItem],
        size: (u32, u32),
        policy: EdgePolicy,
    ) -> FillRoute {
        let mut root = Fills::on(size);
        let mut most = 0.0;
        let mut listed = 0.0;
        self.weigh(items, &mut root, &mut |fills| {
            most += policy.price(fills.reached, fills.size) / PIXELS_A_PIECE;
            listed += fills.pieces;
        });
        most += policy.price(root.reached, size) / PIXELS_A_PIECE;
        listed += root.pieces;
        if listed > most.max(PIECES_AT_LEAST) {
            self.draw_fills_from_triangles(items)
        } else {
            FillRoute::Tiles
        }
    }

    /// Adds the fills of `items` to those of their target, and hands `apart`
    /// the fills of each 3D surface among them, which is a target of its own.
    fn weigh(&self, items: &mut [DrawItem], target: &mut Fills, apart: &mut impl FnMut(&Fills)) {
        for item in items {
            match item {
                DrawItem::Segment(segment) => self.weigh_segment(segment, target),
                DrawItem::OpacityLayer(layer) => {
                    self.weigh(&mut layer.items, target, apart);
                    self.weigh_segment(&layer.final_segment, target);
                }
                DrawItem::Filter(op) => {
                    self.weigh(&mut op.items, target, apart);
                    self.weigh_segment(&op.input, target);
                }
                DrawItem::Spatial(op) => {
                    for surface in op.payload.surfaces_mut() {
                        let mut fills = Fills::on((surface.width, surface.height));
                        self.weigh(&mut surface.items, &mut fills, apart);
                        self.weigh_segment(&surface.final_segment, &mut fills);
                        apart(&fills);
                    }
                }
                DrawItem::AdvancedShape(_)
                | DrawItem::Backdrop(_)
                | DrawItem::PathShadow(_)
                | DrawItem::ShaderFill(_) => {}
            }
        }
    }

    fn weigh_segment(&self, segment: &DrawSegment, target: &mut Fills) {
        for batch in segment.tile_batches() {
            let pieces = f64::from(self.path_cache.tile_pieces(batch.slot, batch.generation));
            segment.visit_copies_on(batch, target.size, &mut |drawn, share| {
                target.pieces += pieces * share;
                target.reached = target.reached.union(drawn);
            });
        }
    }

    /// Has every tile of `items` drawn from the triangles of its fill, unless
    /// one of them has none: a frame draws its fills one way.
    ///
    /// A fill whose copies come to [`RESIDENT_MESH_VERTICES`] is drawn by
    /// instance from the GPU at once. What is left is placed on the CPU in this
    /// frame, less than that many vertices for each entry of the cache.
    pub(crate) fn draw_fills_from_triangles(&mut self, items: &mut [DrawItem]) -> FillRoute {
        let mut copies: FxHashMap<(EntryId, Generation), usize> = FxHashMap::default();
        for_each_segment(items, &mut |segment| {
            for batch in segment.tile_batches() {
                *copies.entry((batch.slot, batch.generation)).or_default() +=
                    batch.instance_count as usize;
            }
        });
        for (&(slot, generation), &copies) in &copies {
            let Some(vertices) =
                self.path_cache
                    .cut_tile_mesh(slot, generation, &mut self.tessellator)
            else {
                return FillRoute::Tiles;
            };
            if vertices.saturating_mul(copies) >= RESIDENT_MESH_VERTICES {
                self.path_cache.keep_tile_mesh_on_gpu(slot);
            }
        }
        for_each_segment(items, &mut |segment| segment.draw_tiles_as_meshes());
        FillRoute::Triangles
    }
}
