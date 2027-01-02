//! A slot that presents to a window (ADR-0305 §2–§6): the window's surface,
//! its configuration and its frame protocol, rendered with the context's
//! shared painter and presentation blit.
//!
//! What is keyed by the presentation lives here: the surface and the target it
//! needs, the size the owner configured, the colour request and latency, the
//! configuration the surface holds with the configures owed to it, and
//! the damage and retained target of the frame protocol. Everything keyed by
//! content (pipelines, glyphs, images, the blit pipelines) is the context's.

use std::sync::Arc;

use flui_foundation::{FrameStamp, PresentGrant, SwapMode};
#[cfg(feature = "testing")]
use flui_platform::FramePacing;
use flui_platform::native_view::NativeViewLayer;
use flui_platform::{DisplayColor, SubpixelOrder, SurfaceTarget};

use crate::{
    device::color::{ColorRequest, ResolvedSurfaceColor, SurfaceColor},
    error::{Error, Result},
    frame::RedrawOwed,
    frame::protocol::FrameProtocol,
    surface::configuration::{
        HeldChain, ModeOffer, Settling, SurfaceOffer, SurfaceSettings, configure_falling,
        configure_in_scope, derive_surface_config,
    },
    surface::factory::PendingSurface,
    surface::layers::{HeldSurface, LayeredChains},
    surface::lease::SurfaceLease,
    surface::pacing::{FrameLatency, SwapChoice},
    surface::present::OwedConfigures,
};
#[cfg(feature = "testing")]
use crate::{
    frame::present_damage::PresentDamage,
    surface::scripted::{AcquireScript, SlotDoubles},
};

mod draw;

pub(crate) use draw::WindowDraw;

/// Whether a lent scene keeps or clears fonts registered by earlier lent
/// scenes before rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "font state on a lent render is either kept or reset"
)]
pub enum FontReset {
    /// Retain fonts registered by earlier lent scenes.
    #[default]
    Keep,
    /// Clear fonts registered by earlier lent scenes before rendering.
    Reset,
}

impl FontReset {
    /// Whether fonts from earlier lent scenes should be cleared.
    #[must_use]
    pub const fn should_reset(self) -> bool {
        matches!(self, Self::Reset)
    }
}

/// The context's parts a window slot works with.
pub(crate) struct SlotDevice<'a> {
    pub(crate) adapter: &'a wgpu::Adapter,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) queue: &'a wgpu::Queue,
    /// Take every surface as one the adapter presents to, in a test: wgpu's
    /// no-op adapter presents to none.
    #[cfg(test)]
    pub(crate) any_surface: bool,
}

