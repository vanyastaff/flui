//! A slot that presents to a window (ADR-0305 §2–§6): the window's surface,
//! its configuration and its frame protocol, rendered with the context's
//! shared painter and presentation blit.
//!
//! What is keyed by the presentation lives here: the surface and the target it
//! needs, the size the owner configured, the colour request and latency, the
//! configuration the surface holds with the suboptimal episode it is in, and
//! the damage and retained target of the frame protocol. Everything keyed by
//! content (pipelines, glyphs, images, the blit pipelines) is the context's.

use std::sync::Arc;

use flui_foundation::FrameStamp;
use flui_foundation::present::{PresentGrant, SwapMode};
use flui_layer::{DamageRegion, Scene};
use flui_platform::{DisplayColor, FramePacing, SurfaceTarget};

#[cfg(all(test, feature = "testing"))]
use crate::testing::{AcquireScript, ScriptedAcquire};
use crate::{
    blit::SurfaceBlitter,
    error::{Error, Result},
    executor::PresentOutcome,
    frame::present_damage::PresentDamage,
    frame::protocol::{FontSource, FrameProtocol},
    painter::FramePainter,
    surface::color::{ColorRequest, OutputEncoding, ResolvedSurfaceColor, SurfaceColor},
    surface::factory::PendingSurface,
    surface::lease::SurfaceLease,
    surface::pacing::{FrameLatency, SwapChoice},
    surface::present::{
        Acquired, SuboptimalEpisode, SurfaceAcquireBackend, SurfaceAcquireOutcome, SwapchainFrame,
        acquire_surface_texture_with,
    },
};

/// The context's parts a window slot works with.
pub(crate) struct SlotDevice<'a> {
    pub(crate) adapter: &'a wgpu::Adapter,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
}

/// The configuration a surface was given.
struct Configured {
    config: wgpu::SurfaceConfiguration,
    color: ResolvedSurfaceColor,
    supports_copy_src: bool,
    /// Whether the surface's suboptimal episode had its configure. It is
    /// this configuration's: one derived again from the surface's
    /// capabilities starts unanswered, and a released surface leaves none.
    suboptimal: SuboptimalEpisode,
    /// Who paces the surface and the present modes it offers, which the
    /// slot's mode is resolved against again when a mode is refused or the
    /// application asks for another.
    modes: ModeOffer,
}

/// What a configured surface offers a present mode from.
struct ModeOffer {
    pacing: FramePacing,
    offered: Vec<wgpu::PresentMode>,
}

impl Configured {
    /// The working format and size the painter renders a frame of this
    /// configuration in.
    fn target(&self) -> (wgpu::TextureFormat, (u32, u32)) {
        (
            self.color.working_format(),
            (self.config.width, self.config.height),
        )
    }

    /// Whether a frame renders into the retained target and reaches the
    /// surface through the presentation blit.
    fn needs_intermediate(&self) -> bool {
        !self.supports_copy_src || self.color.output() != OutputEncoding::Identity
    }
}

/// What a surface and its adapter report about what the surface can show.
pub(crate) struct SurfaceOffer {
    pub(crate) capabilities: wgpu::SurfaceCapabilities,
    /// The surface's own report of its display's range.
    pub(crate) hdr: wgpu::DisplayHdrInfo,
    /// Whether the adapter renders and blends the working format.
    pub(crate) working_renderable: bool,
}

/// The two formats a window slot's frame touches, which differ when the
/// working space is converted on the way out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SlotFormats {
    /// The format the painter draws in: the key of its pipeline set.
    pub(crate) working: wgpu::TextureFormat,
    /// The swapchain texture's format: the key of the presentation
    /// pipelines.
    pub(crate) presented: wgpu::TextureFormat,
}

/// One window's slot.
pub(crate) struct WindowSlot {
    lease: SurfaceLease<wgpu::Surface<'static>>,
    /// Told immediately before each present (ADR-0305 §5).
    target: Arc<dyn SurfaceTarget>,
    /// The size the owner configured, in device pixels; `None` until the
    /// first one arrives.
    size: Option<(u32, u32)>,
    /// The held surface's configuration; `None` while the slot has no size
    /// or no surface.
    configured: Option<Configured>,
    color: ColorRequest,
    latency: FrameLatency,
    /// The present mode the application asks for and the modes the slot's
    /// surfaces refused (ADR-0462 §1): the slot's, so a resize, a latency
    /// change, a release and a rebuilt device keep both.
    swap: SwapChoice,
    frame: FrameProtocol,
    shown: bool,
    /// Whether the window can draw a material, given at attach: its surface
    /// asks for premultiplied alpha (ADR-0469 §3).
    may_show_material: bool,
    /// Whether the held surface logged that it cannot show a transparent
    /// background; a surface attached after a release logs it again.
    background_downgrade_warned: bool,
    /// What each acquire answers instead of the surface, in a test of a
    /// surface no GPU presents to.
    #[cfg(all(test, feature = "testing"))]
    acquire_answers: Option<AcquireScript>,
    /// The damage each present was handed, in order, kept for a test.
    #[cfg(all(test, feature = "testing"))]
    presented_damage: Vec<PresentDamage>,
    /// What each frame drawn to the surface cleared to, in order, kept for a
    /// test.
    #[cfg(all(test, feature = "testing"))]
    presented_clears: Vec<crate::frame::clear::ClearColor>,
    /// What the surface offers instead of what the adapter reports, in a test
    /// of a configuration the no-op adapter cannot offer (an HDR pair).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) offered: Option<Arc<SurfaceOffer>>,
    /// Make the next resize's configure panic, in a test.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) panic_in_next_configure: bool,
}

