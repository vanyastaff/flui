//! Segment-flush, dispatch-loop, and GPU-plumbing component for `FramePainter`.
//!
//! `GpuReplay` owns the five static GPU plumbing fields shared by every flush
//! method, the per-frame texture-instance scratch batch, all six segment
//! flushers that submit recorded `DrawSegment` IR to the GPU, the top-level
//! `submit`, the item loop every run of draw items replays through
//! (`items`), and opacity-layer recursion. Record and replay
//! ownership stay separate: the IR crosses between them and nothing else.
//!
//! ## Order invariant
//!
//! A pass draws the runs of a segment in the order the segment holds them, which recording settled
//! (`record::run_order`). Contiguous geometry runs share a render pass; textures and destination
//! reads remain barriers. Uploading arenas once does not regroup or reorder their ranges.
//!
//! ## Viewport bind-group layout
//!
//! `viewport_bind_group` is created in `GpuReplay::new` against
//! `pipelines.viewport_bind_group_layout()`, the layout every pipeline of
//! that `PipelineSet` was built against. A bind group binds under any
//! pipeline whose layout at its index is group-equivalent (the same entries),
//! so it also binds under the sets the painter builds for other target
//! formats; a layout with other entries is a validation error. See
//! [`pipeline_library::PipelineLibrary`] and [`pipeline_set`].
//!
//! ## No `Matrix4` in this module
//!
//! This module is `Matrix4`-free (same rule as
//! `record/batches/`).  Transforms live in `GpuStateStack` (glam internally) and cross
//! the record/replay boundary as baked float arrays in the `DrawSegment` IR.

use std::sync::Arc;

use wgpu::util::DeviceExt;

use crate::error::Result;

use crate::{
    device::RenderTarget,
    pixel_space::AttachmentOrigin,
    record::command_ir::DrawItem,
    record::instancing::{InstanceBatch, TextureInstance},
    replay::pipeline_set::PipelineSet,
    resources::GpuResources,
    resources::glyph_atlas::TextAtlas,
};

/// The borrows of a frame's GPU state every replay stage takes, and the
/// attachment it draws into.
pub(crate) struct ReplayContext<'a> {
    /// The size of the attachment in texels.
    pub viewport_size: (u32, u32),
    pub surface_format: wgpu::TextureFormat,
    pub device: &'a Arc<wgpu::Device>,
    pub queue: &'a Arc<wgpu::Queue>,
    pub pipelines: &'a mut PipelineSet,
    pub resources: &'a mut GpuResources,
    pub replay_resources: &'a mut ReplayResources,
    pub path_cache: Option<&'a crate::record::path_cache::PathCache>,
    pub encoder: &'a mut crate::device::encoder::FrameEncoder,
    /// The damage rect of the retained image a partial frame redraws
    /// (ADR-0454 §3, ADR-0464 §4); `None` in a whole frame and in every other
    /// attachment.
    pub partial_rect: Option<&'a mut items::PartialRectState>,
}

impl ReplayContext<'_> {
    /// The same borrows for a shorter time, for a method to take apart while
    /// its caller keeps the context.
    pub(crate) fn reborrow(&mut self) -> ReplayContext<'_> {
        ReplayContext {
            viewport_size: self.viewport_size,
            surface_format: self.surface_format,
            device: self.device,
            queue: self.queue,
            pipelines: self.pipelines,
            resources: self.resources,
            replay_resources: self.replay_resources,
            path_cache: self.path_cache,
            encoder: self.encoder,
            partial_rect: self.partial_rect.as_deref_mut(),
        }
    }

    /// The context of another attachment, of `size` texels.
    pub(crate) fn for_attachment(&mut self, size: (u32, u32)) -> ReplayContext<'_> {
        ReplayContext {
            viewport_size: size,
            partial_rect: None,
            ..self.reborrow()
        }
    }

    /// The context of the items a partial frame draws over `rect`.
    fn over_rect<'s>(&'s mut self, rect: &'s mut items::PartialRectState) -> ReplayContext<'s> {
        ReplayContext {
            partial_rect: Some(rect),
            ..self.reborrow()
        }
    }

    /// `FrameEncoder::with_debug_group` for a stage that borrows the rest of
    /// the context beside the encoder.
    pub(crate) fn in_debug_group<R>(
        &mut self,
        name: impl std::fmt::Display,
        encode: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let depth = self.encoder.open_group(name);
        let result = encode(self);
        self.encoder.close_group(depth);
        result
    }
}

