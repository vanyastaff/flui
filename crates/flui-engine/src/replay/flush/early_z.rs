//! Painter's-order early-Z for one segment (ADR-0427 §3).
//!
//! Strictly opaque, pixel-aligned axis-aligned rectangles get monotonically
//! decreasing depths in `(0.0, 1.0)` and draw front to back in one compact
//! 36-byte instanced draw, so hardware Hi-Z rejects what they hide. Every
//! translucent family (rounded boxes and bands, circles, glyphs, `SrcOver`
//! quad linear gradients, shadows) then draws as one depth-tested batch.
//!
//! Drawing a family as one batch moves its runs past the runs of other
//! families. That is exact where each run still draws after every run of
//! another family it meets, so a run that meets an earlier run of another
//! family puts that family's batch before its own, and the batches draw in a
//! topological order of those constraints. When two families must each draw
//! before the other the segment takes the ordered path.
//!
//! A run under a clip is admitted when its pipelines hold the clip without a
//! coverage mask: an exact pixel-aligned rectangle the scissor holds, or one
//! rounded rectangle every instance names in the clip table. Compact rounded
//! and glyph instances carry their clip slot and scissor, so runs under
//! different clips share one draw.

use super::{Arc, DrawRun, DrawSegment, GpuResources, PipelineSet, ScissorRect, scissor_texels};
use flui_foundation::MemoryHolderKind;

use crate::{
    pixel_space::TexelRect,
    record::{
        command_ir::spans_within,
        instancing::{
            CircleInstance, GlyphInstance, GlyphPageKind, RectInstance, pack_texel_scissor,
        },
    },
    resources::memory::{DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder},
};

/// The most translucent runs one pass reorders. Each run is tested against
/// the earlier runs of other families, so the walk is bounded by its square;
/// a segment with more takes the ordered path.
const MAX_REORDERED_RUNS: usize = 1024;

/// How far a compact SDF quad reaches past its shape: the anti-aliasing
/// fringe `rect_rounded_z.wgsl` and the circle shader expand by, in device
/// pixels.
const FRINGE: f32 = 1.5;

const IDENTITY_MAPPING: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

struct DepthAttachment {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The draw that last depth-tested against it.
    last_used: DrawTick,
}

/// The bytes of a single-sample `Depth32Float` attachment of `size`: early-Z
/// never runs in a four-sample pass (ADR-0454 §3).
fn depth_bytes((width, height): (u32, u32)) -> u64 {
    u64::from(width.max(1)) * u64::from(height.max(1)) * 4
}

/// Scratch arenas and 2-slot `Depth32Float` attachment LRU owned by
/// [`super::GpuReplay`] for Painter's-Order Early-Z passes (ADR-0427 §3).
///
/// The attachments are a transient holder of the memory ledger (ADR-0461):
/// an attachment is charged while it sits in the LRU, after the prepared
/// admission of the segment that made it has retired.
pub(crate) struct EarlyZState {
    depth_textures: crate::resources::small_lru::SmallLru<(u32, u32), DepthAttachment, 2>,
    now: DrawTick,
    /// The attachments dropped since the last report, which work already
    /// submitted may still read.
    dropped: DroppedBytes,
    opaque_rects: Vec<crate::record::instancing::CompactOpaqueRectInstance>,
    rounded_rects: Vec<crate::record::instancing::CompactRoundedRectInstance>,
    circles: Vec<crate::record::instancing::CompactCircleInstance>,
    glyphs: Vec<crate::record::instancing::CompactGlyphInstance>,
    linear_gradients: Vec<crate::record::effects::LinearGradientInstance>,
    shadows: Vec<crate::record::instancing::ShadowInstance>,
    run_bounds: Vec<(u8, [f32; 4])>,
    run_links: Vec<(u16, u16)>,
}

impl EarlyZState {
    pub(crate) fn new() -> Self {
        Self {
            depth_textures: crate::resources::small_lru::SmallLru::new(),
            now: DrawTick::default(),
            dropped: DroppedBytes::default(),
            opaque_rects: Vec::new(),
            rounded_rects: Vec::new(),
            circles: Vec::new(),
            glyphs: Vec::new(),
            linear_gradients: Vec::new(),
            shadows: Vec::new(),
            run_bounds: Vec::new(),
            run_links: Vec::new(),
        }
    }

    /// Lets the scratch arenas' room go; the attachments leave through the
    /// memory ledger.
    pub(crate) fn release_scratch(&mut self) {
        self.opaque_rects.clear();
        self.opaque_rects.shrink_to_fit();
        self.rounded_rects.clear();
        self.rounded_rects.shrink_to_fit();
        self.circles.clear();
        self.circles.shrink_to_fit();
        self.glyphs.clear();
        self.glyphs.shrink_to_fit();
        self.linear_gradients.clear();
        self.linear_gradients.shrink_to_fit();
        self.shadows.clear();
        self.shadows.shrink_to_fit();
        self.run_bounds.clear();
        self.run_bounds.shrink_to_fit();
        self.run_links.clear();
        self.run_links.shrink_to_fit();
    }

    fn clear_batches(&mut self) {
        self.opaque_rects.clear();
        self.rounded_rects.clear();
        self.circles.clear();
        self.glyphs.clear();
        self.linear_gradients.clear();
        self.shadows.clear();
    }

