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

use flui_foundation::FrameStamp;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PresentGrant, SwapMode};
use flui_layer::{DamageRegion, Scene};
use flui_platform::{DisplayColor, FramePacing, SubpixelOrder, SurfaceTarget};

#[cfg(feature = "testing")]
use crate::surface::scripted::{AcquireScript, ScriptedAcquire};
use crate::{
    blit::SurfaceBlitter,
    device::color::{ColorRequest, OutputEncoding, ResolvedSurfaceColor, SurfaceColor},
    error::{Error, Result},
    frame::present_damage::PresentDamage,
    frame::protocol::FrameProtocol,
    frame::{PresentOutcome, RedrawOwed},
    painter::FramePainter,
    resources::glyph_atlas::FontSource,
    surface::factory::PendingSurface,
    surface::layers::{DRAWN_WITHIN, HeldSurface, LayeredChains, wait_for_gpu},
    surface::lease::SurfaceLease,
    surface::pacing::{FrameLatency, SwapChoice},
    surface::present::{
        Acquired, OwedConfigures, SurfaceAcquireBackend, SurfaceAcquireOutcome, SwapchainFrame,
        acquire_surface_texture_with,
    },
};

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

/// The configuration a surface was given.
struct Configured {
    config: wgpu::SurfaceConfiguration,
    /// The size of the window's frames, at the top left corner of a swap chain
    /// that may be larger (ADR-0500).
    extent: (u32, u32),
    /// Whether that size is still changing.
    settling: Settling,
    color: ResolvedSurfaceColor,
    supports_copy_src: bool,
    /// The configures the surface is owed for the images it lent. They are
    /// this configuration's: one derived again from the surface's
    /// capabilities starts unanswered, and a released surface leaves none.
    owed_configures: OwedConfigures,
    /// The presents the swap chain of this configuration made: each configure
    /// makes a new one.
    presents: u64,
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
        (self.color.working_format(), self.extent)
    }

    /// The size of the swap chain's textures.
    fn chain(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// The size of the swap chain to make for a window on layers that takes `size`;
    /// `None` where the one held serves it. Sides are at most `max`.
    ///
    /// The first change after a rest is most often the only one (maximized,
    /// restored, snapped) and gets a chain of that size. One that follows it is a
    /// drag's: its chain has room for the next, and serves until the window
    /// outgrows it or it is far too large for the window.
    fn chain_on_resize(&self, size: (u32, u32), max: u32) -> Option<(u32, u32)> {
        let held = self.chain();
        if self.settling.is_over() {
            return (held != size).then_some(size);
        }
        let room = (side_with_room(size.0, max), side_with_room(size.1, max));
        let texels = |(width, height): (u32, u32)| u64::from(width) * u64::from(height);
        let serves = size.0 <= held.0 && size.1 <= held.1 && texels(held) <= 2 * texels(room);
        (!serves).then_some(room)
    }

    /// Whether each channel of a frame reaches the display as it was drawn, with no
    /// conversion that makes it from all three.
    fn shows_channels_unmixed(&self) -> bool {
        self.color.output() == OutputEncoding::Identity
    }

    /// Whether a frame renders into the retained target and reaches the
    /// surface through the presentation blit.
    fn needs_intermediate(&self) -> bool {
        !self.supports_copy_src
            || self.color.output() != OutputEncoding::Identity
            || self.extent != self.chain()
    }
}

/// What a configure of a slot's surface came to, for the slot to commit.
struct Reconfigured {
    config: wgpu::SurfaceConfiguration,
    swap: SwapChoice,
    /// The surface that took it, where it is a new one on a layer of the window
    /// (ADR-0500); `None` for the one the slot holds.
    surface: Option<HeldSurface>,
}

/// How far a window's size is from counting as settled, in presents still to be
/// made at it (ADR-0500).
#[derive(Clone, Copy)]
struct Settling(u32);

impl Settling {
    /// A third of a second to a half on the usual displays, longer than the pauses
    /// inside one drag of an edge.
    const PRESENTS: u32 = 30;

    /// A size nothing changed yet, or not for a while.
    const fn over() -> Self {
        Self(0)
    }

    /// The size just changed.
    const fn from_now() -> Self {
        Self(Self::PRESENTS)
    }

    const fn is_over(self) -> bool {
        self.0 == 0
    }

    fn count_present(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }
}