struct CapturedExternalBinding {
    // Weak identity avoids keeping an unregistered allocation alive past GPU
    // completion while preventing allocation-pointer ABA while the cache entry lives.
    allocation: crate::resources::external_textures::ExternalWeakAllocation,
    binding: wgpu::BindGroup,
    charge: Option<Arc<crate::device::domain::PreparedPermit>>,
    last_enrolled_epoch: Option<u64>,
}

fn segment_gradient_stop_rows(
    segment: &crate::record::command_ir::DrawSegment,
    max_rows: u32,
) -> u32 {
    let stops = bytemuck::cast_slice::<_, u8>(&segment.current_gradient_stops);
    if stops.is_empty() {
        return 0;
    }
    crate::pipelines::effects::gradient_stop_rows(stops.len(), max_rows).unwrap_or(0)
}

fn count_gradient_stop_rows(items: &[DrawItem], max_rows: u32) -> u32 {
    let mut total = 0_u32;
    for item in items {
        let added = match item {
            DrawItem::Segment(segment) => segment_gradient_stop_rows(segment, max_rows),
            DrawItem::OpacityLayer(layer) => count_gradient_stop_rows(&layer.items, max_rows)
                .saturating_add(segment_gradient_stop_rows(&layer.final_segment, max_rows)),
            DrawItem::AdvancedShape(op) => segment_gradient_stop_rows(&op.segment, max_rows),
            DrawItem::Filter(op) => count_gradient_stop_rows(&op.items, max_rows)
                .saturating_add(segment_gradient_stop_rows(&op.input, max_rows)),
            DrawItem::Spatial(op) => {
                let surfaces = match &op.payload {
                    crate::replay::scene3d::SpatialPayload::Scene3d { live_surfaces, .. } => {
                        live_surfaces
                    }
                    crate::replay::scene3d::SpatialPayload::CardScene3d {
                        card_surfaces, ..
                    } => card_surfaces,
                };
                surfaces.iter().flatten().fold(0_u32, |acc, surface| {
                    acc.saturating_add(count_gradient_stop_rows(&surface.items, max_rows))
                        .saturating_add(segment_gradient_stop_rows(
                            &surface.final_segment,
                            max_rows,
                        ))
                })
            }
            DrawItem::Backdrop(_) | DrawItem::PathShadow(_) => 0,
        };
        total = total.saturating_add(added).min(max_rows);
    }
    total
}

/// Owns the five GPU plumbing fields, the per-frame texture-instance scratch
/// batch, all segment-flush methods, the frame's `submit` and its item loop,
/// and opacity-layer recursion.
///
/// Created once per `FramePainter` via `GpuReplay::new` and stored as the
/// `replay` field.  The painter retains `device`, `queue`, `pipelines`,
/// `resources`, `surface_format`, and `size`; those are passed as borrowed
/// parameters so that `&mut GpuReplay` and the painter's own fields can
/// coexist in the same call without an `&mut self` on the painter.
// `wgpu::Device` / `wgpu::Queue` / `wgpu::Buffer` / `wgpu::BindGroup` /
// `wgpu::Sampler` are opaque GPU handles with no useful `Debug` impl.
pub(super) struct GpuReplay {
    // ── Static GPU plumbing moved from FramePainter ───────────────────────────
    /// Viewport uniform buffer (updated on resize, read by all instanced
    /// and gradient pipelines as group 0 binding 0).

    /// Viewport bind group (group 0 for all instanced / gradient / shadow
    /// pipelines).
    ///
    /// Created against `PipelineSet::viewport_bind_group_layout`, so it binds
    /// under every pipeline whose group 0 layout has the same entries.
    pub(super) uniform_size: (u32, u32),
    /// Signed root-space pixel corresponding to attachment pixel (0, 0).
    pub(super) attachment_origin: AttachmentOrigin,
    /// The headroom over SDR white of the window the frame presents to, the
    /// value its presentation blit maps to: `1` for a window with no blit, a
    /// headless frame and an offscreen slot. The viewport uniform carries it to
    /// the image shaders (ADR-0477 §2).
    pub(super) output_headroom: f32,
    pub(super) filter_attachment_depth: usize,
    pub(super) viewport_bind_group: wgpu::BindGroup,
    /// Static bind group with all-unclipped `ClipTable` (`clip_table[0] = ClipSlot::NONE`).
    pub(super) identity_clip_table_bind_group: wgpu::BindGroup,
    /// The clip binding of a path batch with no clip (`ClipSlot::NONE`), made by the first
    /// flush that draws one.
    pub(super) unclipped_path_bind_group: Option<wgpu::BindGroup>,
    /// Transient frame-wide ramp texture of gradient stops.
    pub(super) gradient_stops: flush::ordered::GradientStopRamp,
    /// Painter's-Order Early-Z depth attachment LRU and compact instance arenas.
    pub(super) early_z: flush::early_z::EarlyZState,
    /// Target clip-binding caches, coverage-mask lowering scratch, and frame mask textures.
    pub(super) clips: clip::ClipReplayState,
    /// The shared-atlas and standalone image bind groups, each keyed by the
    /// generation of the texture it binds; the memory pass drops those whose
    /// texture the texture cache evicted (`ImageBindGroupCache::retain_placed`).
    pub(super) image_bindings: flush::ImageBindGroupCache,

