//! GPU-accelerated 2D painter using wgpu + lyon + an engine-owned glyph atlas
//!
//! This is the unified painter implementation that combines:
//! - Shape rendering via vertex batching
//! - Text as a glyph batch of the segment, sampled from `GlyphAtlas`
//! - Path tessellation via lyon
//! - Transform stack for coordinate transformations
//!
//! Follows SOLID and KISS principles with clean separation of concerns.

use std::sync::Arc;

use crate::{
    device::pipeline_device::PipelineSource,
    pipelines::registered::ProgramTable,
    record::batches::{
        DrawBatcher, FillRoute, GlyphDraw, GlyphInk, ParagraphDrawn, RecordTarget, SegmentPool,
        for_each_lasting_tiles,
    },
    record::command_ir::{DrawItem, DrawSegment, Onto, ScissorRect},
    record::compositor::LayerCompositor,
    record::frame_text::{FramePart, StripedText},
    record::gpu_pages::PageUploads,
    record::ink::PixelBox,
    record::layer_share::{share_all, share_targets},
    record::state_stack::GpuStateStack,
    replay::GpuReplay,
    replay::items::PartialRectRun,
    replay::pipeline_library::PipelineLibrary,
    resources::GpuResources,
    resources::glyph_atlas::{FontSource, GlyphAtlas, TextAtlas},
};

/// The painter's fields a draw records with, borrowed apart: the batcher, the
/// target it records into, the state it reads, and the stores a glyph or an
/// image is placed in ([`FramePainter::recording`]).
struct RecordBorrows<'a> {
    batcher: &'a mut DrawBatcher,
    target: RecordTarget<'a>,
    state: &'a GpuStateStack,
    glyph_atlas: &'a mut TextAtlas,
    resources: &'a mut GpuResources,
}

/// Context-wide report counts carried across a dry overlay-inspection walk, so
/// `PainterReports` neither loses earlier ungathered work nor counts the
/// walk's side effects.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct PendingReportCounts {
    ktx2_levels_decoded: u64,
    ktx2_images_refused: u64,
    color_glyphs_unplaced: u64,
    svg_glyphs_drawn_as_fallback: u64,
    dashed_strokes_drawn_solid: u64,
    scene3d_viewports_clamped: u64,
}

/// GPU painter for wgpu-based rendering.
///
/// Manages instanced batching, tessellation, text rendering, and offscreen compositing.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FramePainter` only under `testing`, for the benches"
    )
)]
pub struct FramePainter {
    domain: Arc<crate::device::domain::DeviceDomain>,
    frame_scope: Option<crate::device::domain::FrameSubmissionScope>,
    // ===== GPU State =====
    /// wgpu device (Arc for sharing with text renderer)
    device: Arc<wgpu::Device>,

    /// wgpu queue (Arc for sharing with text renderer)
    queue: Arc<wgpu::Queue>,

    /// Surface texture format (needed for offscreen pipeline creation)
    surface_format: wgpu::TextureFormat,

    /// Viewport size (width, height)
    size: (u32, u32),

    // ===== GPU Resource Managers =====
    /// Facade owning BufferPool, TextureCache, TexturePool, and ExternalTextureRegistry.
    resources: GpuResources,

    /// Cross-frame replay state (`FrameGraph`, `LutCache`, `Scene3dResources`,
    /// `SceneImageHolder`), owned beside `GpuResources` (ADR-0458 §3 M12).
    replay_resources: crate::replay::ReplayResources,

    // ===== Pipeline Collection =====
    /// All render pipelines used by this painter: nine named instanced/gradient/shadow
    /// pipelines + the on-demand shape pipeline cache. See `PipelineSet` for the full
    /// field map from previous painter fields to sub-fields.
    pipelines: PipelineLibrary,

    // ===== Segment-flush replay / GPU plumbing =====
    /// Owns the five static GPU plumbing fields (`viewport_buffer`,
    /// `viewport_bind_group`, `quads`,
    /// `linear_sampler`), the per-frame texture-instance scratch batch, the
    /// segment-flush methods, the frame's `submit` and its item loop, and
    /// opacity-layer recursion (`flush_opacity_layer`).  Separated so the
    /// flush path can borrow `&mut replay` independently of the remaining
    /// painter fields.
    replay: GpuReplay,

    // ===== Record-side draw batcher =====
    /// Owns the tessellator, path cache, and superellipse cache, the three
    /// mutable-but-non-GPU assets used only during draw recording.
    ///
    /// Separated from the flush-side fields so the borrow checker can split
    /// `&mut batcher` from the [`RecordTarget`] (`current_segment`, `draw_order`,
    /// `segment_pool`) and `&state` in the same call ([`Self::recording`]). See
    /// `record/batches.rs` for the borrow seam contract.
    pub(crate) batcher: crate::record::batches::DrawBatcher,

    // ===== Text =====
    /// The rasterised-glyph cache paragraphs are recorded against and the
    /// glyph pipeline samples. One per painter whatever formats it draws to.
    glyph_atlas: TextAtlas,
    /// Who draws the glyphs of drawn faces.
    host_glyphs: Option<Arc<dyn flui_painting::glyphs::HostGlyphs>>,
    /// Context-wide report counts saved around a dry overlay-inspection walk.
    pending_reports: PendingReportCounts,

    // ===== GPU Draw-State Stack =====
    /// Owns the four parallel transform/scissor/SDF-clip stacks and their
    /// cached current values. All save/restore/translate/rotate/scale and
    /// clip operations delegate through this.
    state: GpuStateStack,

    // ===== Opacity/Layer Compositing =====
    /// Owns the layer save-state: `layer_stack`.
    /// All save-layer book-keeping delegates here; GPU emission and draw-record
    /// mutation stay on `FramePainter`.
    compositor: LayerCompositor,
    /// Balanced saves rejected by the effect-depth admission limit.
    suppressed_layer_depth: usize,
    /// The pass of a partial frame the painter records now, counted from 0
    /// within the frame: a backdrop group captures once per pass, from the
    /// pixels that pass drew (`begin_region_pass`).
    region_pass: u32,
    /// How many pictures the frame has shown in parts ([`held_picture`]).
    pictures: u32,

    /// The tick this frame samples the scene's tracks at (ADR-0439 §4): each tracked
    /// transform and opacity layer is opened at its value then. `TrackTime::REST`, every
    /// track at rest, until the frame names one.
    track_time: flui_layer::TrackTime,

    /// The native views the frame shows (ADR-0577).
    native_views: native_views::NativeViews,

    /// The order of the stripes the frame's display has, for its text to take (ADR-0528);
    /// `None` for one without, and for every frame no display shows.
    stripes: Option<flui_platform::SubpixelOrder>,

    /// Whether the memory pass waits for the end of the executor's turn
    /// rather than running at each frame's end (ADR-0461).
    memory_pass_deferred: bool,

    /// Whether a frame of the current draw ran its frame-end memory work
    /// (`end_frame_memory`): a draw that ended before its content still owes
    /// it, and one whose frame ran it owes nothing more.
    draw_memory_closed: bool,

    // ===== Segmented Draw Order =====
    /// Current draw segment accumulating batched commands
    current_segment: Box<DrawSegment>,

    /// Ordered list of completed draw items (segments and offscreen textures)
    draw_order: Vec<DrawItem>,

    /// The damage rects of a partial frame, in pass order, each naming its
    /// clear colour and the slice of `draw_order` items recorded for it
    /// (ADR-0454 §3, ADR-0464 §4).
    partial_rects: Vec<crate::replay::items::PartialRectRun>,

    /// How the frame being recorded has to draw its fills: as the image it
    /// redraws a part of. `None` for a frame that draws its whole target.
    fills_to_follow: Option<FillRoute>,
    /// How the last frame drew its fills.
    fills_drawn: FillRoute,
    /// What each `render` records, printed, once [`Self::print_recordings`] asks.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    printed: Option<crate::record::command_ir::printed::PrintedIr>,

    /// Recycled `DrawSegment` arenas a seal takes the next segment from, and
    /// `PathShadowOp` buffers. Beside `current_segment` rather than in the
    /// batcher, so a [`RecordTarget`] borrows it while the batcher is borrowed.
    segment_pool: SegmentPool,
    /// The points of the gradients drawn lately.
    ramps: crate::record::ramps::Ramps,

    /// How many colours the device's blender takes, which says what modes a draw is recorded in
    /// the pass of its neighbours under.
    blends: crate::shaders::keys::BlendSources,

