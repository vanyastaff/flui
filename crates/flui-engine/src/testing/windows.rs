//! Windows no display shows: a target that records what a renderer tells it, and a real window
//! slot whose acquisitions a test scripts.

use std::sync::Arc;

use flui_foundation::{GpuPassTime, sync::CrossThreadMutex};
use flui_layer::{DamageRegion, Scene};

use super::{
    AcquireScript, FakeDisplay, ScriptedAcquire, fake_display_handle, noop_surface_factory,
};
use crate::{
    error::{Error, Result},
    executor::{PresentOutcome, RasterBackend, SlotId},
};

/// A window on [`FakeDisplay`], named by an Xlib window id: a target a
/// [`noop_surface_factory`] makes a surface for, which no real adapter presents
/// to. It records what a renderer tells it: how often it was asked to be kept
/// past its close
/// ([`SurfaceTarget::keep_past_close`](flui_platform::SurfaceTarget::keep_past_close)),
/// each swap chain the surface had
/// ([`SurfaceTarget::swap_chain_notify`](flui_platform::SurfaceTarget::swap_chain_notify)),
/// the frame each pass named when it told the window a present follows
/// ([`SurfaceTarget::pre_present_notify`](flui_platform::SurfaceTarget::pre_present_notify)),
/// when each was about to be seen
/// ([`SurfaceTarget::before_shown`](flui_platform::SurfaceTarget::before_shown)),
/// each frame it was told is on its way to one
/// ([`SurfaceTarget::frame_sent_notify`](flui_platform::SurfaceTarget::frame_sent_notify)),
/// each it was told ended without it, or that none is on its way
/// ([`SurfaceTarget::frames_settled_notify`](flui_platform::SurfaceTarget::frames_settled_notify)),
/// and how long the GPU took for each it was told of
/// ([`SurfaceTarget::frame_gpu_time_notify`](flui_platform::SurfaceTarget::frame_gpu_time_notify)).
#[derive(Debug)]
pub struct FakeWindow {
    id: std::ffi::c_ulong,
    kept_past_close: std::sync::atomic::AtomicUsize,
    frames_sent: CrossThreadMutex<Vec<flui_foundation::FrameStamp>>,
    frames_settled: CrossThreadMutex<Vec<flui_platform::SettledFrames>>,
    gpu_times: CrossThreadMutex<Vec<flui_foundation::GpuFrameTime>>,
    announced: CrossThreadMutex<Vec<AnnouncedPresent>>,
    about_to_show: CrossThreadMutex<Vec<usize>>,
    /// Where the frames are drawn, and whether the last one was as it was about to be shown.
    gpu: CrossThreadMutex<Option<wgpu::Queue>>,
    shown_drawn: std::sync::atomic::AtomicBool,
    swap_chains: CrossThreadMutex<Vec<AnnouncedSwapChain>>,
    pacing: flui_platform::FramePacing,
    /// Whether a tick a renderer draws alone has room.
    ticks: std::sync::atomic::AtomicBool,
    ticks_settled: std::sync::atomic::AtomicUsize,
    native_view_layer: CrossThreadMutex<Option<flui_platform::native_view::NativeViewLayer>>,
    told_of_native_views: CrossThreadMutex<Vec<ToldOfNativeViews>>,
}

/// What a renderer told a [`FakeWindow`] of its native views.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum ToldOfNativeViews {
    /// Where they stand in the frame about to be drawn
    /// ([`SurfaceTarget::native_views_of_frame`](flui_platform::SurfaceTarget::native_views_of_frame)).
    OfFrame {
        /// The views the frame shows.
        placed: Vec<flui_platform::native_view::NativeViewPlacement>,
        /// Whether its surface can show any.
        surface_shows_them: bool,
        /// How many presents were announced before.
        presents_before: usize,
    },
    /// Whether that frame was presented
    /// ([`SurfaceTarget::native_views_settled`](flui_platform::SurfaceTarget::native_views_settled)).
    Settled {
        /// Whether it was.
        presented: bool,
        /// How many times a frame was about to be seen before.
        shown_before: usize,
    },
}

/// A present a renderer announced to a [`FakeWindow`].
#[derive(Debug, Clone, Copy)]
struct AnnouncedPresent {
    frame: Option<flui_foundation::FrameStamp>,
    statistics: flui_platform::SwapChainStatistics,
}