    fn acquire_depth_view(
        &mut self,
        viewport_size: (u32, u32),
        device: &wgpu::Device,
        resources: &mut GpuResources,
    ) -> Option<wgpu::TextureView> {
        let (vp_w, vp_h) = viewport_size;
        let now = self.now;
        // A new attachment in a full LRU pushes the least recently used one
        // out: its bytes are what the held total lost beyond the new one.
        let held = self.depth_bytes();
        let missing = !self
            .depth_textures
            .iter()
            .any(|(size, _)| *size == viewport_size);
        let view = self
            .depth_textures
            .try_get_or_insert_with(
                &viewport_size,
                || viewport_size,
                || -> Result<DepthAttachment, ()> {
                    if resources
                        .reserve_prepared(crate::device::domain::PreparedCost::objects(2))
                        .is_err()
                    {
                        // Tight prepared budget cannot admit a depth attachment: fall
                        // back cleanly to the non-depth ordered path before reserving
                        // gradient stop slots or uploading any compact vertex buffers.
                        return Err(());
                    }
                    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
                        label: Some("Early-Z Depth Buffer"),
                        size: wgpu::Extent3d {
                            width: vp_w.max(1),
                            height: vp_h.max(1),
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format: wgpu::TextureFormat::Depth32Float,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                        texture_binding_view_dimension: None,
                    });
                    let depth_view = depth_tex.create_view(&wgpu::TextureViewDescriptor::default());
                    Ok(DepthAttachment {
                        _texture: depth_tex,
                        view: depth_view,
                        last_used: now,
                    })
                },
            )
            .ok()
            .map(|att| {
                att.last_used = now;
                att.view.clone()
            });
        if missing && view.is_some() {
            let pushed_out = held
                .saturating_add(depth_bytes(viewport_size))
                .saturating_sub(self.depth_bytes());
            self.dropped.add(MemoryClass::Transient, pushed_out);
        }
        view
    }

    fn depth_bytes(&self) -> u64 {
        self.depth_textures
            .iter()
            .map(|(size, _)| depth_bytes(*size))
            .sum()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_run_bounds_for_test(&mut self, additional: usize) {
        self.run_bounds.reserve(additional);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.opaque_rects.reserve(64);
    }

    /// Whether an early-Z pass since this state was made, or since a critical
    /// reclaim, drew a box through the compact rounded shader
    /// (`rect_rounded_z.wgsl`) and a circle through the compact circle shader
    /// (`circle_compact_z.wgsl`): each pass clears its arenas and keeps their
    /// capacity.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_shapes_drawn(&self) -> (bool, bool) {
        (
            self.rounded_rects.capacity() > 0,
            self.circles.capacity() > 0,
        )
    }

    /// Whether an early-Z pass drew a glyph through the compact glyph shader
    /// (`glyph_compact_z.wgsl`): the pass keeps its arena's capacity.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_glyphs_drawn(&self) -> bool {
        self.glyphs.capacity() > 0
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn retained_scratch_capacity(&self) -> usize {
        self.opaque_rects.capacity()
            + self.rounded_rects.capacity()
            + self.circles.capacity()
            + self.glyphs.capacity()
            + self.linear_gradients.capacity()
            + self.shadows.capacity()
            + self.run_bounds.capacity()
            + self.run_links.capacity()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn run_bounds_capacity(&self) -> usize {
        self.run_bounds.capacity()
    }
}

fn is_strictly_opaque_rect(inst: &RectInstance) -> bool {
    inst.color[3] >= 1.0
        && inst.stroke_width == 0.0
        && inst.corner_radii == [0.0; 4]
        && inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.clip_id == 0
        && inst.bounds[0].fract() == 0.0
        && inst.bounds[1].fract() == 0.0
        && inst.bounds[2].fract() == 0.0
        && inst.bounds[3].fract() == 0.0
        && inst.bounds[2] > 0.0
        && inst.bounds[3] > 0.0
}

/// Whether the compact rounded shader draws `inst`: axis-aligned, its
/// bounds and band in device pixels, anti-aliased, a rounded box.
fn is_compact_rounded_rect(inst: &RectInstance) -> bool {
    inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.shape_flags == 0
}

/// Whether the compact glyph shader draws `glyph`: an axis-aligned quad, and
/// no distance field with an edge bias (a silhouette's included), since the
/// compact instance carries its depth in the bias's lane.
fn is_compact_glyph(glyph: &GlyphInstance) -> bool {
    glyph.transform == [1.0, 0.0, 0.0, 1.0]
        && glyph.origin[0] == 0.0
        && glyph.origin[1] == 0.0
        && (glyph.atlas[3] == 0.0
            || glyph
                .page()
                .is_some_and(|page| page.kind() != GlyphPageKind::Msdf))
}

fn is_compact_circle(inst: &CircleInstance) -> bool {
    inst.clip_id == 0
        && inst.transform[1] == 0.0
        && inst.transform[2] == 0.0
        && inst.transform[0] > 0.0
        && inst.transform[3] > 0.0
        && (inst.center_radius[2] * (inst.transform[0] - inst.transform[3])).abs() <= 1e-3
        && inst.center_radius[0] == 0.0
        && inst.center_radius[1] == 0.0
}

const FAMILY_ROUNDED: u8 = 0;
const FAMILY_GLYPH: u8 = 1;
const FAMILY_LINEAR: u8 = 2;
const FAMILY_CIRCLE: u8 = 3;
const FAMILY_SHADOW: u8 = 4;
const FAMILY_COUNT: usize = 5;
const _: () = assert!(FAMILY_COUNT <= 8, "BatchOrder keeps a family set in a u8");

/// `[left, top, right, bottom]` of an `[x, y, width, height]` box grown by
/// `grow` on every side.
fn edges(xywh: [f32; 4], grow: f32) -> [f32; 4] {
    [
        xywh[0] - grow,
        xywh[1] - grow,
        xywh[0] + xywh[2] + grow,
        xywh[1] + xywh[3] + grow,
    ]
}