/// The side of a swap chain for a window's `side` that is still changing, up to
/// `max`: a quarter more, so a drag that grows a window needs a new chain once in
/// a quarter of its size and not at every step.
const fn side_with_room(side: u32, max: u32) -> u32 {
    let room = side.saturating_add(side / 4).saturating_add(63) / 64 * 64;
    if room < max { room } else { max }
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
    configured: Option<Configured>,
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
    /// Whether the held surface logged that it cannot show a transparent
    /// background; a surface attached after a release logs it again.
    background_downgrade_warned: bool,
    /// What each acquire answers instead of the surface, in a test of a
    /// surface no GPU presents to.
    #[cfg(feature = "testing")]
    pub(crate) acquire_answers: Option<AcquireScript>,
    /// The damage each present was handed, in order, kept for a test.
    #[cfg(feature = "testing")]
    presented_damage: Vec<PresentDamage>,
    /// The last scripted swapchain texture presented by this slot, kept for
    /// readback in `flui_engine::testing`.
    #[cfg(feature = "testing")]
    last_presented: Option<wgpu::Texture>,
    /// Whether `lease` is a placeholder from another `wgpu::Instance` (the
    /// no-op factory paired with a hardware `HeadlessRenderer` device), so
    /// reconfigures skip `wgpu::Surface::configure`.
    #[cfg(feature = "testing")]
    scripted_only_surface: bool,
    /// What each frame drawn to the surface cleared to, in order, kept for a
    /// test.
    #[cfg(all(test, feature = "testing"))]
    presented_clears: Vec<crate::device::clear::ClearColor>,
    /// What the surface offers instead of what the adapter reports, in a test
    /// of a configuration the no-op adapter cannot offer (an HDR pair).
    #[cfg(feature = "testing")]
    pub(crate) offered: Option<Arc<SurfaceOffer>>,
    /// Make the next configure of a configured surface panic, in a test.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) panic_in_next_configure: bool,
    /// What each configure in a mode other than `Fifo` answers instead of the
    /// device, in a test; `None` keeps the device's answer.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) configure_script: Option<crate::surface::scripted::ScriptedConfigure>,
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
        let PendingSurface { lease, target, .. } = surface;
        Ok(Self {
            lease,
            layers,
            layers_refused: false,
            target,
            size: None,
            configured: None,
            color: ColorRequest {
                requested: color,
                display,
            },
            subpixels: None,
            latency,
            swap: SwapChoice::new(swap_mode),
            frame: FrameProtocol::new(),
            shown: true,
            keep_image: false,
            may_show_material,
            background_downgrade_warned: false,
            #[cfg(feature = "testing")]
            acquire_answers: None,
            #[cfg(feature = "testing")]
            presented_damage: Vec::new(),
            #[cfg(feature = "testing")]
            last_presented: None,
            #[cfg(feature = "testing")]
            scripted_only_surface: false,
            #[cfg(all(test, feature = "testing"))]
            presented_clears: Vec::new(),
            #[cfg(feature = "testing")]
            offered: None,
            #[cfg(all(test, feature = "testing"))]
            panic_in_next_configure: false,
            #[cfg(all(test, feature = "testing"))]
            configure_script: None,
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
        let PendingSurface { lease, target, .. } = surface;
        Self {
            lease,
            layers: None,
            layers_refused: false,
            target,
            size: Some(size),
            configured: Some(Configured {
                config,
                extent: size,
                settling: Settling::over(),
                color,
                supports_copy_src: false,
                owed_configures: OwedConfigures::on(wgpu::Backend::Vulkan),
                presents: 0,
                modes: ModeOffer {
                    pacing: FramePacing::Display,
                    offered: vec![wgpu::PresentMode::Fifo],
                },
            }),
            color: color.request(),
            subpixels: None,
            latency: FrameLatency::default(),
            swap: SwapChoice::default(),
            frame: FrameProtocol::new(),
            shown: true,
            keep_image: false,
            may_show_material: false,
            background_downgrade_warned: false,
            acquire_answers: Some(answers),
            presented_damage: Vec::new(),
            last_presented: None,
            scripted_only_surface: false,
            #[cfg(all(test, feature = "testing"))]
            presented_clears: Vec::new(),
            offered: None,
            #[cfg(all(test, feature = "testing"))]
            panic_in_next_configure: false,
            #[cfg(all(test, feature = "testing"))]
            configure_script: None,
        }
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
        let answers: AcquireScript = answers.into();
        let (config, supports_copy_src, color) = derive_surface_config(
            &offer,
            wgpu::PresentMode::Fifo,
            size.0,
            size.1,
            FrameLatency::default(),
            request,
            false,
        )?;
        let PendingSurface { lease, target, .. } = surface;
        Ok(Self {
            lease,
            layers: None,
            layers_refused: false,
            target,
            size: Some(size),
            configured: Some(Configured {
                config,
                extent: size,
                settling: Settling::over(),
                color,
                supports_copy_src,
                owed_configures: OwedConfigures::on(wgpu::Backend::Vulkan),
                presents: 0,
                modes: ModeOffer {
                    pacing: FramePacing::Display,
                    offered: vec![wgpu::PresentMode::Fifo],
                },
            }),
            color: request,
            subpixels: None,
            latency: FrameLatency::default(),
            swap: SwapChoice::default(),
            frame: FrameProtocol::new(),
            shown: true,
            keep_image: false,
            may_show_material: false,
            background_downgrade_warned: false,
            acquire_answers: Some(answers),
            presented_damage: Vec::new(),
            last_presented: None,
            scripted_only_surface: true,
            #[cfg(all(test, feature = "testing"))]
            presented_clears: Vec::new(),
            offered: Some(offer),
            #[cfg(all(test, feature = "testing"))]
            panic_in_next_configure: false,
            #[cfg(all(test, feature = "testing"))]
            configure_script: None,
        })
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

    /// Give the window's frames `size` device pixels, both sides positive and
    /// within the device's limit.
    ///
    /// On layers most sizes of a drag configure nothing: [`Configured::chain_on_resize`]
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
        if self.size == Some(size) && self.configured.is_some() {
            return Ok(());
        }
        let Some(configured) = self.configured.as_ref() else {
            self.size = Some(size);
            return self.configure(gpu);
        };
        let chain = if self.layers.is_some() {
            configured.chain_on_resize(size, max)
        } else {
            Some(size)
        };
        if let Some(chain) = chain {
            let mut config = configured.config.clone();
            (config.width, config.height) = chain;
            let reconfigured = self.reconfigure(gpu, config, self.swap.clone());
            self.commit(reconfigured);
        }
        // After the surface took it: a configure that unwinds leaves the slot at
        // its old size, so the retry configures again.
        self.size = Some(size);
        if let Some(configured) = self.configured.as_mut() {
            configured.extent = size;
            configured.settling = Settling::from_now();
        }
        self.frame.surface_changed();
        Ok(())
    }

    /// Make the swap chain anew at the window's size once that size settled, so
    /// a chain made with room for a drag is not kept after it.
    fn fit_chain(&mut self, gpu: &SlotDevice<'_>) {
        let Some(configured) = self.configured.as_ref() else {
            return;
        };
        if self.layers.is_none()
            || configured.chain() == configured.extent
            || !configured.settling.is_over()
        {
            return;
        }
        let mut config = configured.config.clone();
        (config.width, config.height) = configured.extent;
        let reconfigured = self.reconfigure(gpu, config, self.swap.clone());
        self.commit(reconfigured);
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
    ) -> Reconfigured {
        let unchanged = |config, swap| Reconfigured {
            config,
            swap,
            surface: None,
        };
        if self.configured.is_none() || !self.lease.has_surface() {
            return unchanged(config, swap);
        }
        #[cfg(all(test, feature = "testing"))]
        assert!(
            !std::mem::take(&mut self.panic_in_next_configure),
            "injected panic in a surface configure"
        );
        #[cfg(feature = "testing")]
        if self.scripted_only_surface {
            return unchanged(config, swap);
        }
        let added = self.layers.as_mut().and_then(LayeredChains::add);
        let (Some(held), Some(configured)) = (
            added.as_ref().or_else(|| self.lease.surface()),
            self.configured.as_ref(),
        ) else {
            return unchanged(config, swap);
        };
        let (config, swap) = configure_falling(
            held.surface(),
            gpu.device,
            config,
            swap,
            &configured.modes,
            #[cfg(all(test, feature = "testing"))]
            self.configure_script.as_ref(),
        );
        Reconfigured {
            config,
            swap,
            surface: added,
        }
    }

    /// Hold what a configure came to; the next frame repaints in full, since a
    /// reconfigured swapchain is a new one, which has made no present and may hold
    /// none of the pixels shown.
    fn commit(&mut self, reconfigured: Reconfigured) {
        let Reconfigured {
            config,
            swap,
            surface,
        } = reconfigured;
        self.present_through(surface);
        self.swap = swap;
        if let Some(configured) = self.configured.as_mut() {
            configured.config = config;
            configured.presents = 0;
            configured.owed_configures.configured();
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
        let refused = match &self.configure_script {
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
        self.configured = None;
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
            .configured
            .as_ref()
            .is_some_and(Configured::shows_channels_unmixed);
        self.subpixels.filter(|_| unmixed)
    }

    /// The headroom over SDR white the held configuration samples images and
    /// tone-maps for; `None` while the slot is unconfigured.
    pub(crate) fn headroom(&self) -> Option<f32> {
        self.configured
            .as_ref()
            .map(|configured| configured.color.headroom())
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
        let reconfigured = self.reconfigure(gpu, config, self.swap.clone());
        // Committed once the surface took it, as a resize is.
        self.latency = latency;
        let mode = reconfigured.config.present_mode;
        self.commit(reconfigured);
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
        let Some(configured) = self.configured.as_ref() else {
            self.swap = swap;
            return;
        };
        let resolved = swap.resolve(configured.modes.pacing, &configured.modes.offered);
        if resolved == configured.config.present_mode {
            self.swap = swap;
            return;
        }
        let mut config = configured.config.clone();
        config.present_mode = resolved;
        let reconfigured = self.reconfigure(gpu, config, swap);
        self.commit(reconfigured);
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

    /// The formats the next frame draws in and presents to; `None` while the
    /// slot is not configured.
    pub(crate) fn formats(&self) -> Option<SlotFormats> {
        self.configured.as_ref().map(|configured| SlotFormats {
            working: configured.color.working_format(),
            presented: configured.config.format,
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

    /// Render `scene`, the frame `frame` stamps, with `painter` (retargeted
    /// to [`Self::target_format`]) and present it, repainting at least
    /// `damage`; `timestamps` times the frame on the GPU and `clock` its
    /// steps (ADR-0459).
    ///
    /// # Errors
    /// The frame's acquire, render or submission error.
    #[expect(
        clippy::too_many_arguments,
        reason = "a frame's borrows: the slot's device, the context's painter, the scene, its damage and stamp, and what measures it"
    )]
    pub(crate) fn render(
        &mut self,
        gpu: &SlotDevice<'_>,
        (painter, offscreen): (&mut FramePainter, &mut SurfaceBlitter),
        scene: &Scene,
        damage: DamageRegion,
        frame: FrameStamp,
        timestamps: Option<&mut crate::device::timestamps::GpuTimestamps>,
        error_scopes: Option<&mut crate::device::error_scopes::FrameScopeCollector>,
        clock: &mut crate::device::phases::PhaseClock,
    ) -> Result<PresentOutcome> {
        self.frame.begin_frame();
        self.frame.apply_damage(damage);
        self.frame
            .select_font_source(painter, FontSource::Ordinary, false);
        self.present(
            gpu,
            painter,
            offscreen,
            scene,
            Some(frame),
            timestamps,
            error_scopes,
            clock,
        )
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
        font_reset: FontReset,
        clock: &mut crate::device::phases::PhaseClock,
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
        guard
            .0
            .present(gpu, painter, offscreen, scene, None, None, None, clock)
    }

    /// Present `scene`, the frame `frame` names (`None` for a scene lent
    /// outside the frames, which no report carries), handing the frame to the
    /// surface target with the present so the window's presentation report
    /// names it. `clock` times its steps; the acquisition is timed with the
    /// present, as the step that waits on the surface.
    ///
    /// The image a frame that unwinds was given is dropped once the unwind is caught:
    /// wgpu tells the swap chain of an image it gets back only on a thread that is not
    /// panicking, and Direct3D 12 counts one it is not told of for good, so later frames
    /// would be drawn to another buffer than the one their present shows.
    #[expect(
        clippy::too_many_arguments,
        reason = "a frame's borrows: the slot's device, the context's painter, the scene, its stamp, and what measures it"
    )]
    fn present(
        &mut self,
        gpu: &SlotDevice<'_>,
        painter: &mut FramePainter,
        offscreen: &mut SurfaceBlitter,
        scene: &Scene,
        frame: Option<FrameStamp>,
        timestamps: Option<&mut crate::device::timestamps::GpuTimestamps>,
        error_scopes: Option<&mut crate::device::error_scopes::FrameScopeCollector>,
        clock: &mut crate::device::phases::PhaseClock,
    ) -> Result<PresentOutcome> {
        let mut lent = None;
        let mut caught = FirstPanic::new();
        let drawn = caught.contain(|| {
            self.draw_and_present(
                &mut lent,
                gpu,
                painter,
                offscreen,
                scene,
                frame,
                timestamps,
                error_scopes,
                clock,
            )
        });
        drop(lent);
        caught.resume();
        drawn.expect("BUG: a contained call that did not return holds its panic")
    }

    /// The frame of [`Self::present`]. `lent` holds the image it was given until the
    /// frame presents it.
    #[expect(
        clippy::too_many_arguments,
        reason = "the arguments of `present`, and where the image stays while the frame draws"
    )]
    fn draw_and_present(
        &mut self,
        lent: &mut Option<SwapchainTexture>,
        gpu: &SlotDevice<'_>,
        painter: &mut FramePainter,
        offscreen: &mut SurfaceBlitter,
        scene: &Scene,
        frame: Option<FrameStamp>,
        timestamps: Option<&mut crate::device::timestamps::GpuTimestamps>,
        mut error_scopes: Option<&mut crate::device::error_scopes::FrameScopeCollector>,
        clock: &mut crate::device::phases::PhaseClock,
    ) -> Result<PresentOutcome> {
        use crate::device::phases::Phase;

        // A frame draws only to a surface the slot holds configured. The
        // acquisition below borrows both, so it is never asked of a slot that
        // lacks either.
        let (Some(_), Some(configured)) = (self.lease.surface(), self.configured.as_ref()) else {
            return Ok(PresentOutcome::NotShown);
        };
        let (working_format, size) = configured.target();
        let planned = configured.needs_intermediate() || self.keep_image;
        let plan_phase = Phase::Plan.span().entered();
        let plan_started = web_time::Instant::now();
        let at = painter.track_time();
        self.frame.complete_damage(scene, size, at);
        let skipped = self.frame.plan(planned) == crate::frame::damage::FramePlan::Skip;
        clock.since(Phase::Plan, plan_started);
        drop(plan_phase);
        if skipped {
            return Ok(PresentOutcome::NoDamage);
        }
        // Only for a frame that presents: a swap chain made anew shows nothing
        // until then. The frame is planned again below, over the new chain.
        self.fit_chain(gpu);
        let (Some(surface), Some(configured)) = (
            self.lease.surface().map(HeldSurface::surface),
            self.configured.as_mut(),
        ) else {
            return Ok(PresentOutcome::NotShown);
        };
        let needs_intermediate = configured.needs_intermediate() || self.keep_image;
        let stripes = self
            .subpixels
            .filter(|_| configured.shows_channels_unmixed());
        let acquire_phase = Phase::Present.span().entered();
        let acquire_started = web_time::Instant::now();
        // The frame owes the screen its damage from here on: an occluded
        // window's frame is `NotShown`, never `NoDamage`, so the caller keeps
        // the frame owed (ADR-0068 §1).
        let acquired = acquire_surface_texture_with(
            &mut Acquire {
                surface,
                config: &mut configured.config,
                presents: &mut configured.presents,
                swap: &mut self.swap,
                modes: &configured.modes,
                frame: &mut self.frame,
                gpu,
                #[cfg(feature = "testing")]
                answers: self.acquire_answers.as_mut(),
                #[cfg(feature = "testing")]
                scripted_only_surface: self.scripted_only_surface,
                #[cfg(all(test, feature = "testing"))]
                configure_script: self.configure_script.as_ref(),
            },
            &mut configured.owed_configures,
        );
        clock.since(Phase::Present, acquire_started);
        let (output, after_present) = match acquired {
            Ok(Acquired::Texture(output, after_present)) => {
                // Out of the unwind's reach before a subscriber runs.
                let drawn_into = lent.insert(output);
                drop(acquire_phase);
                (&*drawn_into, after_present)
            }
            Ok(Acquired::Occluded) => {
                drop(acquire_phase);
                return Ok(PresentOutcome::NotShown);
            }
            Err(error) => {
                // Release the dead surface before closing the tracing span
                // (user subscriber code) so an unwind leaves no stale lease.
                // A surface is made on the thread the window system serves,
                // which the executor may not be on, so the owner makes the
                // replacement with its factory and sends it in a `Restore`
                // (ADR-0305 §2, §8).
                if matches!(error, Error::SurfaceReplacementNeeded) {
                    self.release();
                }
                drop(acquire_phase);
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
            scene.background(),
            configured.config.alpha_mode,
            &mut self.background_downgrade_warned,
        );
        #[cfg(all(test, feature = "testing"))]
        self.presented_clears.push(clear);
        let mut steps = SwapchainFrame {
            painter,
            offscreen,
            output: configured.color.output(),
            stripes,
            scene,
            clear,
        };
        let (damage, owed) = self.frame.run(
            plan,
            &domain,
            crate::frame::protocol::FrameTarget {
                output: Some(crate::frame::protocol::FrameOutput {
                    view: &view,
                    texture: output.texture(),
                }),
                size,
                format: working_format,
            },
            &mut steps,
            crate::frame::protocol::FrameMeasure {
                timestamps: timestamps.zip(frame.map(|frame| frame.epoch)),
                error_scopes: error_scopes.as_deref_mut(),
                clock,
            },
        )?;
        let SwapchainFrame {
            painter, offscreen, ..
        } = steps;
        let present_phase = Phase::Present.span().entered();
        let present_started = web_time::Instant::now();
        tracing::trace!(
            target: "flui.gpu",
            event = "present_ready",
            "a frame is drawn, its present follows"
        );
        // A frame on a layer the window does not show yet is seen once it does: `presented`
        // tells the host then.
        if !self.layers.as_ref().is_some_and(LayeredChains::is_waiting) {
            self.target
                .before_shown(&|| wait_for_gpu(gpu.device, Some(DRAWN_WITHIN)));
        }
        // The platform's frame-pacing signal, strictly before the present and only
        // for a frame that presents, with no code of others between them: a host
        // counts the present as made.
        if configured.presents == 0 {
            let host_waits = self.lease.host_waits();
            crate::surface::swap_chain::tell_host(
                &*self.target,
                surface,
                self.latency,
                configured.config.present_mode,
                host_waits,
            );
        }
        self.target.pre_present_notify(
            frame,
            crate::surface::swap_chain::swap_chain_statistics(surface, configured.presents),
        );
        configured.presents = configured.presents.saturating_add(1);
        configured.settling.count_present();
        #[cfg(feature = "testing")]
        self.presented_damage.push(damage);
        let output = lent
            .take()
            .expect("BUG: a frame that drew holds the image it was given");
        // A present's failure names no present mode, whatever mode the surface
        // holds, so it is never a refusal of the mode (ADR-0462 §1): it takes
        // the path a `Fifo` present's failure takes.
        #[cfg(feature = "testing")]
        {
            self.last_presented = output.present(gpu.queue, &damage);
        }
        #[cfg(not(feature = "testing"))]
        output.present(gpu.queue, &damage);
        clock.since(Phase::Present, present_started);
        drop(present_phase);
        #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
        crate::device::tracy::mark_presented_frame();
        tracing::trace!(
            target: "flui.gpu",
            event = "present_submitted",
            "surface frame submitted and presented"
        );
        owed.paid();
        if self.frame.is_retained_valid() {
            if let Some(stamp) = frame {
                self.frame.set_retained_frame(stamp);
            }
            self.keep_image = false;
        }
        // The presented frame settles what its acquisition left owed. A
        // configure owes a repaint nothing else asks for: present the same
        // scene again, at most once (the episode is answered). The second
        // pass is the same frame's: its counters add to this one's.
        let configured_again = after_present.settle(&mut Acquire {
            surface,
            config: &mut configured.config,
            presents: &mut configured.presents,
            swap: &mut self.swap,
            modes: &configured.modes,
            frame: &mut self.frame,
            gpu,
            #[cfg(feature = "testing")]
            answers: self.acquire_answers.as_mut(),
            #[cfg(feature = "testing")]
            scripted_only_surface: self.scripted_only_surface,
            #[cfg(all(test, feature = "testing"))]
            configure_script: self.configure_script.as_ref(),
        });
        if configured_again {
            // The second pass is timed on this draw's clock: the render call
            // the executor times holds both passes.
            return self.present(
                gpu,
                painter,
                offscreen,
                scene,
                frame,
                None,
                error_scopes,
                clock,
            );
        }
        if let (Some(layers), Some(held)) = (self.layers.as_mut(), self.lease.surface())
            && !layers.presented(held, gpu.device, &*self.target)
        {
            // Nobody saw this frame: it is owed again, in full.
            self.leave_layers(gpu)?;
            return Ok(PresentOutcome::NotShown);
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
        #[cfg(feature = "testing")]
        if let Some(offered) = &self.offered {
            return Arc::clone(offered);
        }
        let window = self.layers.as_ref().and_then(LayeredChains::window);
        let window = window.or_else(|| self.surface()).unwrap_or(surface);
        Arc::new(SurfaceOffer {
            capabilities: surface.get_capabilities(adapter),
            hdr: window.display_hdr_info(adapter),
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
        let (config, supports_copy_src, color) = derive_surface_config(
            &offer,
            self.swap.resolve(modes.pacing, &modes.offered),
            width,
            height,
            self.latency,
            self.color,
            self.may_show_material,
        )?;
        #[cfg(feature = "testing")]
        let skip_configure = self.scripted_only_surface;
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
                self.configure_script.as_ref(),
            )
        };
        self.present_through(added);
        self.swap = swap;
        self.configured = Some(Configured {
            config,
            extent: (width, height),
            settling: Settling::over(),
            color,
            supports_copy_src,
            presents: 0,
            owed_configures: OwedConfigures::on(gpu.adapter.get_info().backend),
            modes,
        });
        self.frame.surface_changed();
        Ok(())
    }
}

/// Configure `surface` with `config` and answer the configuration the surface
/// took with the slot's choice after it, for the caller to commit: an unwind
/// in here leaves the caller's configuration and choice as they were, both
/// still what the surface holds.
///
/// A surface that refuses the configuration's present mode (wgpu names the
/// mode in its error) loses that mode for the slot's life, and the slot
/// configures the next mode of its row, down to `Fifo` (ADR-0462 §1). Any
/// other failure (a lost, outdated or otherwise invalid surface) is not the
/// mode's: the mode stays, and the configure is made once more outside the
/// scope, so its failure takes the path a `Fifo` configure's takes.
///
/// wgpu hands a failed configure to the device's error sink, so a mode other
/// than `Fifo` is configured inside a validation scope, which takes the error
/// before the uncaptured handler can: a refused mode is never a frame's
/// fault (ADR-0460). A `Fifo` configure is the end of the row and is not
/// scoped.
fn configure_falling(
    surface: &wgpu::Surface<'static>,
    device: &wgpu::Device,
    mut config: wgpu::SurfaceConfiguration,
    mut swap: SwapChoice,
    modes: &ModeOffer,
    #[cfg(all(test, feature = "testing"))] script: Option<
        &crate::surface::scripted::ScriptedConfigure,
    >,
) -> (wgpu::SurfaceConfiguration, SwapChoice) {
    loop {
        let mode = config.present_mode;
        if mode == wgpu::PresentMode::Fifo {
            surface.configure(device, &config);
            return (config, swap);
        }
        let failure = configure_in_scope(device, || surface.configure(device, &config));
        #[cfg(all(test, feature = "testing"))]
        let failure = match script {
            Some(script) => script.answer(mode),
            None => failure,
        };
        match failure {
            None => return (config, swap),
            Some(error) if refuses_present_mode(&error) => fall(&mut swap, modes, &mut config),
            Some(_) => {
                surface.configure(device, &config);
                return (config, swap);
            }
        }
    }
}

/// Whether `error` is the surface refusing the configuration's present mode:
/// wgpu names the mode (`Requested present mode … is not in the list of
/// supported present modes`). A lost, outdated or invalid surface answers
/// another error, and so does a present, whatever mode the surface holds.
fn refuses_present_mode(error: &wgpu::Error) -> bool {
    matches!(
        error,
        wgpu::Error::Validation { description, .. } if description.contains("present mode")
    )
}

/// Drop the mode `config` holds, which the surface refused, and move `config`
/// to the next mode of the slot's row. Both are moved before the warning,
/// whose subscriber is code the slot does not own.
fn fall(swap: &mut SwapChoice, modes: &ModeOffer, config: &mut wgpu::SurfaceConfiguration) {
    let refused = config.present_mode;
    let dropped = swap.refuse(refused);
    config.present_mode = swap.resolve(modes.pacing, &modes.offered);
    if dropped {
        tracing::warn!(
            target: "flui.gpu",
            event = "present_mode_refused",
            ?refused,
            next = ?config.present_mode,
            "the surface refused a present mode; the slot falls to the next for the rest of its life"
        );
    }
}

/// What `device` answered `call` with: the validation error a scope took
/// before the device's uncaptured handler could, or `None`.
#[cfg(not(target_arch = "wasm32"))]
fn configure_in_scope(device: &wgpu::Device, call: impl FnOnce()) -> Option<wgpu::Error> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    call();
    pollster::block_on(scope.pop())
}

/// A browser answers a scope from an event the owner cannot wait for here. It
/// offers only `Fifo`, which falls to no other mode, and composes no window of
/// layers, so this is not reached there.
#[cfg(target_arch = "wasm32")]
fn configure_in_scope(_device: &wgpu::Device, call: impl FnOnce()) -> Option<wgpu::Error> {
    call();
    None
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
) -> crate::device::clear::ClearColor {
    let shows_backdrop = alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
    if background.is_transparent() && !shows_backdrop && !std::mem::replace(warned, true) {
        tracing::warn!(
            target: "flui.gpu",
            event = "background_downgraded",
            ?alpha_mode,
            "the surface cannot show a transparent background; it clears to the fallback colour"
        );
    }
    crate::device::clear::ClearColor::of(background, shows_backdrop)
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

/// The texture one pass of a window frame draws into and presents.
enum SwapchainTexture {
    /// The surface's own.
    Surface(wgpu::SurfaceTexture),
    /// What a test's scripted acquisition hands out in its place: wgpu's
    /// no-op surface hands out no texture, and no test can make a
    /// `wgpu::SurfaceTexture`.
    #[cfg(feature = "testing")]
    Scripted(crate::surface::scripted::ScriptedImage),
}

impl SwapchainTexture {
    fn texture(&self) -> &wgpu::Texture {
        match self {
            Self::Surface(output) => &output.texture,
            #[cfg(feature = "testing")]
            Self::Scripted(image) => image.texture(),
        }
    }

    /// Hand the drawn texture back to its surface, which shows it, telling the
    /// compositor what changed since the surface's last present. The texture
    /// holds the whole frame, as wgpu asks: the frame drew all of it or
    /// blitted the retained target over all of it.
    #[cfg(feature = "testing")]
    fn present(self, queue: &wgpu::Queue, damage: &PresentDamage) -> Option<wgpu::Texture> {
        match self {
            Self::Surface(output) => {
                queue.present_with_damage(output, damage.rects());
                None
            }
            Self::Scripted(image) => Some(image.texture().clone()),
        }
    }

    #[cfg(not(feature = "testing"))]
    fn present(self, queue: &wgpu::Queue, damage: &PresentDamage) {
        match self {
            Self::Surface(output) => queue.present_with_damage(output, damage.rects()),
        }
    }
}

/// The acquire path's view of a slot: the surface it holds, the configuration
/// that surface was given, and the frame protocol a reconfigure invalidates.
struct Acquire<'a, 'g> {
    surface: &'a wgpu::Surface<'static>,
    config: &'a mut wgpu::SurfaceConfiguration,
    /// The presents made since the last configure, which starts them again.
    presents: &'a mut u64,
    /// The slot's mode choice and what the surface offers, which a
    /// reconfigure the surface refuses falls through.
    swap: &'a mut SwapChoice,
    modes: &'a ModeOffer,
    frame: &'a mut FrameProtocol,
    gpu: &'a SlotDevice<'g>,
    /// What each acquire answers instead of the surface, in a test of a
    /// surface no GPU presents to.
    #[cfg(feature = "testing")]
    answers: Option<&'a mut AcquireScript>,
    #[cfg(feature = "testing")]
    scripted_only_surface: bool,
    /// What each configure answers instead of the device, in a test.
    #[cfg(all(test, feature = "testing"))]
    configure_script: Option<&'a crate::surface::scripted::ScriptedConfigure>,
}

impl SurfaceAcquireBackend for Acquire<'_, '_> {
    type Frame = SwapchainTexture;

    fn acquire(&mut self) -> SurfaceAcquireOutcome<Self::Frame> {
        #[cfg(feature = "testing")]
        if let Some(script) = self.answers.as_deref_mut() {
            let answer = script.answer();
            let extra_usage = if self.scripted_only_surface {
                wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::empty()
            };
            let image = || {
                SwapchainTexture::Scripted(script.lend(self.gpu.device, &*self.config, extra_usage))
            };
            return match answer {
                ScriptedAcquire::Success => SurfaceAcquireOutcome::Success(image()),
                ScriptedAcquire::Suboptimal => SurfaceAcquireOutcome::Suboptimal(image()),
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
        *self.presents = 0;
        #[cfg(feature = "testing")]
        if self.scripted_only_surface {
            self.frame.surface_changed();
            return;
        }
        // Committed once the surface took it, as a resize is.
        let (config, swap) = configure_falling(
            self.surface,
            self.gpu.device,
            self.config.clone(),
            self.swap.clone(),
            self.modes,
            #[cfg(all(test, feature = "testing"))]
            self.configure_script,
        );
        *self.config = config;
        *self.swap = swap;
        self.frame.surface_changed();
    }
}

#[cfg(feature = "testing")]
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

    /// As [`FrameProtocol::pin_region_shape`].
    pub(crate) fn pin_region_shape(
        &mut self,
        shape: Option<crate::frame::region_cost::RegionShape>,
    ) {
        self.frame.pin_region_shape(shape);
    }

    /// Replaces the scripted acquisition sequence.
    pub(crate) fn set_acquire_script(&mut self, answers: impl Into<AcquireScript>) {
        self.acquire_answers = Some(answers.into());
    }

    /// The last scripted swapchain texture presented by this slot.
    pub(crate) fn last_presented(&self) -> Option<&wgpu::Texture> {
        self.last_presented.as_ref()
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
        self.configured
            .as_ref()
            .map(|configured| configured.config.present_mode)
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

#[cfg(test)]
mod refusal_tests {
    use flui_foundation::GpuFault;

    use super::refuses_present_mode;
    use crate::device::frame_errors::wgpu_error;

    /// Only an error that names the present mode refuses it: wgpu 31's
    /// `UnsupportedPresentMode`. A lost, outdated or invalid surface, a queue
    /// family the surface does not support (the no-op adapter's answer) and an
    /// error of another kind refuse nothing (ADR-0462 §1).
    ///
    /// Red-check: let any validation error refuse the mode, and the lost
    /// surface's error does.
    #[test]
    fn only_an_error_naming_the_present_mode_refuses_it() {
        let configure = |cause: &str| {
            format!("Validation Error\n\nCaused by:\n  In Surface::configure\n    {cause}\n")
        };
        for (fault, description, refuses) in [
            (
                GpuFault::Validation,
                configure(
                    "Requested present mode Immediate is not in the list of supported present \
                     modes: [Fifo, Mailbox]",
                ),
                true,
            ),
            (GpuFault::Validation, configure("Invalid surface"), false),
            (
                GpuFault::Validation,
                configure("Surface does not support the adapter's queue family"),
                false,
            ),
            (
                GpuFault::Internal,
                configure("Requested present mode Immediate is not in the list"),
                false,
            ),
        ] {
            assert_eq!(
                refuses_present_mode(&wgpu_error(fault, &description)),
                refuses,
                "{description}"
            );
        }
    }
}
