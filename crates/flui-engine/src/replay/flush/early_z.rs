//! Painter's-order early-Z for one segment (ADR-0427 §3).
//!
//! Strictly opaque, pixel-aligned axis-aligned rectangles, each cut by its
//! scissor, get monotonically decreasing depths in `(0.0, 1.0)` and draw front
//! to back in one compact 36-byte instanced draw, and with them the solid part of each opaque
//! rounded box ([`solid_part`]), so hardware Hi-Z rejects what
//! they hide. Every other draw then tests that depth, in the order of its run in
//! the segment. Recording has joined the runs of a kind (`record::run_order`),
//! so a page comes to about one draw a kind (ADR-0510).
//!
//! A run under a clip is admitted when its draws carry the clip and no
//! coverage mask is read for it (`run_clip`): their scissor holds the
//! rectangles that leave whole pixels, and the slot they name in the clip table
//! one other shape among them. Compact rounded and glyph instances carry both.
//! A gradient and a shadow draw once a scissor, and under no slot.

use std::ops::Range;

use super::{DrawRun, DrawSegment, ScissorRect, clip_stretch, run_clip::run_clip, scissor_texels};

use crate::{
    device::samples::Samples,
    pipelines::{runs::EarlyZPipeline, unit_quad::EARLY_Z_DEPTH},
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        clip_chain::ClipForm,
        command_ir::{RecordedRun, spans_within},
        effects::LinearGradientInstance,
        instancing::{
            CompactGlyphInstance, CompactOpaqueRectInstance, CompactRoundedRectInstance,
            GlyphInstance, GlyphPageKind, RectInstance, ShadowInstance, pack_texel_scissor,
        },
    },
    replay::{GpuReplay, ReplayContext, quad},
    resources::{glyph_atlas::GlyphBindings, uniform_pool::RingBlock},
};

/// Scratch arenas owned by [`super::GpuReplay`] for Painter's-Order Early-Z
/// passes (ADR-0427 §3). The depth a pass tests against is one of the
/// attachments the painter's passes take in turn (ADR-0542 §2).
pub(crate) struct EarlyZState {
    opaque_rects: Vec<CompactOpaqueRectInstance>,
    rounded_rects: Vec<CompactRoundedRectInstance>,
    glyphs: Vec<CompactGlyphInstance>,
    linear_gradients: Vec<LinearGradientInstance>,
    shadows: Vec<ShadowInstance>,
    draws: Vec<BatchDraw>,
    /// The passes drawn so far, by which a test names the route of its frame.
    #[cfg(all(test, feature = "testing"))]
    passes: usize,
}

impl EarlyZState {
    pub(crate) fn new() -> Self {
        Self {
            opaque_rects: Vec::new(),
            rounded_rects: Vec::new(),
            glyphs: Vec::new(),
            linear_gradients: Vec::new(),
            shadows: Vec::new(),
            draws: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            passes: 0,
        }
    }

    /// Lets the scratch arenas' room go.
    pub(crate) fn release_scratch(&mut self) {
        self.opaque_rects.clear();
        self.opaque_rects.shrink_to_fit();
        self.rounded_rects.clear();
        self.rounded_rects.shrink_to_fit();
        self.glyphs.clear();
        self.glyphs.shrink_to_fit();
        self.linear_gradients.clear();
        self.linear_gradients.shrink_to_fit();
        self.shadows.clear();
        self.shadows.shrink_to_fit();
        self.draws.clear();
        self.draws.shrink_to_fit();
    }

    fn clear_batches(&mut self) {
        self.draws.clear();
        self.opaque_rects.clear();
        self.rounded_rects.clear();
        self.glyphs.clear();
        self.linear_gradients.clear();
        self.shadows.clear();
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.opaque_rects.reserve(64);
    }