/// Whether two edge boxes share area; boxes that only touch do not.
fn meet(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

fn union(a: Option<[f32; 4]>, b: [f32; 4]) -> [f32; 4] {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

/// How a run's pipelines hold its clip chain without a coverage mask.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RunClip {
    /// No clip.
    None,
    /// A pixel-exact rectangle the instance scissors hold.
    Scissor,
    /// One rounded rectangle each instance names in the clip table.
    Table,
}

/// Spatial grid dimension for `BatchOrder` overlap lookup (`8x8 = 64` cells).
const GRID_DIM: usize = 8;
const GRID_CELLS: usize = GRID_DIM * GRID_DIM;
const NONE_LINK: u16 = u16::MAX;
/// Runs spanning at most this many cells are indexed per cell; wider runs go
/// to the per-family `large_heads` list.
const MAX_CELLS_PER_RUN: usize = 4;

/// The batches of one pass and the runs they admitted.
///
/// A run that meets an earlier run of another family must draw after it, so
/// that family's batch must draw before its own: each such meeting is an
/// edge between two families. The batches draw in a topological order of
/// those edges, ties broken by first appearance, and a cycle refuses the
/// pass: no order of whole batches keeps the recorded paint order then.
///
/// Earlier runs are indexed in an `8x8` viewport grid (plus a per-family
/// overflow list for wide runs) backed by a reusable `links` arena so overlap
/// checks run in `O(1)` expected time per run with zero warm allocations.
struct BatchOrder<'a> {
    /// The first-appearance rank of each family that has a run.
    rank: [Option<u8>; FAMILY_COUNT],
    count: usize,
    /// Bit `g` of `before[f]`: a batch of family `g` draws before family `f`'s.
    before: [u8; FAMILY_COUNT],
    unions: [Option<[f32; 4]>; FAMILY_COUNT],
    inv_w: f32,
    inv_h: f32,
    cell_heads: [[u16; GRID_CELLS]; FAMILY_COUNT],
    large_heads: [u16; FAMILY_COUNT],
    runs: &'a mut Vec<(u8, [f32; 4])>,
    links: &'a mut Vec<(u16, u16)>,
}

impl<'a> BatchOrder<'a> {
    fn new(
        runs: &'a mut Vec<(u8, [f32; 4])>,
        links: &'a mut Vec<(u16, u16)>,
        viewport_size: (u32, u32),
    ) -> Self {
        runs.clear();
        links.clear();
        let inv_w = (GRID_DIM as f32) / (viewport_size.0.max(1) as f32);
        let inv_h = (GRID_DIM as f32) / (viewport_size.1.max(1) as f32);
        Self {
            rank: [None; FAMILY_COUNT],
            count: 0,
            before: [0; FAMILY_COUNT],
            unions: [None; FAMILY_COUNT],
            inv_w,
            inv_h,
            cell_heads: [[NONE_LINK; GRID_CELLS]; FAMILY_COUNT],
            large_heads: [NONE_LINK; FAMILY_COUNT],
            runs,
            links,
        }
    }

    #[inline]
    fn cell_range(&self, bounds: [f32; 4]) -> (usize, usize, usize, usize) {
        let [l, t, r, b] = bounds;
        if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite()) {
            return (0, GRID_DIM - 1, 0, GRID_DIM - 1);
        }
        let max_cell = (GRID_DIM - 1) as f32;
        let x0 = (l * self.inv_w).floor().clamp(0.0, max_cell) as usize;
        let x1 = (r * self.inv_w).floor().clamp(0.0, max_cell) as usize;
        let y0 = (t * self.inv_h).floor().clamp(0.0, max_cell) as usize;
        let y1 = (b * self.inv_h).floor().clamp(0.0, max_cell) as usize;
        (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1))
    }

    #[inline]
    fn list_meets(&self, mut head: u16, bounds: [f32; 4]) -> bool {
        while head != NONE_LINK {
            let (run_idx, next) = self.links[usize::from(head)];
            if meet(self.runs[usize::from(run_idx)].1, bounds) {
                return true;
            }
            head = next;
        }
        false
    }

    fn family_meets(
        &self,
        earlier: usize,
        bounds: [f32; 4],
        range: (usize, usize, usize, usize),
    ) -> bool {
        if self.list_meets(self.large_heads[earlier], bounds) {
            return true;
        }
        let (x0, x1, y0, y1) = range;
        let heads = &self.cell_heads[earlier];
        for cy in y0..=y1 {
            let row = cy * GRID_DIM;
            for cx in x0..=x1 {
                if self.list_meets(heads[row + cx], bounds) {
                    return true;
                }
            }
        }
        false
    }

    /// Admits a run of `family` whose device bounds are `bounds`, recording
    /// that each family with an earlier run it meets draws before it;
    /// `false` when the pass already holds `MAX_REORDERED_RUNS` runs.
    fn admit(&mut self, family: u8, bounds: [f32; 4]) -> bool {
        if self.runs.len() >= MAX_REORDERED_RUNS {
            return false;
        }
        let index = usize::from(family);
        if self.rank[index].is_none() {
            self.rank[index] = Some(self.count as u8);
            self.count += 1;
        }
        let range = self.cell_range(bounds);
        for earlier in 0..FAMILY_COUNT {
            let bit = 1u8 << earlier;
            if earlier != index
                && self.before[index] & bit == 0
                && self.unions[earlier].is_some_and(|union| meet(union, bounds))
                && self.family_meets(earlier, bounds, range)
            {
                self.before[index] |= bit;
            }
        }
        let run_idx = self.runs.len() as u16;
        self.runs.push((family, bounds));
        let (x0, x1, y0, y1) = range;
        let cell_count = (x1 - x0 + 1) * (y1 - y0 + 1);
        if cell_count <= MAX_CELLS_PER_RUN {
            for cy in y0..=y1 {
                let row = cy * GRID_DIM;
                for cx in x0..=x1 {
                    let cell = row + cx;
                    if let Ok(link_idx) = u16::try_from(self.links.len())
                        && link_idx < NONE_LINK
                    {
                        self.links.push((run_idx, self.cell_heads[index][cell]));
                        self.cell_heads[index][cell] = link_idx;
                    }
                }
            }
        } else if let Ok(link_idx) = u16::try_from(self.links.len())
            && link_idx < NONE_LINK
        {
            self.links.push((run_idx, self.large_heads[index]));
            self.large_heads[index] = link_idx;
        }
        self.unions[index] = Some(union(self.unions[index], bounds));
        true
    }

    /// The families in the order their batches draw and how many there are,
    /// or `None` when two families must each draw before the other.
    fn order(&self) -> Option<([u8; FAMILY_COUNT], usize)> {
        let mut order = [0u8; FAMILY_COUNT];
        let mut placed = 0u8;
        for slot in order.iter_mut().take(self.count) {
            let next = (0..FAMILY_COUNT)
                .filter(|&family| {
                    placed & (1 << family) == 0
                        && self.rank[family].is_some()
                        && self.before[family] & !placed == 0
                })
                .min_by_key(|&family| self.rank[family])?;
            *slot = next as u8;
            placed |= 1 << next;
        }
        Some((order, self.count))
    }
}