impl WindowSlot {
    /// A slot over `surface`, which the adapter must present to; its
    /// surfaces carry premultiplied alpha where offered when
    /// `may_show_material` (ADR-0469 §3).
    ///
    /// # Errors
    /// [`Error::IncompatibleSurface`] when the adapter cannot present
    /// to `surface`.
    pub(crate) fn attach(
        gpu: &SlotDevice<'_>,
        surface: PendingSurface,
        (color, display): (SurfaceColor, Option<DisplayColor>),
        (latency, swap_mode): (FrameLatency, SwapMode),
        may_show_material: bool,
    ) -> Result<Self> {
        let PendingSurface { lease, target } = surface;
        presentable(gpu, &lease)?;
        Ok(Self {
            lease,
            target,
            size: None,
            configured: None,
            color: ColorRequest {
                requested: color,
                display,
            },
            latency,
            swap: SwapChoice::new(swap_mode),
            frame: FrameProtocol::new(),
            shown: true,
            may_show_material,
            background_downgrade_warned: false,
            #[cfg(all(test, feature = "testing"))]
            acquire_answers: None,
            #[cfg(all(test, feature = "testing"))]
            presented_damage: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            presented_clears: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            offered: None,
            #[cfg(all(test, feature = "testing"))]
            panic_in_next_configure: false,
        })
    }