    /// The passes drawn since this state was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn passes_drawn(&self) -> usize {
        self.passes
    }

    /// The depths of the last early-Z pass in the order its boxes were painted in, each with
    /// whether an opaque rectangle has it: `None` where no pass was drawn.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn box_depths(&self) -> Option<Vec<(f32, bool)>> {
        let opaque = self.opaque_rects.iter().map(|rect| (rect.depth_z, true));
        let boxes = self.rounded_rects.iter().map(|rect| (rect.depth_z, false));
        let mut depths: Vec<_> = opaque.chain(boxes).collect();
        depths.sort_by(|one, other| other.0.total_cmp(&one.0));
        (self.passes > 0).then_some(depths)
    }

    /// Whether an early-Z pass since this state was made, or since a critical
    /// reclaim, drew a box or a circle through the compact rounded shader
    /// (`rect_rounded_z.wgsl`): each pass clears its arena and keeps its capacity.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_box_drawn(&self) -> bool {
        self.rounded_rects.capacity() > 0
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
            + self.glyphs.capacity()
            + self.linear_gradients.capacity()
            + self.shadows.capacity()
            + self.draws.capacity()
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

/// The least area of a [`solid_part`], cut by its scissor, worth a rectangle of its own, in
/// device pixels: a smaller one hides less than its vertices cost.
const LEAST_SOLID_AREA: f32 = 1024.0;

/// The whole pixels a compact rounded box covers with its opaque colour, as one rectangle
/// `[x, y, width, height]`: the box inset at each side by what its longer corner there takes,
/// `r (1 - 1/√2)`, where a square between two arcs touches both. The centre of a pixel within it
/// lies half a pixel or more inside every side and arc, which is where coverage is whole.
///
/// `None` for a box that hides nothing: a translucent one, a band, or one its clip may cut.
fn solid_part(inst: &RectInstance) -> Option<[f32; 4]> {
    const CORNER: f32 = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
    if inst.color[3] < 1.0 || inst.stroke_width != 0.0 || inst.clip_id != 0 {
        return None;
    }
    let [x, y, width, height] = inst.bounds;
    let [top_left, top_right, bottom_right, bottom_left] = inst.corner_radii;
    let left = (x + top_left.max(bottom_left) * CORNER).ceil();
    let top = (y + top_left.max(top_right) * CORNER).ceil();
    let right = (x + width - top_right.max(bottom_right) * CORNER).floor();
    let bottom = (y + height - bottom_right.max(bottom_left) * CORNER).floor();
    let (width, height) = (right - left, bottom - top);
    (width > 0.0 && height > 0.0).then_some([left, top, width, height])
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

/// The compact instances a draw takes, and the pipeline that goes with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Batch {
    Rounded,
    Glyph,
    LinearGradient,
    Shadow,
}

/// One draw of the pass.
#[derive(Clone, Debug)]
struct BatchDraw {
    batch: Batch,
    instances: Range<u32>,
    /// Whether a draw among them names a slot of the clip table.
    slots: bool,
    /// The scissor of the pass, which instances that carry their own leave whole.
    scissor: TexelRect,
}

/// Adds `draw` to what the pass draws: to its last draw where one call draws
/// both.
fn add_draw(draws: &mut Vec<BatchDraw>, draw: BatchDraw) {
    if draw.instances.is_empty() {
        return;
    }
    if let Some(last) = draws.last_mut()
        && last.batch == draw.batch
        && last.slots == draw.slots
        && last.scissor == draw.scissor
        && last.instances.end == draw.instances.start
    {
        last.instances.end = draw.instances.end;
        return;
    }
    draws.push(draw);
}

/// Adds the draws of `instances`, each its clip's id and its `[x, y, width,
/// height]`, which lie in the arena of `batch` from `first` on and hold their
/// own scissors: one draw where none of them names a slot (`slots`), else one a
/// stretch ([`clip_stretch`]).
fn add_stretches(
    draws: &mut Vec<BatchDraw>,
    (batch, scissor): (Batch, TexelRect),
    slots: bool,
    first: usize,
    instances: impl ExactSizeIterator<Item = (u32, [f32; 4])>,
) {
    let mut add = |range: Range<usize>, slots| {
        add_draw(
            draws,
            BatchDraw {
                batch,
                instances: range.start as u32..range.end as u32,
                slots,
                scissor,
            },
        );
    };
    if !slots {
        add(first..first + instances.len(), false);
        return;
    }
    let areas = instances.map(|(clip, [_, _, width, height])| (clip != 0, width * height));
    for stretch in clip_stretch::split(first, areas) {
        add(stretch.draws, stretch.slots);
    }
}