/// Whether `inner` lies inside `outer`; a scissor with no texel lies
/// anywhere.
fn texels_within(inner: Option<TexelRect>, outer: TexelRect) -> bool {
    inner.is_none_or(|inner| {
        inner.x() >= outer.x()
            && inner.y() >= outer.y()
            && u64::from(inner.x()) + u64::from(inner.width())
                <= u64::from(outer.x()) + u64::from(outer.width())
            && u64::from(inner.y()) + u64::from(inner.height())
                <= u64::from(outer.y()) + u64::from(outer.height())
    })
}

impl super::GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors flush_segment's disjoint GPU state borrows"
    )]
    pub(super) fn try_flush_segment_early_z(
        &mut self,
        segment: &DrawSegment,
        viewport_size: (u32, u32),
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: crate::frame::RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<bool> {
        if segment.rect_batch.is_empty() || (segment.rect_batch.len() < 4 && segment.runs.len() < 2)
        {
            return Ok(false);
        }
        let identity_mapping = segment.attachment_to_root == IDENTITY_MAPPING;
        let clipped_segment = !segment.clip_table.is_unclipped_only();

        // The pass scissor: the one scissor of every family that has no
        // scissor of its own in the instance (shadows, circles, gradients).
        let mut fixed_scissor: Option<ScissorRect> = None;
        let mut agree = |scissor: ScissorRect| match fixed_scissor {
            None => {
                fixed_scissor = Some(scissor);
                true
            }
            Some(fixed) => fixed == scissor,
        };
        let mut has_linear = false;
        for run in &segment.linear_gradient_runs {
            if run.blend != flui_painting::paint::BlendMode::SrcOver || run.mesh.is_some() {
                return Ok(false);
            }
            if !agree(run.scissor) {
                return Ok(false);
            }
        }
        for region in segment
            .circle_scissors
            .iter()
            .chain(segment.shadow_scissors.iter())
        {
            if !agree(region.scissor) {
                return Ok(false);
            }
        }
        let pass_scissor = fixed_scissor.flatten();
        let (vp_w, vp_h) = viewport_size;
        let origin = self.attachment_origin;
        let Some(pass_texels) = scissor_texels(pass_scissor, (vp_w, vp_h), origin) else {
            return Ok(false);
        };
        if !segment.glyph_batch.instances.iter().all(is_compact_glyph) {
            return Ok(false);
        }

        let mut run_bounds = std::mem::take(&mut self.early_z.run_bounds);
        let mut run_links = std::mem::take(&mut self.early_z.run_links);
        let mut batches = BatchOrder::new(&mut run_bounds, &mut run_links, viewport_size);
        let admitted = (|| {
            for run in &segment.runs {
                if super::coverage::run_needs_portable(device, segment, run) {
                    return false;
                }
                let run_clip = if run.clip.is_empty() {
                    RunClip::None
                } else if !identity_mapping {
                    return false;
                } else if run.clip.integral_rect_scissor().is_some() {
                    RunClip::Scissor
                } else if run.clip.is_one_rounded_link() {
                    RunClip::Table
                } else {
                    return false;
                };
                let (family, bounds) = match &run.kind {
                    DrawRun::Rect(range) => {
                        let mut bounds = None;
                        for (piece, region) in spans_within(&segment.rect_scissors, range.clone()) {
                            for inst in &segment.rect_batch.instances[piece] {
                                if run_clip == RunClip::Table && inst.clip_id == 0 {
                                    return false;
                                }
                                if is_strictly_opaque_rect(inst) && region.scissor == pass_scissor {
                                    continue;
                                }
                                if !is_compact_rounded_rect(inst)
                                    || !texels_within(
                                        scissor_texels(region.scissor, (vp_w, vp_h), origin),
                                        pass_texels,
                                    )
                                {
                                    return false;
                                }
                                bounds = Some(union(bounds, edges(inst.bounds, FRINGE)));
                            }
                        }
                        let Some(bounds) = bounds else {
                            // Every instance is opaque: pass 1 orders it by depth.
                            continue;
                        };
                        (FAMILY_ROUNDED, bounds)
                    }
                    DrawRun::Glyph(range) => {
                        let mut bounds = None;
                        for (piece, region) in spans_within(&segment.glyph_scissors, range.clone())
                        {
                            if !texels_within(
                                scissor_texels(region.scissor, (vp_w, vp_h), origin),
                                pass_texels,
                            ) {
                                return false;
                            }
                            for glyph in &segment.glyph_batch.instances[piece] {
                                if run_clip == RunClip::Table && glyph.clip_id == 0 {
                                    return false;
                                }
                                bounds = Some(union(bounds, edges(glyph.dst_rect, 0.0)));
                            }
                        }
                        let Some(bounds) = bounds else { continue };
                        (FAMILY_GLYPH, bounds)
                    }
                    DrawRun::Circle(range) if run_clip != RunClip::Table => {
                        let mut bounds = None;
                        for inst in &segment.circle_batch.instances[range.clone()] {
                            if !is_compact_circle(inst) {
                                return false;
                            }
                            let reach = inst.center_radius[2] * inst.transform[0] + FRINGE;
                            let [cx, cy] =
                                [inst.transform_translate[0], inst.transform_translate[1]];
                            bounds = Some(union(
                                bounds,
                                [cx - reach, cy - reach, cx + reach, cy + reach],
                            ));
                        }
                        let Some(bounds) = bounds else { continue };
                        (FAMILY_CIRCLE, bounds)
                    }
                    DrawRun::Shadow(range) if run_clip != RunClip::Table => {
                        let mut bounds = None;
                        for inst in &segment.shadow_batch.instances[range.clone()] {
                            bounds = Some(union(bounds, edges(inst.bounds, 0.0)));
                        }
                        let Some(bounds) = bounds else { continue };
                        (FAMILY_SHADOW, bounds)
                    }
                    DrawRun::LinearGradient(range) if run_clip != RunClip::Table => {
                        has_linear = true;
                        let mut bounds = None;
                        for inst in &segment.linear_gradient_batch.instances[range.clone()] {
                            if inst.clip_id != 0 {
                                return false;
                            }
                            let [left, top, width, height] = inst.bounds;
                            let [m11, m12, m21, m22] = inst.transform;
                            let [tx, ty, _, _] = inst.transform_translate;
                            let (right, bottom) = (left + width, top + height);
                            for (lx, ly) in
                                [(left, top), (right, top), (left, bottom), (right, bottom)]
                            {
                                let (px, py) = (m11 * lx + m21 * ly + tx, m12 * lx + m22 * ly + ty);
                                bounds = Some(union(
                                    bounds,
                                    [px - FRINGE, py - FRINGE, px + FRINGE, py + FRINGE],
                                ));
                            }
                        }
                        let Some(bounds) = bounds else { continue };
                        (FAMILY_LINEAR, bounds)
                    }
                    _ => return false,
                };
                if !bounds.iter().all(|edge| edge.is_finite()) || !batches.admit(family, bounds) {
                    return false;
                }
            }
            true
        })();
        let family_order = admitted.then(|| batches.order()).flatten();
        self.early_z.run_bounds = run_bounds;
        self.early_z.run_links = run_links;
        let Some((family_order, family_count)) = family_order else {
            return Ok(false);
        };

        self.prepare_viewport_binding(device, pipelines, resources)?;

        let Some(depth_view) = self
            .early_z
            .acquire_depth_view(viewport_size, device, resources)
        else {
            return Ok(false);
        };

        let stop_binding = if has_linear {
            let stops = bytemuck::cast_slice(&segment.current_gradient_stops);
            if stops.is_empty() {
                None
            } else {
                let max_rows = device.limits().max_texture_dimension_2d;
                let Some(rows) =
                    crate::pipelines::effects::gradient_stop_rows(stops.len(), max_rows)
                else {
                    return Err(crate::error::Error::PreparedResourceLimit {
                        resource: "gradient stop bytes",
                        requested: stops.len(),
                        limit: max_rows as usize
                            * crate::pipelines::effects::GRADIENT_STOP_ROW_BYTES,
                    });
                };
                resources.reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
                Some(self.prepare_pooled_gradient_bind_group(device, queue, pipelines, stops, rows))
            }
        } else {
            None
        };
        let clip_table_binding = clipped_segment.then(|| {
            let uniform_slice = resources.uniform_pool_mut().alloc_padded(
                segment.clip_table.as_bytes(),
                crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
            );
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Early-Z Clip Table Bind Group"),
                layout: &pipelines.clip_table_bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_slice.as_binding_resource(),
                }],
            })
        });

        // Assign monotonic decreasing Z values in (0.0, 1.0) in painter's order.
        let total_steps = segment.rect_batch.len() + segment.runs.len();
        let denom = (total_steps + 2) as f32;
        self.early_z.clear_batches();
        let mut step = 0usize;
        for run in &segment.runs {
            match &run.kind {
                DrawRun::Rect(range) => {
                    for (piece, region) in spans_within(&segment.rect_scissors, range.clone()) {
                        let scissor = pack_texel_scissor(scissor_texels(
                            region.scissor,
                            (vp_w, vp_h),
                            origin,
                        ));
                        for inst in &segment.rect_batch.instances[piece] {
                            step += 1;
                            let z = 1.0 - (step as f32) / denom;
                            if is_strictly_opaque_rect(inst) && region.scissor == pass_scissor {
                                self.early_z.opaque_rects.push(
                                    crate::record::instancing::CompactOpaqueRectInstance {
                                        bounds: inst.bounds,
                                        color: inst.color,
                                        depth_z: z,
                                    },
                                );
                            } else {
                                self.early_z.rounded_rects.push(
                                    crate::record::instancing::CompactRoundedRectInstance {
                                        bounds: inst.bounds,
                                        color: inst.color,
                                        corner_radii: inst.corner_radii,
                                        depth_z: z,
                                        stroke_width: inst.stroke_width,
                                        clip_id: inst.clip_id,
                                        scissor,
                                    },
                                );
                            }
                        }
                    }
                }
                DrawRun::Circle(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.circle_batch.instances[range.clone()] {
                        self.early_z.circles.push(
                            crate::record::instancing::CompactCircleInstance {
                                center_radius_z: [
                                    inst.transform_translate[0],
                                    inst.transform_translate[1],
                                    inst.center_radius[2] * inst.transform[0],
                                    z,
                                ],
                                color: inst.color,
                            },
                        );
                    }
                }
                DrawRun::Glyph(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for (piece, region) in spans_within(&segment.glyph_scissors, range.clone()) {
                        let scissor = pack_texel_scissor(scissor_texels(
                            region.scissor,
                            (vp_w, vp_h),
                            origin,
                        ));
                        for inst in &segment.glyph_batch.instances[piece] {
                            self.early_z.glyphs.push(
                                crate::record::instancing::CompactGlyphInstance {
                                    dst_rect: inst.dst_rect,
                                    atlas_z: [inst.atlas[0], inst.atlas[1], inst.atlas[2], z],
                                    color: inst.color,
                                    clip_id: inst.clip_id,
                                    scissor,
                                },
                            );
                        }
                    }
                }
                DrawRun::LinearGradient(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.linear_gradient_batch.instances[range.clone()] {
                        let mut copy = *inst;
                        copy.transform_translate[2] = z;
                        self.early_z.linear_gradients.push(copy);
                    }
                }
                DrawRun::Shadow(range) => {
                    step += 1;
                    let z = 1.0 - (step as f32) / denom;
                    for inst in &segment.shadow_batch.instances[range.clone()] {
                        let mut copy = *inst;
                        copy.flags_and_depth[1] = z.to_bits();
                        self.early_z.shadows.push(copy);
                    }
                }
                _ => unreachable!("BUG: the admission walk refuses every other run"),
            }
        }
        // Front-to-back order for strictly opaque rects: hardware Hi-Z rejects
        // all occluded fragments before running a single fragment shader.
        self.early_z.opaque_rects.reverse();

        let mut upload = |label: &'static str, bytes: &[u8]| {
            (!bytes.is_empty()).then(|| {
                resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(device, encoder.untallied(), label, bytes)
                    .clone()
            })
        };
        let rect_buffer = upload(
            "Early-Z Opaque Rects",
            bytemuck::cast_slice(&self.early_z.opaque_rects),
        );
        let rounded_buffer = upload(
            "Early-Z Rounded Rects",
            bytemuck::cast_slice(&self.early_z.rounded_rects),
        );
        let circle_buffer = upload(
            "Early-Z Circles",
            bytemuck::cast_slice(&self.early_z.circles),
        );
        let glyph_buffer = upload("Early-Z Glyphs", bytemuck::cast_slice(&self.early_z.glyphs));
        let linear_buffer = upload(
            "Early-Z Linear Gradients",
            bytemuck::cast_slice(&self.early_z.linear_gradients),
        );
        let shadow_buffer = upload(
            "Early-Z Shadows",
            bytemuck::cast_slice(&self.early_z.shadows),
        );

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("Ordered Geometry Runs (Early-Z)"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target.view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: initial_load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_viewport(0.0, 0.0, vp_w as f32, vp_h as f32, 0.0, 1.0);
        pass.set_scissor(pass_texels);
        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        pass.set_vertex_buffer(0, self.unit_quad_buffer.slice(..));
        pass.set_index_buffer(
            self.unit_quad_index_buffer.slice(..),
            wgpu::IndexFormat::Uint16,
        );

        // Pass 1: Front-to-back strictly opaque rects (depth writes enabled).
        if let Some(rect_buf) = &rect_buffer {
            pass.set_pipeline(&pipelines.instanced_rect_opaque_z);
            pass.set_vertex_buffer(1, rect_buf.slice(..));
            pass.draw_indexed(0..6, 0, 0..self.early_z.opaque_rects.len() as u32);
        }

        // Pass 2: each translucent family as one batch, depth-tested against
        // the opaque rects, in the order of its first run.
        for &family in &family_order[..family_count] {
            match family {
                FAMILY_ROUNDED => {
                    if let Some(rounded_buf) = &rounded_buffer {
                        match &clip_table_binding {
                            Some(table) => {
                                pass.set_pipeline(&pipelines.instanced_rrect_clipped_z);
                                pass.set_bind_group(1, &pipelines.shape_group_one, &[]);
                                pass.set_bind_group(2, table, &[]);
                            }
                            None => pass.set_pipeline(&pipelines.instanced_rrect_unclipped_z),
                        }
                        pass.set_vertex_buffer(1, rounded_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.early_z.rounded_rects.len() as u32);
                    }
                }
                FAMILY_CIRCLE => {
                    if let Some(circle_buf) = &circle_buffer {
                        pass.set_pipeline(&pipelines.instanced_circle_unclipped_z);
                        pass.set_vertex_buffer(1, circle_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.early_z.circles.len() as u32);
                    }
                }
                FAMILY_GLYPH => {
                    if let (Some(glyph_buf), Some(glyph_bg)) =
                        (&glyph_buffer, &self.glyph_bind_group)
                    {
                        match &clip_table_binding {
                            Some(table) => {
                                pass.set_pipeline(&pipelines.instanced_glyph_clipped_z);
                                pass.set_bind_group(2, table, &[]);
                            }
                            None => pass.set_pipeline(&pipelines.instanced_glyph_unclipped_z),
                        }
                        pass.set_bind_group(1, glyph_bg, &[]);
                        pass.set_vertex_buffer(1, glyph_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.early_z.glyphs.len() as u32);
                    }
                }
                FAMILY_LINEAR => {
                    if let (Some(linear_buf), Some(stops_bg)) = (&linear_buffer, &stop_binding) {
                        pass.set_pipeline(&pipelines.linear_gradient_unclipped_z);
                        pass.set_bind_group(1, stops_bg, &[]);
                        pass.set_vertex_buffer(1, linear_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.early_z.linear_gradients.len() as u32);
                    }
                }
                FAMILY_SHADOW => {
                    if let Some(shadow_buf) = &shadow_buffer {
                        pass.set_pipeline(&pipelines.shadow_z);
                        pass.set_vertex_buffer(1, shadow_buf.slice(..));
                        pass.draw_indexed(0..6, 0, 0..self.early_z.shadows.len() as u32);
                    }
                }
                _ => unreachable!("BUG: BatchOrder holds only the five families"),
            }
        }
        Ok(true)
    }
}