/// A change of its swap chain a renderer announced to a [`FakeWindow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnouncedSwapChain {
    /// How many presents were announced before it, of the chains before it.
    pub presents_before: usize,
    /// How many presents the new one holds between the application and the
    /// screen; `None` where the surface has none any more.
    pub latency: Option<flui_foundation::FrameLatency>,
    /// The mode its presents are made in; `None` where the surface has none any
    /// more.
    pub mode: Option<flui_foundation::PresentedMode>,
}

impl FakeWindow {
    /// A window with Xlib id `id`, whose display paces its surface.
    #[must_use]
    pub fn new(id: std::ffi::c_ulong) -> Self {
        Self {
            id,
            kept_past_close: std::sync::atomic::AtomicUsize::new(0),
            frames_sent: CrossThreadMutex::default(),
            frames_settled: CrossThreadMutex::default(),
            gpu_times: CrossThreadMutex::default(),
            announced: CrossThreadMutex::new(Vec::new()),
            about_to_show: CrossThreadMutex::default(),
            gpu: CrossThreadMutex::default(),
            shown_drawn: std::sync::atomic::AtomicBool::new(false),
            swap_chains: CrossThreadMutex::new(Vec::new()),
            pacing: flui_platform::FramePacing::Display,
            ticks: std::sync::atomic::AtomicBool::new(true),
            ticks_settled: std::sync::atomic::AtomicUsize::new(0),
            native_view_layer: CrossThreadMutex::default(),
            told_of_native_views: CrossThreadMutex::default(),
        }
    }

    /// The window holds native views on `layer` from now on; none with `None`, as until told.
    pub fn hold_native_views(&self, layer: Option<flui_platform::native_view::NativeViewLayer>) {
        *self.native_view_layer.lock() = layer;
    }

    /// What a renderer told the window of its native views since the last call, in order.
    #[must_use]
    pub fn take_told_of_native_views(&self) -> Vec<ToldOfNativeViews> {
        std::mem::take(&mut *self.told_of_native_views.lock())
    }

    /// Answer a renderer from now on that a tick it draws alone has `room`, or
    /// none; it has some until told.
    pub fn answer_ticks(&self, room: bool) {
        self.ticks.store(room, std::sync::atomic::Ordering::SeqCst);
    }

    /// How many ticks the window was told ended without a present.
    #[must_use]
    pub fn ticks_settled(&self) -> usize {
        self.ticks_settled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A window with Xlib id `id` whose compositor paces its surface, as a
    /// Wayland window's does.
    #[must_use]
    pub fn compositor_paced(id: std::ffi::c_ulong) -> Self {
        Self {
            pacing: flui_platform::FramePacing::Compositor,
            ..Self::new(id)
        }
    }

    /// The frames the window was told are on their way to a present another
    /// thread makes, in order.
    #[must_use]
    pub fn frames_sent(&self) -> Vec<flui_foundation::FrameStamp> {
        self.frames_sent.lock().clone()
    }

    /// What the window was told of frames that ended without a present, in order.
    #[must_use]
    pub fn frames_settled(&self) -> Vec<flui_platform::SettledFrames> {
        self.frames_settled.lock().clone()
    }

    /// How long the GPU took for each frame the window was told of, in order.
    #[must_use]
    pub fn gpu_times(&self) -> Vec<flui_foundation::GpuFrameTime> {
        self.gpu_times.lock().clone()
    }

    /// How many times the host asked to keep this window past its close.
    #[must_use]
    pub fn kept_past_close(&self) -> usize {
        self.kept_past_close
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The presents a renderer announced to this window, in order: the frame
    /// each named (`None` for a scene lent outside the frames), one for each
    /// pass that reached its present.
    #[must_use]
    pub fn announced_presents(&self) -> Vec<Option<flui_foundation::FrameStamp>> {
        self.announced
            .lock()
            .iter()
            .map(|present| present.frame)
            .collect()
    }

    /// Each time a renderer told this window that a frame is about to be seen: how
    /// many presents were announced before.
    #[must_use]
    pub fn about_to_show(&self) -> Vec<usize> {
        self.about_to_show.lock().clone()
    }

    /// The frames of this window are drawn on `queue`, for [`Self::was_shown_drawn`].
    #[cfg(test)]
    pub(crate) fn draws_on(&self, queue: &wgpu::Queue) {
        *self.gpu.lock() = Some(queue.clone());
    }

    /// Whether the GPU was done with the last frame once the window had it finished, right
    /// before it was seen.
    #[cfg(test)]
    pub(crate) fn was_shown_drawn(&self) -> bool {
        self.shown_drawn.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// The changes of its swap chain a renderer announced to this window, in order.
    #[must_use]
    pub fn announced_swap_chains(&self) -> Vec<AnnouncedSwapChain> {
        self.swap_chains.lock().clone()
    }

    /// What the renderer said of its swap chain with each of those presents,
    /// in the same order.
    #[must_use]
    pub fn announced_statistics(&self) -> Vec<flui_platform::SwapChainStatistics> {
        self.announced
            .lock()
            .iter()
            .map(|present| present.statistics)
            .collect()
    }
}

impl raw_window_handle::HasWindowHandle for FakeWindow {
    fn window_handle(
        &self,
    ) -> Result<raw_window_handle::WindowHandle<'_>, raw_window_handle::HandleError> {
        let raw = raw_window_handle::RawWindowHandle::Xlib(
            raw_window_handle::XlibWindowHandle::new(self.id),
        );
        // SAFETY: an Xlib window handle is an integer id, not a pointer, so
        // `borrow_raw` has no pointee whose validity it must be promised.
        #[expect(unsafe_code, reason = "test double: a window handle without a pointer")]
        let handle = unsafe { raw_window_handle::WindowHandle::borrow_raw(raw) };
        Ok(handle)
    }
}

impl raw_window_handle::HasDisplayHandle for FakeWindow {
    fn display_handle(
        &self,
    ) -> Result<raw_window_handle::DisplayHandle<'_>, raw_window_handle::HandleError> {
        Ok(fake_display_handle())
    }
}

impl flui_platform::SurfaceTarget for FakeWindow {
    fn pre_present_notify(
        &self,
        frame: Option<flui_foundation::FrameStamp>,
        statistics: flui_platform::SwapChainStatistics,
    ) {
        self.announced
            .lock()
            .push(AnnouncedPresent { frame, statistics });
    }

