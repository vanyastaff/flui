//! A windowless twin of a window slot's frame path, for tests of partial
//! frames: a swapchain image cannot be read back, and this frame path's
//! images can.

use std::sync::Arc;

use flui_foundation::{
    DebugOverlays, FrameEpoch, GpuFault, geometry::Rect, memory::MemoryPressureLevel,
};
use flui_layer::{DamageRegion, FullReason, Region, Scene, TextureUpdates};
use flui_painting::paint::TextureId;

use crate::{
    blit::{
        SurfaceBlitter,
        overlay::{OverlayDamage, OverlayEncoded, encode_frame_overlays},
    },
    device::{
        clear::ClearColor,
        color::OutputEncoding,
        domain::{DeviceDomain, PreparedIrLimits, PreparedPermit, SubmissionPermits},
        encoder::{FrameEncoder, GpuWork},
        phases::PhaseClock,
        readback::{drain, readback_rgba},
        timestamps::GpuTimestamps,
    },
    error::{Error, Result},
    executor::{GpuFrameTime, PresentOutcome},
    frame::{
        damage::FramePlan,
        painter_reports::{PainterReports, SlotFrame, SlotReport},
        protocol::{
            FontSource, FrameMeasure, FrameOutput, FrameProtocol, FrameSteps, FrameTarget,
            RasterCounters, inspect_scene_overlay_marks, record_frame_content,
        },
        region_cost::RegionShape,
    },
    headless::HeadlessRenderer,
    painter::{FramePainter, SubmitFaults},
    record::cache::{CachePolicy, DrawnLineages},
    resources::{
        external_textures::{
            ExternalAlpha, ExternalColorEncoding, ExternalSampling, ExternalTextureDescriptor,
        },
        memory::MemoryLedger,
    },
};

/// What a capture draws in and reads back: `readback_rgba` answers its bytes
/// as they stand.
const CAPTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

impl HeadlessRenderer {
    /// A capture that keeps its frames: see [`RetainedCapture`].
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a zero or over-limit size.
    pub(crate) fn retained_capture(&self, size: (u32, u32)) -> Result<RetainedCapture> {
        let domain = Arc::clone(self.context().domain());
        self.retained_capture_in_domain(size, domain)
    }

    pub(crate) fn retained_capture_with_limits(
        &self,
        size: (u32, u32),
        limits: PreparedIrLimits,
    ) -> Result<RetainedCapture> {
        let domain = DeviceDomain::sharing_errors(self.context().domain(), limits);
        self.retained_capture_in_domain(size, domain)
    }

    fn retained_capture_in_domain(
        &self,
        size: (u32, u32),
        domain: Arc<DeviceDomain>,
    ) -> Result<RetainedCapture> {
        let (width, height) = size;
        let max_dim = self.max_texture_dimension();
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(Error::InvalidTargetSize { width, height });
        }
        let device = Arc::clone(domain.device());
        let surface = create_capture_texture(&device, width, height);
        let surface_view = surface.create_view(&wgpu::TextureViewDescriptor::default());
        let timestamps = GpuTimestamps::try_new(domain.device(), domain.queue());
        Ok(RetainedCapture {
            domain: Arc::clone(&domain),
            queue: Arc::clone(domain.queue()),
            device,
            painter: FramePainter::with_domain(Arc::clone(&domain), CAPTURE_FORMAT, size),
            offscreen: SurfaceBlitter::on_domain(domain),
            surface,
            surface_view,
            frame: FrameProtocol::new(),
            size,
            intermediate_required: false,
            fail_after_begin: false,
            panic_after_record: false,
            fail_after_record: false,
            refused_call: None,
            last_plan: None,
            last_ir: None,
            keep_ir: false,
            lineage: DrawnLineages::new(),
            timestamps,
            epoch: FrameEpoch::ZERO,
            reports: PainterReports::default(),
            report: RasterCounters::default(),
            present_again: None,
        })
    }
}