impl MemoryHolder for EarlyZState {
    fn report(&mut self, report: &mut HolderReport<'_>) {
        let bytes = self.depth_bytes();
        let kind = MemoryHolderKind::DepthAttachments;
        report.held(kind, MemoryClass::Transient, bytes);
        report.dropped(kind, &mut self.dropped);
    }

    fn begin_draw(&mut self, now: DrawTick) {
        self.now = now;
    }

    fn oldest(&self, class: MemoryClass, now: DrawTick) -> Option<DrawTick> {
        if class != MemoryClass::Transient {
            return None;
        }
        self.depth_textures
            .iter()
            .map(|(_, att)| att.last_used)
            .filter(|tick| *tick < now)
            .min()
    }

    fn evict_oldest(&mut self, class: MemoryClass, before: DrawTick, _need: u64) -> Evicted {
        if class != MemoryClass::Transient {
            return Evicted::default();
        }
        let held = self.depth_bytes();
        self.depth_textures.retain(|_, att| att.last_used >= before);
        let bytes = held - self.depth_bytes();
        self.dropped.add(MemoryClass::Transient, bytes);
        Evicted { bytes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::instancing::GlyphPage;

    /// An axis-aligned glyph is drawn compact on every page, a silhouette
    /// included, except a distance field with an edge bias, whose bias lane
    /// the compact instance takes for its depth: a silhouette's as well as a
    /// glyph's. The route keeps a biased field glyph off the identity
    /// transform today; this holds the rule for the quad itself.
    #[test]
    fn a_compact_glyph_is_axis_aligned_and_keeps_no_edge_bias() {
        let rect = [0.0, 0.0, 8.0, 8.0];
        let white = [1.0; 4];
        let mask =
            GlyphInstance::with_rgba(rect, [0, 0], GlyphPage::new(GlyphPageKind::Mask), white);
        let color =
            GlyphInstance::with_rgba(rect, [0, 0], GlyphPage::new(GlyphPageKind::Color), white);
        let field = GlyphInstance::with_msdf(rect, [0, 0], 0.0, white);
        let biased = GlyphInstance::with_msdf(rect, [0, 0], 0.25, white);
        // (row, instance, drawn compact)
        let rows = [
            ("a mask", mask, true),
            ("a mask's silhouette", mask.silhouette(), true),
            ("a colour image's silhouette", color.silhouette(), true),
            ("a field without bias", field, true),
            (
                "a field's silhouette without bias",
                field.silhouette(),
                true,
            ),
            ("a field with bias", biased, false),
            ("a biased field's silhouette", biased.silhouette(), false),
            (
                "a mapped mask",
                mask.with_affine([1.0, 0.0, 0.0, 1.0], [2.0, 0.0]),
                false,
            ),
        ];
        let failed: Vec<&str> = rows
            .iter()
            .filter(|(_, glyph, want)| is_compact_glyph(glyph) != *want)
            .map(|(row, ..)| *row)
            .collect();
        assert!(failed.is_empty(), "{failed:?}");
    }

    /// A page survives its lane, and a silhouette's silhouette is itself:
    /// the uncorrected bit is set, never added again.
    #[test]
    fn a_glyph_page_reads_back_from_its_lane() {
        for kind in [
            GlyphPageKind::Mask,
            GlyphPageKind::Color,
            GlyphPageKind::ColorSilhouette,
            GlyphPageKind::Msdf,
        ] {
            let page = GlyphPage::new(kind);
            for page in [page, page.silhouette(), page.silhouette().silhouette()] {
                assert_eq!(GlyphPage::from_lane(page.lane()), Some(page), "{page:?}");
            }
            assert_eq!(
                page.silhouette().silhouette(),
                page.silhouette(),
                "{kind:?}"
            );
        }
        // The values the glyph shaders decode: kind in bits 0 and 1, bit 2
        // for coverage drawn uncorrected.
        let lanes = [
            GlyphPage::new(GlyphPageKind::Mask).lane(),
            GlyphPage::new(GlyphPageKind::Color).lane(),
            GlyphPage::new(GlyphPageKind::Color).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).lane(),
            GlyphPage::new(GlyphPageKind::Mask).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).silhouette().lane(),
        ];
        assert_eq!(lanes, [0.0, 1.0, 2.0, 3.0, 4.0, 7.0]);
        assert_eq!(GlyphPage::from_lane(5.0), None);
    }