    /// Shared unit-quad vertex buffer (0,0 to 1,1) reused by all instanced
    /// pipelines.
    unit_quad_buffer: wgpu::Buffer,

    /// Shared unit-quad index buffer (two triangles: 0,1,2 and 0,2,3).
    unit_quad_index_buffer: wgpu::Buffer,

    /// Images, composited layers, offscreen reads and 3D cards (`samplers::LINEAR`).
    pub(super) linear_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    external_linear_sampler: wgpu::Sampler,
    // Frame-local strong leases prevent pointer reuse while bindings are cached.
    external_bindings: rustc_hash::FxHashMap<
        (usize, crate::resources::external_textures::ExternalSampling),
        CapturedExternalBinding,
    >,
    /// The conversion rows of each Y'CbCr matrix and range a frame drew, in
    /// a uniform buffer made once (ADR-0444).
    yuv_conversions:
        rustc_hash::FxHashMap<crate::pipelines::external_yuv::YuvConversionKey, wgpu::Buffer>,

    // ── Per-frame texture-instance scratch batch ─────────────────────────────
    /// Per-frame scratch batch for texture instances.
    ///
    /// Allocated once at construction time (1 024-instance capacity) and
    /// cleared after each flush.  Accumulate with `.texture_batch.add(instance)`;
    /// submit with one of the `flush_texture_batch*` methods.
    pub(super) texture_batch: InstanceBatch<TextureInstance>,
    /// What the glyphs of the submit in progress are read through, taken at
    /// the top of [`Self::submit`] so every `flush_segment`, including
    /// the ones an offscreen layer reaches, samples the same pages.
    pub(super) glyph_bindings: Option<crate::resources::glyph_atlas::GlyphBindings>,
    /// Where a pass with tessellated edges draws at four samples (ADR-0482).
    pub(super) edges: edge_rects::EdgePolicy,
    /// Scratch room for what the fills of the segment being flushed bind.
    shader_fills: Vec<flush::shader_fills::PreparedFill>,
}

// `submit` and all flush methods accept `device`, `queue`, `pipelines`,
// `resources`, and `viewport_size` as borrowed parameters because those live
// on `FramePainter`.  The painter retains `size` for record-side methods that
// also need it; passing it explicitly keeps the borrow-seam clean.
//
// `cast_possible_truncation`, `cast_sign_loss`, and `cast_possible_wrap` are
// suppressed for the same reason as in `painter.rs`: GPU rendering converts
// between numeric types (pixel coords, buffer indices, instance counts)
// intentionally.
impl GpuReplay {
    /// How a pass chooses where it draws at four samples.
    pub(crate) fn edge_policy(&self) -> edge_rects::EdgePolicy {
        self.edges
    }

    /// Construct a new [`GpuReplay`] with all five GPU plumbing fields initialised.
    ///
    /// `pipelines` must already be constructed (it owns the
    /// `viewport_bind_group_layout`); the bind group created here is built
    /// against that layout and binds under every set whose layout has its
    /// entries.
    ///
    /// Mirrors the viewport-buffer / bind-group / unit-quad / sampler
    /// construction a painter built over a shared device needs.
    pub(super) fn new(
        device: &wgpu::Device,
        pipelines: &PipelineSet,
        initial_width: u32,
        initial_height: u32,
    ) -> Self {
        let (clips, viewport_bind_group) = clip::ClipReplayState::new(
            device,
            pipelines.viewport_bind_group_layout(),
            initial_width,
            initial_height,
        );

        // ── Shared unit quad geometry ─────────────────────────────────────────
        #[rustfmt::skip]
        let unit_quad_vertices: &[f32] = &[
            0.0, 0.0,  // Top-left
            1.0, 0.0,  // Top-right
            1.0, 1.0,  // Bottom-right
            0.0, 1.0,  // Bottom-left
        ];
        let unit_quad_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Unit Quad Vertex Buffer"),
            contents: bytemuck::cast_slice(unit_quad_vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let unit_quad_indices: &[u16] = &[
            0, 1, 2, // Triangle 1
            0, 2, 3, // Triangle 2
        ];
        let unit_quad_index_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Unit Quad Index Buffer"),
            contents: bytemuck::cast_slice(unit_quad_indices),
            usage: wgpu::BufferUsages::INDEX,
        });