/// The retained capture's stand-in for a swapchain image.
fn create_capture_texture(device: &wgpu::Device, width: u32, height: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("FLUI Headless Capture Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: CAPTURE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

/// A windowless stand-in for a window slot's frame path, for
/// tests of partial frames: it keeps a [`FrameProtocol`] and a "surface"
/// texture across frames and runs each frame through the same
/// [`FrameProtocol::plan`] and [`FrameProtocol::run`] a window slot
/// does, recording content through the same `frame::protocol::record_frame_content`
/// (the partial-frame scissor and clear included). Only the clear, the
/// content encoding and presentation target are its own ([`FrameSteps`]),
/// and it owns its painter where a slot draws with the context's.
///
/// Crate-private and test-only: the public golden-image API is settled with
/// the CPU backend (ADR-0087 §2), and this exists to pin the GPU partial
/// path's pixels, which a swapchain cannot be read back to show.
pub(crate) struct RetainedCapture {
    domain: Arc<DeviceDomain>,
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    painter: FramePainter,
    offscreen: SurfaceBlitter,
    /// Stands in for the swapchain image the windowed path presents.
    surface: wgpu::Texture,
    surface_view: wgpu::TextureView,
    frame: FrameProtocol,
    size: (u32, u32),
    /// Stands in for a surface without `COPY_SRC`: every frame renders
    /// through the retained target.
    intermediate_required: bool,
    /// When set, the next frame's content pass fails (after the retained
    /// target was begun) and the flag clears itself.
    fail_after_begin: bool,
    /// When set, the next frame panics once its content is recorded, before
    /// it is submitted, and the flag clears itself.
    panic_after_record: bool,
    /// When set, the next frame fails once its content is recorded, before
    /// it is submitted, and the flag clears itself.
    fail_after_record: bool,
    /// A call wgpu refuses that the next frame's content makes, once.
    refused_call: Option<RefusedCall>,
    last_plan: Option<FramePlan>,
    /// The IR the last frame that recorded content recorded.
    last_ir: Option<Vec<u8>>,
    /// Whether a frame keeps its IR in `last_ir`.
    keep_ir: bool,
    /// The lineage of the version the capture last drew, as the context
    /// keeps each slot's.
    lineage: DrawnLineages<()>,
    /// Times each frame on the GPU, as a window slot's ring does, where the
    /// device writes timestamps; each frame takes the next epoch.
    timestamps: Option<Box<GpuTimestamps>>,
    epoch: FrameEpoch,
    /// The capture's painter work and what its reports counted, as a
    /// `GpuContext` keeps them for its painter.
    reports: PainterReports,
    /// The last frame's report ([`Self::counters`]).
    report: RasterCounters,
    /// The second pass of the next frame, when it presents twice
    /// ([`Self::present_again_next_frame`]); taken by that frame.
    present_again: Option<SecondPass>,
}

/// What the second pass of a frame presented twice meets, as a window
/// slot's re-present after a suboptimal present does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecondPass {
    /// The same scene is drawn again and presented.
    Drawn,
    /// The surface hands out no texture: the frame ends not shown.
    NotShown,
}

/// A call wgpu refuses that a capture's frame makes in its content step
/// ([`RetainedCapture::refuse_next_frame_call`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefusedCall {
    /// A copy past the target's bounds, encoded on the frame's thread: the
    /// frame's own work.
    CopyOutOfBounds,
    /// A texture of no size, created on another thread while the frame's
    /// window is open: not the frame's work.
    TextureOnAnotherThread,
    /// [`Self::CopyOutOfBounds`] encoded and finished on another thread, as
    /// the encode worker records, and submitted with the frame's commands.
    CopyEncodedOnAnotherThread,
}

impl RetainedCapture {
    /// The next frame's content makes `call`, which wgpu refuses.
    pub(crate) fn refuse_next_frame_call(&mut self, call: RefusedCall) {
        self.refused_call = Some(call);
    }

    /// The surface's pixels as tight RGBA8 rows, top row first.
    ///
    /// # Errors
    /// [`Error::ReadbackTimedOut`] when the GPU stalls.
    pub(crate) fn read_rgba(&self) -> Result<Vec<u8>> {
        readback_rgba(&self.domain, &self.surface, self.size.0, self.size.1)
    }