/// Whether `run` draws under `clip` through the compact pipelines.
fn is_compact_run(segment: &DrawSegment, run: &DrawRun, clip: ClipForm) -> bool {
    if clip == ClipForm::Mask {
        return false;
    }
    match run {
        DrawRun::Rect(range) => segment.rect_batch.instances[range.clone()]
            .iter()
            .all(|rect| is_strictly_opaque_rect(rect) || is_compact_rounded_rect(rect)),
        DrawRun::Glyph(range) => segment.glyph_batch.instances[range.clone()]
            .iter()
            .all(is_compact_glyph),
        DrawRun::Shadow(_) | DrawRun::LinearGradient(_) => clip != ClipForm::Slot,
        _ => false,
    }
}

/// The part of an opaque rectangle its scissor leaves, both on whole pixels:
/// `[x, y, width, height]` in root pixels, `None` for nothing.
fn cut_by_scissor(
    [x, y, width, height]: [f32; 4],
    scissor: TexelRect,
    origin: AttachmentOrigin,
) -> Option<[f32; 4]> {
    let root = |origin: i64, texel: u32| (origin + i64::from(texel)) as f32;
    let left = x.max(root(origin.x, scissor.x()));
    let top = y.max(root(origin.y, scissor.y()));
    let right = (x + width).min(root(origin.x, scissor.x() + scissor.width()));
    let bottom = (y + height).min(root(origin.y, scissor.y() + scissor.height()));
    (left < right && top < bottom).then_some([left, top, right - left, bottom - top])
}