    /// The chunks' recordings kept past their frame. Beside the glyph atlas
    /// and the image cache whose texels they name: a new painter (device
    /// recovery, a torn painter replaced) starts with none.
    recording_cache: crate::record::cache::RecordingCache,
    /// The window the glyphs of the chunk being recorded are kept in, when it is to be captured
    /// for the cache, in place of the pixels it can change: the recording is spliced under
    /// other scissors and culled there (ADR-0306 §2). Set by `begin_chunk`, cleared by the next
    /// `begin_chunk`, the chunk's `ChunkScope::finish` and `finish_frame`.
    capture_window: Option<crate::record::cache::CaptureWindow>,
    /// The mesh surfaces the frame's walk is inside and the ones it recorded for the scenes
    /// that sample them (ADR-0438).
    mesh_surfaces: mesh_surface::MeshSurfaces,
    /// The room a splice counts the glyphs its entry scissor keeps in,
    /// reused from splice to splice: at most one count per glyph of the
    /// largest recording a culling splice met, which the cache's budget
    /// bounds.
    splice_glyph_counts: Vec<usize>,
    /// The scopes the layer walk opened, innermost last (ADR-0463 §5): what
    /// each pop that takes no argument closes. Kept here so its capacity
    /// outlives the dispatcher of one pass, and cleared when a frame begins,
    /// so a frame that failed or unwound leaves nothing for the next.
    walk_scopes: Vec<walk_scope::WalkScope>,
    /// The filter layers whose morphology was said to be drawn by the box around
    /// it (ADR-0447 §5).
    bounded_kernels: bounded_kernels::BoundedKernels,
    /// Debug-overlay marks collected during the current frame's scene walk
    /// (ADR-0459 §4); disarmed when no overlay is active.
    overlay_marks: overlay_marks::OverlayMarks,
    /// Reusable cull path and walk stack for `layers::walk::walk_scene_with_scratch`
    /// so warm walks deeper than eight boundaries allocate nothing (ADR-0463 §6).
    walk_scratch: walk_scratch::WalkScratch,
    /// The entries the slot being drawn leaves out for a panic, lent by the context for the
    /// slot's frame, with the entry being recorded (ADR-0540).
    poisoned: poisoned::PoisonedEntries,
    /// The slot currently recording into this painter, when driven by
    /// `GpuContext` (`None` for standalone painter/protocol callers), so
    /// unregistered external texture faults record owed bounds per slot
    /// (ADR-0463 §3).
    active_slot: Option<crate::device::slot::SlotId>,
    /// The faults a test armed for the next submissions, lent by the context
    /// for the frame it draws.
    #[cfg(test)]
    submit_faults: SubmitFaults,
}

/// A fault a test injects into a frame at its submission, after the frame
/// recorded and encoded its content.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SubmitFault {
    /// The frame panics.
    Panic,
    /// The frame fails, as a refused submission does.
    Error,
}

/// The submission faults a test armed: the context keeps them between
/// frames and lends them to the painter for each frame it draws, and only a
/// submission consumes one, so a frame that ends before it submits leaves
/// them armed for the next.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SubmitFaults {
    /// Submissions ahead that panic, met before `fail_next`.
    pub(crate) panics_ahead: u32,
    /// Whether the submission after them fails.
    pub(crate) fail_next: bool,
}

#[cfg(test)]
impl SubmitFaults {
    /// The fault the next submission meets, consumed.
    pub(crate) fn take(&mut self) -> Option<SubmitFault> {
        if self.panics_ahead > 0 {
            self.panics_ahead -= 1;
            return Some(SubmitFault::Panic);
        }
        std::mem::take(&mut self.fail_next).then_some(SubmitFault::Error)
    }
}

impl std::fmt::Debug for FramePainter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FramePainter")
            .field("surface_format", &self.surface_format)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

// GPU rendering routinely converts between numeric types for pixel coordinates,
// color channels, buffer indices, and instance counts.
#[cfg_attr(
    not(feature = "testing"),
    expect(
        unreachable_pub,
        reason = "`flui_engine::testing` re-exports `FramePainter` only under `testing`, for the benches"
    )
)]
impl FramePainter {
    /// Start a caller-owned frame before recording any drawing commands.
    ///
    /// After success, record draws, encode them with [`Self::render_to_view`],
    /// submit the encoder, then call [`Self::finish_frame`]. Inside the crate
    /// a frame submits through the painter's managed submission
    /// (`submit_frame_encoder`); a caller outside it submits to the queue
    /// itself, outside the admission and quota below.
    /// Intermediate flushes and submissions share the same cumulative frame quota.
    /// If encoding or submission fails, discard any unsubmitted encoders and
    /// still finish the frame. A failed begin does not start a frame; do not finish
    /// an already active frame just because a nested begin was rejected.
    /// # Errors
    /// Rejects a nested frame, pending-work backpressure, a device-progress
    /// failure, or a closing/lost device domain.
    #[cfg(feature = "testing")]
    pub fn begin_frame(&mut self) -> crate::error::Result<()> {
        let scope = self.domain.begin_frame_scope()?;
        self.frame_scope = Some(scope);
        // A caller's painter draws one frame at a time: each is a draw of
        // the memory ledger's clock (ADR-0461).
        self.begin_draw();
        self.reset_frame_state();
        Ok(())
    }

    /// Recording reset inside an outer managed DeviceDomain frame scope.
    pub(crate) fn begin_frame_in_scope(&mut self) {
        self.reset_frame_state();
    }

    /// Samples the tracks of what is recorded from here on at `at`: the frame's tick, set
    /// by every frame that takes the painter, so no frame reads the one before it.
    pub(crate) fn sample_tracks_at(&mut self, at: flui_layer::TrackTime) {
        self.track_time = at;
    }

    /// The tick this frame samples tracks at.
    pub(crate) fn track_time(&self) -> flui_layer::TrackTime {
        self.track_time
    }

    /// Samples the images of what is drawn from here on for a window whose
    /// headroom over SDR white is `headroom` (ADR-0477 §2): the value its
    /// presentation blit maps to. Every frame that takes the painter starts at
    /// `1` (`GpuContext::take_painter`) and a window frame sets its window's, so
    /// no frame reads the headroom of the window drawn before it.
    pub(crate) fn sample_images_for(&mut self, headroom: f32) {
        self.replay.output_headroom = if headroom.is_finite() {
            headroom.max(1.0)
        } else {
            1.0
        };
    }

    /// Records the text of what is drawn from here on for a display whose stripes stand in
    /// `order` (ADR-0528 §4); in grays where the device cannot blend a channel by a coverage of
    /// its own. Every frame that takes the painter starts with none and a window frame sets its
    /// window's.
    pub(crate) fn draw_text_for(&mut self, order: Option<flui_platform::SubpixelOrder>) {
        self.stripes = order.filter(|_| self.blends == crate::shaders::keys::BlendSources::Two);
    }