    pub(crate) fn read_retained_rgba(&self) -> Result<Vec<u8>> {
        let texture = self
            .frame
            .retained_texture()
            .expect("a committed frame exists");
        readback_rgba(&self.domain, texture, self.size.0, self.size.1)
    }

    /// Writes `rgba` into `(x, y, width, height)` of the retained target, as
    /// a stale previous frame would have left it. Panics before the target
    /// exists.
    pub(crate) fn paint_retained(
        &self,
        (x, y, width, height): (u32, u32, u32, u32),
        rgba: [u8; 4],
    ) {
        let texture = self
            .frame
            .retained_texture()
            .expect("the retained target is allocated by a retained frame");
        let data: Vec<u8> = std::iter::repeat_n(rgba, (width * height) as usize)
            .flatten()
            .collect();
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(height),
            },
            wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Makes the next frame panic once its content is recorded, before it is
    /// submitted: a raster-side panic in the middle of a frame.
    pub(crate) fn panic_after_next_record(&mut self) {
        self.panic_after_record = true;
    }

    /// Makes the next frame's content pass fail after it began the retained
    /// target.
    pub(crate) fn fail_next_frame_after_begin(&mut self) {
        self.fail_after_begin = true;
    }

    /// Makes the next frame's content pass fail once it is recorded, before
    /// it is submitted.
    pub(crate) fn fail_next_frame_after_record(&mut self) {
        self.fail_after_record = true;
    }

    /// Makes the next frame's submission fail, as a submission the device
    /// domain refuses does.
    pub(crate) fn refuse_next_submission(&mut self) {
        self.painter.lend_submit_faults(SubmitFaults {
            panics_ahead: 0,
            fail_next: true,
        });
    }

    /// The oldest GPU frame time read back and not taken yet (ADR-0388).
    pub(crate) fn take_gpu_time(&mut self) -> Option<GpuFrameTime> {
        self.timestamps.as_mut()?.take()
    }

    /// Whether the capture's device writes timestamps, so its frames are
    /// timed.
    pub(crate) const fn has_frame_timer(&self) -> bool {
        self.timestamps.is_some()
    }

    /// The capture's timestamp ring, where its device writes timestamps.
    pub(crate) fn timestamps_mut(&mut self) -> Option<&mut GpuTimestamps> {
        self.timestamps.as_deref_mut()
    }

    /// Sets the debug overlays drawn on this capture's frames (ADR-0459 §4).
    pub(crate) fn set_debug_overlays(&mut self, overlays: DebugOverlays) {
        self.frame.set_debug_overlays(overlays);
    }

    /// Applies external-texture updates as the windowed renderer does.
    pub(crate) fn apply_texture_updates(&mut self, updates: TextureUpdates) -> Result<()> {
        self.painter.apply_texture_updates(updates)
    }

    /// Registers a one-texel external texture of `rgba` under `id`, or, when
    /// `id` is registered already, replaces its content through
    /// `ExternalTextureRegistry::update`, as a video decoder hands over its
    /// next frame behind the same id.
    pub(crate) fn set_solid_texture(&mut self, id: TextureId, rgba: [u8; 4]) {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("retained capture external texture"),
            size: wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        let registry = self.painter.external_texture_registry_mut();
        if registry.get(id).is_some() {
            registry
                .update(id, texture)
                .expect("registered compatible texture");
        } else {
            registry
                .register(
                    id,
                    texture,
                    ExternalTextureDescriptor::new(
                        ExternalSampling::Nearest,
                        ExternalAlpha::Straight,
                        ExternalColorEncoding::EncodedSrgb,
                    ),
                )
                .expect("supported test texture");
        }
    }

    /// Renders every later frame through the retained target, as on a
    /// surface without `COPY_SRC`.
    pub(crate) fn require_intermediate(&mut self) {
        self.intermediate_required = true;
    }