    fn before_shown(&self, finish: &dyn Fn()) {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

        // Only a test that asks has the frame finished first: a host whose window is not being
        // resized leaves it to the GPU.
        let queue = self.gpu.lock().clone();
        if let Some(queue) = queue {
            let drawn = std::sync::Arc::new(AtomicBool::new(false));
            let done = std::sync::Arc::clone(&drawn);
            queue.on_submitted_work_done(move || done.store(true, SeqCst));
            finish();
            self.shown_drawn.store(drawn.load(SeqCst), SeqCst);
        }
        let presents = self.announced.lock().len();
        self.about_to_show.lock().push(presents);
    }

    fn swap_chain_notify(&self, chain: Option<flui_platform::NewSwapChain>) {
        let presents_before = self.announced.lock().len();
        self.swap_chains.lock().push(AnnouncedSwapChain {
            presents_before,
            latency: chain.as_ref().map(|chain| chain.latency),
            mode: chain.map(|chain| chain.mode),
        });
    }

    fn native_view_layer(&self) -> Option<flui_platform::native_view::NativeViewLayer> {
        *self.native_view_layer.lock()
    }

    fn native_views_of_frame(&self, frame: flui_platform::native_view::NativeViewsOfFrame<'_>) {
        let presents_before = self.announced.lock().len();
        self.told_of_native_views
            .lock()
            .push(ToldOfNativeViews::OfFrame {
                placed: frame.placed.to_vec(),
                surface_shows_them: frame.surface_shows_them,
                presents_before,
            });
    }

    fn native_views_settled(&self, presented: bool) {
        let shown_before = self.about_to_show.lock().len();
        self.told_of_native_views
            .lock()
            .push(ToldOfNativeViews::Settled {
                presented,
                shown_before,
            });
    }

    fn frame_pacing(&self) -> flui_platform::FramePacing {
        self.pacing
    }