        let identity_clip_entries = [crate::record::clip_slot::ClipSlot::NONE;
            crate::record::clip_table::MAX_SEGMENT_CLIPS];
        let identity_clip_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Identity Segment Clip Table Buffer"),
            contents: bytemuck::cast_slice(&identity_clip_entries),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let identity_clip_table_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Identity Segment Clip Table Bind Group"),
            layout: &pipelines.clip_table_bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: identity_clip_buffer.as_entire_binding(),
            }],
        });

        Self {
            viewport_bind_group,
            identity_clip_table_bind_group,
            unclipped_path_bind_group: None,
            gradient_stops: flush::ordered::GradientStopRamp::new(),
            early_z: flush::early_z::EarlyZState::new(),
            clips,
            image_bindings: flush::ImageBindGroupCache::new(),
            uniform_size: (initial_width, initial_height),
            attachment_origin: AttachmentOrigin::ROOT,
            output_headroom: 1.0,
            filter_attachment_depth: 0,
            unit_quad_buffer,
            unit_quad_index_buffer,
            linear_sampler: device.create_sampler(&crate::pipelines::samplers::LINEAR),
            nearest_sampler: device.create_sampler(&crate::pipelines::samplers::NEAREST),
            external_linear_sampler: device
                .create_sampler(&crate::pipelines::samplers::EXTERNAL_LINEAR),
            external_bindings: rustc_hash::FxHashMap::default(),
            yuv_conversions: rustc_hash::FxHashMap::default(),
            texture_batch: InstanceBatch::new(1024),
            glyph_bindings: None,
            edges: edge_rects::EdgePolicy::on(&device.adapter_info()),
            shader_fills: Vec::new(),
        }
    }

    /// Holds `mask` as a clip mask of the frame, as a frame that unwound
    /// before it finished leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold_clip_mask(&mut self, mask: crate::resources::texture_pool::PooledTexture) {
        self.clips.hold_mask(mask);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.early_z.reserve_scratch_for_test();
        self.gradient_stops.dirty_for_test();
    }

    /// The early-Z passes drawn so far
    /// ([`flush::early_z::EarlyZState::passes_drawn`]).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn early_z_passes(&self) -> usize {
        self.early_z.passes_drawn()
    }

    /// Whether an early-Z pass drew a compact rounded box and a compact
    /// circle ([`flush::early_z::EarlyZState::compact_shapes_drawn`]).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_shapes_drawn(&self) -> (bool, bool) {
        self.early_z.compact_shapes_drawn()
    }

    /// Whether an early-Z pass drew a glyph through the compact glyph shader
    /// ([`flush::early_z::EarlyZState::compact_glyphs_drawn`]).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_glyphs_drawn(&self) -> bool {
        self.early_z.compact_glyphs_drawn()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn retained_scratch_capacity(&self) -> usize {
        self.early_z.retained_scratch_capacity()
            + self.gradient_stops.scratch_capacity()
            + self.clips.retained_scratch_capacity()
            + self.external_bindings.capacity()
    }

    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn cached_standalone_bind_group_count(&self) -> usize {
        self.image_bindings.entry_count()
    }

    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn cached_atlas_page_bind_group_count(&self) -> usize {
        self.image_bindings.atlas_page_count()
    }

    /// Returns the clip masks only an open frame reads to `pool` and drops every binding and
    /// scratch capacity the replay keeps between frames; the next frame
    /// builds them again. The memory ledger decides when (ADR-0461 §4).
    pub(crate) fn reclaim(&mut self, pool: &mut crate::resources::texture_pool::TexturePool) {
        self.clips.reclaim(pool);
        self.image_bindings.reclaim();
        self.external_bindings.clear();
        self.external_bindings.shrink_to_fit();
        self.glyph_bindings = None;
        self.gradient_stops.release_scratch();
        self.early_z.release_scratch();
        self.shader_fills = Vec::new();
        self.unclipped_path_bind_group = None;
    }

    pub(super) fn finish_external_frame(
        &mut self,
        pool: &mut crate::resources::texture_pool::TexturePool,
    ) {
        // Release the cloned glyph atlas bind group so a subsequent atlas grow
        // or Critical reset drops the old GPU pages immediately.
        self.glyph_bindings = None;
        self.external_bindings.retain(|_, captured| {
            if captured.allocation.is_alive() {
                captured.charge = None;
                captured.last_enrolled_epoch = None;
                true
            } else {
                false
            }
        });
        self.clips.finish_frame(pool);
        self.gradient_stops.finish_frame();
    }

    /// Update CPU target state; bindings already encoded remain immutable.
    pub(super) fn update_viewport(&mut self, width: u32, height: u32) {
        self.uniform_size = (width, height);
        self.attachment_origin = AttachmentOrigin::ROOT;
        self.filter_attachment_depth = 0;
    }

    /// Extra destination-read storage inside a foreground attachment is admitted
    /// with the same completion-owned permits as its source and filter passes.
    pub(crate) fn admit_filter_composite(
        &self,
        size: (u32, u32),
        resources: &mut GpuResources,
    ) -> Result<()> {
        if self.filter_attachment_depth == 0 {
            return Ok(());
        }
        resources.admit_foreground_target(size, 1)?;
        resources.reserve_prepared(crate::device::domain::PreparedCost::objects(6))
    }

    /// Freeze group zero before any kind of composite, including offscreen-only work.
    pub(super) fn prepare_viewport_binding(
        &mut self,
        device: &Arc<wgpu::Device>,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
    ) -> Result<()> {
        self.viewport_bind_group = self.prepare_unclipped_binding(device, pipelines, resources)?;
        Ok(())
    }

    // =========================================================================
    // Frame submission
    // =========================================================================

    /// Replay the frame's drained draw items onto `target`: binds the frame's
    /// state (viewport, glyph pages, the frame graph's transients), starts its
    /// 3D scenes on the encode worker, and runs the items through the one item
    /// loop (`replay/items.rs`) with `initial_load` as the run's first load.
    /// The frame graph's transients go back to the pool on every exit.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources, glyph atlas and encoder are independent borrows of the frame's state that the caller holds as separate locals"
    )]
    pub(super) fn submit(
        &mut self,
        items: &mut Vec<DrawItem>,
        partial_rects: &[items::PartialRectRun],
        segment_pool: &mut crate::record::batches::SegmentPool,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        replay_resources: &mut ReplayResources,
        glyphs: &TextAtlas,
        path_cache: &crate::record::path_cache::PathCache,
        encoder: &mut crate::device::encoder::FrameEncoder,
        target: RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> Result<()> {
        self.clips.begin_submit();
        self.external_bindings
            .retain(|_, captured| captured.allocation.is_alive());
        let max_rows = device.limits().max_texture_dimension_2d;
        let total_stop_rows = count_gradient_stop_rows(items, max_rows);
        self.gradient_stops.reserve_frame_rows(
            device,
            &pipelines.gradient_bind_group_layout,
            resources,
            encoder,
            total_stop_rows,
            max_rows,
        )?;
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);
        self.prepare_viewport_binding(device, pipelines, resources)?;
        // Recording is complete, so the atlas' pages are final for this
        // submit; every segment flushed below binds them.
        self.glyph_bindings = Some(glyphs.bindings().clone());
        self.gradient_stops
            .release_glyph_pages_but(glyphs.bindings());
        // Declare every offscreen stage of the frame on one render graph and
        // bind its aliased transients before any of them is encoded
        // (ADR-0429). They go back to the pool below, on every exit.
        {
            let (layer_pool, content_phases) = resources.layer_pool_and_phases_mut();
            replay_resources
                .lower_frame(
                    items,
                    crate::graph::frame::FrameAttachment {
                        origin: self.attachment_origin,
                        size: viewport_size,
                        backing: crate::replay::backdrop::backdrop_backing(target, surface_format)
                            .ok()
                            .map(|texture| (texture.width(), texture.height())),
                    },
                    surface_format,
                    device.limits().max_texture_dimension_2d,
                    layer_pool,
                    content_phases,
                )
                .expect(
                    "BUG: the frame lowering declares passes that read only earlier passes' textures",
                );
        }
        // Top-level 3D scenes are prepared now and recorded on the encode
        // worker while the walk below records the rest (ADR-0432).
        let mut ahead = crate::replay::scene3d::ScenesAhead::default();
        let prepared_ahead = self.prepare_scenes_ahead(
            items,
            segment_pool,
            &mut ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                replay_resources,
                path_cache: Some(path_cache),
                partial_rect: None,
                encoder,
            },
            &mut ahead,
        );
        if let Err(error) = prepared_ahead {
            replay_resources.release_frame_graph(resources.layer_texture_pool_mut());
            crate::replay::scene3d::join_scenes_ahead(ahead, encoder, resources, replay_resources);
            return Err(error);
        }
        let mut caught = flui_foundation::panic::FirstPanic::new();
        let loop_res = caught.contain(|| {
            let _replay_phase = crate::device::phases::Phase::Replay.span().entered();
            let mut ctx = ReplayContext {
                viewport_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                replay_resources,
                path_cache: Some(path_cache),
                partial_rect: None,
                encoder,
            };
            if !partial_rects.is_empty() && matches!(initial_load, wgpu::LoadOp::Load) {
                self.replay_partial_rects(
                    items,
                    partial_rects,
                    &mut ctx,
                    target,
                    Some(segment_pool),
                    Some(&mut ahead),
                )
            } else {
                self.replay_items(
                    items,
                    None,
                    &mut ctx,
                    items::ItemRun {
                        target,
                        first_load: initial_load,
                        pool: Some(segment_pool),
                        ahead: Some(&mut ahead),
                    },
                )
            }
        });
        replay_resources.release_frame_graph(resources.layer_texture_pool_mut());
        let mut joined = flui_foundation::panic::FirstPanic::new();
        joined.contain(|| {
            crate::replay::scene3d::join_scenes_ahead(ahead, encoder, resources, replay_resources);
        });
        joined.absorb(caught);
        joined.resume();
        loop_res.expect("BUG: a contained call that did not return holds its panic")
    }
}