    /// Reclaims the painter's caches at `level`, between frames, as the
    /// windowed renderer does under memory pressure.
    pub(crate) fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.painter.reclaim(level);
    }

    /// Makes every later glyph placement that needs room miss as a full
    /// glyph atlas does, until `full` is `false`.
    pub(crate) fn hold_glyph_atlas_full(&mut self, full: bool) {
        self.painter.hold_glyph_atlas_full(full);
    }

    /// Marks the painter's image atlas full, so the frame boundary resets it
    /// once an entry goes a frame unused.
    pub(crate) fn mark_image_atlas_full(&mut self) {
        self.painter.mark_image_atlas_full();
    }

    /// The capture's glyph atlas misses and evictions since its painter was
    /// made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn glyph_churn(&self) -> crate::resources::glyph_atlas::GlyphChurn {
        self.painter.glyph_churn()
    }

    /// How many faces the capture's glyph rasterizer has registered.
    pub(crate) fn glyph_face_count(&mut self) -> usize {
        self.painter.glyph_face_count()
    }

    /// Keeps the IR each later frame records, for [`Self::last_ir`].
    pub(crate) fn keep_recorded_ir(&mut self) {
        self.keep_ir = true;
    }

    /// The IR the last frame recorded before its replay, as bytes; `None`
    /// before a frame recorded with [`Self::keep_recorded_ir`] on.
    pub(crate) fn last_ir(&self) -> Option<&[u8]> {
        self.last_ir.as_deref()
    }

    /// The plan the last frame ran.
    pub(crate) fn last_plan(&self) -> Option<FramePlan> {
        self.last_plan
    }

    /// Whether the retained target holds a valid committed frame.
    #[cfg(feature = "testing")]
    pub(crate) fn is_retained_valid(&self) -> bool {
        self.frame.is_retained_valid()
    }

    /// Applies a late browser WebGPU error-scope fault to this capture's frame
    /// protocol, as `WindowSlot::reset_after_late_fault` does (ADR-0460 §1, §3).
    #[cfg(feature = "testing")]
    pub(crate) fn reset_after_late_fault(&mut self) {
        self.frame
            .reset_after_late_fault(Some(self.painter.memory_mut()));
    }

    /// How many recordings the painter's cache keeps, and the entries its
    /// evictions looked at since the last call.
    pub(crate) fn recording_cache_work(&mut self) -> (usize, u64) {
        self.painter.recording_cache_work()
    }

    /// Bounds the painter's cache and transient memory at `budget` bytes.
    pub(crate) fn set_memory_budget(&mut self, budget: u64) {
        self.painter.memory_mut().set_explicit_budget(Some(budget));
    }

    /// The capture's painter, for a test that reads or changes its caches
    /// between frames.
    pub(crate) fn painter_mut(&mut self) -> &mut FramePainter {
        &mut self.painter
    }

    /// Renders `scene` as a window slot renders a lent scene: a frame no
    /// damage producer accounted for, which no report carries.
    ///
    /// # Errors
    /// The frame's failure.
    pub(crate) fn render_unmanaged(&mut self, scene: &Scene) -> Result<PresentOutcome, Error> {
        self.frame.begin_unmanaged();
        let result = self.render_with_fonts(scene, FontSource::Ordinary, false);
        self.frame.end_unmanaged();
        self.report_frame(SlotFrame::Lent, &result);
        result
    }

    /// The headless twin of `WindowSlot::render_immediate`: a plugin's scene, with
    /// the fonts it carries, rendered outside the damage protocol.
    pub(crate) fn render_immediate(
        &mut self,
        scene: &Scene,
        reset_fonts: bool,
    ) -> Result<PresentOutcome, Error> {
        self.frame.begin_unmanaged();
        let result = self.render_with_fonts(scene, FontSource::Plugin, reset_fonts);
        self.frame.end_unmanaged();
        self.report_frame(SlotFrame::Lent, &result);
        result
    }

    /// Exercises the same source admission before managed damage planning.
    pub(crate) fn render_plugin_frame(
        &mut self,
        scene: &Scene,
        reset_fonts: bool,
    ) -> Result<PresentOutcome, Error> {
        let rendered = self.render_with_fonts(scene, FontSource::Plugin, reset_fonts);
        self.report_frame(SlotFrame::Managed, &rendered);
        rendered
    }

    /// Opens a frame and renders `scene` with the fonts of `source`
    /// (`reset_fonts` drops the ones an earlier plugin scene registered).
    fn render_with_fonts(
        &mut self,
        scene: &Scene,
        source: FontSource,
        reset_fonts: bool,
    ) -> Result<PresentOutcome, Error> {
        self.frame.begin_frame();
        self.frame.apply_external_texture_damage(
            self.painter.external_texture_registry_mut(),
            None,
            self.size,
        );
        self.frame
            .select_font_source(&mut self.painter, source, reset_fonts);
        self.render_frame_inner(scene)
    }

    /// The report of the frame just run, decided as `GpuContext::draw_slot`
    /// decides a slot's (`SlotReport::of`); a frame that failed, a
    /// withheld report included, shows zero.
    fn report_frame(&mut self, drawn: SlotFrame, rendered: &Result<PresentOutcome, Error>) {
        let counters = self.frame.counters();
        self.report = rendered
            .as_ref()
            .ok()
            .and_then(|&outcome| {
                let decided = SlotReport::of(drawn, outcome, counters.as_ref());
                self.reports.deliver(&mut self.painter, &decided)
            })
            .unwrap_or_default();
    }

    /// Makes the next frame present twice, as a window slot presents a frame
    /// again after a suboptimal present: the surface is reconfigured and the
    /// second pass of the same frame meets `second`.
    pub(crate) fn present_again_next_frame(&mut self, second: SecondPass) {
        self.present_again = Some(second);
    }
}