    fn brute_force_order(items: &[(u8, [f32; 4])]) -> Option<([u8; FAMILY_COUNT], usize)> {
        let mut rank = [None; FAMILY_COUNT];
        let mut count = 0usize;
        let mut before = [0u8; FAMILY_COUNT];
        for (i, &(fam, b)) in items.iter().enumerate() {
            let idx = usize::from(fam);
            if rank[idx].is_none() {
                rank[idx] = Some(count as u8);
                count += 1;
            }
            for &(other_fam, other_b) in &items[..i] {
                let other = usize::from(other_fam);
                if other != idx && meet(other_b, b) {
                    before[idx] |= 1u8 << other;
                }
            }
        }
        let mut order = [0u8; FAMILY_COUNT];
        let mut placed = 0u8;
        for slot in order.iter_mut().take(count) {
            let next = (0..FAMILY_COUNT)
                .filter(|&family| {
                    placed & (1 << family) == 0
                        && rank[family].is_some()
                        && before[family] & !placed == 0
                })
                .min_by_key(|&family| rank[family])?;
            *slot = next as u8;
            placed |= 1 << next;
        }
        Some((order, count))
    }

    #[test]
    fn spatial_grid_batch_order_matches_brute_force_reference() {
        let mut state: u64 = 0x5EED_CAFE_BABE_1234;
        let mut next_u32 = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (state >> 32) as u32
        };