pub(crate) mod backdrop;
pub(crate) mod background_clear;
pub(crate) mod clip;
pub(crate) mod clip_mask;
mod composite;
pub(crate) use composite::GroupCompositeSpec;
pub(crate) mod edge_rects;
pub(crate) mod filter_chain;
pub(crate) mod flush;
mod image_filter;
pub(crate) mod items;
pub(crate) use flush::TextureBatchDraw;
pub(crate) mod offscreen;
pub(crate) mod path_shadow;
pub(crate) mod pipeline_deferred;
pub(crate) mod pipeline_library;
pub(crate) mod pipeline_set;
pub(crate) mod portable_coverage;
pub(crate) mod resources;
pub(crate) use resources::ReplayResources;
pub(crate) mod sample_pass;
pub(crate) mod scene3d;

#[cfg(all(test, feature = "testing"))]
mod tests {
    use super::*;

    #[test]
    fn critical_reclaim_clears_glyph_bindings_and_shrinks_scratch() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("GpuReplay reclaim")
        else {
            return;
        };
        let pipelines =
            crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut replay = GpuReplay::new(&device, &pipelines, 64, 64);
        let mut pool =
            crate::resources::texture_pool::TexturePool::with_capacity(Arc::clone(&device), 8);

        let atlas = crate::resources::glyph_atlas::GlyphAtlas::new(
            Arc::clone(&device),
            queue,
            &pipelines.glyph_atlas_bind_group_layout,
            flui_painting::glyphs::FontRasterizer::new(),
        );
        let clip_table = replay.identity_clip_table_bind_group.clone();
        replay.glyph_bindings = Some(atlas.bindings().clone());
        replay.clips.segment_bindings.push(clip_table);
        replay.gradient_stops.dirty_for_test();
        replay.early_z.reserve_scratch_for_test();

        replay.reclaim(&mut pool);
        assert_eq!(replay.clips.segment_bindings.len(), 0);
        assert!(
            replay.glyph_bindings.is_none(),
            "critical reclaim must drop the glyph bindings so old atlas textures are freed"
        );
        assert_eq!(replay.gradient_stops.cursor(), 0);
        assert_eq!(replay.gradient_stops.scratch_capacity(), 0);
        assert_eq!(replay.early_z.retained_scratch_capacity(), 0);
    }
}