    /// A slot over `surface`, configured at `size` in 8-bit sRGB as if the
    /// adapter offered it: wgpu's no-op adapter reports no capabilities, so a
    /// test reaches the acquire path of a surface no GPU presents to, and
    /// each acquire answers from `answers` (one [`ScriptedAcquire`] answers
    /// them all).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn configured_without_capabilities(
        surface: PendingSurface,
        size: (u32, u32),
        answers: impl Into<AcquireScript>,
    ) -> Self {
        let answers: AcquireScript = answers.into();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let caps = wgpu::SurfaceCapabilities {
            formats: vec![format],
            format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                format,
                color_spaces: wgpu::SurfaceColorSpaces::SRGB,
            }],
            ..Default::default()
        };
        let color = ResolvedSurfaceColor::resolve(
            SurfaceColor::Srgb8,
            &caps,
            None,
            &wgpu::DisplayHdrInfo::default(),
            false,
        )
        .expect("BUG: a surface offering BGRA8 in sRGB resolves to 8-bit sRGB");
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.0,
            height: size.1,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: FrameLatency::default().frames(),
            alpha_mode: wgpu::CompositeAlphaMode::Opaque,
            view_formats: Vec::new(),
            color_space: color.color_space(),
        };
        let PendingSurface { lease, target } = surface;
        Self {
            lease,
            target,
            size: Some(size),
            configured: Some(Configured {
                config,
                color,
                supports_copy_src: false,
                suboptimal: SuboptimalEpisode::default(),
                modes: ModeOffer {
                    pacing: FramePacing::Display,
                    offered: vec![wgpu::PresentMode::Fifo],
                },
            }),
            color: color.request(),
            latency: FrameLatency::default(),
            swap: SwapChoice::default(),
            frame: FrameProtocol::new(),
            shown: true,
            may_show_material: false,
            background_downgrade_warned: false,
            #[cfg(all(test, feature = "testing"))]
            acquire_answers: Some(answers),
            #[cfg(all(test, feature = "testing"))]
            presented_damage: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            presented_clears: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            offered: None,
            #[cfg(all(test, feature = "testing"))]
            panic_in_next_configure: false,
        }
    }

    /// The slot as if its surface also offered `COPY_SRC`: with the identity
    /// output of 8-bit sRGB, a frame painted in full draws straight into the
    /// surface's texture, and no intermediate target comes between them.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn offering_copy_src(mut self) -> Self {
        if let Some(configured) = self.configured.as_mut() {
            configured.supports_copy_src = true;
            configured.config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        self
    }

    /// Give the surface `size` device pixels, both sides positive and within
    /// the device's limit.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] for a size outside the device's
    /// limit, which leaves the slot as it was; a configuration error of the
    /// surface.
    pub(crate) fn resize(&mut self, gpu: &SlotDevice<'_>, size: (u32, u32)) -> Result<()> {
        let max = gpu.device.limits().max_texture_dimension_2d;
        let (width, height) = size;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(Error::InvalidTargetSize { width, height });
        }
        if self.size == Some(size) && self.configured.is_some() {
            return Ok(());
        }
        let Some(configured) = self.configured.as_ref() else {
            self.size = Some(size);
            return self.configure(gpu);
        };
        let mut config = configured.config.clone();
        config.width = width;
        config.height = height;
        if let Some(surface) = self.lease.surface() {
            #[cfg(all(test, feature = "testing"))]
            assert!(
                !std::mem::take(&mut self.panic_in_next_configure),
                "injected panic in a surface configure"
            );
            configure_falling(
                surface,
                gpu.device,
                &mut config,
                &mut self.swap,
                &configured.modes,
            );
        }
        // Committed once the surface took it: a configure that unwinds
        // leaves the slot at its old size, so the retry configures again.
        self.size = Some(size);
        if let Some(configured) = self.configured.as_mut() {
            configured.config = config;
        }
        self.frame.surface_changed();
        Ok(())
    }

    /// Drop the surface; the target stays, and frames settle not shown until
    /// a [`Self::restore`].
    pub(crate) fn release(&mut self) {
        if self.lease.has_surface() {
            self.lease.release();
        }
        self.configured = None;
        self.background_downgrade_warned = false;
        self.frame.release_target();
        self.frame.surface_changed();
    }

    /// Update window visibility and drop retained intermediate targets while
    /// the window cannot be seen.
    pub(crate) fn set_shown(&mut self, shown: bool) {
        self.shown = shown;
        if !shown {
            self.frame.release_target();
        }
    }

    /// Whether the window is currently shown.
    pub(crate) fn is_shown(&self) -> bool {
        self.shown
    }

    /// Hands the charges of the retained images that went to `ledger`.
    pub(crate) fn settle_memory(&mut self, ledger: &mut crate::resources::memory::MemoryLedger) {
        self.frame.settle_memory(ledger);
    }

    /// Forgets the retained images' charges with the ledger that counted
    /// them, which went with the device.
    pub(crate) fn forget_memory(&mut self) {
        self.frame.forget_memory();
    }

    /// Drops the spare image under critical memory pressure, keeping the one
    /// the window shows.
    pub(crate) fn release_spare(&mut self) {
        self.frame.release_spare();
    }

    /// The retained image the window shows, when one is allocated.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn retained_texture(&self) -> Option<&wgpu::Texture> {
        self.frame.retained_texture()
    }

    /// Drops both retained images, the one the window shows included, and
    /// hands their charges to `ledger`: a slot being detached.
    pub(crate) fn release_images(&mut self, ledger: &mut crate::resources::memory::MemoryLedger) {
        self.frame.release_target();
        self.frame.settle_memory(ledger);
    }

    /// The configured target's size and bytes per pixel, for the memory
    /// budget's share of a shown window.
    pub(crate) fn budget_share(&self) -> Option<(u32, u32, u32)> {
        if !self.shown {
            return None;
        }
        let (format, (width, height)) = self.target_format()?;
        Some((width, height, format.block_copy_size(None).unwrap_or(4)))
    }

    /// What the passes of the slot's last frame that committed did, summed;
    /// `None` when none of its passes committed.
    pub(crate) fn counters(&self) -> Option<crate::frame::protocol::RasterCounters> {
        self.frame.counters()
    }

    /// The surface the slot holds; `None` while it is released.
    pub(crate) fn surface(&self) -> Option<&wgpu::Surface<'static>> {
        self.lease.surface()
    }

    /// The context rebuilt its device: configure the held surface on the new
    /// one from the new adapter's capabilities (ADR-0063 decision 6), at the
    /// slot's size. What the frame protocol retained was the old device's
    /// and is dropped, so the next frame repaints in full. A released slot
    /// stays released until its restore.
    ///
    /// # Errors
    /// [`Error::IncompatibleSurface`] when the new adapter cannot
    /// present to the surface, which is then dropped for the owner to
    /// replace; [`Error::InvalidTargetSize`] when the slot's size is over
    /// the new device's limit, which leaves the surface unconfigured until a
    /// resize fits; a configuration error.
    pub(crate) fn rebuild(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        self.configured = None;
        self.frame.release_target();
        self.frame.surface_changed();
        if !self.lease.has_surface() {
            return Ok(());
        }
        if let Err(error) = presentable(gpu, &self.lease) {
            self.lease.release();
            return Err(error);
        }
        self.configure(gpu)
    }

    /// Present to `surface` from now on, configured at the slot's size.
    ///
    /// # Errors
    /// [`Error::IncompatibleSurface`] when the adapter cannot present
    /// to `surface`, which leaves the slot released; a configuration error.
    pub(crate) fn restore(&mut self, gpu: &SlotDevice<'_>, surface: PendingSurface) -> Result<()> {
        self.release();
        presentable(gpu, &surface.lease)?;
        self.adopt(gpu, surface)
    }

    /// Hold `surface`, which the adapter presents to, configured at the
    /// slot's size for the colour the slot last resolved against.
    fn adopt(&mut self, gpu: &SlotDevice<'_>, surface: PendingSurface) -> Result<()> {
        let PendingSurface { lease, target } = surface;
        self.lease = lease;
        self.target = target;
        self.configure(gpu)
    }

    /// The window's display now reports `display` as its colour: the held
    /// surface is configured again when its colour was resolved for another.
    ///
    /// # Errors
    /// The surface offers no configuration for the request; it keeps its old
    /// one.
    pub(crate) fn set_display_color(
        &mut self,
        gpu: &SlotDevice<'_>,
        display: DisplayColor,
    ) -> Result<()> {
        self.color.display = Some(display);
        if let Some(configured) = self.configured.as_mut() {
            if configured.color.request() == self.color {
                return Ok(());
            }
            if self.color.requested == SurfaceColor::Srgb8
                && configured.color.requested() == SurfaceColor::Srgb8
            {
                configured.color.set_display(Some(display));
                return Ok(());
            }
        }
        self.configure(gpu)
    }

    /// Hold `latency` frames ahead of the display from the next configuration,
    /// which happens now for a configured surface.
    pub(crate) fn set_frame_latency(&mut self, gpu: &SlotDevice<'_>, latency: FrameLatency) {
        let Some(configured) = self.configured.as_ref() else {
            self.latency = latency;
            return;
        };
        if configured.config.desired_maximum_frame_latency == latency.frames() {
            self.latency = latency;
            return;
        }
        let mut config = configured.config.clone();
        config.desired_maximum_frame_latency = latency.frames();
        if let Some(surface) = self.lease.surface() {
            configure_falling(
                surface,
                gpu.device,
                &mut config,
                &mut self.swap,
                &configured.modes,
            );
        }
        // Committed once the surface took it, as a resize is. A reconfigured
        // swapchain may hold none of the pixels shown, so the next frame
        // repaints in full, as after a resize.
        self.latency = latency;
        if let Some(configured) = self.configured.as_mut() {
            configured.config = config;
        }
        self.frame.surface_changed();
    }

    /// Ask for `mode` from now on (ADR-0462 §1). The request is the slot's
    /// whatever it resolves to, so the grant of the next frame names it; a
    /// configured surface is configured again only when the mode resolves to
    /// another present mode than the one it holds.
    pub(crate) fn set_swap_mode(&mut self, gpu: &SlotDevice<'_>, mode: SwapMode) {
        self.swap.set_requested(mode);
        let Some(configured) = self.configured.as_ref() else {
            return;
        };
        let resolved = self
            .swap
            .resolve(configured.modes.pacing, &configured.modes.offered);
        if resolved == configured.config.present_mode {
            return;
        }
        let mut config = configured.config.clone();
        config.present_mode = resolved;
        if let Some(surface) = self.lease.surface() {
            configure_falling(
                surface,
                gpu.device,
                &mut config,
                &mut self.swap,
                &configured.modes,
            );
        }
        // Committed once the surface took it, as a resize is, and the next
        // frame repaints in full.
        if let Some(configured) = self.configured.as_mut() {
            configured.config = config;
        }
        self.frame.surface_changed();
    }

    /// What the slot's frames present with now: the mode asked for and the
    /// mode the held surface is configured with (ADR-0462 §3); `None` while the
    /// slot holds no configured surface.
    pub(crate) fn present_grant(&self) -> Option<PresentGrant> {
        self.lease.surface()?;
        let configured = self.configured.as_ref()?;
        Some(
            self.swap
                .grant(configured.config.present_mode, configured.modes.pacing),
        )
    }

    /// What the window's surfaces are made over, which the slot tells of its
    /// presents.
    pub(crate) fn surface_target(&self) -> &Arc<dyn SurfaceTarget> {
        &self.target
    }

    /// The working format and size the painter renders the next frame in;
    /// `None` while the slot has nothing to present into.
    pub(crate) fn target_format(&self) -> Option<(wgpu::TextureFormat, (u32, u32))> {
        self.lease.surface()?;
        self.configured.as_ref().map(Configured::target)
    }

    /// Render `scene`, the frame `frame` stamps, with `painter` (retargeted
    /// to [`Self::target_format`]) and present it, repainting at least
    /// `damage`; `timer` times the frame on the GPU (ADR-0388).
    ///
    /// # Errors
    /// The frame's acquire, render or submission error.
    pub(crate) fn render(
        &mut self,
        gpu: &SlotDevice<'_>,
        (painter, offscreen): (&mut FramePainter, &mut SurfaceBlitter),
        scene: &Scene,
        damage: DamageRegion,
        frame: FrameStamp,
        timer: Option<&mut crate::device::timer::FrameGpuTimer>,
    ) -> Result<PresentOutcome> {
        self.frame.begin_frame();
        self.frame.apply_damage(damage);
        self.frame
            .select_font_source(painter, FontSource::Ordinary, false);
        self.present(gpu, painter, offscreen, scene, Some(frame), timer)
    }

    /// Render `scene`, lent outside the slot's frames, in full with the fonts
    /// it carries (`reset_fonts` drops the ones an earlier lent scene
    /// registered), and present it. The screen then shows a scene no frame
    /// described, so the slot's next frame renders in full.
    ///
    /// # Errors
    /// As [`Self::render`].
    pub(crate) fn render_immediate(
        &mut self,
        gpu: &SlotDevice<'_>,
        painter: &mut FramePainter,
        offscreen: &mut SurfaceBlitter,
        scene: &Scene,
        font_reset: crate::executor::FontReset,
    ) -> Result<PresentOutcome> {
        struct UnmanagedGuard<'a>(&'a mut WindowSlot);
        impl Drop for UnmanagedGuard<'_> {
            fn drop(&mut self) {
                self.0.frame.end_unmanaged();
            }
        }

        self.frame
            .select_font_source(painter, FontSource::Plugin, font_reset.should_reset());
        self.frame.begin_frame();
        self.frame.begin_unmanaged();
        let guard = UnmanagedGuard(self);
        guard.0.present(gpu, painter, offscreen, scene, None, None)
    }

    /// Present `scene`, the frame `frame` names (`None` for a scene lent
    /// outside the frames, which no report carries), handing the frame to the
    /// surface target with the present so the window's presentation report
    /// names it.
    fn present(
        &mut self,
        gpu: &SlotDevice<'_>,
        painter: &mut FramePainter,
        offscreen: &mut SurfaceBlitter,
        scene: &Scene,
        frame: Option<FrameStamp>,
        timer: Option<&mut crate::device::timer::FrameGpuTimer>,
    ) -> Result<PresentOutcome> {
        // A frame draws only to a surface the slot holds configured. The
        // acquisition below borrows both, so it is never asked of a slot that
        // lacks either.
        let (Some(surface), Some(configured)) = (self.lease.surface(), self.configured.as_mut())
        else {
            return Ok(PresentOutcome::NotShown);
        };
        let (working_format, size) = configured.target();
        let needs_intermediate = configured.needs_intermediate();
        if self.frame.can_be_partial() {
            self.frame.include_backdrop_dependencies(scene, size);
        }
        if self.frame.plan(needs_intermediate) == crate::frame::damage::FramePlan::Skip {
            return Ok(PresentOutcome::NoDamage);
        }
        // The frame owes the screen its damage from here on: an occluded
        // window's frame is `NotShown`, never `NoDamage`, so the caller keeps
        // the frame owed (ADR-0068 §1).
        let acquired = acquire_surface_texture_with(
            &mut Acquire {
                surface,
                config: &mut configured.config,
                swap: &mut self.swap,
                modes: &configured.modes,
                frame: &mut self.frame,
                gpu,
                #[cfg(all(test, feature = "testing"))]
                answers: self.acquire_answers.as_mut(),
            },
            &mut configured.suboptimal,
        );
        let (output, after_present) = match acquired {
            Ok(Acquired::Texture(output, after_present)) => (output, after_present),
            Ok(Acquired::Occluded) => return Ok(PresentOutcome::NotShown),
            Err(error) => {
                // A surface still lost after its reconfigure is dropped, and
                // the slot makes none: a surface is made on the thread the
                // window system serves, which the executor may not be on
                // (Apple and Android hosts answer `Unavailable` elsewhere),
                // so the owner makes the replacement with its factory and
                // sends it in a `Restore` (ADR-0305 §2, §8).
                if matches!(error, Error::SurfaceReplacementNeeded) {
                    self.release();
                }
                return Err(error);
            }
        };
        // Acquiring may have configured the surface again, which owes a full
        // repaint: plan again.
        let plan = self.frame.plan(needs_intermediate);
        let view = output
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());
        let domain = Arc::clone(painter.domain());
        let clear = frame_clear(
            scene.version().background(),
            configured.config.alpha_mode,
            &mut self.background_downgrade_warned,
        );
        #[cfg(all(test, feature = "testing"))]
        self.presented_clears.push(clear);
        let mut steps = SwapchainFrame {
            painter,
            offscreen,
            output: configured.color.output(),
            scene,
            clear,
        };
        let (damage, owed) = self.frame.run(
            plan,
            &domain,
            crate::frame::protocol::FrameTarget {
                view: &view,
                texture: output.texture(),
                size,
                format: working_format,
            },
            &mut steps,
            timer.zip(frame.map(|frame| frame.epoch)),
        )?;
        let SwapchainFrame {
            painter, offscreen, ..
        } = steps;
        // The platform's frame-pacing signal, strictly before the present and
        // only for a frame that presents.
        self.target.pre_present_notify(
            frame,
            crate::surface::present::swap_chain_statistics(surface),
        );
        tracing::trace!(
            target: "flui.gpu",
            event = "pre_present_notified",
            "platform notified before present"
        );
        #[cfg(all(test, feature = "testing"))]
        self.presented_damage.push(damage);
        let mode = configured.config.present_mode;
        let refused = if mode == wgpu::PresentMode::Fifo {
            output.present(gpu.queue, &damage);
            false
        } else {
            // As a configure is: a present refused in a mode other than
            // `Fifo` is the mode's, never the frame's fault (ADR-0462 §1).
            let refused = refused_in_scope(gpu.device, || output.present(gpu.queue, &damage));
            #[cfg(all(test, feature = "testing"))]
            let refused = self
                .swap
                .scripted_refusal(mode, crate::surface::pacing::Step::Present)
                .unwrap_or(refused);
            refused
        };
        if refused {
            // Nothing was shown: the damage stays owed, the slot falls to the
            // next mode of its row, and the same scene presents again in it.
            // Each refusal drops a mode and a `Fifo` present is never
            // refused here, so this ends.
            drop(owed);
            fall(
                &mut self.swap,
                &configured.modes,
                &mut configured.config,
                "present",
            );
            configure_falling(
                surface,
                gpu.device,
                &mut configured.config,
                &mut self.swap,
                &configured.modes,
            );
            self.frame.surface_changed();
            return self.present(gpu, painter, offscreen, scene, frame, None);
        }
        tracing::trace!(
            target: "flui.gpu",
            event = "present_submitted",
            "surface frame submitted and presented"
        );
        owed.paid();
        // The presented frame settles what its acquisition left owed. A
        // configure owes a repaint nothing else asks for: present the same
        // scene again, at most once (the episode is answered). The second
        // pass is the same frame's: its counters add to this one's.
        let configured_again = after_present.settle(&mut Acquire {
            surface,
            config: &mut configured.config,
            swap: &mut self.swap,
            modes: &configured.modes,
            frame: &mut self.frame,
            gpu,
            #[cfg(all(test, feature = "testing"))]
            answers: self.acquire_answers.as_mut(),
        });
        if configured_again {
            return self.present(gpu, painter, offscreen, scene, frame, None);
        }
        Ok(PresentOutcome::Presented)
    }

    /// The formats the slot's frames will draw in and present to once it is
    /// configured, read from the surface's capabilities before any size is
    /// known; `None` while it holds no surface or its colour cannot be
    /// resolved. It resolves the colour as [`derive_surface_config`] does,
    /// without that function's warnings, which the first configure logs once
    /// (ADR-0256 §1).
    pub(crate) fn expected_formats(&self, gpu: &SlotDevice<'_>) -> Option<SlotFormats> {
        let surface = self.lease.surface()?;
        let offer = self.offer(surface, gpu.adapter);
        let color = ResolvedSurfaceColor::resolve(
            self.color.requested,
            &offer.capabilities,
            self.color.display,
            &offer.hdr,
            offer.working_renderable,
        )
        .ok()?;
        Some(SlotFormats {
            working: color.working_format(),
            presented: color.format(),
        })
    }

    /// What `surface` offers on `adapter`.
    #[cfg_attr(
        not(all(test, feature = "testing")),
        expect(
            clippy::unused_self,
            reason = "only a test's `offered` replaces what the adapter reports"
        )
    )]
    fn offer(&self, surface: &wgpu::Surface<'_>, adapter: &wgpu::Adapter) -> Arc<SurfaceOffer> {
        #[cfg(all(test, feature = "testing"))]
        if let Some(offered) = &self.offered {
            return Arc::clone(offered);
        }
        Arc::new(SurfaceOffer {
            capabilities: surface.get_capabilities(adapter),
            hdr: surface.display_hdr_info(adapter),
            working_renderable: crate::surface::color::is_working_format_renderable(adapter),
        })
    }

    /// Configure the held surface at the slot's size from its own
    /// capabilities; nothing while it has no size or no surface.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] when the size is over the device's
    /// limit, which leaves the slot unconfigured; a configuration error.
    fn configure(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        let (Some(surface), Some((width, height))) = (self.lease.surface(), self.size) else {
            return Ok(());
        };
        // Every configuration checks the size against the device it is made
        // on: a rebuilt device's limit can be below the size an older one
        // took, and the slot then stays unconfigured until a resize fits.
        let max = gpu.device.limits().max_texture_dimension_2d;
        if width > max || height > max {
            return Err(Error::InvalidTargetSize { width, height });
        }
        let offer = self.offer(surface, gpu.adapter);
        let modes = ModeOffer {
            pacing: self.lease.pacing(),
            offered: offer.capabilities.present_modes.clone(),
        };
        let (mut config, supports_copy_src, color) = derive_surface_config(
            &offer,
            self.swap.resolve(modes.pacing, &modes.offered),
            width,
            height,
            self.latency,
            self.color,
            self.may_show_material,
        )?;
        let validate_real_adapter = {
            #[cfg(all(test, feature = "testing"))]
            {
                self.offered.is_none()
            }
            #[cfg(not(all(test, feature = "testing")))]
            {
                true
            }
        };
        if validate_real_adapter {
            crate::surface::color::validate_content_format_multisampled(
                gpu.adapter,
                color.working_format(),
            )?;
        }
        configure_falling(surface, gpu.device, &mut config, &mut self.swap, &modes);
        self.configured = Some(Configured {
            config,
            color,
            supports_copy_src,
            suboptimal: SuboptimalEpisode::default(),
            modes,
        });
        self.frame.surface_changed();
        Ok(())
    }
}