    /// The headroom the frame's images are sampled for.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn sampled_image_headroom(&self) -> f32 {
        self.replay.output_headroom
    }

    /// Records what follows as pass `pass` of a partial frame. A grouped
    /// backdrop filter shares its group's backdrop only within its pass:
    /// each pass clears and redraws its own rect, so a copy an earlier
    /// pass took holds the previous frame's pixels where this one draws.
    pub(crate) fn begin_region_pass(&mut self, pass: u32) {
        self.region_pass = pass;
    }

    /// Has the next frame draw its fills by `route`, or, for `None`, by what
    /// they cost (ADR-0515).
    pub(crate) fn follow_fills(&mut self, route: Option<FillRoute>) {
        self.fills_to_follow = route;
    }

    /// Has each `render` add what it recorded to `into`, or none do; answers the text so far.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    pub(crate) fn print_recordings(
        &mut self,
        into: Option<crate::record::command_ir::printed::PrintedIr>,
    ) -> Option<crate::record::command_ir::printed::PrintedIr> {
        std::mem::replace(&mut self.printed, into)
    }

    /// How the last frame drew its fills.
    pub(crate) fn fills_drawn(&self) -> FillRoute {
        self.fills_drawn
    }

    /// Closes the current partial-frame region pass, sealing its segment so
    /// the pass's `draw_order` range is exact (ADR-0454 §3, ADR-0464 §4).
    pub(crate) fn end_region_pass(&mut self) {
        self.recording().target.close();
        if let Some(DrawItem::Backdrop(pane)) = self.draw_order.last_mut() {
            pane.ends_a_rect = true;
        }
        if let Some(last) = self.partial_rects.last_mut() {
            last.items.end = self.draw_order.len();
        }
    }

    /// The memory ledger of this painter's holders (ADR-0461).
    pub(crate) fn memory_mut(&mut self) -> &mut crate::resources::memory::MemoryLedger {
        &mut self.resources.memory
    }

    /// The scene image caches the painter draws and ages with: the slots'
    /// ones the GPU context lends, and its own (ADR-0473).
    pub(crate) fn scene_images_mut(&mut self) -> &mut crate::replay::scene3d::SceneImageHolder {
        self.replay_resources.scene_images_mut()
    }

    /// The frame was submitted, every encoder it was replayed into, and no
    /// fault was captured: the scene images it admitted and the clip masks it
    /// drew are kept.
    pub(crate) fn commit_frame(&mut self) {
        self.replay_resources
            .scene_images_mut()
            .drawing_mut()
            .commit();
        self.replay.clips.kept.commit();
    }

    /// Finish a caller-owned frame after submitting its final encoder.
    ///
    /// Call once, including when rendering failed and the encoder was discarded.
    /// Rewinds the frame's pools and runs the memory ledger's one pass
    /// (ADR-0461). Do not call between the passes a frame is rendered in: a later
    /// one can still reference resources an earlier one used.
    pub fn finish_frame(&mut self) {
        // Whatever became of the frame, what its content measured ends with
        // it: the next frame measures its own.
        *self.resources.content_phases_mut() = crate::device::phases::ContentPhases::default();
        // A frame that did not commit keys nothing (ADR-0473 §2).
        self.replay_resources
            .scene_images_mut()
            .drawing_mut()
            .discard();
        self.retire_prepared_after_external_submit();
        self.replay.finish_external_frame();
        // Every encoded flush in this frame must retain distinct writable buffers
        // until the final submission. Resetting after a render aliases encoders.
        self.resources.buffer_pool_mut().reset();
        // Recycle any un-replayed segments (such as a dry `RetainedOverlay`
        // inspection walk or an aborted frame) before `recycle_frame_clips` so
        // their `ClipChain` links drop to strong-count 1 and return to the pool.
        self.segment_pool
            .recycle_draw_items(self.draw_order.drain(..));
        if !self.current_segment.has_retained_capacity()
            && let Some(recycled) = self.segment_pool.take_warm_segment()
        {
            let cold = std::mem::replace(&mut self.current_segment, recycled);
            self.segment_pool.park_segment(cold);
        }
        self.current_segment.clear_for_new_frame();
        self.state.recycle_frame_clips();
        // Rewinding per `render` would alias a backdrop-flush uniform with a
        // final-render uniform in the same frame (`UniformPool::reset_frame`).
        self.resources.uniform_pool_mut().reset_frame();
        self.resources.end_pass_attachments();
        // After the final submit every pooled buffer is free, and an object a
        // holder drops stays counted until the submissions that read it
        // finish, so the pass never frees memory the frame in flight reads.
        self.end_frame_memory();
        // A frame that unwound or failed before its replay read the GPU
        // creations leaves them here; they are this frame's, so the next
        // frame must not report them as its own.
        let _unreported_textures = self
            .resources
            .take_texture_creations()
            .saturating_add(self.replay_resources.take_texture_creations());
        let _unreported_bindings = self
            .resources
            .take_bind_group_creations()
            .saturating_add(self.replay_resources.take_bind_group_creations());
        let _unreported_glyph_textures = self.glyph_atlas.take_texture_creations();
        let _unreported_glyph_bindings = self.glyph_atlas.take_bind_group_creations();
        let _unreported_uploads = self.resources.take_uploaded_bytes();
        self.partial_rects.clear();
        self.overlay_marks.clear();
        self.state.reset();
        self.compositor.reset();
        self.suppressed_layer_depth = 0;
        self.capture_window = None;
        self.replay.update_viewport(self.size.0, self.size.1);
        self.frame_scope = None;
        self.region_pass = 0;
        self.pictures = 0;
        self.report_unsampled_images();
    }

    /// Takes all context-wide recording report counts before a dry
    /// overlay-inspection walk so [`Self::discard_dry_walk_reports`] can drop
    /// anything the walk incremented and restore earlier ungathered counts.
    pub(crate) fn snapshot_report_counters(&mut self) -> PendingReportCounts {
        let ktx2 = self.take_ktx2_work();
        PendingReportCounts {
            ktx2_levels_decoded: ktx2.levels_decoded,
            ktx2_images_refused: ktx2.images_refused,
            color_glyphs_unplaced: self.take_color_glyphs_unplaced(),
            svg_glyphs_drawn_as_fallback: self.take_svg_glyphs_drawn_as_fallback(),
            dashed_strokes_drawn_solid: self.take_dashed_strokes_drawn_solid(),
            scene3d_viewports_clamped: self.take_scene3d_viewports_clamped(),
        }
    }

    /// Drops unsampled-image records and every context-wide report counter
    /// accumulated during a dry overlay-inspection walk that did not replay
    /// into a target, then restores `saved`.
    pub(crate) fn discard_dry_walk_reports(&mut self, saved: PendingReportCounts) {
        let _unsampled = self.resources.texture_cache_mut().take_unsampled();
        let _discarded = self.snapshot_report_counters();
        self.pending_reports = saved;
    }

    /// Logs the images this frame's whole-image readers did not draw. Last in
    /// [`Self::finish_frame`], once the frame's state is reset: a subscriber is
    /// user code, and the first one that panics is resumed after every event
    /// is written, with nothing of the frame left half done.
    fn report_unsampled_images(&mut self) {
        use crate::resources::texture_cache::{UnsampledImage, WholeImageReader};

        let unsampled = self.resources.texture_cache_mut().take_unsampled();
        if unsampled.is_empty() {
            return;
        }
        let mut first = flui_foundation::panic::FirstPanic::new();
        for UnsampledImage { reader, error } in unsampled {
            first.contain(|| match reader {
                WholeImageReader::ImageShader => tracing::error!(
                    target: "flui.gpu",
                    event = "image_shader_image_not_loaded",
                    "an image shader's image is not drawn: {error}"
                ),
                WholeImageReader::Material => tracing::error!(
                    target: "flui.gpu",
                    event = "material_image_not_loaded",
                    "a material's image is not drawn: {error}"
                ),
            });
        }
        first.resume();
    }
    /// A painter on `device` and `queue`, which no other painter or
    /// blitter draws on: its device domain takes the device's error
    /// handler, so a painter built earlier on the device has every frame
    /// refused with [`Error::GpuErrorHandlerReplaced`](crate::error::Error::GpuErrorHandlerReplaced)
    /// (ADR-0460 §1). A second painter on the device is built with
    /// [`Self::beside`].
    #[must_use]
    #[cfg(feature = "testing")]
    pub fn with_shared_device(
        device: Arc<wgpu::Device>,
        queue: Arc<wgpu::Queue>,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        Self::with_domain(
            crate::device::domain::DeviceDomain::new(device, queue),
            surface_format,
            size,
        )
    }

    /// A painter on `other`'s device, sharing its device domain and the
    /// record of the device's errors.
    #[must_use]
    #[cfg(feature = "testing")]
    pub fn beside(other: &Self, surface_format: wgpu::TextureFormat, size: (u32, u32)) -> Self {
        Self::with_domain(Arc::clone(&other.domain), surface_format, size)
    }

    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn with_domain(
        domain: Arc<crate::device::domain::DeviceDomain>,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        // A painter of its own keeps no pipeline cache: only a `GpuContext`
        // saves one between runs.
        let source = PipelineSource::new(None, domain.pipeline_table());
        Self::with_source(
            domain,
            source,
            ProgramTable::default(),
            surface_format,
            size,
        )
    }

    /// A painter drawing into targets of `surface_format`, which finds its
    /// pipelines through `source`, and those of the application's programs
    /// in `programs`. Its glyph atlas serves [`FontSource::Ordinary`] until
    /// [`Self::select_font_source`] names another.
    pub(crate) fn with_source(
        domain: Arc<crate::device::domain::DeviceDomain>,
        source: PipelineSource,
        programs: ProgramTable,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        let device = Arc::clone(domain.device());
        let queue = Arc::clone(domain.queue());
        let blends = crate::shaders::keys::BlendSources::of(&device);
        #[cfg(debug_assertions)]
        tracing::trace!(
            "FramePainter::new: format={:?}, size=({}, {})",
            surface_format,
            size.0,
            size.1
        );
        let pipelines = PipelineLibrary::new(&device, source.clone(), programs, surface_format);

        // ===== Replay / GPU plumbing (viewport buffer/bind-group, unit quad, sampler) =====
        // The viewport bind group is made against the selected set's layout,
        // which every set of the device shares.
        let replay = GpuReplay::new(&device, pipelines.current(), size.0, size.1);

        // Glyph bitmaps come from `FontRasterizer` over the faces each paragraph's
        // runs carry (ADR-0416 §5): the atlas owns its rasterizer and the
        // registry of faces it has drawn, and shares no font state.
        let glyph_atlas = GlyphAtlas::new(
            Arc::clone(&device),
            Arc::clone(&queue),
            &pipelines.current().glyph_atlas_bind_group_layout,
            FontSource::Ordinary.rasterizer(),
        );

        // ===== Resource managers =====
        let resources = GpuResources::with_source(Arc::clone(&domain), source);
        let replay_resources = crate::replay::ReplayResources::new(&device);

        Self {
            domain,
            frame_scope: None,
            device,
            queue,
            surface_format,
            size,
            resources,
            replay_resources,
            pipelines,
            replay,
            batcher: crate::record::batches::DrawBatcher::new(),
            host_glyphs: None,
            glyph_atlas,
            pending_reports: PendingReportCounts::default(),
            state: GpuStateStack::new(),
            compositor: LayerCompositor::new(),
            suppressed_layer_depth: 0,
            region_pass: 0,
            pictures: 0,
            track_time: flui_layer::TrackTime::REST,
            native_views: native_views::NativeViews::default(),
            stripes: None,
            memory_pass_deferred: false,
            draw_memory_closed: false,
            current_segment: Box::new(DrawSegment::new()),
            draw_order: Vec::new(),
            partial_rects: Vec::new(),
            fills_to_follow: None,
            fills_drawn: FillRoute::default(),
            #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
            printed: None,
            segment_pool: SegmentPool::new(),
            ramps: crate::record::ramps::Ramps::default(),
            blends,
            recording_cache: crate::record::cache::RecordingCache::new(),
            capture_window: None,
            splice_glyph_counts: Vec::new(),
            mesh_surfaces: mesh_surface::MeshSurfaces::default(),
            walk_scopes: Vec::new(),
            bounded_kernels: bounded_kernels::BoundedKernels::default(),
            overlay_marks: overlay_marks::OverlayMarks::default(),
            walk_scratch: walk_scratch::WalkScratch::default(),
            poisoned: poisoned::PoisonedEntries::default(),
            active_slot: None,
            #[cfg(test)]
            submit_faults: SubmitFaults::default(),
        }
    }

    /// Have `host` draw the glyphs of drawn faces (ADR-0644).
    pub(crate) fn set_host_glyphs(&mut self, host: Arc<dyn flui_painting::glyphs::HostGlyphs>) {
        self.glyph_atlas
            .rasterizer_mut()
            .set_host_glyphs(Some(Arc::clone(&host)));
        self.host_glyphs = Some(host);
    }

    /// Serve scenes whose font blob ids belong to `source` from now on. Each
    /// source keeps its faces, its glyphs and its recordings while another is
    /// served; `reset_fonts` drops those of `source`, whose faces an earlier
    /// scene of it registered. Called before recording a frame, after the
    /// previous frame's commands have been submitted or discarded.
    ///
    /// The painter holds the namespace because every window of a
    /// `GpuContext` draws through one painter, and a rebuilt painter starts
    /// on [`FontSource::Ordinary`]:
    /// a window's record of the source its last frame used says nothing of
    /// the one another window or a rebuild left.
    pub(crate) fn select_font_source(&mut self, source: FontSource, reset_fonts: bool) {
        if reset_fonts {
            // The count is the painter's work since its last report, which
            // the dropped rasterizer must not take with it.
            self.pending_reports.svg_glyphs_drawn_as_fallback =
                self.take_svg_glyphs_drawn_as_fallback();
        }
        self.glyph_atlas.select_source(source, reset_fonts, || {
            let mut rasterizer = source.rasterizer();
            rasterizer.set_host_glyphs(self.host_glyphs.clone());
            rasterizer
        });
        self.recording_cache.select_source(source, reset_fonts);
    }

    /// The namespace of font blob ids the painter serves now.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn font_source(&self) -> FontSource {
        self.glyph_atlas.source()
    }

    /// Draw the next frames into targets of `format`.
    ///
    /// The pipelines the painter found for a format stay with it, so a painter
    /// that serves targets of several formats in turn asks the device's table
    /// once for each; the glyph atlas, the image and path caches and the pooled
    /// buffers are format-free and stay as they are. Call between frames.
    pub(crate) fn retarget(&mut self, format: wgpu::TextureFormat) {
        if format == self.surface_format {
            return;
        }
        self.pipelines.select(&self.device, format);
        self.surface_format = format;
        // A kept recording names no pipeline and no format-dependent value
        // (a chunk that draws a backdrop is a draw item and is not kept), so
        // the recordings stay.
    }

    /// The painter's library, whose sets let go of what the registered
    /// programs ask for no more (ADR-0513 §5).
    pub(crate) fn pipelines_mut(&mut self) -> &mut PipelineLibrary {
        &mut self.pipelines
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn transient_scratch_bytes(&self) -> (usize, usize) {
        self.resources.transient_scratch_bytes()
    }

    /// Leaves a filter transient and a clip mask held, as a frame that
    /// unwound between taking them from the layer texture pool and handing
    /// them back does.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold_frame_textures(&mut self) {
        self.replay_resources
            .hold_filter_transient(self.resources.layer_texture_pool_mut());
        let mask = self.resources.layer_texture_pool_mut().acquire(
            32,
            32,
            wgpu::TextureFormat::Rgba8Unorm,
        );
        self.replay.hold_clip_mask(mask);
    }

    /// Current `(glyph_atlas, texture_atlas)` occupancy in permille (`0..=1000`).
    #[must_use]
    pub(crate) fn atlas_occupancies_permille(&self) -> (u16, u16) {
        (
            self.glyph_atlas.occupancy_permille(),
            self.resources.texture_cache().atlas_occupancy_permille(),
        )
    }

    // ===== Accessors =====

    /// Makes every later glyph placement that needs room miss as a full
    /// page at the device limit does, until `full` is `false`.
    #[cfg(test)]
    pub(crate) fn hold_glyph_atlas_full(&mut self, full: bool) {
        self.glyph_atlas.hold_full(full);
    }

    /// Marks the shared image atlas full, as a failed packing does, so the
    /// frame boundary resets it once an entry of it goes a frame unused.
    #[cfg(test)]
    pub(crate) fn mark_image_atlas_full(&mut self) {
        self.resources.texture_cache_mut().mark_atlas_full();
    }

    /// Gives back every glyph, as a `Critical` reclaim or the budget's order
    /// does, and keeps the recordings: a kept recording over a glyph finds
    /// it gone, or placed again under a new generation, at its splice.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reset_glyph_atlas(&mut self) {
        self.glyph_atlas.reset();
    }

    /// How many atlas pages the replay keeps a shared bind group for.
    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn cached_atlas_page_bind_group_count(&self) -> usize {
        self.replay.cached_atlas_page_bind_group_count()
    }

    /// The glyph atlas's misses and evictions since it was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn glyph_churn(&self) -> crate::resources::glyph_atlas::GlyphChurn {
        self.glyph_atlas.churn()
    }

    /// How many faces the glyph rasterizer has registered: one per distinct
    /// face the paragraphs it rasterized named.
    #[cfg(test)]
    pub(crate) fn glyph_face_count(&mut self) -> usize {
        self.glyph_atlas.rasterizer_mut().fonts().face_count()
    }

    /// Returns a reference to the wgpu device.
    #[must_use]
    pub(crate) fn device(&self) -> &Arc<wgpu::Device> {
        &self.device
    }

    /// Returns a reference to the wgpu queue.
    #[must_use]
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn queue(&self) -> &Arc<wgpu::Queue> {
        &self.queue
    }

    // ===== Frame Lifecycle =====

    /// Reset all per-frame clip/transform/opacity/layer state to pristine values.
    ///
    /// Must be called at the **start** of every frame, before any damage scissor
    /// or other per-frame setup, so that state from frame N is never visible in
    /// frame N+1.
    ///
    /// Without this call the damage-scissor that was intersected into
    /// `current_scissor` during a partial-damage frame leaks into the next
    /// frame, causing full-repaint frames to silently clip to the previous
    /// damage rect.
    pub(crate) fn reset_frame_state(&mut self) {
        // Assert save/restore balance at the frame boundary BEFORE clearing.
        //
        // Not placed in `GpuStateStack::Drop`: a panic during unwind would abort.
        //
        // The assertion logic lives in `GpuStateStack::debug_assert_balanced`
        // so it can be exercised by unit tests without a GPU.
        self.state.debug_assert_balanced();
        self.compositor.debug_assert_balanced();

        self.state.reset();
        self.compositor.reset();
        self.suppressed_layer_depth = 0;
        self.walk_scopes.clear();
        // A chunk whose recording unwound left its glyph log open, and its
        // fault slot.
        self.glyph_atlas.commit_scope();
        drop(self.glyph_atlas.take_slot_log());
        let _ = self.current_segment.budget.close_faults();

        // A contained replay panic can bypass a nested attachment restore.
        self.replay.update_viewport(self.size.0, self.size.1);
        self.resources.reset_frame_work();

        tracing::trace!("FramePainter::reset_frame_state: per-frame state cleared");
    }

    /// Render all batched geometry to a texture view.
    ///
    /// Called for each encoded flush after its drawing operations. Draw items are
    /// replayed in the order they were recorded, with offscreen textures
    /// interleaved at the correct Z-position.
    ///
    /// The item loop and opacity-layer recursion live in
    /// `GpuReplay::submit` (see `replay/items.rs`); `render` is responsible only for
    /// the record-finish steps (cache advance, stats trace,
    /// `finish_current_segment`). Buffer-pool reuse waits for `finish_frame`.
    ///
    /// # Arguments
    /// * `view`    - Texture view to render to
    /// * `encoder` - Command encoder
    #[tracing::instrument(level = "trace", skip_all)]
    #[must_use = "errors must be propagated or handled"]
    #[cfg(feature = "testing")]
    pub(crate) fn render(
        &mut self,
        target: crate::device::RenderTarget<'_>,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        self.render_with_load(target, wgpu::LoadOp::Load, encoder)
    }

    /// Renders all batched geometry to `target`, folding `initial_load`
    /// into its first pass. A pass that draws tessellated geometry draws at
    /// four samples and resolves into `target`'s image; a view-only target
    /// that loads draws such a pass at one sample (ADR-0454 §3).
    #[tracing::instrument(level = "trace", skip_all)]
    #[must_use = "errors must be propagated or handled"]
    pub(crate) fn render_with_load(
        &mut self,
        target: crate::device::RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        self.current_segment.recording_result()?;

        // Log rendering stats before finalising (so counts reflect pre-drain state).
        let glyph_count =
            self.current_segment.glyph_batch.len() + self.current_segment.placed_glyph_batch.len();
        let rect_count = self.current_segment.rect_batch.len();
        let buffer_stats = self.resources.buffer_pool_mut().stats();

        tracing::trace!(
            vertices = self.current_segment.vertices.len(),
            indices = self.current_segment.indices.len(),
            glyphs = glyph_count,
            rects = rect_count,
            segments = self.draw_order.len(),
            cache_hit_rate = format!("{:.0}%", buffer_stats.reuse_rate * 100.0),
            "Drawing commands"
        );

        self.recording().target.close();
        encoder.count_work(self.send_glyphs()?);
        let items = &mut self.draw_order;
        let follow = self.fills_to_follow.take();
        // Triangles have no smooth edge where a pass has no four samples.
        let four_samples = crate::replay::sample_pass::serves_four_samples(
            self.surface_format,
            self.device.features(),
        );
        let route = if four_samples {
            follow
        } else {
            Some(FillRoute::Tiles)
        };
        let policy = self.replay.edge_policy();
        self.resources.uniform_pool_mut().begin_batch();
        let mut uploads = PageUploads {
            device: &self.device,
            queue: &self.queue,
            ledger: &mut self.resources.memory,
        };
        let (fills, triangles_uploaded) = self.batcher.settle_fills(
            items,
            route,
            self.size,
            &|reached, size| policy.price(reached, size),
            &mut uploads,
        );
        encoder.count_uploaded_bytes(triangles_uploaded);
        self.fills_drawn = follow.unwrap_or(fills);
        let mut partial_rects = std::mem::take(&mut self.partial_rects);
        if let Some(order) = self.stripes {
            if partial_rects.is_empty() {
                let whole = FramePart {
                    items: 0..items.len(),
                    pixels: PixelBox::of_size(self.size),
                    starts_opaque: matches!(initial_load, wgpu::LoadOp::Clear(c) if c.a >= 1.0),
                };
                StripedText::settle(order, items, [whole]);
            } else {
                let parts = partial_rects.iter().map(PartialRectRun::part);
                StripedText::settle(order, items, parts);
            }
        }
        #[cfg(all(test, feature = "testing"))]
        {
            self.segment_pool.places_contents_apart =
                !self.replay_resources.frame_graph().joins_composites();
        }
        let past_one = crate::shaders::is_extended_range(self.surface_format);
        if partial_rects.is_empty() {
            let on = Onto {
                pixels: PixelBox::of_size(self.size),
                sources: self.blends,
                past_one,
            };
            share_all(items, on, &mut self.segment_pool);
        } else {
            let rects = partial_rects.iter_mut().map(PartialRectRun::shared_part);
            let of = (self.blends, past_one);
            share_targets(items, rects, of, &mut self.segment_pool);
        }
        self.segment_pool.join_runs(items, self.size);

        let resident_uploaded = self
            .batcher
            .path_cache
            .prepare_resident_meshes(&mut uploads);
        encoder.count_uploaded_bytes(resident_uploaded);
        #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
        if let Some(printed) = &mut self.printed {
            printed.items(0, items);
        }
        // The paths drawn as tiles: every fill of a frame that keeps them (ADR-0512), and in a
        // frame of triangles those in an image or a program (ADR-0555 §4) and those a shadow is
        // cut from (ADR-0428 §1) alone. The ledger may refuse a new page, and with it the frame; a
        // frame that draws no tiles asks for none.
        let paths = &mut self.batcher.path_cache;
        let sheet_layout = self.pipelines.current().path_tile_sheet_layout();
        let tiles_uploaded = match fills {
            FillRoute::Tiles => paths.prepare_tiles(&mut uploads, sheet_layout),
            FillRoute::Triangles => {
                let mut uploaded = Ok(0);
                for_each_lasting_tiles(items, &mut |slot, generation| {
                    if let Ok(total) = uploaded {
                        uploaded = paths
                            .prepare_tiles_at(slot, generation, &mut uploads, sheet_layout)
                            .map(|bytes| total + bytes);
                    }
                });
                uploaded
            }
        };
        let lines_uploaded = tiles_uploaded.and_then(|tiles| {
            let lines = self.batcher.line_cache.prepare(&mut uploads)?;
            Ok(tiles + lines)
        });
        let result = lines_uploaded.and_then(|uploaded| {
            encoder.count_uploaded_bytes(uploaded);
            encoder.with_debug_group("FLUI Frame", |encoder| {
                self.replay.submit(
                    items,
                    &partial_rects,
                    self.size,
                    self.surface_format,
                    &self.device,
                    &self.queue,
                    self.pipelines.current_mut(),
                    &mut self.resources,
                    &mut self.replay_resources,
                    &self.glyph_atlas,
                    &self.batcher.path_cache,
                    &self.batcher.line_cache,
                    encoder,
                    target,
                    initial_load,
                )
            })
        });
        // Flush staged uniform writes and unmap active StagingBelt chunks
        // before returning control to the submitter.
        self.resources.uniform_pool_mut().end_batch();
        self.resources.buffer_pool_mut().finish_belt();
        encoder.count_texture_creations(
            self.resources
                .take_texture_creations()
                .saturating_add(self.replay_resources.take_texture_creations())
                .saturating_add(self.glyph_atlas.take_texture_creations()),
        );
        encoder.count_bind_group_creations(
            self.resources
                .take_bind_group_creations()
                .saturating_add(self.replay_resources.take_bind_group_creations())
                .saturating_add(self.glyph_atlas.take_bind_group_creations()),
        );
        encoder.count_uploaded_bytes(self.resources.take_uploaded_bytes());
        // What the replay read goes back to the pool for the next recording,
        // whether the replay finished or refused the frame, and the emptied
        // order keeps its capacity across flushes and frames.
        self.segment_pool.recycle_draw_items(items.drain(..));
        result?;

        Ok(())
    }

    /// Whether the last frame, partial or not, lacks an entry left out after a panic that the next
    /// full one may draw (ADR-0540 §2).
    pub(crate) fn owes_entries(&self, was_partial: bool) -> bool {
        self.poisoned.owes_a_frame(was_partial)
    }

    /// Whether the last frame left out a glyph that has room on its page now (ADR-0511 §2).
    pub(crate) fn owes_glyphs(&self) -> bool {
        self.glyph_atlas.owes_repaint()
    }

    /// Brings the glyph pages' textures to the glyphs placed so far, a page
    /// of another size in a submission of its own (ADR-0511 §3), and answers
    /// the work that submission did.
    ///
    /// # Errors
    /// The domain's refusal of the submission, which leaves the glyph atlas
    /// empty.
    fn send_glyphs(&mut self) -> crate::error::Result<crate::device::encoder::GpuWork> {
        let domain = &self.domain;
        let mut copied = crate::device::encoder::GpuWork::default();
        self.glyph_atlas.send(|copies| {
            copied = copies.work();
            let permits = crate::device::domain::SubmissionPermits::new();
            let prepared = domain.prepare(copies.finish(), permits)?;
            let _index = domain.submit(prepared)?;
            Ok(())
        })?;
        Ok(copied)
    }

    /// Convenience wrapper: render to a plain `TextureView` with no backdrop
    /// sampling back-reference (write-only target).
    ///
    /// This encodes work; it neither submits nor finishes the frame. Begin with
    /// [`Self::begin_frame`] before recording, submit every encoder containing
    /// prepared draws (inside the crate through the managed
    /// `submit_frame_encoder`), then finish with
    /// [`Self::finish_frame`]. Multiple flushes may share one encoder. On error,
    /// discard that encoder and finish the frame; do not submit its partial work.
    /// Direct queue submission bypasses the painter's submission admission and
    /// cumulative frame quota and is outside this managed lifecycle.
    ///
    /// Use this for benchmarks and callers that do not own a backing
    /// `wgpu::Texture` to supply. Call [`Self::render_to_texture`] when the
    /// backing texture is available, so blend passes can read its destination.
    /// # Errors
    ///
    /// Returns an [`Error`](crate::Error) when recording validation, resource
    /// admission, or replay encoding fails.
    #[must_use = "errors must be propagated or handled"]
    #[cfg(feature = "testing")]
    pub fn render_to_view(
        &mut self,
        view: &wgpu::TextureView,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        self.render(crate::device::RenderTarget::view_only(view), encoder)
    }

    /// Encode into a plain `TextureView` with an explicit initial load op.
    #[must_use = "errors must be propagated or handled"]
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn render_to_view_with_load(
        &mut self,
        view: &wgpu::TextureView,
        initial_load: wgpu::LoadOp<wgpu::Color>,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        self.render_with_load(
            crate::device::RenderTarget::view_only(view),
            initial_load,
            encoder,
        )
    }

    /// Encode into a texture whose previous contents can be read for blending.
    ///
    /// The texture must match this painter's extent and format, be a single-layer,
    /// single-sample 2D attachment, and permit `RENDER_ATTACHMENT | COPY_SRC`.
    /// The texture and encoder must belong to this painter's device. Only mip
    /// level zero is rendered. Validation precedes encoding. The managed lifecycle
    /// is the same as `render_to_view`.
    /// # Errors
    ///
    /// Returns [`Error::InvalidRenderTarget`](crate::Error::InvalidRenderTarget)
    /// when `texture` violates the attachment contract, or any recording,
    /// resource-admission, or replay error.
    #[must_use = "errors must be propagated or handled"]
    #[cfg(feature = "testing")]
    pub fn render_to_texture(
        &mut self,
        texture: &wgpu::Texture,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        self.render_to_texture_with_load(texture, wgpu::LoadOp::Load, encoder)
    }

    #[must_use = "errors must be propagated or handled"]
    pub(crate) fn render_to_texture_with_load(
        &mut self,
        texture: &wgpu::Texture,
        initial_load: wgpu::LoadOp<wgpu::Color>,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<()> {
        let reason = if texture.dimension() != wgpu::TextureDimension::D2
            || texture.depth_or_array_layers() != 1
        {
            Some("target must be a single-layer 2D texture")
        } else if texture.sample_count() != 1 {
            Some("target must have one sample")
        } else if (texture.width(), texture.height()) != self.size {
            Some("target extent must match the painter")
        } else if texture.format() != self.surface_format {
            Some("target format must match the painter")
        } else if !texture
            .usage()
            .contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC)
        {
            Some("target requires RENDER_ATTACHMENT and COPY_SRC usage")
        } else {
            None
        };
        if let Some(reason) = reason {
            return Err(crate::Error::InvalidRenderTarget { reason });
        }
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            mip_level_count: Some(1),
            ..Default::default()
        });
        self.render_with_load(
            crate::device::RenderTarget::sampleable(&view, texture),
            initial_load,
            encoder,
        )
    }

    /// Resize the viewport.
    ///
    /// Call this when the window is resized.
    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        self.size = (width, height);
        self.replay.update_viewport(width, height);
        // Delegate the GPU uniform-buffer write to GpuReplay, which owns the
        // buffer.  The write is byte-identical: [width, height, 0.0, 0.0].
    }

    // ===== External Texture Registry Access =====

    /// Access registered external allocations and declared sampling/alpha policy.
    ///
    /// Imports remain a trusted same-device raw wgpu contract; the registry
    /// cannot prove foreign-device provenance. Recorded draws hold allocation
    /// leases, so update/unregister cannot replace already recorded work.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn external_texture_registry(
        &self,
    ) -> &crate::resources::external_textures::ExternalTextureRegistry {
        self.resources.external_texture_registry()
    }

    /// Register, replace, or unregister external allocations.
    ///
    /// Update preserves descriptor and dimensions. Use unregister/register to
    /// change policy. Writes into the same allocation stay visible to recorded
    /// draws; allocation ownership does not copy texel contents.
    #[cfg(any(test, feature = "testing"))]
    pub fn external_texture_registry_mut(
        &mut self,
    ) -> &mut crate::resources::external_textures::ExternalTextureRegistry {
        self.resources.external_texture_registry_mut()
    }

    /// Upload each frame of `updates` as its texture's current allocation
    /// and release the retired textures.
    ///
    /// A frame replaces an allocation of the same size in place
    /// (`ExternalTextureRegistry::update`) and re-registers one of another
    /// size; recorded draws keep the allocation they leased. Frames are
    /// straight-alpha, encoded-sRGB RGBA8, sampled linearly.
    ///
    /// # Errors
    ///
    /// The first frame refused: an empty image, one past the device's texture
    /// limit, or one the registry rejects;
    /// every other frame and every retirement is still applied.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn apply_texture_updates(
        &mut self,
        updates: flui_layer::TextureUpdates,
    ) -> crate::error::Result<()> {
        self.resources
            .external_texture_registry_mut()
            .apply(updates)
    }

    /// Takes the reusable walk scratch buffers out for one scene walk.
    pub(crate) fn take_walk_scratch(&mut self) -> walk_scratch::WalkScratch {
        std::mem::take(&mut self.walk_scratch)
    }

    /// Returns the walk scratch buffers with their capacities intact.
    pub(crate) fn restore_walk_scratch(&mut self, scratch: walk_scratch::WalkScratch) {
        self.walk_scratch = scratch;
    }

    /// Swaps the entries a slot leaves out for a panic with `other`: in for the slot's frame,
    /// and out before the painter goes back or is dropped.
    pub(crate) fn swap_poisoned(&mut self, other: &mut poisoned::PoisonedEntries) {
        std::mem::swap(&mut self.poisoned, other);
    }

    /// Begins the recording of the display list or effect layer at `at` of `scene`; `false`
    /// for one the slot leaves out.
    pub(crate) fn begin_entry(
        &mut self,
        scene: &flui_layer::SceneVersion,
        at: flui_layer::EntryAddress,
    ) -> bool {
        let (state, track_time) = (&self.state, self.track_time);
        let ambient = crate::record::cache::AmbientKey::new(self.size, self.stripes.is_some());
        let recorded = (self.poisoned).admits(scene, at, || poisoned::RecordedUnder {
            ctm: state.ctm(),
            ambient,
            is_cut: state.clip_chain_ref().has_antialias(),
            track_time,
        });
        if recorded {
            self.poisoned.begin(at);
        }
        recorded
    }

    /// Ends the recording [`Self::begin_entry`] began.
    pub(crate) fn end_entry(&mut self, scene: &flui_layer::SceneVersion) {
        self.poisoned.end(scene);
    }

    /// Sets the slot currently recording into this painter (ADR-0463 §3).
    pub(crate) fn set_active_slot(&mut self, slot: Option<crate::device::slot::SlotId>) {
        self.active_slot = slot;
    }

    /// Clears the active slot's missing-texture owed bounds at the start of a
    /// full frame so textures no longer referenced are forgotten (ADR-0463 §3).
    pub(crate) fn clear_missing_textures(&mut self) {
        let slot = self.active_slot;
        self.resources
            .external_texture_registry_mut()
            .clear_slot_owed(slot);
    }

    /// Notes that the active slot left out `bounds` because `id` was not
    /// registered (ADR-0463 §3).
    pub(crate) fn note_missing_texture(
        &mut self,
        id: flui_painting::paint::TextureId,
        bounds: flui_foundation::geometry::Rect<i32>,
    ) {
        let slot = self.active_slot;
        self.resources
            .external_texture_registry_mut()
            .note_missing_texture(slot, id, bounds);
    }

    /// Takes any owed missing-texture bounds recorded for `slot` on this
    /// painter's own registry.
    pub(crate) fn take_slot_owed_textures(
        &mut self,
        slot: Option<crate::device::slot::SlotId>,
    ) -> crate::resources::external_textures::SlotOwedBounds {
        self.resources
            .external_texture_registry_mut()
            .take_slot_owed(slot)
    }

    /// Drops any owed missing-texture bookkeeping for a detached `slot`.
    pub(crate) fn remove_slot_owed_textures(&mut self, slot: crate::device::slot::SlotId) {
        self.resources
            .external_texture_registry_mut()
            .remove_slot(slot);
    }

    /// Exchange the painter's external textures with `textures`: a context
    /// that shares one painter between presentations lends each its own for
    /// the length of its frame, and takes them back after.
    pub(crate) fn swap_external_textures(
        &mut self,
        textures: &mut crate::resources::external_textures::ExternalTextureRegistry,
    ) {
        std::mem::swap(self.resources.external_texture_registry_mut(), textures);
    }

    // ===== Helper Methods =====

    /// The accumulated current transform (CTM) as a [`flui_foundation::geometry::Matrix4`].
    ///
    /// The painter stores its CTM as a `glam::Mat4`; both `glam::Mat4` and
    /// `Matrix4` are column-major `[f32; 16]`, so this is a direct reinterpret
    /// of the 16 floats.
    ///
    /// Captured by ordered effect recording to map local bounds before sampling /
    /// compositing. The layer walk pushes the `RenderRoot` root `scale(dpr)`
    /// (and every intervening `TransformLayer`/`OffsetLayer`) onto this CTM via
    /// `push_transform`/`push_offset`, so reading it here is the same source of
    /// truth the display-list backdrop path ("Path B") receives as its
    /// `transform` argument.
    pub(crate) fn current_transform_matrix(&self) -> flui_foundation::geometry::Matrix4 {
        self.state.current_transform_matrix()
    }

    /// Takes the open segment unsealed and opens its successor from the pool,
    /// on the same budget: a layer or an isolation keeps the taken segment and
    /// goes back to it when it closes.
    pub(super) fn take_current_segment(&mut self) -> Box<DrawSegment> {
        let successor = self
            .segment_pool
            .successor(self.current_segment.budget.clone());
        std::mem::replace(&mut self.current_segment, successor)
    }

    /// Seals the open segment into the draw order ([`RecordTarget::seal`]).
    pub(super) fn finish_current_segment(&mut self) {
        self.recording().target.seal();
    }

    /// Records [`DrawBatcher::fill_past_box`] directly for warm-frame allocation
    /// tests (`flui_engine::testing::record_fill_past_box`).
    #[cfg(feature = "testing")]
    pub(crate) fn record_fill_past_box(
        &mut self,
        uv_box: flui_foundation::geometry::Rect<f64>,
        cover: flui_foundation::geometry::Rect<f64>,
        paint: &flui_painting::paint::Paint,
    ) -> bool {
        let RecordBorrows {
            mut target, state, ..
        } = self.recording();
        DrawBatcher::fill_past_box(&mut target, state, uv_box, cover, paint)
    }

    /// The fields a draw records with, borrowed apart.
    fn recording(&mut self) -> RecordBorrows<'_> {
        RecordBorrows {
            batcher: &mut self.batcher,
            target: RecordTarget {
                segment: &mut self.current_segment,
                order: &mut self.draw_order,
                pool: &mut self.segment_pool,
                ramps: &mut self.ramps,
                blends: self.blends,
            },
            state: &self.state,
            glyph_atlas: &mut self.glyph_atlas,
            resources: &mut self.resources,
        }
    }

    /// Opens a damage rect's partial pass (`damage::begin_partial`): seals any
    /// previous segment and records the rect and its clear colour so replay
    /// clears it inside a rect-sized four-sample pass when its first pass draws
    /// tessellated edges, or in a one-sample clear pass otherwise
    /// (ADR-0454 §3, ADR-0464 §4).
    pub(crate) fn begin_partial_rect(
        &mut self,
        rect: flui_layer::DamageRect,
        clear: crate::device::clear::ClearColor,
    ) {
        self.finish_current_segment();
        let start = self.draw_order.len();
        self.partial_rects
            .push(crate::replay::items::PartialRectRun {
                rect,
                clear,
                items: start..start,
            });
    }

    /// Records `op` at the painter's clip, as an item of its own.
    pub(crate) fn emit_spatial_op(&mut self, mut op: crate::record::spatial::SpatialOp) {
        op.scissor = self.state.current_scissor();
        op.clip = (!self.state.clip_chain_ref().is_unclipped()).then(|| {
            crate::record::command_ir::GroupClip {
                chain: self.state.clip_chain(),
            }
        });
        let item = crate::record::command_ir::DrawItem::Spatial(op);
        self.recording().target.push_apart(item);
    }

    /// Records `record_body` over `background`, then `custom_shader` over the whole of `map`'s
    /// content, into an offscreen recorded apart from the frame.
    pub(crate) fn record_isolated_2d_surface(
        &mut self,
        map: &scene3d::SurfaceMap,
        background: flui_painting::styling::Color,
        custom_shader: Option<&flui_painting::paint::FragmentShader>,
        record_body: impl FnOnce(&mut FramePainter),
    ) -> crate::record::spatial::IsolatedSurface {
        /// Puts the frame's recording back when replaying the list unwinds.
        struct IsolationGuard<'a> {
            painter: &'a mut FramePainter,
            open: Option<mesh_surface::OpenIsolation>,
        }
        impl Drop for IsolationGuard<'_> {
            fn drop(&mut self) {
                if let Some(open) = self.open.take() {
                    self.painter.abandon_isolation(open);
                }
            }
        }

        let open = self.open_isolation(map.texels.0, map.texels.1);
        let guard = IsolationGuard {
            painter: self,
            open: Some(open),
        };
        guard
            .painter
            .state
            .enter_offscreen(&map.to_texels, map.is_resampled);
        guard.painter.validate_current_transform();
        if !background.is_transparent() {
            guard
                .painter
                .draw_rect(map.content, &flui_painting::paint::Paint::fill(background));
        }
        record_body(guard.painter);
        if let Some(frag) = custom_shader {
            let paint = flui_painting::paint::Paint::fill(flui_painting::styling::Color::WHITE)
                .with_shader(flui_painting::paint::Shader::fragment(frag.clone()));
            guard.painter.draw_rect(map.content, &paint);
        }
        let mut guard = guard;
        let open = guard
            .open
            .take()
            .expect("BUG: the guard holds the isolation until it closes");
        guard.painter.close_isolation(open)
    }

    /// What the frame's content spent recording and lowering since the last
    /// call, measured where the painter runs them.
    pub(crate) fn content_phases_mut(&mut self) -> &mut crate::device::phases::ContentPhases {
        self.resources.content_phases_mut()
    }

    #[cfg(all(test, feature = "testing"))]
    #[must_use]
    pub(crate) fn cached_standalone_bind_group_count(&self) -> usize {
        self.replay.cached_standalone_bind_group_count()
    }

    /// The painter's pools and caches, for a test that puts an entry in one.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn resources_mut(&mut self) -> &mut GpuResources {
        &mut self.resources
    }
}

