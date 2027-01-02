//! What a window's surface is configured with: derived from what the surface
//! offers, held with the swap chain it made, and given again in the next
//! present mode where the surface refuses one (ADR-0462 §1, ADR-0500).

use flui_platform::FramePacing;

use crate::{
    device::color::{ColorRequest, OutputEncoding, ResolvedSurfaceColor},
    error::Result,
    surface::pacing::{FrameLatency, SwapChoice},
    surface::present::OwedConfigures,
};

/// The configuration a surface was given.
pub(super) struct SurfaceSettings {
    /// The swap chain it made.
    pub(super) chain: HeldChain,
    /// The size of the window's frames, at the top left corner of a swap chain
    /// that may be larger (ADR-0500).
    pub(super) extent: (u32, u32),
    /// Whether that size is still changing.
    pub(super) settling: Settling,
    pub(super) color: ResolvedSurfaceColor,
    /// The configures the surface is owed for the images it lent. They are
    /// this configuration's: one derived again from the surface's
    /// capabilities starts unanswered, and a released surface leaves none.
    pub(super) owed_configures: OwedConfigures,
}

/// The swap chain a surface holds, and what it can be made anew from.
pub(super) struct HeldChain {
    pub(super) config: wgpu::SurfaceConfiguration,
    /// The presents it made.
    pub(super) presents: u64,
    /// Who paces the surface and the present modes it offers, which the
    /// slot's mode is resolved against again when a mode is refused or the
    /// application asks for another.
    pub(super) modes: ModeOffer,
}

impl HeldChain {
    /// The chain `config` makes on a surface that offers `modes`: it has made no present.
    pub(super) const fn new(config: wgpu::SurfaceConfiguration, modes: ModeOffer) -> Self {
        Self {
            config,
            presents: 0,
            modes,
        }
    }

    /// The size of its textures.
    pub(super) const fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Whether a frame may draw straight into its textures: what reads back what lies
    /// beneath it copies from them.
    const fn can_be_copied_from(&self) -> bool {
        self.config.usage.contains(wgpu::TextureUsages::COPY_SRC)
    }

    /// The surface took `config`, which made a new chain in place of this one.
    pub(super) fn replaced_by(&mut self, config: wgpu::SurfaceConfiguration) {
        self.config = config;
        self.presents = 0;
    }
}

/// What a configured surface offers a present mode from.
pub(super) struct ModeOffer {
    pub(super) pacing: FramePacing,
    pub(super) offered: Vec<wgpu::PresentMode>,
}

impl SurfaceSettings {
    /// The working format and size the painter renders a frame of this
    /// configuration in.
    pub(super) fn target(&self) -> (wgpu::TextureFormat, (u32, u32)) {
        (self.color.working_format(), self.extent)
    }

    /// The size of the swap chain to make for a window on layers that takes `size`;
    /// `None` where the one held serves it. Sides are at most `max`.
    ///
    /// The first change after a rest is most often the only one (maximized,
    /// restored, snapped) and gets a chain of that size. One that follows it is a
    /// drag's: its chain has room for the next, and serves until the window
    /// outgrows it or it is far too large for the window.
    pub(super) fn chain_on_resize(&self, size: (u32, u32), max: u32) -> Option<(u32, u32)> {
        let held = self.chain.size();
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
    pub(super) fn shows_channels_unmixed(&self) -> bool {
        self.color.output() == OutputEncoding::Identity
    }

    /// Whether the window system shows what lies under the surface where a frame leaves it
    /// transparent.
    pub(super) fn shows_alpha(&self) -> bool {
        self.chain.config.alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied
    }

    /// Whether a frame renders into the retained target and reaches the
    /// surface through the presentation blit.
    pub(super) fn needs_intermediate(&self) -> bool {
        !self.chain.can_be_copied_from()
            || self.color.output() != OutputEncoding::Identity
            || self.extent != self.chain.size()
    }
}

/// How far a window's size is from counting as settled, in presents still to be
/// made at it (ADR-0500).
#[derive(Clone, Copy)]
pub(super) struct Settling(u32);

impl Settling {
    /// A third of a second to a half on the usual displays, longer than the pauses
    /// inside one drag of an edge.
    const PRESENTS: u32 = 30;

    /// A size nothing changed yet, or not for a while.
    pub(super) const fn over() -> Self {
        Self(0)
    }

    /// The size just changed.
    pub(super) const fn from_now() -> Self {
        Self(Self::PRESENTS)
    }

    pub(super) const fn is_over(self) -> bool {
        self.0 == 0
    }