/// Configure `surface` with `config`. A surface that refuses the
/// configuration under a mode other than `Fifo` loses that mode for the
/// slot's life, and the slot configures the next mode of its row, down to
/// `Fifo` (ADR-0462 §1); `config` leaves holding the mode the surface took.
///
/// wgpu hands a refused configure to the device's error sink, so a mode other
/// than `Fifo` is configured inside a validation scope that takes the refusal
/// before the uncaptured handler can: it is never a frame's fault (ADR-0460).
/// A `Fifo` configure is the end of the row and is not scoped, so its refusal
/// reaches the handler as before.
fn configure_falling(
    surface: &wgpu::Surface<'static>,
    device: &wgpu::Device,
    config: &mut wgpu::SurfaceConfiguration,
    swap: &mut SwapChoice,
    modes: &ModeOffer,
) {
    loop {
        let mode = config.present_mode;
        if mode == wgpu::PresentMode::Fifo {
            surface.configure(device, config);
            return;
        }
        let refused = refused_in_scope(device, || surface.configure(device, config));
        #[cfg(all(test, feature = "testing"))]
        let refused = swap
            .scripted_refusal(mode, crate::surface::pacing::Step::Configure)
            .unwrap_or(refused);
        if !refused {
            return;
        }
        fall(swap, modes, config, "configure");
    }
}