    fn keep_past_close(&self) {
        self.kept_past_close
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    fn frame_sent_notify(&self, frame: flui_foundation::FrameStamp) {
        self.frames_sent.lock().push(frame);
    }

    fn frames_settled_notify(&self, settled: flui_platform::SettledFrames) {
        self.frames_settled.lock().push(settled);
    }

    fn frame_gpu_time_notify(&self, time: flui_foundation::GpuFrameTime) {
        self.gpu_times.lock().push(time);
    }

    fn tick_has_room(&self, _interval: std::time::Duration) -> bool {
        self.ticks.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn tick_settled_notify(&self) {
        self.ticks_settled
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A real `WindowSlot` attached to a
/// [`HeadlessRenderer`](crate::HeadlessRenderer)'s GPU context with scripted
/// swapchain acquisition, so integration and golden tests exercise the exact
/// window-slot frame protocol, damage planning, post-timestamp debug overlays
/// and `present_with_damage` rects without an OS window.
pub struct ScriptedWindowSlot<'a> {
    renderer: &'a crate::HeadlessRenderer,
    slot: SlotId,
    size: (u32, u32),
    next_epoch: u64,
}

/// What a pass with tessellated edges draws at four samples (ADR-0482), for
/// [`ScriptedWindowSlot::pin_edges`].
#[expect(
    clippy::exhaustive_enums,
    reason = "the shapes a bench compares, matched whole by it"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinnedEdges {
    /// The rects that hold its edges or its whole target, whichever the
    /// engine predicts cheaper.
    Cheaper,
    /// Its whole target.
    Whole,
    /// The rects that hold its edges.
    Rects,
}

impl std::fmt::Debug for ScriptedWindowSlot<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScriptedWindowSlot")
            .field("slot", &self.slot)
            .field("size", &self.size)
            .field("next_epoch", &self.next_epoch)
            .finish_non_exhaustive()
    }
}

impl<'a> ScriptedWindowSlot<'a> {
    /// An 8-bit `Rgba8Unorm` sRGB window slot at `size` device pixels.
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid or `renderer` is busy.
    pub fn srgb8(renderer: &'a crate::HeadlessRenderer, size: (u32, u32)) -> Result<Self> {
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let offer = Arc::new(crate::surface::configuration::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Srgb8,
                display: None,
            },
            offer,
        )
    }

    /// A hardware-sRGB (`Bgra8UnormSrgb`) window slot whose presented format
    /// differs from the painter's `Rgba8Unorm` working format and uses linear
    /// presentation output encoding.
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid or `renderer` is busy.
    pub fn non_working_srgb(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
    ) -> Result<Self> {
        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let offer = Arc::new(crate::surface::configuration::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Srgb8,
                display: None,
            },
            offer,
        )
    }