impl EarlyZState {
    /// Fills the arenas with the compact instances of `segment`'s runs and
    /// lists the draws they come to. Every run is one [`is_compact_run`] is true
    /// of. `base_stop` is where the stops of the segment's gradients begin.
    fn lay_out(
        &mut self,
        segment: &DrawSegment,
        clip_of: impl Fn(&RecordedRun) -> ClipForm,
        size: (u32, u32),
        whole: TexelRect,
        origin: AttachmentOrigin,
        base_stop: u32,
    ) {
        self.clear_batches();
        let texels = |scissor: ScissorRect| scissor_texels(scissor, size, origin);
        // Decreasing depths in (0.0, 1.0) in the order the runs are drawn in.
        // A box takes two, its own and one before it for its solid part.
        let steps = 2 * segment.rect_batch.len() + segment.runs.len();
        let depth_of = |step: usize| 1.0 - (step as f32) / ((steps + 2) as f32);
        let mut step = 0_usize;
        let mut next_depth = || {
            step += 1;
            depth_of(step)
        };
        for recorded in &segment.runs {
            let slots = clip_of(recorded) == ClipForm::Slot;
            let run = &recorded.kind;
            match run {
                DrawRun::Rect(range) => {
                    let first = self.rounded_rects.len();
                    for (piece, region) in spans_within(&segment.rect_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let packed = pack_texel_scissor(Some(scissor));
                        for rect in &segment.rect_batch.instances[piece] {
                            let depth_z = next_depth();
                            if is_strictly_opaque_rect(rect) {
                                if let Some(bounds) = cut_by_scissor(rect.bounds, scissor, origin) {
                                    self.opaque_rects.push(CompactOpaqueRectInstance {
                                        bounds,
                                        color: rect.color,
                                        depth_z,
                                    });
                                }
                                continue;
                            }
                            // Nearer than the box itself, so it is not shaded twice, and
                            // farther than whatever stands on it. The first box painted has
                            // nothing beneath it to hide.
                            let solid = (depth_z < depth_of(1))
                                .then(|| solid_part(rect))
                                .flatten()
                                .and_then(|part| cut_by_scissor(part, scissor, origin))
                                .filter(|&[_, _, width, height]| {
                                    width * height >= LEAST_SOLID_AREA
                                });
                            if let Some(bounds) = solid {
                                self.opaque_rects.push(CompactOpaqueRectInstance {
                                    bounds,
                                    color: rect.color,
                                    depth_z: next_depth(),
                                });
                            }
                            self.rounded_rects.push(CompactRoundedRectInstance {
                                bounds: rect.bounds,
                                color: rect.color,
                                corner_radii: rect.corner_radii,
                                depth_z,
                                stroke_width: rect.stroke_width,
                                clip_id: rect.clip_id,
                                scissor: packed,
                            });
                        }
                    }
                    let rects = self.rounded_rects[first..].iter();
                    let rects = rects.map(|rect| (rect.clip_id, rect.bounds));
                    add_stretches(
                        &mut self.draws,
                        (Batch::Rounded, whole),
                        slots,
                        first,
                        rects,
                    );
                }
                DrawRun::Glyph(range) => {
                    let depth_z = next_depth();
                    let first = self.glyphs.len();
                    for (piece, region) in spans_within(&segment.glyph_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let packed = pack_texel_scissor(Some(scissor));
                        self.glyphs
                            .extend(segment.glyph_batch.instances[piece].iter().map(|glyph| {
                                CompactGlyphInstance {
                                    dst_rect: glyph.dst_rect,
                                    atlas_z: [
                                        glyph.atlas[0],
                                        glyph.atlas[1],
                                        glyph.atlas[2],
                                        depth_z,
                                    ],
                                    color: glyph.color,
                                    clip_id: glyph.clip_id,
                                    scissor: packed,
                                }
                            }));
                    }
                    let glyphs = self.glyphs[first..].iter();
                    let glyphs = glyphs.map(|glyph| (glyph.clip_id, glyph.dst_rect));
                    add_stretches(&mut self.draws, (Batch::Glyph, whole), slots, first, glyphs);
                }
                DrawRun::LinearGradient(_) => {
                    let depth_z = next_depth();
                    for (piece, span) in segment.gradient_spans(run) {
                        let Some(scissor) = texels(span.scissor) else {
                            continue;
                        };
                        let first = self.linear_gradients.len() as u32;
                        self.linear_gradients.extend(
                            segment.linear_gradient_batch.instances[piece]
                                .iter()
                                .map(|gradient| {
                                    let mut gradient = *gradient;
                                    gradient.stop_offset += base_stop;
                                    gradient.transform_translate[2] = depth_z;
                                    gradient
                                }),
                        );
                        let instances = first..self.linear_gradients.len() as u32;
                        add_draw(
                            &mut self.draws,
                            BatchDraw {
                                batch: Batch::LinearGradient,
                                instances,
                                slots: false,
                                scissor,
                            },
                        );
                    }
                }
                DrawRun::Shadow(range) => {
                    let depth_z = next_depth();
                    for (piece, region) in spans_within(&segment.shadow_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let first = self.shadows.len() as u32;
                        self.shadows
                            .extend(segment.shadow_batch.instances[piece].iter().map(|shadow| {
                                let mut shadow = *shadow;
                                shadow.flags_and_depth[1] = depth_z.to_bits();
                                shadow
                            }));
                        let instances = first..self.shadows.len() as u32;
                        add_draw(
                            &mut self.draws,
                            BatchDraw {
                                batch: Batch::Shadow,
                                instances,
                                slots: false,
                                scissor,
                            },
                        );
                    }
                }
                _ => unreachable!("BUG: a run without a compact pipeline is refused before"),
            }
        }
        // Front to back: hardware Hi-Z rejects what an opaque rectangle hides
        // before a fragment shader runs.
        self.opaque_rects.reverse();
    }
}