/// The frame entry points a readback test drives, as the windowed renderer's.
impl RetainedCapture {
    /// Render `scene` with the damage the capture holds.
    pub(crate) fn render_scene(&mut self, scene: &Scene) -> Result<PresentOutcome, Error> {
        let rendered = self.render_with_fonts(scene, FontSource::Ordinary, false);
        self.report_frame(SlotFrame::Managed, &rendered);
        rendered
    }

    pub(crate) fn resize(&mut self, _width: u32, _height: u32) {
        // The capture's size is fixed at construction; a resize is modelled
        // by what the windowed renderer does to its frame state.
        self.frame.surface_changed();
    }

    pub(crate) fn mark_dirty(&mut self, rect: Rect<f64>) {
        self.frame.mark_dirty(rect, self.size);
    }

    /// As [`FramePainter::edge_policy_mut`].
    #[cfg(feature = "testing")]
    pub(crate) fn edge_policy_mut(&mut self) -> &mut crate::replay::edge_rects::EdgePolicy {
        self.painter.edge_policy_mut()
    }

    /// As [`FramePainter::memory_mut`].
    #[cfg(feature = "testing")]
    pub(crate) fn memory_mut(&mut self) -> &mut crate::resources::memory::MemoryLedger {
        self.painter.memory_mut()
    }

    /// As [`FrameProtocol::pin_region_shape`](FrameProtocol::pin_region_shape).
    pub(crate) fn pin_region_shape(&mut self, shape: Option<RegionShape>) {
        self.frame.pin_region_shape(shape);
    }

    /// Owes `damage`, as a window slot applies a publication's damage:
    /// a region rect by rect.
    pub(crate) fn apply_damage(&mut self, damage: DamageRegion) {
        self.frame.apply_damage(damage);
    }

    /// The last frame's report: what its passes' walk, recording and
    /// encoding did, with the painter's work since the previous report; zero
    /// for a skipped, failed or not-shown frame and after a lent scene, which
    /// leave the painter's work to the next report.
    pub(crate) fn counters(&self) -> RasterCounters {
        self.report
    }

    pub(crate) fn mark_full_repaint(&mut self) {
        self.frame.mark_full_repaint();
    }

    /// The next frame's error window records `fault` as it opens, as the
    /// device's handler records an error of the frame's work.
    pub(crate) fn fault_next_frame(&self, fault: GpuFault) {
        self.domain.frame_errors().arm(fault);
    }

    /// The fault of a frame that unwound, as its owner takes it.
    pub(crate) fn take_unwound_fault(&self) -> Option<GpuFault> {
        self.domain.frame_errors().take_unwound()
    }

    /// Whether the frame protocol holds a retained target.
    pub(crate) fn holds_retained_target(&self) -> bool {
        self.frame.retained_texture().is_some()
    }