/// Drop the mode `config` holds, which the surface refused at `step`, and
/// move `config` to the next mode of the slot's row.
fn fall(
    swap: &mut SwapChoice,
    modes: &ModeOffer,
    config: &mut wgpu::SurfaceConfiguration,
    step: &'static str,
) {
    let refused = config.present_mode;
    swap.refuse(refused);
    config.present_mode = swap.resolve(modes.pacing, &modes.offered);
    tracing::warn!(
        target: "flui.gpu",
        event = "present_mode_refused",
        ?refused,
        next = ?config.present_mode,
        step,
        "the surface refused a present mode; the slot falls to the next for the rest of its life"
    );
}

/// Whether `device` refused `call` as invalid. A refusal is taken by a
/// validation scope, so the device's uncaptured handler never sees it.
#[cfg(not(target_arch = "wasm32"))]
fn refused_in_scope(device: &wgpu::Device, call: impl FnOnce()) -> bool {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    call();
    pollster::block_on(scope.pop()).is_some()
}

/// Whether `device` refused `call` as invalid. A browser answers a scope from
/// an event the owner cannot wait for here, and a browser's surface offers
/// only `Fifo`, whose configure is never scoped, so this is not reached there.
#[cfg(target_arch = "wasm32")]
fn refused_in_scope(_device: &wgpu::Device, call: impl FnOnce()) -> bool {
    call();
    false
}