    /// An HDR `Rgba16Float` (`ExtendedSrgbLinear`) window slot with `headroom`
    /// over SDR white (`headroom > 1.0`).
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid, `headroom` is not valid HDR
    /// headroom, or `renderer` is busy.
    pub fn hdr_rgba16f(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        headroom: f32,
    ) -> Result<Self> {
        let sdr = wgpu::TextureFormat::Rgba8Unorm;
        let hdr_fmt = wgpu::TextureFormat::Rgba16Float;
        let offer = Arc::new(crate::surface::configuration::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![hdr_fmt, sdr],
                format_capabilities: vec![
                    wgpu::SurfaceFormatCapabilities {
                        format: hdr_fmt,
                        color_spaces: wgpu::SurfaceColorSpaces::EXTENDED_SRGB_LINEAR,
                    },
                    wgpu::SurfaceFormatCapabilities {
                        format: sdr,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    },
                ],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        let head =
            flui_platform::Headroom::try_new(headroom).map_err(|_| Error::InvalidRenderTarget {
                reason: "scripted HDR headroom must be finite and above 1.0",
            })?;
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Hdr,
                display: Some(flui_platform::DisplayColor::High(
                    flui_platform::ColorGamut::Srgb,
                    Ok(head),
                )),
            },
            offer,
        )
    }

    /// An HDR10 `Rgb10a2Unorm` (`Bt2100Pq`) window slot with `headroom` over
    /// SDR white (`headroom > 1.0`).
    ///
    /// # Errors
    /// Returns [`Error`] if `size` is invalid, `headroom` is not valid HDR
    /// headroom, or `renderer` is busy.
    pub fn hdr_pq10(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        headroom: f32,
    ) -> Result<Self> {
        let sdr = wgpu::TextureFormat::Rgba8Unorm;
        let pq_fmt = wgpu::TextureFormat::Rgb10a2Unorm;
        let offer = Arc::new(crate::surface::configuration::SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![pq_fmt, sdr],
                format_capabilities: vec![
                    wgpu::SurfaceFormatCapabilities {
                        format: pq_fmt,
                        color_spaces: wgpu::SurfaceColorSpaces::BT2100_PQ,
                    },
                    wgpu::SurfaceFormatCapabilities {
                        format: sdr,
                        color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                    },
                ],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: vec![wgpu::CompositeAlphaMode::Opaque],
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        });
        let head =
            flui_platform::Headroom::try_new(headroom).map_err(|_| Error::InvalidRenderTarget {
                reason: "scripted HDR headroom must be finite and above 1.0",
            })?;
        Self::attach_with_offer(
            renderer,
            size,
            crate::surface::color::ColorRequest {
                requested: crate::SurfaceColor::Hdr,
                display: Some(flui_platform::DisplayColor::High(
                    flui_platform::ColorGamut::DisplayP3,
                    Ok(head),
                )),
            },
            offer,
        )
    }

    fn attach_with_offer(
        renderer: &'a crate::HeadlessRenderer,
        size: (u32, u32),
        request: crate::surface::color::ColorRequest,
        offer: Arc<crate::surface::configuration::SurfaceOffer>,
    ) -> Result<Self> {
        let factory = noop_surface_factory(Arc::new(FakeDisplay));
        let surface = factory.create(Arc::new(FakeWindow::new(1)))?;
        let slot = renderer.with_testing_context(|context, mint| {
            let max = context.max_texture_dimension();
            if size.0 == 0 || size.1 == 0 || size.0 > max || size.1 > max {
                return Err(Error::InvalidTargetSize {
                    width: size.0,
                    height: size.1,
                });
            }
            let slot = mint.mint()?;
            let window = crate::surface::slot::WindowSlot::scripted_with_offer(
                surface,
                size,
                request,
                offer,
                ScriptedAcquire::Success,
            )?;
            context.insert_scripted_window(slot, window)?;
            Ok(slot)
        })?;
        Ok(Self {
            renderer,
            slot,
            size,
            next_epoch: 1,
        })
    }

    /// Configures `overlays` on this window slot through [`RasterBackend::set_debug_overlays`].
    ///
    /// # Errors
    /// Returns [`Error`] if `renderer` is busy or the slot is detached.
    pub fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) -> Result<()> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| context.set_debug_overlays(slot, overlays))
    }

    /// Replaces the scripted swapchain acquisition answers.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn set_acquire_script(&mut self, script: impl Into<AcquireScript>) {
        let slot = self.slot;
        let script = script.into();
        self.renderer
            .with_testing_context(|context, _| {
                if let Some(window) = context.scripted_window_mut(slot) {
                    window.set_acquire_script(script);
                }
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Redraws every damage region one pass per rect while `pinned`, whatever
    /// the planner predicts, and as the planner chooses otherwise.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn pin_region_to_rects(&mut self, pinned: bool) {
        let slot = self.slot;
        let shape = pinned.then_some(crate::frame::region_cost::RegionShape::Rects);
        self.renderer
            .with_testing_context(|context, _| {
                if let Some(window) = context.scripted_window_mut(slot) {
                    window.pin_region_shape(shape);
                }
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Draws every pass with tessellated edges in `shape` from now on. The
    /// first frame makes the painter this pins, so a call before it is lost.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn pin_edges(&mut self, shape: PinnedEdges) {
        use crate::replay::edge_rects::EdgeShape;
        let shape = match shape {
            PinnedEdges::Cheaper => EdgeShape::Cheaper,
            PinnedEdges::Whole => EdgeShape::Whole,
            PinnedEdges::Rects => EdgeShape::Rects,
        };
        self.renderer
            .with_testing_context(|context, _| {
                context.pin_edge_shape(shape);
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Arms a one-shot pipeline failure on the next debug-overlay draw.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    pub fn refuse_next_overlay_pipeline(&mut self) {
        self.renderer
            .with_testing_context(|context, _| {
                context.refuse_next_overlay_pipeline();
                Ok(())
            })
            .expect("scripted window slot is idle");
    }

    /// Whether an unchanged scene would render on the next frame (instead of
    /// skipping before acquisition).
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn needs_frame(&self) -> bool {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                Ok(context
                    .scripted_window_mut(slot)
                    .is_some_and(|window| window.needs_frame()))
            })
            .expect("scripted window slot is idle")
    }

    /// Renders one frame of `scene` with `damage` into this window slot.
    ///
    /// # Errors
    /// Forwards any frame or acquisition [`Error`].
    pub fn render(&mut self, scene: &Scene, damage: DamageRegion) -> Result<PresentOutcome> {
        let slot = self.slot;
        let epoch = flui_foundation::FrameEpoch::from_raw(self.next_epoch);
        self.next_epoch = self.next_epoch.saturating_add(1);
        let stamp = flui_foundation::FrameStamp::new(
            flui_foundation::PresentationAddress {
                ui_runtime_id: flui_foundation::UiRuntimeId::new(1),
                presentation_id: flui_foundation::PresentationId::new(1),
            },
            epoch,
            flui_foundation::SurfaceGeneration::ZERO.next(),
        );
        self.renderer.with_testing_context(|context, _| {
            let outcome =
                context.render(slot, stamp, scene, damage, flui_layer::TrackTime::REST)?;
            context.collect_slot_timestamps(slot);
            Ok(outcome)
        })
    }

    /// Drains the `present_with_damage` rect lists handed to each present since
    /// the last call (an empty inner `Vec` denotes full-surface damage).
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_presented_damage(&mut self) -> Vec<Vec<wgpu::Rect<u32>>> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                Ok(context
                    .scripted_window_mut(slot)
                    .map_or_else(Vec::new, |window| {
                        window
                            .take_presented_damage()
                            .into_iter()
                            .map(|damage| damage.rects().to_vec())
                            .collect()
                    }))
            })
            .expect("scripted window slot is idle")
    }

    /// Takes the [`RasterCounters`](crate::frame::protocol::RasterCounters) of
    /// the last frame rendered on this slot.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_last_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| Ok(context.take_last_counters(slot)))
            .expect("scripted window slot is idle")
    }

    /// Takes the oldest unread [`GpuFrameTime`](crate::executor::GpuFrameTime)
    /// recorded on this slot's timestamp ring.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_gpu_time(&mut self) -> Option<crate::executor::GpuFrameTime> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| {
                context.collect_slot_timestamps(slot);
                Ok(context.take_gpu_time(slot))
            })
            .expect("scripted window slot is idle")
    }

    /// Takes the pass scopes read back under the current arm on this slot.
    ///
    /// # Panics
    /// Panics if `renderer` is currently busy.
    #[must_use]
    pub fn take_pass_times(&mut self) -> Vec<GpuPassTime> {
        let slot = self.slot;
        self.renderer
            .with_testing_context(|context, _| Ok(context.take_pass_times(slot)))
            .expect("scripted window slot is idle")
            .map_or_else(Vec::new, |times| times.passes)
    }

    /// Reads back the 4-byte-per-pixel bytes of the last presented swapchain
    /// texture (RGBA8 on `Rgba8Unorm`, BGRA8 on `Bgra8UnormSrgb`).
    ///
    /// # Errors
    /// Returns [`Error`] if no frame has presented yet or readback fails.
    pub fn read_presented_bytes(&self) -> Result<Vec<u8>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let texture = context
                .scripted_window_mut(slot)
                .and_then(|window| window.last_presented().cloned())
                .ok_or(Error::InvalidRenderTarget {
                    reason: "no presented texture is available on the scripted window slot",
                })?;
            crate::device::readback::readback_rgba(&domain, &texture, width, height)
        })
    }

    /// Reads back the `Rgba16Float` pixels of the last presented swapchain
    /// texture as `[r, g, b, a]` `f32` values.
    ///
    /// # Errors
    /// Returns [`Error`] if no frame has presented yet or readback fails.
    pub fn read_presented_rgba16f(&self) -> Result<Vec<[f32; 4]>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let texture = context
                .scripted_window_mut(slot)
                .and_then(|window| window.last_presented().cloned())
                .ok_or(Error::InvalidRenderTarget {
                    reason: "no presented texture is available on the scripted window slot",
                })?;
            let raw =
                crate::device::readback::readback_texels(&domain, &texture, width, height, 8)?;
            Ok(decode_rgba16f_bytes(&raw))
        })
    }

    /// Reads back the 4-byte-per-pixel RGBA8 bytes of the slot's committed
    /// `RetainedTarget`, or `None` when no retained target is allocated.
    ///
    /// # Errors
    /// Returns [`Error`] if readback fails.
    pub fn read_retained_rgba(&self) -> Result<Option<Vec<u8>>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let Some(texture) = context
                .scripted_window_mut(slot)
                .and_then(|window| window.retained_texture().cloned())
            else {
                return Ok(None);
            };
            crate::device::readback::readback_rgba(&domain, &texture, width, height).map(Some)
        })
    }

    /// Reads back the `Rgba16Float` pixels of the slot's committed
    /// `RetainedTarget`, or `None` when no retained target is allocated.
    ///
    /// # Errors
    /// Returns [`Error`] if readback fails.
    pub fn read_retained_rgba16f(&self) -> Result<Option<Vec<[f32; 4]>>> {
        let slot = self.slot;
        let (width, height) = self.size;
        self.renderer.with_testing_context(|context, _| {
            let domain = Arc::clone(context.domain());
            let Some(texture) = context
                .scripted_window_mut(slot)
                .and_then(|window| window.retained_texture().cloned())
            else {
                return Ok(None);
            };
            let raw =
                crate::device::readback::readback_texels(&domain, &texture, width, height, 8)?;
            Ok(Some(decode_rgba16f_bytes(&raw)))
        })
    }
}