        let mut runs = Vec::new();
        let mut links = Vec::new();
        for trial in 0..64 {
            let count = 8 + (trial % 48);
            let mut items = Vec::with_capacity(count);
            for idx in 0..count {
                let fam = (next_u32() as u8) % (FAMILY_COUNT as u8);
                let bounds = if idx % 11 == 0 {
                    // Wide run spanning > 4 cells (goes to large_heads).
                    [-20.0, -10.0, 1400.0, 900.0]
                } else if idx % 13 == 0 {
                    // Off-screen negative coordinates.
                    [-200.0, -150.0, -50.0, -20.0]
                } else {
                    let x = ((next_u32() % 1920) as f32) - 40.0;
                    let y = ((next_u32() % 1080) as f32) - 40.0;
                    let w = 10.0 + ((next_u32() % 180) as f32);
                    let h = 10.0 + ((next_u32() % 180) as f32);
                    [x, y, x + w, y + h]
                };
                items.push((fam, bounds));
            }

            let mut grid = BatchOrder::new(&mut runs, &mut links, (1920, 1080));
            for &(fam, b) in &items {
                assert!(grid.admit(fam, b));
            }
            let got = grid.order();
            let expected = brute_force_order(&items);
            assert_eq!(got, expected, "trial {trial} mismatch");
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod early_z_state_tests {
    use super::{EarlyZState, depth_bytes};
    use crate::{
        device::domain::{DeviceDomain, PreparedCost, PreparedIrLimits, SubmissionSerial},
        resources::GpuResources,
        resources::memory::{MemoryHolder, MemoryLedger, evict_to},
    };

    /// An attachment in the LRU keeps its charge after the prepared
    /// admission of the segment that made it retires, and the ledger's
    /// order releases it only once a later draw no longer uses it.
    #[test]
    fn an_early_z_attachment_stays_charged_while_it_sits_in_its_lru() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = DeviceDomain::new(std::sync::Arc::clone(&device), queue);
        let mut resources = GpuResources::new(domain);
        let mut ledger = MemoryLedger::default();
        let mut state = EarlyZState::new();
        state.begin_draw(ledger.tick());

        let _ = state
            .acquire_depth_view((16, 8), &device, &mut resources)
            .expect("the depth attachment is admitted");
        drop(resources.take_prepared_permits());
        assert_eq!(
            ledger.measure(&mut [&mut state]).transient,
            depth_bytes((16, 8)),
            "the attachment is counted while the LRU keeps it"
        );

        let _ = evict_to(&mut ledger, &mut [&mut state], 0);
        assert_eq!(
            ledger.measure(&mut [&mut state]).transient,
            depth_bytes((16, 8)),
            "the draw that used it keeps it"
        );
        ledger.advance_tick();
        state.begin_draw(ledger.tick());
        let _ = evict_to(&mut ledger, &mut [&mut state], 0);
        assert!(state.depth_textures.is_empty());
        let done = SubmissionSerial::default();
        ledger.sweep(done, done);
        assert_eq!(ledger.measure(&mut [&mut state]).transient, 0);
    }

    #[test]
    fn early_z_state_caches_two_depth_sizes_refuses_over_budget_and_reclaims_arenas() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let domain = DeviceDomain::with_limits(
            std::sync::Arc::clone(&device),
            queue,
            PreparedIrLimits {
                // Two objects per attachment: the 4x4 and 8x8 fit, a
                // third does not.
                cost: PreparedCost::objects(4),
                submissions: 16,
                frame_submissions: 16,
            },
        );
        let mut resources = GpuResources::new(domain);
        let mut state = EarlyZState::new();

        let view_4x4 = state
            .acquire_depth_view((4, 4), &device, &mut resources)
            .expect("4x4 depth attachment fits quota");
        let view_8x8 = state
            .acquire_depth_view((8, 8), &device, &mut resources)
            .expect("8x8 depth attachment fits quota");
        assert_eq!(
            state.acquire_depth_view((4, 4), &device, &mut resources),
            Some(view_4x4),
            "2-slot LRU reuses 4x4 without recharging quota"
        );
        assert!(
            state
                .acquire_depth_view((16, 16), &device, &mut resources)
                .is_none(),
            "over-quota depth allocation falls back without panicking"
        );
        assert_eq!(
            state.acquire_depth_view((8, 8), &device, &mut resources),
            Some(view_8x8),
            "refused insertion leaves existing LRU entries intact"
        );

        state.opaque_rects.reserve(16);
        state.rounded_rects.reserve(16);
        state.circles.reserve(16);
        state.glyphs.reserve(16);
        state.linear_gradients.reserve(16);
        state.shadows.reserve(16);
        state.run_bounds.reserve(16);
        state.run_links.reserve(16);

        state.release_scratch();
        assert!(
            !state.depth_textures.is_empty(),
            "the ledger owns the attachments"
        );
        assert_eq!(state.opaque_rects.capacity(), 0);
        assert_eq!(state.rounded_rects.capacity(), 0);
        assert_eq!(state.circles.capacity(), 0);
        assert_eq!(state.glyphs.capacity(), 0);
        assert_eq!(state.linear_gradients.capacity(), 0);
        assert_eq!(state.shadows.capacity(), 0);
        assert_eq!(state.run_bounds.capacity(), 0);
        assert_eq!(state.run_links.capacity(), 0);
    }
}