    /// Why the next frame repaints in full, when it does.
    pub(crate) fn owed_full(&self) -> Option<FullReason> {
        self.frame.owed_full()
    }

    /// The calls the capture's painter made into a lyon tessellator since it
    /// was made.
    pub(crate) const fn tessellator_calls(&self) -> u64 {
        self.painter.batcher.tessellator.lyon_calls()
    }
}

impl RetainedCapture {
    fn render_frame_inner(&mut self, scene: &Scene) -> Result<PresentOutcome, Error> {
        // A window's swapchain bounds how many of its frames are in flight. A capture has none,
        // and on a slow device a loop of frames would fill the submission budget, or hold every
        // image evicted since the last wait, and be refused for room that is only late.
        drain(&self.domain)?;
        // The capture is driven frame by frame: each frame is a draw.
        self.frame.settle_memory(self.painter.memory_mut());
        self.painter.begin_draw();
        let plan = self.frame.plan_scene(
            &mut self.painter,
            &mut self.lineage,
            scene,
            self.size,
            self.intermediate_required,
        );
        self.last_plan = Some(plan);
        if plan == FramePlan::Skip {
            // A frame with no damage still ages the entries, as a window's.
            self.painter.end_frame_memory();
            return Ok(PresentOutcome::NoDamage);
        }
        let mut steps = CaptureFrame {
            painter: &mut self.painter,
            offscreen: &mut self.offscreen,
            scene,
            fail: &mut self.fail_after_begin,
            panic: &mut self.panic_after_record,
            fail_recorded: &mut self.fail_after_record,
            refused_call: self.refused_call.take(),
            ir: self.keep_ir.then_some(&mut self.last_ir),
        };
        self.epoch = self.epoch.next();
        let epoch = self.epoch;
        let ran = self.frame.run(
            plan,
            &self.domain,
            FrameTarget {
                output: Some(FrameOutput {
                    view: &self.surface_view,
                    texture: &self.surface,
                }),
                size: self.size,
                format: CAPTURE_FORMAT,
            },
            &mut steps,
            FrameMeasure {
                timestamps: self.timestamps.as_deref_mut().map(|ring| (ring, epoch)),
                error_scopes: None,
                clock: &mut PhaseClock::default(),
            },
        );
        if let Some(ring) = self.timestamps.as_mut() {
            ring.collect();
        }
        let (_, owed) = ran?;
        owed.paid();
        // As a window slot after a suboptimal present: the reconfigure owes
        // a full repaint, and the same scene is presented again as a second
        // pass of this frame, which a surface that hands out no texture ends
        // not shown.
        match self.present_again.take() {
            Some(SecondPass::Drawn) => {
                self.frame.surface_changed();
                self.render_frame_inner(scene)
            }
            Some(SecondPass::NotShown) => {
                self.frame.surface_changed();
                Ok(PresentOutcome::NotShown)
            }
            None => Ok(PresentOutcome::Presented),
        }
    }
}

/// The capture's side of `FrameProtocol::run`.
struct CaptureFrame<'a> {
    painter: &'a mut FramePainter,
    offscreen: &'a mut SurfaceBlitter,
    scene: &'a Scene,
    fail: &'a mut bool,
    panic: &'a mut bool,
    fail_recorded: &'a mut bool,
    refused_call: Option<RefusedCall>,
    /// The IR the frame recorded, read before it is replayed.
    ir: Option<&'a mut Option<Vec<u8>>>,
}