    pub(super) fn count_present(&mut self) {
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

impl SurfaceOffer {
    /// The offer without the formats that hold alpha in two bits, for a window whose surface shows
    /// what lies under it: an antialiased edge has four steps in them.
    pub(crate) fn without_two_bit_alpha(&self) -> Self {
        let is_kept = |format: wgpu::TextureFormat| format != wgpu::TextureFormat::Rgb10a2Unorm;
        let wgpu::SurfaceCapabilities {
            formats,
            format_capabilities,
            present_modes,
            alpha_modes,
            usages,
        } = &self.capabilities;
        Self {
            capabilities: wgpu::SurfaceCapabilities {
                formats: (formats.iter().copied())
                    .filter(|&format| is_kept(format))
                    .collect(),
                format_capabilities: (format_capabilities.iter().copied())
                    .filter(|offered| is_kept(offered.format))
                    .collect(),
                present_modes: present_modes.clone(),
                alpha_modes: alpha_modes.clone(),
                usages: *usages,
            },
            hdr: self.hdr.clone(),
            working_renderable: self.working_renderable,
        }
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
pub(super) fn configure_falling(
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
pub(super) fn configure_in_scope(
    device: &wgpu::Device,
    call: impl FnOnce(),
) -> Option<wgpu::Error> {
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    call();
    pollster::block_on(scope.pop())
}

/// A browser answers a scope from an event the owner cannot wait for here. It
/// offers only `Fifo`, which falls to no other mode, and composes no window of
/// layers, so this is not reached there.
#[cfg(target_arch = "wasm32")]
pub(super) fn configure_in_scope(
    _device: &wgpu::Device,
    call: impl FnOnce(),
) -> Option<wgpu::Error> {
    call();
    None
}

/// The [`wgpu::SurfaceConfiguration`] of `width` by `height` that a surface with
/// `offer` takes, with the colour the request was granted.
///
/// Its usage holds `COPY_SRC` where the surface offers it, which decides whether a
/// frame draws straight into the swapchain image ([`HeldChain::can_be_copied_from`]).
///
/// Every configuration of a slot's surface goes through here: a first
/// configure, a resize past a released span, a restored surface, a rebuilt
/// device and a display whose colour changed. A surface made for another
/// window or adapter can report different capabilities, and
/// `Surface::configure` panics on a stale `format`/`color_space`/
/// `present_mode`/`alpha_mode` (see its own `# Panics` list), so every one of
/// those is re-derived here rather than carried over.
pub(super) fn derive_surface_config(
    offer: &SurfaceOffer,
    present_mode: wgpu::PresentMode,
    width: u32,
    height: u32,
    latency: FrameLatency,
    color: ColorRequest,
    needs_alpha: bool,
) -> Result<(wgpu::SurfaceConfiguration, ResolvedSurfaceColor)> {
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
        // Whether the window needs alpha changes while the surface is held as its first
        // native view comes and its last one goes (ADR-0577 §3). DX12 cannot change the
        // alpha mode of a swapchain it holds, but only a window on layers is offered
        // one there, and it gets a new chain for each configuration.
        alpha_mode: alpha_mode(&surface_caps.alpha_modes, needs_alpha),
        view_formats: vec![],
        // The window's `FrameLatency` (ADR-0347), `Balanced` unless the window asked for
        // `Low`. The value only takes effect at `Surface::configure`: a configuration is
        // derived here from the slot's stored setting, and `WindowSlot::set_frame_latency`
        // configures the held surface again with only this field changed. It is the only
        // in-flight bound FLUI sets: the frame clock throttles by interval, never by frames in
        // flight, and wgpu ignores it on GL, where the driver queue is the only bound.
        desired_maximum_frame_latency: latency.frames(),
    };

    Ok((config, surface_color))
}

/// The alpha mode of a surface that offers `offered`; `needs_alpha` for a window that can
/// draw a material behind its content (ADR-0469 §3) or holds native views (ADR-0577 §3):
/// `PreMultiplied` there when offered, else `Opaque` when offered, else
/// `Auto`. The engine writes premultiplied alpha, so `PostMultiplied` is never
/// chosen, nor `Inherit`, which leaves alpha's meaning to the window system.
fn alpha_mode(offered: &[wgpu::CompositeAlphaMode], needs_alpha: bool) -> wgpu::CompositeAlphaMode {
    use wgpu::CompositeAlphaMode::{Auto, Opaque, PreMultiplied};
    if needs_alpha && offered.contains(&PreMultiplied) {
        PreMultiplied
    } else if offered.contains(&Opaque) {
        Opaque
    } else {
        Auto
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
    /// ```diff
    /// src/surface/configuration.rs
    /// -        wgpu::Error::Validation { description, .. } if description.contains("present mode")
    /// +        wgpu::Error::Validation { .. }
    /// ```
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

#[cfg(test)]
mod alpha_mode_tests {
    use wgpu::CompositeAlphaMode::{Auto, Inherit, Opaque, PostMultiplied, PreMultiplied};

    use super::{FrameLatency, SurfaceOffer, derive_surface_config};
    use crate::surface::color::{ColorRequest, SurfaceColor};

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
        let (config, _) = derive_surface_config(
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
}