// ===== Recording cache =====
impl FramePainter {
    /// The pixels a draw recorded now can change: the active scissor's, or under none those that can
    /// come to the target ([`LayerCompositor::reads`]). `None` in a layer whose filter goes by all
    /// its content. Neither the clips around a layer nor the damage cut them, so what a layer
    /// records, and whether it takes a target, are a partial frame's as a full one's.
    fn shown_pixels(&self) -> ScissorRect {
        (self.state.current_scissor()).or_else(|| self.compositor.reads(self.size))
    }

    /// How a paragraph recorded now records its glyphs in `ink`: it leaves out those outside the
    /// pixels it can change or, while a chunk is captured, outside its window, since its recording
    /// is culled at each splice (ADR-0562).
    fn glyph_draw(&self, ink: GlyphInk) -> GlyphDraw {
        let shown = self.shown_pixels();
        GlyphDraw {
            ink,
            cull: match &self.capture_window {
                Some(window) => window.cull(shown),
                None => shown,
            },
            stripes: self.stripes.is_some(),
        }
    }

    /// Notes a paragraph recorded as [`glyph_draw`](Self::glyph_draw) said.
    fn note_paragraph(&mut self, drawn: ParagraphDrawn) {
        if let Some(window) = &mut self.capture_window {
            window.note(drawn);
        }
    }