/// Derive a [`wgpu::SurfaceConfiguration`] for `surface` from its own
/// capabilities on `adapter`.
///
/// Returns the config — with `width`/`height` threaded in from the caller,
/// since only the caller knows which size is authoritative — whether the
/// surface supports `COPY_SRC` (which both picks `usage` here and decides
/// whether a frame renders directly into the swapchain image), and the
/// colour the request was granted.
///
/// Every configuration of a slot's surface goes through here: a first
/// configure, a resize past a released span, a restored surface, a rebuilt
/// device and a display whose colour changed. A surface made for another
/// window or adapter can report different capabilities, and
/// `Surface::configure` panics on a stale `format`/`color_space`/
/// `present_mode`/`alpha_mode` (see its own `# Panics` list), so every one of
/// those is re-derived here rather than carried over.
fn derive_surface_config(
    offer: &SurfaceOffer,
    present_mode: wgpu::PresentMode,
    width: u32,
    height: u32,
    latency: FrameLatency,
    color: ColorRequest,
    may_show_material: bool,
) -> Result<(wgpu::SurfaceConfiguration, bool, ResolvedSurfaceColor)> {
    let surface_caps = &offer.capabilities;
    let surface_color = ResolvedSurfaceColor::resolve(
        color.requested,
        surface_caps,
        color.display,
        &offer.hdr,
        offer.working_renderable,
    )?;
    if surface_color.is_downgraded() {
        tracing::warn!(
            target: "flui.gpu",
            event = "surface_color_downgraded",
            requested = ?surface_color.requested(),
            granted = ?surface_color.granted(),
            "the surface cannot meet the requested colour capability"
        );
    }
    tracing::debug!(
        target: "flui.gpu",
        format = ?surface_color.format(),
        color_space = ?surface_color.color_space(),
        working_format = ?surface_color.working_format(),
        display = ?color.display,
        "Selected surface color configuration"
    );

    let supports_copy_src = surface_caps.usages.contains(wgpu::TextureUsages::COPY_SRC);
    if !supports_copy_src && surface_color.output() == OutputEncoding::Identity {
        tracing::warn!("Surface does not support COPY_SRC; backdrop blur will use fallback path");
    }

    let surface_usage = wgpu::TextureUsages::RENDER_ATTACHMENT
        | (surface_caps.usages & (wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST));

    let config = wgpu::SurfaceConfiguration {
        usage: surface_usage,
        format: surface_color.format(),
        color_space: surface_color.color_space(),
        width,
        height,
        // The slot's swap mode resolved against the surface (ADR-0462 §1).
        present_mode,
        // Chosen from what the surface offers and whether the window can
        // draw a material, both fixed while the surface is held, so a held
        // surface never changes it: DX12 cannot change the alpha mode of a
        // swapchain it holds (ADR-0469 §3).
        alpha_mode: alpha_mode(&surface_caps.alpha_modes, may_show_material),
        view_formats: vec![],
        // The window's `FrameLatency` (ADR-0347), `Balanced` unless the window asked for
        // `Low`. The value only takes effect at `Surface::configure`: a configuration is
        // derived here from the slot's stored setting, and `WindowSlot::set_frame_latency`
        // configures the held surface again with only this field changed. It is the only
        // in-flight bound FLUI sets: the frame clock throttles by interval, never by frames in
        // flight, and wgpu ignores it on GL, where the driver queue is the only bound.
        desired_maximum_frame_latency: latency.frames(),
    };

    Ok((config, supports_copy_src, surface_color))
}