impl FrameSteps for CaptureFrame<'_> {
    fn content(
        &mut self,
        _view: &wgpu::TextureView,
        texture: &wgpu::Texture,
        _retained: bool,
        partial: Option<&Region>,
        reads: CachePolicy,
        encoder: &mut FrameEncoder,
    ) -> Result<RasterCounters> {
        if std::mem::take(self.fail) {
            return Err(Error::Timeout);
        }
        // The capture's texture keeps alpha, so a transparent background
        // reads as alpha 0 (ADR-0469 §2).
        let clear = ClearColor::offscreen(self.scene.background());
        (self.painter).show_native_views_of(self.scene, clear, |_| true);
        let recorded = record_frame_content(self.painter, self.scene, partial, reads, clear)?;
        if let Some(ir) = self.ir.as_deref_mut() {
            *ir = Some(self.painter.recorded_ir());
        }
        assert!(
            !std::mem::take(self.panic),
            "injected panic after the frame was recorded"
        );
        if std::mem::take(self.fail_recorded) {
            return Err(Error::Timeout);
        }
        let initial_load = if partial.is_none() {
            wgpu::LoadOp::Clear(clear.wgpu())
        } else {
            wgpu::LoadOp::Load
        };
        self.painter
            .render_to_texture_with_load(texture, initial_load, encoder)?;
        let copy_out_of_bounds = |encoder: &mut FrameEncoder| {
            let size = texture.size();
            encoder.copy_texture_to_texture(
                texture.as_image_copy(),
                wgpu::TexelCopyTextureInfo {
                    origin: wgpu::Origin3d {
                        x: size.width,
                        y: 0,
                        z: 0,
                    },
                    ..texture.as_image_copy()
                },
                size,
            );
        };
        match self.refused_call {
            Some(RefusedCall::CopyOutOfBounds) => copy_out_of_bounds(encoder),
            Some(RefusedCall::CopyEncodedOnAnotherThread) => {
                let device = self.painter.domain().device();
                let commands = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let mut worker = FrameEncoder::new(device, Some("worker"));
                            copy_out_of_bounds(&mut worker);
                            worker.finish()
                        })
                        .join()
                        .expect("the worker encodes")
                });
                let at = encoder.split();
                let _after = encoder.insert(at, commands, GpuWork::default());
            }
            Some(RefusedCall::TextureOnAnotherThread) => {
                let device = self.painter.domain().device();
                std::thread::scope(|scope| {
                    let _refused = scope.spawn(|| {
                        device.create_texture(&wgpu::TextureDescriptor {
                            label: Some("refused on another thread"),
                            size: wgpu::Extent3d {
                                width: 0,
                                height: 0,
                                depth_or_array_layers: 1,
                            },
                            mip_level_count: 1,
                            sample_count: 1,
                            dimension: wgpu::TextureDimension::D2,
                            format: CAPTURE_FORMAT,
                            usage: wgpu::TextureUsages::TEXTURE_BINDING,
                            view_formats: &[],
                            texture_binding_view_dimension: None,
                        })
                    });
                });
            }
            None => {}
        }
        Ok(recorded)
    }

    fn blit(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        encoder: &mut FrameEncoder,
    ) -> Result<Arc<PreparedPermit>> {
        self.offscreen.encode_presentation(
            retained,
            surface,
            view,
            (
                OutputEncoding::Identity,
                ClearColor::offscreen(self.scene.background()),
            ),
            encoder,
        )
    }

    fn submit(&mut self, encoder: FrameEncoder, permits: SubmissionPermits) -> Result<()> {
        self.painter
            .submit_frame_encoder(encoder, permits)
            .map(|_| ())
    }

    fn committed(&mut self) {
        self.painter.commit_frame();
    }

    fn unwound(&mut self) {
        self.painter.drop_recordings();
    }

    fn finish(&mut self) {
        self.painter.finish_frame();
    }

    fn ledger(&mut self) -> &mut MemoryLedger {
        self.painter.memory_mut()
    }

    fn inspect_overlays(&mut self) -> Result<()> {
        inspect_scene_overlay_marks(self.painter, self.scene)
    }

    fn overlay(
        &mut self,
        overlays: DebugOverlays,
        recorded_tint_phase: u8,
        damage: OverlayDamage<'_>,
        (output, size): (FrameOutput<'_>, (u32, u32)),
        encoder: &mut FrameEncoder,
    ) -> OverlayEncoded {
        encode_frame_overlays(
            (self.painter, self.offscreen, OutputEncoding::Identity),
            (overlays, recorded_tint_phase),
            damage,
            (output.view, output.texture.format(), size),
            encoder,
        )
    }

    fn painter(&mut self) -> &mut FramePainter {
        self.painter
    }
}