    /// Evicts cached recordings of scene nodes retired on `scene`'s lineage.
    pub(crate) fn evict_retired_scene_nodes(&mut self, scene: &flui_layer::SceneVersion) {
        self.recording_cache.evict_retired_nodes(scene);
    }

    /// Synchronises `node`'s cached chunk slots with a republished `content`.
    pub(crate) fn sync_scene_node(
        &mut self,
        node: flui_layer::SceneNodeId,
        content: &std::sync::Arc<flui_layer::BoundaryContent>,
    ) {
        self.recording_cache.sync_node(node, content);
    }

    /// Take the count of the pipelines compiled on the frame path, for any
    /// format this painter drew with, since this was last asked.
    #[cfg_attr(
        not(feature = "testing"),
        expect(
            unreachable_pub,
            reason = "FramePainter is re-exported by flui_engine::testing"
        )
    )]
    #[must_use]
    pub fn take_pipeline_builds(&self) -> u32 {
        self.pipelines
            .take_pipeline_builds()
            .saturating_add(self.resources.texture_cache().take_pipeline_builds())
    }

    /// Whether top-level 3D scenes are prepared ahead of the walk and
    /// recorded on the encode worker (on by default, ADR-0432); off, every
    /// scene records in place in the frame's one encoder. For comparing the
    /// two paths' pixels and encode times.
    #[cfg(feature = "testing")]
    pub fn set_parallel_encoding(&mut self, enabled: bool) {
        self.replay_resources
            .scene3d_mut()
            .set_parallel_encoding(enabled);
    }

    /// How many bind groups this painter's 3D scenes have created: a warm
    /// frame of an unchanged scene creates none (ADR-0434).
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn scene3d_bind_groups_created(&self) -> u64 {
        self.replay_resources.scene3d().bind_groups_created()
    }

    /// How many scene recordings the encode worker recorded for this painter.
    #[cfg(feature = "testing")]
    #[must_use]
    pub fn worker_recordings(&self) -> u64 {
        self.replay_resources.scene3d().worker_recordings()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn replay_resources(&self) -> &crate::replay::ReplayResources {
        &self.replay_resources
    }

    /// Where passes with tessellated edges draw at four samples from now on.
    #[cfg(feature = "testing")]
    pub(crate) fn edge_policy_mut(&mut self) -> &mut crate::replay::edge_rects::EdgePolicy {
        &mut self.replay.edges
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn lower_frame_for_test(
        &mut self,
        items: &mut [DrawItem],
        root: crate::graph::frame::FrameAttachment,
        format: wgpu::TextureFormat,
        max_extent: u32,
    ) -> std::result::Result<(), crate::graph::compile::CompileError> {
        let (layer_pool, content_phases) = self.resources.layer_pool_and_phases_mut();
        self.replay_resources.lower_frame(
            items,
            root,
            format,
            max_extent,
            layer_pool,
            content_phases,
        )
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn release_frame_graph_for_test(&mut self) {
        self.replay_resources.release_frame_graph();
    }

    /// Drops every kept recording, as a raster panic does (ADR-0304 §10).
    pub(crate) fn drop_recordings(&mut self) {
        self.recording_cache.advance_epoch();
    }

    /// Drops the kept recordings of `lineage`'s content, and what was said of
    /// its filter layers, once no target draws any of it ([`DrawnLineages`]).
    ///
    /// [`DrawnLineages`]: crate::record::cache::DrawnLineages
    pub(crate) fn drop_recordings_of(&mut self, lineage: flui_layer::Lineage) {
        self.recording_cache.drop_lineage(lineage);
        self.forget_filters_of(lineage);
    }

    /// How many recordings the cache keeps, and the entries its evictions
    /// and lineage drops looked at since the last call.
    #[cfg(test)]
    pub(crate) fn recording_cache_work(&mut self) -> (usize, u64) {
        (
            self.recording_cache.len(),
            self.recording_cache.take_visits(),
        )
    }

    /// How many kept recordings left the cache since this was last asked,
    /// and the bytes it holds now.
    pub(crate) fn take_recording_cache_evictions(&mut self) -> u64 {
        self.recording_cache.take_evictions()
    }

    /// The `KTX2` levels the texture cache decoded and the images it refused
    /// since this was last asked.
    pub(crate) fn take_ktx2_work(&mut self) -> crate::resources::texture_cache::Ktx2Work {
        let work = self.resources.texture_cache_mut().take_ktx2_work();
        crate::resources::texture_cache::Ktx2Work {
            levels_decoded: std::mem::take(&mut self.pending_reports.ktx2_levels_decoded)
                .saturating_add(work.levels_decoded),
            images_refused: std::mem::take(&mut self.pending_reports.ktx2_images_refused)
                .saturating_add(work.images_refused),
        }
    }

    /// The colour glyphs drawn at rest whose device-size image the glyph
    /// atlas could not place since the last call (ADR-0471 §2).
    pub(crate) fn take_color_glyphs_unplaced(&mut self) -> u64 {
        std::mem::take(&mut self.pending_reports.color_glyphs_unplaced)
            .saturating_add(self.glyph_atlas.take_color_glyphs_unplaced())
    }

    /// The `SVG ` glyphs drawn as their outline since the last call, each
    /// counted once per entry of the conversion cache (ADR-0476 §4), those
    /// of a dropped rasterizer included.
    pub(crate) fn take_svg_glyphs_drawn_as_fallback(&mut self) -> u64 {
        self.glyph_atlas.rasterizers_mut().fold(
            std::mem::take(&mut self.pending_reports.svg_glyphs_drawn_as_fallback),
            |drawn, rasterizer| {
                drawn.saturating_add(rasterizer.take_svg_glyphs_drawn_as_fallback())
            },
        )
    }

    /// The next fill or stroke that is cut into triangles panics.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) const fn panic_in_next_tessellation(&mut self) {
        self.batcher.tessellator.panic_in_next_call();
    }

    /// The first panic of the tessellation of a fill that the frame drew from its tiles, since
    /// the last call (ADR-0540 §4).
    pub(crate) fn take_cut_panic(&mut self) -> flui_foundation::panic::FirstPanic {
        self.batcher.path_cache.take_cut_panic()
    }

    /// The dashed strokes the tessellator drew solid since the last call.
    pub(crate) fn take_dashed_strokes_drawn_solid(&mut self) -> u64 {
        std::mem::take(&mut self.pending_reports.dashed_strokes_drawn_solid)
            .saturating_add(self.batcher.tessellator.take_dashed_strokes_drawn_solid())
            .saturating_add(self.batcher.path_cache.take_dashed_strokes_drawn_solid())
    }

    /// The 3D viewports and card surfaces recorded above the size limit
    /// since the last call (ADR-0473 §4).
    pub(crate) fn take_scene3d_viewports_clamped(&mut self) -> u64 {
        std::mem::take(&mut self.pending_reports.scene3d_viewports_clamped)
            .saturating_add(self.replay_resources.scene3d_mut().take_viewports_clamped())
    }

    /// The image shader and fragment program draws refused because a
    /// referenced image could not be loaded since the last call (ADR-0467 §1).
    pub(crate) fn take_shader_images_missing(&mut self) -> u64 {
        self.resources.take_shader_images_missing()
    }

    /// `rect`'s edges on whole device pixels, when the drawing transform is
    /// at rest on the device grid (ADR-0425).
    pub(crate) fn fit_device_edges(
        &self,
        rect: flui_foundation::geometry::Rect<f64>,
    ) -> Option<flui_foundation::geometry::Rect<f64>> {
        self.state
            .fit_edges(rect)
            .ok()
            .map(|fitted| fitted.device())
    }

    /// The IR recorded so far this frame, as bytes a test compares.
    #[cfg(test)]
    pub(crate) fn recorded_ir(&self) -> Vec<u8> {
        fn items_ir(items: &[DrawItem], last: &DrawSegment, out: &mut Vec<u8>) {
            for item in items {
                if let DrawItem::Segment(segment) = item {
                    segment.ir_bytes(out);
                    continue;
                }
                out.extend_from_slice(b"<item>");
                match item {
                    DrawItem::OpacityLayer(layer) => {
                        items_ir(&layer.items, &layer.final_segment, out);
                    }
                    DrawItem::Filter(op) => items_ir(&op.items, &op.input, out),
                    DrawItem::Segment(_)
                    | DrawItem::Backdrop(_)
                    | DrawItem::PathShadow(_)
                    | DrawItem::PicturePart(_)
                    | DrawItem::Spatial(_) => {}
                }
            }
            last.ir_bytes(out);
        }
        let mut out = Vec::new();
        items_ir(&self.draw_order, &self.current_segment, &mut out);
        out
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_order_len(&self) -> usize {
        self.draw_order.len()
    }

    /// The input and output supports of each filter recorded so far this
    /// frame, in recording order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn filter_supports(
        &self,
    ) -> Vec<(
        flui_foundation::geometry::Rect<f64>,
        flui_foundation::geometry::Rect<f64>,
    )> {
        self.draw_order
            .iter()
            .filter_map(|item| match item {
                DrawItem::Filter(op) => Some((op.input_support, op.output_support)),
                _ => None,
            })
            .collect()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn current_segment_counts(&self) -> (usize, usize, usize) {
        (
            self.current_segment.vertices.len(),
            self.current_segment.shadow_batch.len(),
            self.current_segment.rect_batch.len(),
        )
    }

    /// The letters recorded so far in the open segment.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn current_letters(&self) -> &[crate::record::glyph_quad::GlyphInstance] {
        &self.current_segment.glyph_batch.instances
    }

    /// The glyphs recorded so far in the open segment: the letters in their longer form, then
    /// the placed ones.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn current_glyphs(&self) -> Vec<crate::record::instancing::PlacedGlyphInstance> {
        let letters = self.current_letters().iter();
        let placed = &self.current_segment.placed_glyph_batch.instances;
        letters
            .map(crate::record::glyph_quad::GlyphInstance::as_placed)
            .chain(placed.iter().copied())
            .collect()
    }

    /// How many rounded boxes the open segment holds: those with circular
    /// corners (`RectInstance`), those with elliptical ones
    /// (`EllipticalRectInstance`), and what the paths beside them left: tessellated
    /// vertices, or a copy of tiles.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn current_rounded_box_counts(&self) -> (usize, usize, usize) {
        (
            self.current_segment.rect_batch.len(),
            self.current_segment.elliptical_rect_batch.len(),
            self.current_segment.vertices.len()
                + self.current_segment.resident_mesh_instances.len(),
        )
    }

    /// The clip slot each arc recorded so far in the open segment names.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn current_arc_clip_ids(&self) -> Vec<u32> {
        self.current_segment
            .arc_batch
            .instances
            .iter()
            .map(|instance| instance.clip_id)
            .collect::<Vec<u32>>()
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn texture_cache_mut(
        &mut self,
    ) -> &mut crate::resources::texture_cache::TextureCache {
        self.resources.texture_cache_mut()
    }

    pub(crate) fn domain(&self) -> &Arc<crate::device::domain::DeviceDomain> {
        &self.domain
    }

    /// Submits the frame of a test, and fails the test on any error the device raised since the last one:
    /// a refused frame leaves its target as it was, so a test that compares two of them compares nothing.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn submit_encoder(
        &mut self,
        encoder: crate::device::encoder::FrameEncoder,
    ) -> crate::error::Result<Option<wgpu::SubmissionIndex>> {
        let submitted =
            self.submit_frame_encoder(encoder, crate::device::domain::SubmissionPermits::new());
        let raised = self.domain.frame_errors().take_log();
        assert!(
            raised.is_empty(),
            "the device refused the frame: {raised:#?}"
        );
        submitted
    }

    /// Lends the painter the submission faults a test armed, for the frame
    /// it draws next.
    #[cfg(test)]
    pub(crate) fn lend_submit_faults(&mut self, faults: SubmitFaults) {
        self.submit_faults = faults;
    }

    /// The submission faults the painter's frames have not met, given back.
    #[cfg(test)]
    pub(crate) fn take_submit_faults(&mut self) -> SubmitFaults {
        std::mem::take(&mut self.submit_faults)
    }

    pub(crate) fn submit_frame_encoder(
        &mut self,
        encoder: crate::device::encoder::FrameEncoder,
        mut permits: crate::device::domain::SubmissionPermits,
    ) -> crate::error::Result<Option<wgpu::SubmissionIndex>> {
        #[cfg(test)]
        match self.submit_faults.take() {
            Some(SubmitFault::Panic) => {
                panic!("injected panic between a slot's encoding and its submission")
            }
            Some(SubmitFault::Error) => return Err(crate::error::Error::Timeout),
            None => {}
        }
        self.domain.poll();
        self.resources.drain_prepared_permits_into(&mut permits);
        let leases = self.resources.take_external_leases();
        let prepared =
            self.domain
                .prepare_with_external_leases(encoder.finish(), permits, leases)?;
        Ok(self.domain.submit(prepared)?)
    }

    /// Preserve accounting for trusted callers that submit directly to the queue.
    fn retire_prepared_after_external_submit(&mut self) {
        let permits = self.resources.take_prepared_permits();
        let leases = self.resources.take_external_leases();
        self.domain
            .retire_resources_after_previous_submissions(permits, leases);
    }
}

// ===== Submodule declarations =====
pub(crate) mod backdrop;
mod beneath;
mod bounded_kernels;
mod bounds;
mod chunk_scope;
pub(crate) use beneath::Above;
pub(crate) use chunk_scope::{ChunkScope, ChunkStart};
pub(crate) use held_picture::HeldPicture;
pub(crate) mod scene3d;
mod walk_scope;
pub(crate) mod walk_scratch;
pub(crate) use walk_scope::{ClipFrame, WalkScope};
mod draw;
mod filter_demand;
mod filter_plan;
mod held_picture;
mod image_filter;
mod layer;
mod mask_blur;
mod mesh_surface;
pub(crate) mod native_views;
mod opacity_elision;
pub(crate) mod overlay_marks;
pub(crate) mod poisoned;
mod projective;
pub(crate) use projective::TransformScope;
mod memory;
mod shader_mask;
mod transform_clip;

// ─── Shared growth helper ─────────────────────────────────────────────────────

#[cfg(all(test, feature = "testing"))]
mod tests;