/// The alpha mode of a surface that offers `offered`, for a window that can
/// draw a material behind its content when `may_show_material` (ADR-0469 §3):
/// `PreMultiplied` there when offered, else `Opaque` when offered, else
/// `Auto`. The engine writes premultiplied alpha, so `PostMultiplied` is never
/// chosen, nor `Inherit`, which leaves alpha's meaning to the window system.
pub(crate) fn alpha_mode(
    offered: &[wgpu::CompositeAlphaMode],
    may_show_material: bool,
) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode::{Auto, Opaque, PreMultiplied};
    if may_show_material && offered.contains(&PreMultiplied) {
        PreMultiplied
    } else if offered.contains(&Opaque) {
        Opaque
    } else {
        Auto
    }
}

/// What a frame of `background` clears to on a surface configured with
/// `alpha_mode`: only a `PreMultiplied` surface shows a transparent
/// background, and any other clears to its fallback colour so the window
/// shows that and not black. The first such frame of a held surface logs
/// `background_downgraded`, and `warned` keeps the rest quiet (ADR-0469 §3).
fn frame_clear(
    background: flui_layer::SceneBackground,
    alpha_mode: wgpu::CompositeAlphaMode,
    warned: &mut bool,
) -> crate::frame::clear::ClearColor {
    let shows_backdrop = alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
    if background.is_transparent() && !shows_backdrop && !std::mem::replace(warned, true) {
        tracing::warn!(
            target: "flui.gpu",
            event = "background_downgraded",
            ?alpha_mode,
            "the surface cannot show a transparent background; it clears to the fallback colour"
        );
    }
    crate::frame::clear::ClearColor::of(background, shows_backdrop)
}

/// Whether the context's adapter presents to the surface `lease` holds.
fn presentable(gpu: &SlotDevice<'_>, lease: &SurfaceLease<wgpu::Surface<'static>>) -> Result<()> {
    match lease.surface() {
        Some(surface) if gpu.adapter.is_surface_supported(surface) => Ok(()),
        Some(_) | None => Err(Error::IncompatibleSurface),
    }
}

/// The texture one pass of a window frame draws into and presents.
enum SwapchainTexture {
    /// The surface's own.
    Surface(wgpu::SurfaceTexture),
    /// What a test's scripted acquisition hands out in its place: wgpu's
    /// no-op surface hands out no texture, and no test can make a
    /// `wgpu::SurfaceTexture`.
    #[cfg(all(test, feature = "testing"))]
    Scripted(wgpu::Texture),
}

impl SwapchainTexture {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(output) => &output.texture,
            #[cfg(all(test, feature = "testing"))]
            Self::Scripted(texture) => texture,
        }
    }

    /// Hand the drawn texture back to its surface, which shows it, telling the
    /// compositor what changed since the surface's last present. The texture
    /// holds the whole frame, as wgpu asks: the frame drew all of it or
    /// blitted the retained target over all of it.
    fn present(self, queue: &wgpu::Queue, damage: &PresentDamage) {
        match self {
            Self::Surface(output) => queue.present_with_damage(output, damage.rects()),
            // No surface shows a scripted texture.
            #[cfg(all(test, feature = "testing"))]
            Self::Scripted(_) => {}
        }
    }
}

/// The acquire path's view of a slot: the surface it holds, the configuration
/// that surface was given, and the frame protocol a reconfigure invalidates.
struct Acquire<'a, 'g> {
    surface: &'a wgpu::Surface<'static>,
    config: &'a mut wgpu::SurfaceConfiguration,
    /// The slot's mode choice and what the surface offers, which a
    /// reconfigure the surface refuses falls through.
    swap: &'a mut SwapChoice,
    modes: &'a ModeOffer,
    frame: &'a mut FrameProtocol,
    gpu: &'a SlotDevice<'g>,
    /// What each acquire answers instead of the surface, in a test of a
    /// surface no GPU presents to.
    #[cfg(all(test, feature = "testing"))]
    answers: Option<&'a mut AcquireScript>,
}

impl SurfaceAcquireBackend for Acquire<'_, '_> {
    type Frame = SwapchainTexture;

    fn acquire(&mut self) -> SurfaceAcquireOutcome<Self::Frame> {
        #[cfg(all(test, feature = "testing"))]
        if let Some(answer) = self.answers.as_deref_mut().map(AcquireScript::answer) {
            let texture = || {
                SwapchainTexture::Scripted(crate::testing::scripted_surface_texture(
                    self.gpu.device,
                    &*self.config,
                ))
            };
            return match answer {
                ScriptedAcquire::Success => SurfaceAcquireOutcome::Success(texture()),
                ScriptedAcquire::Suboptimal => SurfaceAcquireOutcome::Suboptimal(texture()),
                ScriptedAcquire::Timeout => SurfaceAcquireOutcome::Timeout,
                ScriptedAcquire::Occluded => SurfaceAcquireOutcome::Occluded,
                ScriptedAcquire::Outdated => SurfaceAcquireOutcome::Outdated,
                ScriptedAcquire::Validation => SurfaceAcquireOutcome::Validation,
                ScriptedAcquire::Lost => SurfaceAcquireOutcome::Lost,
            };
        }
        SurfaceAcquireOutcome::from(self.surface.get_current_texture())
            .map(SwapchainTexture::Surface)
    }

    fn reconfigure(&mut self) {
        configure_falling(
            self.surface,
            self.gpu.device,
            self.config,
            self.swap,
            self.modes,
        );
        self.frame.surface_changed();
    }
}

#[cfg(all(test, feature = "testing"))]
impl WindowSlot {
    /// Whether the held configuration's frames render into the retained
    /// target; an unconfigured slot's do not.
    fn needs_intermediate(&self) -> bool {
        self.configured
            .as_ref()
            .is_some_and(Configured::needs_intermediate)
    }

    /// The damage each present since the last call was handed, in order.
    pub(crate) fn take_presented_damage(&mut self) -> Vec<PresentDamage> {
        std::mem::take(&mut self.presented_damage)
    }

    /// What each frame drawn to the surface since the last call cleared to,
    /// in order.
    pub(crate) fn take_presented_clears(&mut self) -> Vec<crate::frame::clear::ClearColor> {
        std::mem::take(&mut self.presented_clears)
    }

    /// The slot as if attached for a window that can draw a material: its
    /// next configuration asks for premultiplied alpha where offered.
    pub(crate) fn showing_material(mut self) -> Self {
        self.may_show_material = true;
        self
    }