/// What a configure of a slot's surface came to, for the slot to commit.
struct ReconfigureOutcome {
    config: wgpu::SurfaceConfiguration,
    swap: SwapChoice,
    /// The surface that took it, where it is a new one on a layer of the window
    /// (ADR-0500); `None` for the one the slot holds.
    surface: Option<HeldSurface>,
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
    lease: SurfaceLease<HeldSurface>,
    /// The layers of the window that each swap chain gets one of; `None` where
    /// chains are made on the window itself (ADR-0500).
    layers: Option<LayeredChains>,
    /// The window refused to show a layer, so no surface it gets later is composed
    /// of them either.
    layers_refused: bool,
    /// Told immediately before each present (ADR-0305 §5).
    target: Arc<dyn SurfaceTarget>,
    /// The size the owner configured, in device pixels; `None` until the
    /// first one arrives.
    size: Option<(u32, u32)>,
    /// The held surface's configuration; `None` while the slot has no size
    /// or no surface.
    surface_settings: Option<SurfaceSettings>,
    color: ColorRequest,
    /// The order of the display's stripes, for text to take; `None` for grayscale text.
    subpixels: Option<SubpixelOrder>,
    latency: FrameLatency,
    /// The present mode the application asks for and the modes the slot's
    /// surfaces refused (ADR-0462 §1): the slot's, so a resize, a latency
    /// change, a release and a rebuilt device keep both.
    swap: SwapChoice,
    frame: FrameProtocol,
    shown: bool,
    /// Forces the next rendered frame to draw in full into the retained image
    /// and mark it valid (ADR-0472 §2).
    keep_image: bool,
    /// Whether the window can draw a material, given at attach: its surface
    /// asks for premultiplied alpha (ADR-0469 §3).
    may_show_material: bool,
    /// What the window does with the native views it held as the last frame began; `None` while
    /// it held none. Its surface keeps alpha for them (ADR-0577 §3).
    native_views: Option<NativeViewLayer>,
    /// Whether the held surface logged that it cannot show a transparent
    /// background; a surface attached after a release logs it again.
    background_downgrade_warned: bool,
    #[cfg(feature = "testing")]
    pub(crate) doubles: SlotDoubles,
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
        presentable(gpu, &surface.lease)?;
        let layers = surface.layers(gpu.adapter);
        let mut slot = Self::unconfigured(
            surface,
            ColorRequest {
                requested: color,
                display,
            },
        );
        slot.layers = layers;
        slot.latency = latency;
        slot.swap = SwapChoice::new(swap_mode);
        slot.may_show_material = may_show_material;
        Ok(slot)
    }

    /// A shown slot over `surface` with no size yet, no layers and the default pacing.
    fn unconfigured(surface: PendingSurface, color: ColorRequest) -> Self {
        let PendingSurface { lease, target, .. } = surface;
        Self {
            lease,
            layers: None,
            layers_refused: false,
            target,
            size: None,
            surface_settings: None,
            color,
            subpixels: None,
            latency: FrameLatency::default(),
            swap: SwapChoice::default(),
            frame: FrameProtocol::new(),
            shown: true,
            keep_image: false,
            may_show_material: false,
            native_views: None,
            background_downgrade_warned: false,
            #[cfg(feature = "testing")]
            doubles: SlotDoubles::default(),
        }
    }

    /// A slot over `surface`, which `config` configured and whose acquisitions `answers`
    /// answer.
    #[cfg(feature = "testing")]
    fn scripted(
        surface: PendingSurface,
        request: ColorRequest,
        (config, color): (wgpu::SurfaceConfiguration, ResolvedSurfaceColor),
        answers: AcquireScript,
    ) -> Self {
        let mut slot = Self::unconfigured(surface, request);
        let extent = (config.width, config.height);
        slot.size = Some(extent);
        slot.surface_settings = Some(SurfaceSettings {
            chain: HeldChain::new(
                config,
                ModeOffer {
                    pacing: FramePacing::Display,
                    offered: vec![wgpu::PresentMode::Fifo],
                },
            ),
            extent,
            settling: Settling::over(),
            color,
            owed_configures: OwedConfigures::on(wgpu::Backend::Vulkan),
        });
        slot.doubles.acquire_answers = Some(answers);
        slot
    }

    /// A slot over `surface`, configured at `size` in 8-bit sRGB as if the
    /// adapter offered it: wgpu's no-op adapter reports no capabilities, so a
    /// test reaches the acquire path of a surface no GPU presents to, and
    /// each acquire answers from `answers` (one `ScriptedAcquire` answers
    /// them all).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn configured_without_capabilities(
        surface: PendingSurface,
        size: (u32, u32),
        answers: impl Into<AcquireScript>,
    ) -> Self {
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
        Self::scripted(surface, color.request(), (config, color), answers.into())
    }

    /// A scripted window slot configured against `offer` and `request`, with a
    /// placeholder surface that never calls `wgpu::Surface::configure` so it
    /// runs on a real GPU context (`HeadlessRenderer`) without a window.
    #[cfg(feature = "testing")]
    pub(crate) fn scripted_with_offer(
        surface: PendingSurface,
        size: (u32, u32),
        request: ColorRequest,
        offer: Arc<SurfaceOffer>,
        answers: impl Into<AcquireScript>,
    ) -> Result<Self> {
        let derived = derive_surface_config(
            &offer,
            wgpu::PresentMode::Fifo,
            size.0,
            size.1,
            FrameLatency::default(),
            request,
            false,
        )?;
        let mut slot = Self::scripted(surface, request, derived, answers.into());
        slot.doubles.is_surface_scripted = true;
        slot.doubles.offered = Some(offer);
        Ok(slot)
    }

    /// The slot as if its surface also offered `COPY_SRC`: with the identity
    /// output of 8-bit sRGB, a frame painted in full draws straight into the
    /// surface's texture, and no intermediate target comes between them.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn offering_copy_src(mut self) -> Self {
        if let Some(surface_settings) = self.surface_settings.as_mut() {
            surface_settings.chain.config.usage |= wgpu::TextureUsages::COPY_SRC;
        }
        self
    }

    /// Give the window's frames `size` device pixels, both sides positive and
    /// within the device's limit.
    ///
    /// On layers most sizes of a drag configure nothing: [`SurfaceSettings::chain_on_resize`]
    /// (ADR-0500).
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
        if self.size == Some(size) && self.surface_settings.is_some() {
            return Ok(());
        }
        let Some(surface_settings) = self.surface_settings.as_ref() else {
            self.size = Some(size);
            return self.configure(gpu);
        };
        let chain = if self.layers.is_some() {
            surface_settings.chain_on_resize(size, max)
        } else {
            Some(size)
        };
        if let Some(chain) = chain {
            let mut config = surface_settings.chain.config.clone();
            (config.width, config.height) = chain;
            let reconfigure_outcome = self.reconfigure(gpu, config, self.swap.clone());
            self.commit(reconfigure_outcome);
        }
        // After the surface took it: a configure that unwinds leaves the slot at
        // its old size, so the retry configures again.
        self.size = Some(size);
        if let Some(surface_settings) = self.surface_settings.as_mut() {
            surface_settings.extent = size;
            surface_settings.settling = Settling::from_now();
        }
        self.frame.surface_changed();
        Ok(())
    }

    /// Make the swap chain anew at the window's size once that size settled, so
    /// a chain made with room for a drag is not kept after it.
    fn fit_chain(&mut self, gpu: &SlotDevice<'_>) {
        let Some(surface_settings) = self.surface_settings.as_ref() else {
            return;
        };
        if self.layers.is_none()
            || surface_settings.chain.size() == surface_settings.extent
            || !surface_settings.settling.is_over()
        {
            return;
        }
        let mut config = surface_settings.chain.config.clone();
        (config.width, config.height) = surface_settings.extent;
        let reconfigure_outcome = self.reconfigure(gpu, config, self.swap.clone());
        self.commit(reconfigure_outcome);
    }

    /// Configure the held surface with `config` under `swap`, or on layers a new
    /// one, falling as [`configure_falling`] does, and answer what it came to for
    /// [`Self::commit`]: nothing of the slot changes here, so a configure that
    /// unwinds leaves the slot naming what the surface holds. Without a surface or
    /// a configuration, nothing is configured and both come back as they went.
    fn reconfigure(
        &mut self,
        gpu: &SlotDevice<'_>,
        config: wgpu::SurfaceConfiguration,
        swap: SwapChoice,
    ) -> ReconfigureOutcome {
        let unchanged = |config, swap| ReconfigureOutcome {
            config,
            swap,
            surface: None,
        };
        if self.surface_settings.is_none() || !self.lease.has_surface() {
            return unchanged(config, swap);
        }
        #[cfg(all(test, feature = "testing"))]
        assert!(
            !std::mem::take(&mut self.doubles.panic_in_next_configure),
            "injected panic in a surface configure"
        );
        #[cfg(feature = "testing")]
        if self.doubles.is_surface_scripted {
            return unchanged(config, swap);
        }
        let added = self.layers.as_mut().and_then(LayeredChains::add);
        let (Some(held), Some(surface_settings)) = (
            added.as_ref().or_else(|| self.lease.surface()),
            self.surface_settings.as_ref(),
        ) else {
            return unchanged(config, swap);
        };
        let (config, swap) = configure_falling(
            held.surface(),
            gpu.device,
            config,
            swap,
            &surface_settings.chain.modes,
            #[cfg(all(test, feature = "testing"))]
            self.doubles.configure_script.as_ref(),
        );
        ReconfigureOutcome {
            config,
            swap,
            surface: added,
        }
    }

    /// Hold what a configure came to; the next frame repaints in full, since a
    /// reconfigured swapchain is a new one, which has made no present and may hold
    /// none of the pixels shown.
    fn commit(&mut self, reconfigure_outcome: ReconfigureOutcome) {
        let ReconfigureOutcome {
            config,
            swap,
            surface,
        } = reconfigure_outcome;
        self.present_through(surface);
        self.swap = swap;
        if let Some(surface_settings) = self.surface_settings.as_mut() {
            surface_settings.chain.replaced_by(config);
            surface_settings.owed_configures.configured();
        }
        self.frame.surface_changed();
    }

    /// Hold `added`, a surface on the layer added last, in place of the one held,
    /// which the window shows until the first present through this one.
    fn present_through(&mut self, added: Option<HeldSurface>) {
        if let (Some(added), Some(layers)) = (added, self.layers.as_mut()) {
            layers.replaced(self.lease.replace(added));
        }
    }

    /// Present on the window itself from here on, a restored surface's included, as
    /// where its host gives no layers.
    ///
    /// # Errors
    /// [`Error::SurfaceReplacementNeeded`] where the window's own surface takes no
    /// configuration: the slot is then released.
    fn leave_layers(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        self.layers_refused = true;
        // The layers go first: the window takes a swap chain only without them.
        let Some(window) = self.layers.take().and_then(LayeredChains::into_window) else {
            return Ok(());
        };
        drop(self.lease.replace(window));
        self.unconfigure();
        let mut configured = Ok(());
        let refused = configure_in_scope(gpu.device, || configured = self.configure(gpu));
        #[cfg(all(test, feature = "testing"))]
        let refused = match &self.doubles.configure_script {
            Some(script) => script.answer(wgpu::PresentMode::Fifo),
            None => refused,
        };
        let failure = match (configured, refused) {
            (Ok(()), None) => return Ok(()),
            (Ok(()), Some(refused)) => refused.to_string(),
            (Err(error), _) => error.to_string(),
        };
        self.release();
        tracing::warn!(
            target: "flui.gpu",
            failure,
            "a window that shows no layers takes no swap chain of its own either"
        );
        Err(Error::SurfaceReplacementNeeded)
    }

    /// Forget how the surface was configured and what its frames retained: the
    /// next one repaints in full, and the window waits for nothing of the swap
    /// chain.
    fn unconfigure(&mut self) {
        self.surface_settings = None;
        self.frame.release_target();
        self.frame.surface_changed();
        self.target.swap_chain_notify(None);
    }

    /// Drop the surface; the target stays, and frames settle not shown until
    /// a [`Self::restore`].
    pub(crate) fn release(&mut self) {
        if self.lease.has_surface() {
            self.lease.release();
        }
        self.layers = None;
        self.unconfigure();
        self.background_downgrade_warned = false;
    }

    /// Update window visibility; the retained image stays valid while hidden
    /// so a window snapshot can copy it without drawing a frame (ADR-0472 §2).
    /// Critical memory pressure releases hidden windows' retained images.
    pub(crate) fn set_shown(&mut self, shown: bool) {
        self.shown = shown;
    }

    /// Drops the retained target (used under critical memory pressure for
    /// hidden windows).
    pub(crate) fn release_retained_target(&mut self) {
        self.frame.release_target();
    }

    /// Force the next rendered frame to draw in full into the retained image
    /// and mark it valid (ADR-0472 §2).
    pub(crate) fn keep_next_image(&mut self) {
        self.keep_image = true;
        self.frame.require_retained_image();
    }

    /// The valid retained working image and the stamp of the frame that last
    /// drew it (ADR-0472 §2); `None` when no valid retained image is held.
    pub(crate) fn snapshot_source(
        &self,
    ) -> Option<(&wgpu::Texture, wgpu::TextureFormat, (u32, u32), FrameStamp)> {
        self.frame.snapshot_source()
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

    /// The retained image the window shows, when one is allocated.
    #[cfg(feature = "testing")]
    pub(crate) fn retained_texture(&self) -> Option<&wgpu::Texture> {
        self.frame.retained_texture()
    }

    /// Drops the retained image and hands its charge to `ledger`: a slot being
    /// detached.
    pub(crate) fn release_images(&mut self, ledger: &mut crate::resources::memory::MemoryLedger) {
        self.frame.release_target();
        self.frame.settle_memory(ledger);
    }

    /// Releases the retained target and marks a full repaint owed after a late
    /// browser WebGPU error-scope answer reports a fault for an already settled
    /// frame (ADR-0460 §1, §3; ADR-0464 §2).
    pub(crate) fn reset_after_late_fault(
        &mut self,
        ledger: Option<&mut crate::resources::memory::MemoryLedger>,
    ) {
        self.frame.reset_after_late_fault(ledger);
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

    /// What the image the slot drew last lacks that its next frame may draw.
    pub(crate) const fn owes_redraw(&self) -> Option<RedrawOwed> {
        self.frame.owes_redraw()
    }

    /// The surface the slot holds; `None` while it is released.
    pub(crate) fn surface(&self) -> Option<&wgpu::Surface<'static>> {
        self.lease.surface().map(HeldSurface::surface)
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
        self.unconfigure();
        if !self.lease.has_surface() {
            return Ok(());
        }
        if let Err(error) = presentable(gpu, &self.lease) {
            self.lease.release();
            self.layers = None;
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
        self.compose_of(|| surface.layers(gpu.adapter));
        let PendingSurface { lease, target, .. } = surface;
        self.lease = lease;
        self.target = target;
        self.configure(gpu)
    }

    /// Hold the window's `layers` for the swap chains to come; none where the window
    /// refused to show one before.
    pub(crate) fn compose_of(&mut self, layers: impl FnOnce() -> Option<LayeredChains>) {
        self.layers = if self.layers_refused { None } else { layers() };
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
        if let Some(surface_settings) = self.surface_settings.as_mut() {
            if surface_settings.color.request() == self.color {
                return Ok(());
            }
            if self.color.requested == SurfaceColor::Srgb8
                && surface_settings.color.requested() == SurfaceColor::Srgb8
            {
                surface_settings.color.set_display(Some(display));
                return Ok(());
            }
        }
        self.configure(gpu)
    }

    /// Takes up what the window does with its native views now, before a frame: the first one it
    /// holds has its surface configured with alpha, and the last one gone without (ADR-0577 §3).
    ///
    /// # Errors
    /// As [`Self::configure`]; the surface then keeps the configuration it had, and the views are
    /// not shown on it. The next frame does not ask again: the surface offers what it did.
    pub(crate) fn fit_native_views(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        let layer = self.target.native_view_layer();
        let before = std::mem::replace(&mut self.native_views, layer);
        if before.is_some() && layer.is_some() && before != layer {
            // The picture on the screen has holes for the views, or none, and no damage says so.
            self.frame.mark_full_repaint();
        }
        // A window that shows a material has the alpha already, and in 8 bits the format too.
        let is_fit = self.may_show_material && self.color.requested == SurfaceColor::Srgb8;
        if before.is_some() == layer.is_some() || is_fit || self.surface_settings.is_none() {
            return Ok(());
        }
        self.configure(gpu)
    }

    /// The stripes of the window's pixels stand in `order` from now on (ADR-0528 §4).
    pub(crate) fn set_subpixels(&mut self, order: Option<SubpixelOrder>) {
        if std::mem::replace(&mut self.subpixels, order) != order {
            self.frame.mark_full_repaint();
        }
    }

    /// The stripes the window's text may take: none where a blit mixes the channels on their
    /// way to the display.
    pub(crate) fn stripes(&self) -> Option<SubpixelOrder> {
        let unmixed = self
            .surface_settings
            .as_ref()
            .is_some_and(SurfaceSettings::shows_channels_unmixed);
        self.subpixels.filter(|_| unmixed)
    }

    /// The headroom over SDR white the held configuration samples images and
    /// tone-maps for; `None` while the slot is unconfigured.
    pub(crate) fn headroom(&self) -> Option<f32> {
        self.surface_settings
            .as_ref()
            .map(|surface_settings| surface_settings.color.headroom())
    }

    /// Hold `latency` frames ahead of the display from the next configuration,
    /// which happens now for a configured surface.
    pub(crate) fn set_frame_latency(&mut self, gpu: &SlotDevice<'_>, latency: FrameLatency) {
        let Some(surface_settings) = self.surface_settings.as_ref() else {
            self.latency = latency;
            return;
        };
        if surface_settings.chain.config.desired_maximum_frame_latency == latency.frames() {
            self.latency = latency;
            return;
        }
        let mut config = surface_settings.chain.config.clone();
        config.desired_maximum_frame_latency = latency.frames();
        let reconfigure_outcome = self.reconfigure(gpu, config, self.swap.clone());
        // Committed once the surface took it, as a resize is.
        self.latency = latency;
        let mode = reconfigure_outcome.config.present_mode;
        self.commit(reconfigure_outcome);
        // At once, not only with the next present: a change back before that one
        // would leave its host without word of what the chain gave meanwhile.
        if let Some(surface) = self.lease.surface().map(HeldSurface::surface) {
            let host_waits = self.lease.host_waits();
            crate::surface::swap_chain::tell_host(
                &*self.target,
                surface,
                latency,
                mode,
                host_waits,
            );
        }
    }

    /// Ask for `mode` from now on (ADR-0462 §1). The request is the slot's
    /// whatever it resolves to, so the grant of the next frame names it; a
    /// configured surface is configured again only when the mode resolves to
    /// another present mode than the one it holds. The request is committed
    /// with the configuration the surface took, so a configure that unwinds
    /// leaves the grant naming the request the held mode was resolved for.
    pub(crate) fn set_swap_mode(&mut self, gpu: &SlotDevice<'_>, mode: SwapMode) {
        let mut swap = self.swap.clone();
        swap.set_requested(mode);
        let Some(surface_settings) = self.surface_settings.as_ref() else {
            self.swap = swap;
            return;
        };
        let resolved = swap.resolve(
            surface_settings.chain.modes.pacing,
            &surface_settings.chain.modes.offered,
        );
        if resolved == surface_settings.chain.config.present_mode {
            self.swap = swap;
            return;
        }
        let mut config = surface_settings.chain.config.clone();
        config.present_mode = resolved;
        let reconfigure_outcome = self.reconfigure(gpu, config, swap);
        self.commit(reconfigure_outcome);
    }

    /// Draw `overlays` after composition on this window slot from now on
    /// (ADR-0459 §4).
    pub(crate) fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) {
        self.frame.set_debug_overlays(overlays);
    }

    /// The post-composition debug overlays enabled on this window slot.
    pub(crate) const fn debug_overlays(&self) -> flui_foundation::DebugOverlays {
        self.frame.debug_overlays()
    }

    /// What the slot's frames present with now: the mode asked for and the
    /// mode the held surface is configured with (ADR-0462 §3); `None` while the
    /// slot holds no configured surface.
    pub(crate) fn present_grant(&self) -> Option<PresentGrant> {
        self.lease.surface()?;
        let surface_settings = self.surface_settings.as_ref()?;
        Some(self.swap.grant(
            surface_settings.chain.config.present_mode,
            surface_settings.chain.modes.pacing,
        ))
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
        self.surface_settings.as_ref().map(SurfaceSettings::target)
    }

    /// The formats the next frame draws in and presents to; `None` while the
    /// slot is not configured.
    pub(crate) fn formats(&self) -> Option<SlotFormats> {
        self.surface_settings
            .as_ref()
            .map(|surface_settings| SlotFormats {
                working: surface_settings.color.working_format(),
                presented: surface_settings.chain.config.format,
            })
    }

    /// Marks bounds owed by newly registered external textures on this
    /// window's damage tracker (ADR-0463 §3).
    pub(crate) fn mark_owed_pixel_rects(
        &mut self,
        rects: &[flui_foundation::geometry::Rect<i32>],
        surface: (u32, u32),
    ) {
        self.frame.mark_owed_pixel_rects(rects, surface);
    }

    /// The formats the slot's frames will draw in and present to once it is
    /// configured, read from the surface's capabilities before any size is
    /// known; `None` while it holds no surface or its colour cannot be
    /// resolved. It resolves the colour as [`derive_surface_config`] does,
    /// without that function's warnings, which the first configure logs once
    /// (ADR-0256 §1).
    pub(crate) fn expected_formats(&self, gpu: &SlotDevice<'_>) -> Option<SlotFormats> {
        let surface = self.lease.surface()?.surface();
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
    fn offer(&self, surface: &wgpu::Surface<'_>, adapter: &wgpu::Adapter) -> Arc<SurfaceOffer> {
        let made = || {
            let window = self.layers.as_ref().and_then(LayeredChains::window);
            let window = window.or_else(|| self.surface()).unwrap_or(surface);
            Arc::new(SurfaceOffer {
                capabilities: surface.get_capabilities(adapter),
                hdr: window.display_hdr_info(adapter),
                working_renderable: crate::surface::color::is_working_format_renderable(adapter),
            })
        };
        #[cfg(feature = "testing")]
        let offer = (self.doubles.offered.as_ref()).map_or_else(made, Arc::clone);
        #[cfg(not(feature = "testing"))]
        let offer = made();
        if self.native_views.is_some() {
            Arc::new(offer.without_two_bit_alpha())
        } else {
            offer
        }
    }

    /// Configure the held surface at the slot's size from its own
    /// capabilities; nothing while it has no size or no surface.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] when the size is over the device's
    /// limit, which leaves the slot unconfigured; a configuration error.
    fn configure(&mut self, gpu: &SlotDevice<'_>) -> Result<()> {
        let (Some(_), Some((width, height))) = (self.lease.surface(), self.size) else {
            return Ok(());
        };
        // Every configuration checks the size against the device it is made
        // on: a rebuilt device's limit can be below the size an older one
        // took, and the slot then stays unconfigured until a resize fits.
        let max = gpu.device.limits().max_texture_dimension_2d;
        if width > max || height > max {
            return Err(Error::InvalidTargetSize { width, height });
        }
        let added = self.layers.as_mut().and_then(LayeredChains::add);
        if added.is_none() && self.lease.surface().is_some_and(HeldSurface::is_on_window) {
            // The window takes a swap chain of its own only without the layers.
            self.layers = None;
        }
        let Some(held) = added.as_ref().or_else(|| self.lease.surface()) else {
            return Ok(());
        };
        let surface = held.surface();
        let offer = self.offer(surface, gpu.adapter);
        let modes = ModeOffer {
            pacing: self.lease.pacing(),
            offered: offer.capabilities.present_modes.clone(),
        };
        let (config, color) = derive_surface_config(
            &offer,
            self.swap.resolve(modes.pacing, &modes.offered),
            width,
            height,
            self.latency,
            self.color,
            self.may_show_material || self.native_views.is_some(),
        )?;
        #[cfg(feature = "testing")]
        let skip_configure = self.doubles.is_surface_scripted;
        #[cfg(not(feature = "testing"))]
        let skip_configure = false;
        let (config, swap) = if skip_configure {
            (config, self.swap.clone())
        } else {
            configure_falling(
                surface,
                gpu.device,
                config,
                self.swap.clone(),
                &modes,
                #[cfg(all(test, feature = "testing"))]
                self.doubles.configure_script.as_ref(),
            )
        };
        self.present_through(added);
        self.swap = swap;
        self.surface_settings = Some(SurfaceSettings {
            chain: HeldChain::new(config, modes),
            extent: (width, height),
            settling: Settling::over(),
            color,
            owed_configures: OwedConfigures::on(gpu.adapter.get_info().backend),
        });
        self.frame.surface_changed();
        Ok(())
    }
}

/// Whether the context's adapter presents to the surface `lease` holds.
fn presentable(gpu: &SlotDevice<'_>, lease: &SurfaceLease<HeldSurface>) -> Result<()> {
    #[cfg(test)]
    if gpu.any_surface && lease.surface().is_some() {
        return Ok(());
    }
    match lease.surface() {
        Some(held) if gpu.adapter.is_surface_supported(held.surface()) => Ok(()),
        Some(_) | None => Err(Error::IncompatibleSurface),
    }
}

#[cfg(feature = "testing")]
impl WindowSlot {
    /// Whether the held configuration's frames render into the retained
    /// target; an unconfigured slot's do not.
    fn needs_intermediate(&self) -> bool {
        self.surface_settings
            .as_ref()
            .is_some_and(SurfaceSettings::needs_intermediate)
    }

    /// The damage each present since the last call was handed, in order.
    pub(crate) fn take_presented_damage(&mut self) -> Vec<PresentDamage> {
        std::mem::take(&mut self.doubles.presented_damage)
    }

    /// As [`FrameProtocol::pin_region_shape`].
    pub(crate) fn pin_region_shape(
        &mut self,
        shape: Option<crate::frame::region_cost::RegionShape>,
    ) {
        self.frame.pin_region_shape(shape);
    }

    /// Replaces the scripted acquisition sequence.
    pub(crate) fn set_acquire_script(&mut self, answers: impl Into<AcquireScript>) {
        self.doubles.acquire_answers = Some(answers.into());
    }

    /// The last scripted swapchain texture presented by this slot.
    pub(crate) fn last_presented(&self) -> Option<&wgpu::Texture> {
        self.doubles.last_presented.as_ref()
    }

    /// Whether the next frame of an unchanged scene would render.
    pub(crate) fn needs_frame(&self) -> bool {
        self.frame.plan(self.needs_intermediate()) != crate::frame::damage::FramePlan::Skip
    }
}

#[cfg(all(test, feature = "testing"))]
impl WindowSlot {
    /// What each frame drawn to the surface since the last call cleared to,
    /// in order.
    pub(crate) fn take_presented_clears(&mut self) -> Vec<crate::device::clear::ClearColor> {
        std::mem::take(&mut self.doubles.presented_clears)
    }

    /// The slot as if attached for a window that can draw a material: its
    /// next configuration asks for premultiplied alpha where offered.
    pub(crate) fn showing_material(mut self) -> Self {
        self.may_show_material = true;
        self
    }

    /// The alpha mode of the held configuration; `None` while unconfigured.
    pub(crate) fn configured_alpha_mode(&self) -> Option<wgpu::CompositeAlphaMode> {
        self.surface_settings
            .as_ref()
            .map(|surface_settings| surface_settings.chain.config.alpha_mode)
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
        self.surface_settings
            .as_ref()
            .map(|surface_settings| surface_settings.color.granted())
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
        self.unconfigure();
        self.configure(gpu)
    }

    /// The slot as if the window's host composed it of layers, which `source`
    /// makes. The surface held so far stays the one the window shows.
    pub(crate) fn on_layers(
        mut self,
        source: impl crate::surface::layers::LayerSource + 'static,
    ) -> Self {
        self.layers = Some(LayeredChains::from_source(source));
        self
    }

    /// A surface on a layer the slot does not come to hold, as one whose configure
    /// unwound.
    pub(crate) fn add_a_layer(&mut self) -> Option<HeldSurface> {
        self.layers.as_mut().and_then(LayeredChains::add)
    }

    /// Ask for `mode` from the next configuration on, configuring nothing.
    pub(crate) fn request_swap_mode(&mut self, mode: SwapMode) {
        self.swap.set_requested(mode);
    }

    /// The present mode of the held configuration; `None` while unconfigured.
    pub(crate) fn configured_present_mode(&self) -> Option<wgpu::PresentMode> {
        self.surface_settings
            .as_ref()
            .map(|surface_settings| surface_settings.chain.config.present_mode)
    }
}