impl GpuReplay {
    /// Draws `segment` in one pass with a depth attachment when every one of
    /// its runs has a compact pipeline; draws nothing and answers `false`
    /// otherwise.
    pub(super) fn try_flush_segment_early_z(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
        target: crate::device::RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<bool> {
        let size = ctx.viewport_size;
        let Some(whole) = TexelRect::whole(size) else {
            return Ok(false);
        };
        let clip_of = |run: &RecordedRun| run_clip(ctx.device, segment, run);
        if !segment.early_z_has_a_pipeline_for_all()
            || (segment.rect_batch.len() < 4 && segment.runs.len() < 2)
            || !segment
                .runs
                .iter()
                .all(|run| is_compact_run(segment, &run.kind, clip_of(run)))
        {
            return Ok(false);
        }

        self.prepare_viewport_binding(ctx.device, ctx.pipelines, ctx.resources)?;
        // A refused depth leaves the segment to the ordered route, before a
        // gradient stop slot is reserved or an instance uploaded.
        let taken = ctx
            .resources
            .take_spare_attachment(size, EARLY_Z_DEPTH, Samples::One);
        let depth_view = match taken {
            Ok(depth) => depth,
            Err(refused) => {
                tracing::debug!(
                    requested = refused.requested,
                    limit = refused.limit,
                    "the memory ledger's hard limit refused the depth of an early-Z pass"
                );
                return Ok(false);
            }
        };
        let (stop_binding, base_stop) = if segment.linear_gradient_batch.is_empty() {
            (None, 0)
        } else {
            self.prepare_gradient_stops(segment, ctx)?
        };
        let clip_of = |run: &RecordedRun| run_clip(ctx.device, segment, run);
        self.early_z.lay_out(
            segment,
            clip_of,
            size,
            whole,
            self.attachment_origin,
            base_stop,
        );
        #[cfg(all(test, feature = "testing"))]
        {
            self.early_z.passes += 1;
        }
        let clip_table = self.early_z.draws.iter().any(|draw| draw.slots).then(|| {
            ctx.resources.uniform_pool_mut().alloc_block(
                RingBlock::ClipTable,
                segment.clip_table.as_bytes(),
                &ctx.pipelines.clip_table_bind_group_layout,
            )
        });

        let mut upload = |label: &'static str, bytes: &[u8]| {
            (!bytes.is_empty()).then(|| {
                ctx.resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        ctx.device,
                        ctx.encoder.untallied(),
                        label,
                        bytes,
                    )
                    .clone()
            })
        };
        let state = &self.early_z;
        let opaque = upload(
            "Early-Z Opaque Rects",
            bytemuck::cast_slice(&state.opaque_rects),
        );
        let rounded = upload(
            "Early-Z Rounded Rects",
            bytemuck::cast_slice(&state.rounded_rects),
        );
        let glyphs = upload("Early-Z Glyphs", bytemuck::cast_slice(&state.glyphs));
        let gradients = upload(
            "Early-Z Linear Gradients",
            bytemuck::cast_slice(&state.linear_gradients),
        );
        let shadows = upload("Early-Z Shadows", bytemuck::cast_slice(&state.shadows));

        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
        pass.set_viewport(size);
        pass.set_scissor(whole);
        pass.set_bind_group(0, &self.viewport_bind_group, &[]);
        self.quads.bind(&mut pass);