    /// The alpha mode of the held configuration; `None` while unconfigured.
    pub(crate) fn configured_alpha_mode(&self) -> Option<wgpu::CompositeAlphaMode> {
        self.configured
            .as_ref()
            .map(|configured| configured.config.alpha_mode)
    }

    /// Pay the damage owed, as a presented frame does.
    pub(crate) fn settle_presented(&mut self) {
        self.frame.settle_owed();
    }

    /// Ask for `color` from the next configuration on.
    pub(crate) fn set_surface_color(&mut self, color: SurfaceColor) {
        self.color.requested = color;
    }

    /// The colour the held configuration delivers; `None` while the slot is
    /// unconfigured.
    pub(crate) fn granted_color(&self) -> Option<SurfaceColor> {
        self.configured
            .as_ref()
            .map(|configured| configured.color.granted())
    }

    /// [`Self::restore`] without the support check, which wgpu's no-op
    /// adapter fails for every surface.
    pub(crate) fn restore_unchecked(
        &mut self,
        gpu: &SlotDevice<'_>,
        surface: PendingSurface,
    ) -> Result<()> {
        self.release();
        self.adopt(gpu, surface)
    }

    /// [`Self::rebuild`] without the support check, which wgpu's no-op adapter
    /// fails for every surface.
    pub(crate) fn rebuild_unchecked(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        self.configured = None;
        self.frame.release_target();
        self.frame.surface_changed();
        self.configure(gpu)
    }

    /// Have the slot's surfaces refuse to configure in each mode of
    /// `configure` and to present in each of `present`, in place of what wgpu
    /// answers; an empty script refuses nothing.
    pub(crate) fn refuse_modes(
        &mut self,
        configure: &[wgpu::PresentMode],
        present: &[wgpu::PresentMode],
    ) {
        self.swap.scripted = Some(crate::surface::pacing::ScriptedRefusals {
            configure: configure.to_vec(),
            present: present.to_vec(),
        });
    }

    /// Ask for `mode` from the next configuration on, configuring nothing.
    pub(crate) fn request_swap_mode(&mut self, mode: SwapMode) {
        self.swap.set_requested(mode);
    }

    /// The present mode of the held configuration; `None` while unconfigured.
    pub(crate) fn configured_present_mode(&self) -> Option<wgpu::PresentMode> {
        self.configured
            .as_ref()
            .map(|configured| configured.config.present_mode)
    }

    /// Whether the next frame of an unchanged scene would render.
    pub(crate) fn needs_frame(&self) -> bool {
        self.frame.plan(self.needs_intermediate()) != crate::frame::damage::FramePlan::Skip
    }
}

#[cfg(test)]
mod background_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_layer::SceneBackground;
    use flui_painting::styling::OpaqueColor;
    use wgpu::CompositeAlphaMode::{Auto, Inherit, Opaque, PostMultiplied, PreMultiplied};

    use super::{FrameLatency, SurfaceOffer, derive_surface_config, frame_clear};
    use crate::surface::color::{ColorRequest, SurfaceColor};
    use crate::tests::support::EventCounter;

    /// A surface offering 8-bit sRGB and `alpha_modes`.
    fn offer(alpha_modes: &[wgpu::CompositeAlphaMode]) -> SurfaceOffer {
        let format = wgpu::TextureFormat::Bgra8Unorm;
        SurfaceOffer {
            capabilities: wgpu::SurfaceCapabilities {
                formats: vec![format],
                format_capabilities: vec![wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces: wgpu::SurfaceColorSpaces::SRGB,
                }],
                present_modes: vec![wgpu::PresentMode::Fifo],
                alpha_modes: alpha_modes.to_vec(),
                usages: wgpu::TextureUsages::RENDER_ATTACHMENT,
            },
            hdr: wgpu::DisplayHdrInfo::default(),
            working_renderable: true,
        }
    }

    /// The alpha mode a surface offering `alpha_modes` is configured with,
    /// for a window that can draw a material when `material`.
    fn configured(
        alpha_modes: &[wgpu::CompositeAlphaMode],
        material: bool,
    ) -> wgpu::CompositeAlphaMode {
        let (config, _, _) = derive_surface_config(
            &offer(alpha_modes),
            wgpu::PresentMode::Fifo,
            16,
            16,
            FrameLatency::default(),
            ColorRequest {
                requested: SurfaceColor::Srgb8,
                display: None,
            },
            material,
        )
        .expect("an sRGB surface configures");
        config.alpha_mode
    }

    #[test]
    fn alpha_mode_is_chosen_at_attach() {
        for (offered, material, chosen) in [
            (&[Opaque, PreMultiplied][..], true, PreMultiplied),
            (&[Opaque, PreMultiplied][..], false, Opaque),
            (&[Opaque][..], true, Opaque),
            (&[Inherit][..], true, Auto),
            (&[PostMultiplied, Inherit][..], true, Auto),
        ] {
            assert_eq!(
                configured(offered, material),
                chosen,
                "{offered:?}, material: {material}"
            );
        }
    }

    #[test]
    fn downgraded_transparent_clears_to_fallback_once() {
        let transparent = SceneBackground::for_window(OpaqueColor::BLACK, true);
        let count = Arc::new(AtomicUsize::new(0));
        let mut warned = false;
        tracing::subscriber::with_default(
            EventCounter::new("background_downgraded", Arc::clone(&count)),
            || {
                for _ in 0..3 {
                    assert_eq!(
                        frame_clear(transparent, Opaque, &mut warned).rgba(),
                        [0.0, 0.0, 0.0, 1.0],
                        "an opaque surface clears to the fallback"
                    );
                }
                assert_eq!(
                    frame_clear(transparent, PreMultiplied, &mut warned).rgba(),
                    [0.0; 4],
                    "a premultiplied surface shows the backdrop"
                );
                let white = SceneBackground::default();
                assert_eq!(frame_clear(white, Opaque, &mut warned).rgba(), [1.0; 4]);
            },
        );
        assert_eq!(count.load(Ordering::Relaxed), 1, "the warning fires once");
    }
}