impl Drop for ScriptedWindowSlot<'_> {
    fn drop(&mut self) {
        let slot = self.slot;
        let _ = self.renderer.with_testing_context(|context, _| {
            let _ = context.detach(slot);
            Ok(())
        });
    }
}

fn decode_rgba16f_bytes(raw: &[u8]) -> Vec<[f32; 4]> {
    let mut out = Vec::with_capacity(raw.len() / 8);
    for px in raw.as_chunks::<8>().0 {
        out.push([
            flui_foundation::half_float::decode(u16::from_le_bytes([px[0], px[1]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[2], px[3]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[4], px[5]])),
            flui_foundation::half_float::decode(u16::from_le_bytes([px[6], px[7]])),
        ]);
    }
    out
}

/// The calls wgpu refused on a domain's device, as the text of each error,
/// read from the log of the record the domain's handler writes
/// (`device::frame_errors`): the handler stays the domain's, so a frame's
/// window still sees the errors its work raises. wgpu validates every call
/// over its no-op backend, which executes none, so a test of a frame on that
/// backend reads here whether the frame's passes, pipelines and bindings fit
/// the textures they were given.
#[cfg(test)]
#[derive(Debug, Clone)]
pub(crate) struct RefusedCalls(Arc<crate::device::frame_errors::FrameErrors>);