        let (device, pipelines) = (ctx.device, &*ctx.pipelines);
        // Pass 1: the opaque rectangles, front to back, which write depth.
        if let Some(opaque) = &opaque {
            pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::OpaqueRect));
            pass.set_vertex_buffer(1, opaque.slice(..));
            pass.draw_indexed(quad::QUAD, 0, 0..state.opaque_rects.len() as u32);
        }

        // Pass 2: the other draws in their order, tested against that depth.
        let mut bound = None;
        let mut scissor = whole;
        for draw in &state.draws {
            if bound != Some((draw.batch, draw.slots)) {
                let table = clip_table.as_ref().filter(|_| draw.slots);
                let instances = match draw.batch {
                    Batch::Rounded => {
                        if let Some(table) = table {
                            pass.set_pipeline(
                                pipelines.early_z(device, EarlyZPipeline::RoundedRectClipped),
                            );
                            pass.set_bind_group(1, &ctx.pipelines.shape_group_one, &[]);
                            table.bind(2, &mut pass);
                        } else {
                            pass.set_pipeline(
                                pipelines.early_z(device, EarlyZPipeline::RoundedRect),
                            );
                        }
                        &rounded
                    }
                    Batch::Glyph => {
                        let Some(atlas) = self.glyph_bindings.as_ref().map(GlyphBindings::group)
                        else {
                            continue;
                        };
                        let kind = match (table, segment.takes_stripes) {
                            (None, false) => EarlyZPipeline::Glyph,
                            (None, true) => EarlyZPipeline::GlyphStripes,
                            (Some(_), false) => EarlyZPipeline::GlyphClipped,
                            (Some(_), true) => EarlyZPipeline::GlyphClippedStripes,
                        };
                        pass.set_pipeline(pipelines.early_z(device, kind));
                        if let Some(table) = table {
                            table.bind(2, &mut pass);
                        }
                        pass.set_bind_group(1, atlas, &[]);
                        &glyphs
                    }
                    Batch::LinearGradient => {
                        let Some(stops) = &stop_binding else {
                            continue;
                        };
                        pass.set_pipeline(
                            pipelines.early_z(device, EarlyZPipeline::LinearGradient),
                        );
                        pass.set_bind_group(1, stops, &[]);
                        &gradients
                    }
                    Batch::Shadow => {
                        pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::Shadow));
                        &shadows
                    }
                };
                let Some(instances) = instances else {
                    continue;
                };
                pass.set_vertex_buffer(1, instances.slice(..));
                bound = Some((draw.batch, draw.slots));
            }
            if scissor != draw.scissor {
                pass.set_scissor(draw.scissor);
                scissor = draw.scissor;
            }
            let mesh = match draw.batch {
                Batch::Rounded | Batch::LinearGradient => self.quads.of_box(),
                Batch::Glyph | Batch::Shadow => quad::QUAD,
            };
            pass.draw_indexed(mesh, 0, draw.instances.clone());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::instancing::GlyphPage;
    use flui_platform::SubpixelOrder;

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

    /// An upright opaque box in device pixels.
    fn upright_box(bounds: [f32; 4], corner_radii: [f32; 4]) -> RectInstance {
        RectInstance {
            bounds,
            color: [0.5, 0.5, 0.5, 1.0],
            corner_radii,
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 2],
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        }
    }

    /// Every pixel of a solid part lies half a pixel or more inside the box's sides and arcs, so
    /// its coverage is whole, wherever the box stands on the grid; and the part is not needlessly
    /// small: at a corner of one radius it leaves out under a pixel past the square in the arc.
    ///
    /// Red-check: halve `CORNER`, and a pixel past an arc is in the part.
    #[test]
    fn a_solid_part_holds_whole_pixels_alone() {
        let radii = [
            [0.0; 4],
            [16.0; 4],
            [40.0; 4],
            [3.0, 24.0, 0.0, 11.5],
            [30.0, 0.0, 7.0, 0.0],
        ];
        for corners in radii {
            for offset in [0.0, 0.3, 0.5, 0.9] {
                let (x, y, width, height) = (10.0 + offset, 20.0 + offset, 80.4, 80.0);
                let bounds = [x, y, width, height].map(|side| side as f32);
                let inst = upright_box(bounds, corners);
                let part = solid_part(&inst).expect("an opaque box of 80 by 80 hides something");
                let [left, top, across, down] = part.map(f64::from);
                assert!(
                    part.iter().all(|side| side.fract() == 0.0),
                    "{corners:?} at {offset}: whole pixels, {part:?}"
                );
                let longest = f64::from(corners.iter().copied().fold(0.0, f32::max));
                assert!(
                    across.min(down) >= 80.0 - 2.0 * (longest * 0.293 + 1.0),
                    "{corners:?} at {offset}: {part:?}"
                );
                let ends = |start: f64, length: f64| [start + 0.5, start + length - 0.5];
                for (column, pixel_x) in ends(left, across).into_iter().enumerate() {
                    for (row, pixel_y) in ends(top, down).into_iter().enumerate() {
                        // Past the sides, then past the arc about the corner nearest the pixel.
                        let to_side = [
                            pixel_x - x,
                            pixel_y - y,
                            x + width - pixel_x,
                            y + height - pixel_y,
                        ];
                        let radius = f64::from(corners[[[0, 3], [1, 2]][column][row]]);
                        let within = [to_side[column * 2], to_side[row * 2 + 1]];
                        let past = within.map(|within| (radius - within).max(0.0));
                        let to_arc = if past[0] > 0.0 && past[1] > 0.0 {
                            radius - past[0].hypot(past[1])
                        } else {
                            f64::MAX
                        };
                        let inside = to_side.into_iter().fold(to_arc, f64::min);
                        assert!(
                            inside >= 0.5 - 1e-4,
                            "{corners:?} at {offset}: ({pixel_x}, {pixel_y}) is {inside} inside"
                        );
                    }
                }
            }
        }
    }

    /// A box that lets anything through, or may be cut, hides nothing.
    #[test]
    fn a_box_that_shows_what_is_under_it_has_no_solid_part() {
        let opaque = upright_box([0.0, 0.0, 80.0, 80.0], [8.0; 4]);
        assert!(solid_part(&opaque).is_some());
        let mut translucent = opaque;
        translucent.color[3] = 0.99;
        let mut band = opaque;
        band.stroke_width = 2.0;
        let mut cut = opaque;
        cut.clip_id = 1;
        for (name, inst) in [
            ("translucent", translucent),
            ("a band", band),
            ("under a clip", cut),
        ] {
            assert_eq!(solid_part(&inst), None, "{name}");
        }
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
            GlyphPageKind::Stripes,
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
        // for coverage drawn uncorrected, bit 3 for a mask of three
        // coverages, bits 4 and 5 for the order it is drawn in, bit 6 for a
        // glyph filled with a gradient.
        let lanes = [
            GlyphPage::new(GlyphPageKind::Mask).lane(),
            GlyphPage::new(GlyphPageKind::Color).lane(),
            GlyphPage::new(GlyphPageKind::Color).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).lane(),
            GlyphPage::new(GlyphPageKind::Mask).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Stripes).lane(),
            GlyphPage::new(GlyphPageKind::Stripes).silhouette().lane(),
        ];
        assert_eq!(lanes, [0.0, 1.0, 2.0, 3.0, 4.0, 7.0, 8.0, 12.0]);
        for (order, lane) in [(SubpixelOrder::Rgb, 24.0), (SubpixelOrder::Bgr, 40.0)] {
            let page = GlyphPage::new(GlyphPageKind::Stripes).in_stripes(Some(order));
            assert_eq!(page.map(GlyphPage::lane), Some(lane), "{order:?}");
            for lane in [lane, lane + 64.0] {
                let page = GlyphPage::from_lane(lane).expect("a page in stripes");
                assert_eq!(page.lane(), lane);
                assert_eq!(page.in_stripes(Some(order)), Some(page), "{order:?}");
            }
        }
        for lane in [64.0, 67.0, 72.0] {
            assert_eq!(GlyphPage::from_lane(lane).map(GlyphPage::lane), Some(lane));
        }
        // Stripes of a mask with one coverage, of both orders at once, and
        // of a shadow; a colour image drawn uncorrected; a gradient shadow.
        for lane in [5.0, 16.0, 28.0, 48.0, 56.0, 68.0] {
            assert_eq!(GlyphPage::from_lane(lane), None, "{lane}");
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod early_z_state_tests {
    use super::EarlyZState;

    #[test]
    fn a_reclaim_lets_the_arenas_go() {
        let mut state = EarlyZState::new();
        state.opaque_rects.reserve(16);
        state.rounded_rects.reserve(16);
        state.glyphs.reserve(16);
        state.linear_gradients.reserve(16);
        state.shadows.reserve(16);
        state.draws.reserve(16);
        assert!(state.retained_scratch_capacity() >= 6 * 16);

        state.release_scratch();
        assert_eq!(state.retained_scratch_capacity(), 0);
    }
}
