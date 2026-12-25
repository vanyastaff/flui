//! Painter's-order early-Z for one segment (ADR-0427 §3).
//!
//! Strictly opaque, pixel-aligned axis-aligned rectangles, each cut by its
//! scissor, get monotonically decreasing depths in `(0.0, 1.0)` and draw front
//! to back in one compact 36-byte instanced draw, so hardware Hi-Z rejects what
//! they hide. Every other draw then tests that depth, in the order of its run in
//! the segment. Recording has joined the runs of a kind (`record::run_order`),
//! so a page comes to about one draw a kind (ADR-0510).
//!
//! A run under a clip is admitted when its draws carry the clip and no
//! coverage mask is read for it (`run_clip`): their scissor holds the
//! rectangles that leave whole pixels, and the slot they name in the clip table
//! one other shape among them. Compact rounded and glyph instances carry both.
//! A circle, a gradient and a shadow draw once a scissor, and under no slot.

use std::ops::Range;

use super::{
    DrawRun, DrawSegment, GpuResources, ScissorRect, clip_stretch, run_clip::run_clip,
    scissor_texels,
};
use flui_foundation::MemoryHolderKind;

use crate::{
    pipelines::runs::EarlyZPipeline,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        clip_chain::ClipForm,
        command_ir::{RecordedRun, spans_within},
        effects::LinearGradientInstance,
        instancing::{
            CircleInstance, CompactCircleInstance, CompactGlyphInstance, CompactOpaqueRectInstance,
            CompactRoundedRectInstance, GlyphInstance, GlyphPageKind, RectInstance, ShadowInstance,
            pack_texel_scissor,
        },
    },
    replay::{GpuReplay, ReplayContext, quad},
    resources::{
        glyph_atlas::GlyphBindings,
        memory::{DrawTick, DroppedBytes, Evicted, HolderReport, MemoryClass, MemoryHolder},
        uniform_pool::RingBlock,
    },
};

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
    opaque_rects: Vec<CompactOpaqueRectInstance>,
    rounded_rects: Vec<CompactRoundedRectInstance>,
    circles: Vec<CompactCircleInstance>,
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
            depth_textures: crate::resources::small_lru::SmallLru::new(),
            now: DrawTick::default(),
            dropped: DroppedBytes::default(),
            opaque_rects: Vec::new(),
            rounded_rects: Vec::new(),
            circles: Vec::new(),
            glyphs: Vec::new(),
            linear_gradients: Vec::new(),
            shadows: Vec::new(),
            draws: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            passes: 0,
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
        self.draws.clear();
        self.draws.shrink_to_fit();
    }

    fn clear_batches(&mut self) {
        self.draws.clear();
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
                    resources.count_texture_creation();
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
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.opaque_rects.reserve(64);
    }

    /// The passes drawn since this state was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn passes_drawn(&self) -> usize {
        self.passes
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

/// The compact instances a draw takes, and the pipeline that goes with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Batch {
    Rounded,
    Circle,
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
        // One that names a slot is not compact.
        DrawRun::Circle(range) => segment.circle_batch.instances[range.clone()]
            .iter()
            .all(is_compact_circle),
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
        let steps = segment.rect_batch.len() + segment.runs.len();
        let mut step = 0_usize;
        let mut next_depth = || {
            step += 1;
            1.0 - (step as f32) / ((steps + 2) as f32)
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
                DrawRun::Circle(range) => {
                    let depth_z = next_depth();
                    for (piece, region) in spans_within(&segment.circle_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let first = self.circles.len() as u32;
                        self.circles
                            .extend(segment.circle_batch.instances[piece].iter().map(|circle| {
                                CompactCircleInstance {
                                    center_radius_z: [
                                        circle.transform_translate[0],
                                        circle.transform_translate[1],
                                        circle.center_radius[2] * circle.transform[0],
                                        depth_z,
                                    ],
                                    color: circle.color,
                                }
                            }));
                        let instances = first..self.circles.len() as u32;
                        add_draw(
                            &mut self.draws,
                            BatchDraw {
                                batch: Batch::Circle,
                                instances,
                                slots: false,
                                scissor,
                            },
                        );
                    }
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
        let Some(depth_view) = self
            .early_z
            .acquire_depth_view(size, ctx.device, ctx.resources)
        else {
            return Ok(false);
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
        let circles = upload("Early-Z Circles", bytemuck::cast_slice(&state.circles));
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
                    Batch::Circle => {
                        pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::Circle));
                        &circles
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
                Batch::Circle | Batch::Glyph | Batch::Shadow => quad::QUAD,
            };
            pass.draw_indexed(mesh, 0, draw.instances.clone());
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
        state.draws.reserve(16);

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
        assert_eq!(state.draws.capacity(), 0);
    }
}