#[cfg(test)]
impl RefusedCalls {
    /// Keep what wgpu refuses on `domain`'s device from here on.
    pub(crate) fn of(domain: &crate::device::domain::DeviceDomain) -> Self {
        let errors = Arc::clone(domain.frame_errors());
        let _earlier = errors.take_log();
        Self(errors)
    }

    /// What was refused since the last call, in order.
    pub(crate) fn take(&self) -> Vec<String> {
        self.0.take_log()
    }
}

/// A surface whose acquisitions answer from a script, in order, and which
/// logs each call the acquire path makes on it: how the escalation of
/// [`acquire_surface_texture_with`](crate::surface::present::acquire_surface_texture_with)
/// is read without a GPU surface.
#[cfg(test)]
pub(crate) struct ScriptedSurface {
    outcomes: std::vec::IntoIter<crate::surface::present::SurfaceAcquireOutcome<u8>>,
    /// The calls made on the surface since a test last cleared them.
    pub(crate) calls: Vec<&'static str>,
}

#[cfg(test)]
impl ScriptedSurface {
    /// A surface whose acquisitions answer `outcomes`, in order.
    pub(crate) fn new(outcomes: Vec<crate::surface::present::SurfaceAcquireOutcome<u8>>) -> Self {
        Self {
            outcomes: outcomes.into_iter(),
            calls: Vec::new(),
        }
    }

    /// Whether every scripted answer was asked for.
    pub(crate) fn is_spent(&self) -> bool {
        self.outcomes.as_slice().is_empty()
    }
}

#[cfg(test)]
impl crate::surface::present::SurfaceAcquireBackend for ScriptedSurface {
    type Frame = u8;

    fn acquire(&mut self) -> crate::surface::present::SurfaceAcquireOutcome<Self::Frame> {
        self.calls.push("acquire");
        self.outcomes
            .next()
            .expect("BUG: the case scripts every acquisition it makes")
    }

    fn reconfigure(&mut self) {
        self.calls.push("reconfigure");
    }
}
