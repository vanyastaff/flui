//! What the window surface carries: the colour request, the pair the adapter
//! granted, and the transform from the renderer's working space to it.
//!
//! The renderer paints in one working space, extended-range sRGB-encoded
//! (ADR-0256). A surface that is not plain 8-bit sRGB is reached through the
//! presentation blit, which converts working pixels to the surface's gamut and
//! transfer function; [`ResolvedSurfaceColor`] is what that conversion needs
//! and what the application can read back.

use bytemuck::{Pod, Zeroable};
use flui_platform::{ColorGamut, DisplayColor, DynamicRange, Headroom};

use crate::error::{Error, Result};

/// The headroom assumed for an HDR display whose peak the platform does not
/// report, as a multiple of SDR white.
const DEFAULT_HDR_HEADROOM: f32 = 4.0;

/// SDR white in nits when it is mapped to an absolute-luminance signal (PQ) on a
/// display that reports no SDR white: the reference white of ITU-R BT.2408.
const PQ_REFERENCE_WHITE_NITS: f32 = 203.0;

/// The colour capability an application asks of its window surface.
///
/// A request, not a promise: the surface's capabilities decide, a request the
/// surface cannot meet falls back down the chain `Hdr` → `WideGamut` →
/// `Srgb8`, and the slot's `ResolvedSurfaceColor` holds what was granted.
///
/// # Examples
///
/// ```
/// use flui_engine::SurfaceColor;
///
/// assert_eq!(SurfaceColor::default(), SurfaceColor::Srgb8);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SurfaceColor {
    /// 8 bits per channel in sRGB. Every surface offers it; the renderer
    /// paints straight into the swapchain.
    #[default]
    Srgb8,
    /// A standard-dynamic-range surface wider than sRGB (Display P3), where the
    /// platform offers one.
    WideGamut,
    /// An extended-range surface: values above SDR white drive brighter output,
    /// where the platform offers one and the display is in HDR mode.
    Hdr,
}

/// How the working-space pixels reach the surface.
///
/// The cases that are not [`Self::Identity`] go through the presentation blit
/// in an intermediate target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum OutputEncoding {
    /// The surface holds the working pixels as they are.
    Identity,
    /// Convert in the blit.
    Transform(OutputTransform),
}

impl OutputEncoding {
    /// The headroom over SDR white the blit maps to, `1` with no blit: the
    /// value a frame's images are sampled for (ADR-0477 §2).
    pub(crate) const fn headroom(self) -> f32 {
        match self {
            Self::Identity => 1.0,
            Self::Transform(transform) => transform.headroom,
        }
    }

    /// Converts a premultiplied working-space sRGB colour into this target
    /// encoding (ADR-0459 §4).
    pub(crate) fn encode_premultiplied(self, srgb_premul: [f32; 4]) -> [f32; 4] {
        match self {
            Self::Identity => srgb_premul,
            Self::Transform(transform) => convert_pixel(transform, srgb_premul),
        }
    }

    /// The output encoding of an offscreen target in `format`: sRGB targets
    /// encode linear outputs in hardware on store, while plain UNorm and
    /// `Rgba16Float` working targets store extended-range sRGB directly.
    pub(crate) const fn for_offscreen_format(format: wgpu::TextureFormat) -> Self {
        if matches!(
            format,
            wgpu::TextureFormat::Rgba8UnormSrgb | wgpu::TextureFormat::Bgra8UnormSrgb
        ) {
            Self::Transform(OutputTransform {
                gamut: Gamut::Srgb,
                transfer: Transfer::Linear,
                headroom: 1.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            })
        } else {
            Self::Identity
        }
    }
}

/// The surface colour space a blit converts to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct OutputTransform {
    pub(crate) gamut: Gamut,
    pub(crate) transfer: Transfer,
    /// The brightest value the display can show, as a multiple of SDR white;
    /// highlights above it are compressed toward it.
    pub(crate) headroom: f32,
    /// The nits SDR white maps to in a PQ signal: the display's reported SDR white,
    /// and [`PQ_REFERENCE_WHITE_NITS`] where it reports none (ADR-0470 §5). Read only
    /// by [`Transfer::Pq`].
    pub(crate) white_nits: f32,
}

/// Primaries of the output colour space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Gamut {
    Srgb,
    DisplayP3,
    Rec2020,
}

/// Transfer function of the output colour space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transfer {
    /// sRGB-encoded, clamped to `0..=1` (an SDR surface).
    Srgb,
    /// sRGB-encoded, range kept.
    SrgbExtended,
    /// Linear, `1.0` = SDR white (scRGB).
    Linear,
    /// SMPTE ST 2084 over an absolute 10 000-nit range.
    Pq,
}

/// What a surface's colour is chosen from besides its capabilities: the
/// application's request and the colour the platform reports for the display
/// the window is on, which a recreated surface is resolved against again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ColorRequest {
    pub(crate) requested: SurfaceColor,
    pub(crate) display: Option<DisplayColor>,
}

/// The colour configuration a surface was given.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ResolvedSurfaceColor {
    request: ColorRequest,
    granted: SurfaceColor,
    format: wgpu::TextureFormat,
    color_space: wgpu::SurfaceColorSpace,
    working_format: wgpu::TextureFormat,
    output: OutputEncoding,
}

impl ResolvedSurfaceColor {
    /// What the application asked for.
    #[must_use]
    pub(crate) const fn requested(&self) -> SurfaceColor {
        self.request.requested
    }

    /// Updates the recorded display colour without re-resolving an `Srgb8`
    /// surface whose format and encoding are independent of the display.
    pub(crate) const fn set_display(&mut self, display: Option<DisplayColor>) {
        self.request.display = display;
    }

    /// What the surface delivers. Differs from [`requested`](Self::requested)
    /// when the surface could not meet it.
    #[must_use]
    pub(crate) const fn granted(&self) -> SurfaceColor {
        self.granted
    }

    /// Whether the request was met only in part.
    #[must_use]
    pub(crate) fn is_downgraded(&self) -> bool {
        self.request.requested != self.granted
    }

    /// The swapchain texture format.
    #[must_use]
    pub(crate) const fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// The colour space the swapchain was configured with.
    #[must_use]
    pub(crate) const fn color_space(&self) -> wgpu::SurfaceColorSpace {
        self.color_space
    }

    /// The format the renderer paints in, which the swapchain format is
    /// converted from when they differ.
    #[must_use]
    pub(crate) const fn working_format(&self) -> wgpu::TextureFormat {
        self.working_format
    }

    /// How far above SDR white the display can show, as a multiple; `1.0` for
    /// an SDR surface.
    #[must_use]
    pub(crate) const fn headroom(&self) -> f32 {
        self.output.headroom()
    }

    pub(crate) const fn output(&self) -> OutputEncoding {
        self.output
    }

    /// What this configuration was resolved from, for the surface that
    /// replaces this one.
    pub(crate) const fn request(&self) -> ColorRequest {
        self.request
    }

    /// Choose the surface configuration for `requested` from what the surface
    /// offers.
    ///
    /// The display's state comes from `display`, the colour the platform
    /// reports for the display the window is on, where it reports one, and
    /// otherwise from `hdr`, what the surface reports. A display that is not
    /// in a high-range mode, or reports no headroom over SDR white, is treated
    /// as SDR even where the surface lists extended colour spaces. The
    /// headroom the tone mapping is bounded by is the platform's, then the
    /// surface's, then a default for an HDR display that reports no peak. A
    /// display the platform reports in the sRGB gamut gets no wide-gamut
    /// surface: there is nothing wider to show.
    /// `working_renderable` says whether the adapter can render and blend
    /// [`wgpu::TextureFormat::Rgba16Float`], the working format of every
    /// non-`Srgb8` configuration.
    ///
    /// # Errors
    /// [`Error::UnsupportedSurfaceColorConfiguration`] when the surface
    /// offers no 8-bit sRGB pair, the one every request can fall back to.
    pub(crate) fn resolve(
        requested: SurfaceColor,
        caps: &wgpu::SurfaceCapabilities,
        display: Option<DisplayColor>,
        hdr: &wgpu::DisplayHdrInfo,
        working_renderable: bool,
    ) -> Result<Self> {
        let sdr = select_sdr(caps)?;
        let request = ColorRequest { requested, display };
        let (display_is_hdr, headroom) = display_range(display, hdr);
        // A PQ signal places SDR white where the display reports it (ADR-0470 §5).
        let pq_white_nits = hdr
            .luminance
            .and_then(|luminance| luminance.sdr_white_nits)
            .filter(|nits| nits.is_finite() && *nits > 0.0)
            .unwrap_or(PQ_REFERENCE_WHITE_NITS);
        let display_is_wide =
            display.is_none_or(|color| color.color_space().gamut != ColorGamut::Srgb);
        let offers =
            |format, space: wgpu::SurfaceColorSpaces| caps.color_spaces(format).contains(space);
        let working = wgpu::TextureFormat::Rgba16Float;
        let converted = |granted, format, color_space, gamut, transfer, headroom| Self {
            request,
            granted,
            format,
            color_space,
            working_format: working,
            output: OutputEncoding::Transform(OutputTransform {
                gamut,
                transfer,
                headroom,
                white_nits: pq_white_nits,
            }),
        };

        if requested == SurfaceColor::Hdr && working_renderable && display_is_hdr {
            use wgpu::{SurfaceColorSpace as Space, SurfaceColorSpaces as Spaces};
            let head = headroom.unwrap_or(DEFAULT_HDR_HEADROOM);
            let f16 = wgpu::TextureFormat::Rgba16Float;
            let candidates = [
                (
                    f16,
                    Space::ExtendedDisplayP3,
                    Spaces::EXTENDED_DISPLAY_P3,
                    Gamut::DisplayP3,
                    Transfer::SrgbExtended,
                ),
                (
                    f16,
                    Space::ExtendedSrgbLinear,
                    Spaces::EXTENDED_SRGB_LINEAR,
                    Gamut::Srgb,
                    Transfer::Linear,
                ),
                (
                    f16,
                    Space::ExtendedSrgb,
                    Spaces::EXTENDED_SRGB,
                    Gamut::Srgb,
                    Transfer::SrgbExtended,
                ),
                (
                    wgpu::TextureFormat::Rgb10a2Unorm,
                    Space::Bt2100Pq,
                    Spaces::BT2100_PQ,
                    Gamut::Rec2020,
                    Transfer::Pq,
                ),
            ];
            for (format, space, flag, gamut, transfer) in candidates {
                if offers(format, flag) {
                    return Ok(converted(
                        SurfaceColor::Hdr,
                        format,
                        space,
                        gamut,
                        transfer,
                        head,
                    ));
                }
            }
        }
        if requested != SurfaceColor::Srgb8 && working_renderable && display_is_wide {
            // A deeper pair first, so a wide gradient or photo does not band in the
            // step it gained (ADR-0470 §5); the 10-bit pair costs what the 8-bit one does.
            for format in [
                wgpu::TextureFormat::Rgb10a2Unorm,
                wgpu::TextureFormat::Rgba16Float,
                wgpu::TextureFormat::Bgra8Unorm,
                wgpu::TextureFormat::Rgba8Unorm,
            ] {
                if offers(format, wgpu::SurfaceColorSpaces::DISPLAY_P3) {
                    return Ok(converted(
                        SurfaceColor::WideGamut,
                        format,
                        wgpu::SurfaceColorSpace::DisplayP3,
                        Gamut::DisplayP3,
                        Transfer::Srgb,
                        1.0,
                    ));
                }
            }
        }
        let SdrChoice {
            format,
            working_format,
            output,
        } = sdr;
        Ok(Self {
            request,
            granted: SurfaceColor::Srgb8,
            format,
            color_space: wgpu::SurfaceColorSpace::Srgb,
            working_format,
            output,
        })
    }
}

/// Whether the display shows extended range, and the headroom it reports:
/// the platform's answer where it gives a colour for the display, the
/// surface's otherwise.
///
/// A platform colour in standard range is SDR whatever the surface says, and
/// so is one in high range whose reported headroom is no more than white
/// (ADR-0256 §2: no headroom over SDR white means SDR): Windows with the SDR
/// brightness set above the panel's peak, a Wayland output whose target peak
/// is below its reference white. A high-range colour that reports no headroom
/// takes the surface's when that is over white. Without a platform colour, a
/// surface that reports no headroom is taken as HDR-capable (wgpu reports
/// `Some(1.0)` for a definitively-SDR display, and [`surface_headroom`] reads
/// a figure that is no usable number the same way).
fn display_range(display: Option<DisplayColor>, hdr: &wgpu::DisplayHdrInfo) -> (bool, Option<f32>) {
    let surface = surface_headroom(hdr);
    match display {
        Some(color) => {
            let reported = color.headroom().ok().map(Headroom::get);
            (
                color.color_space().dynamic_range == DynamicRange::High
                    && reported.is_none_or(|h| h > 1.0),
                reported.or_else(|| surface.filter(|&h| h > 1.0)),
            )
        }
        None => (surface.is_none_or(|h| h > 1.0), surface),
    }
}

/// The headroom the surface reports for its display, `None` where it reports
/// none.
///
/// Each figure the surface gives is checked before it is believed: a headroom
/// multiplier is finite, and a luminance (the peak, the SDR white level) is
/// finite and positive, since the headroom is one divided by the other. A
/// figure that fails (NaN, an infinity, a white level of zero or below it, a
/// ratio that overflows) is no headroom to tone-map to, so the display reads
/// as SDR white, `1.0`. wgpu answers most such figures with `None`, which
/// would otherwise read as a display that says nothing and so as
/// HDR-capable.
///
/// One figure that fails is enough, even beside a multiplier that passes
/// (where wgpu would take the multiplier): a surface that reports a
/// luminance no display has is not trusted with HDR, and SDR is the side a
/// wrong answer costs least on. A finite multiplier of zero, below zero or
/// subnormal passes this check and is returned as it is; it is no more than
/// white, so the callers' `> 1.0` filters read it as SDR.
fn surface_headroom(hdr: &wgpu::DisplayHdrInfo) -> Option<f32> {
    let multiplier = hdr.headroom.and_then(|headroom| headroom.current);
    let luminances = hdr
        .luminance
        .map(|luminance| [luminance.max_nits, luminance.sdr_white_nits]);
    let unusable = multiplier.is_some_and(|multiplier| !multiplier.is_finite())
        || luminances
            .into_iter()
            .flatten()
            .flatten()
            .any(|nits| !(nits.is_finite() && nits > 0.0));
    if unusable {
        return Some(1.0);
    }
    hdr.tone_map_headroom()
        .map(|headroom| if headroom.is_finite() { headroom } else { 1.0 })
}

/// The standard-dynamic-range sRGB configuration every request falls back to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SdrChoice {
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) working_format: wgpu::TextureFormat,
    pub(crate) output: OutputEncoding,
}

/// Choose the sRGB configuration, in order of preference:
///
/// 1. `Bgra8Unorm` / `Rgba8Unorm`: `Color::to_rgba_f32_array` and the shaders
///    preserve encoded values, and a plain UNorm format stores those bytes
///    without another transfer function. The renderer paints into it directly.
/// 2. `Rgb10a2Unorm`, the same way.
/// 3. `Bgra8UnormSrgb` / `Rgba8UnormSrgb`: the hardware encodes on store, so
///    the renderer paints into an `Rgba8Unorm` working target and the
///    presentation blit writes the decoded (linear) values for the format to
///    encode again. The round trip is exact for 8-bit values.
///
/// An FP16/Auto surface can instead select `ExtendedSrgbLinear` and brighten
/// the same values, which is why an HDR surface is only ever chosen on request.
pub(crate) fn select_sdr(caps: &wgpu::SurfaceCapabilities) -> Result<SdrChoice> {
    use wgpu::TextureFormat as Format;
    let srgb = |format| {
        caps.color_spaces(format)
            .contains(wgpu::SurfaceColorSpaces::SRGB)
    };
    for format in [Format::Bgra8Unorm, Format::Rgba8Unorm, Format::Rgb10a2Unorm] {
        if srgb(format) {
            return Ok(SdrChoice {
                format,
                working_format: format,
                output: OutputEncoding::Identity,
            });
        }
    }
    for format in [Format::Bgra8UnormSrgb, Format::Rgba8UnormSrgb] {
        if srgb(format) {
            return Ok(SdrChoice {
                format,
                working_format: Format::Rgba8Unorm,
                output: OutputEncoding::Transform(OutputTransform {
                    gamut: Gamut::Srgb,
                    transfer: Transfer::Linear,
                    headroom: 1.0,
                    white_nits: PQ_REFERENCE_WHITE_NITS,
                }),
            });
        }
    }
    Err(Error::UnsupportedSurfaceColorConfiguration {
        supported: caps.format_capabilities.clone(),
    })
}

/// Whether `adapter` can render to and blend the working format, which the
/// retained target also copies from and to.
pub(crate) fn is_working_format_renderable(adapter: &wgpu::Adapter) -> bool {
    let features = adapter.get_texture_format_features(wgpu::TextureFormat::Rgba16Float);
    features.allowed_usages.contains(
        wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
    ) && features
        .flags
        .contains(wgpu::TextureFormatFeatureFlags::BLENDABLE)
}

/// The blit's uniform block; the layout `present_transform.wgsl` declares.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct OutputParams {
    /// Rows of the linear sRGB → output primaries matrix, each padded to a vec4.
    matrix: [[f32; 4]; 3],
    transfer: u32,
    headroom: f32,
    reference_white_nits: f32,
    _pad: f32,
}

impl OutputParams {
    pub(crate) fn new(transform: OutputTransform) -> Self {
        let rows = gamut_matrix(transform.gamut);
        Self {
            matrix: rows.map(|[r, g, b]| [r, g, b, 0.0]),
            transfer: match transform.transfer {
                Transfer::Srgb => 0,
                Transfer::SrgbExtended => 1,
                Transfer::Linear => 2,
                Transfer::Pq => 3,
            },
            headroom: transform.headroom,
            reference_white_nits: transform.white_nits,
            _pad: 0.0,
        }
    }
}

/// Linear sRGB → linear output primaries (D65 throughout).
const fn gamut_matrix(gamut: Gamut) -> [[f32; 3]; 3] {
    match gamut {
        Gamut::Srgb => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        Gamut::DisplayP3 => [
            [0.822_462_1, 0.177_538, 0.0],
            [0.033_194_1, 0.966_805_8, 0.0],
            [0.017_082_7, 0.072_397_4, 0.910_519_9],
        ],
        Gamut::Rec2020 => [
            [0.627_404, 0.329_282, 0.043_313_6],
            [0.069_097_0, 0.919_54, 0.011_361_2],
            [0.016_391_6, 0.088_013_2, 0.895_595],
        ],
    }
}

/// Reference implementation of the blit's colour conversion, one premultiplied
/// pixel. The shader mirrors it; the readback test holds the two together, and
/// debug overlays convert their palette colours through it (ADR-0459 §4).
pub(crate) fn convert_pixel(transform: OutputTransform, pixel: [f32; 4]) -> [f32; 4] {
    let alpha = pixel[3];
    let straight = if alpha > 0.0 {
        [pixel[0] / alpha, pixel[1] / alpha, pixel[2] / alpha]
    } else {
        [0.0; 3]
    };
    let linear = straight.map(srgb_decode);
    let linear = tone_map(linear, transform.headroom);
    let m = gamut_matrix(transform.gamut);
    let mapped = m.map(|row| row[0] * linear[0] + row[1] * linear[1] + row[2] * linear[2]);
    let encoded = mapped.map(|v| match transform.transfer {
        Transfer::Srgb => srgb_encode(v).clamp(0.0, 1.0),
        Transfer::SrgbExtended => srgb_encode(v),
        Transfer::Linear => v,
        Transfer::Pq => pq_encode(v.max(0.0) * transform.white_nits / 10_000.0),
    });
    [
        encoded[0] * alpha,
        encoded[1] * alpha,
        encoded[2] * alpha,
        alpha,
    ]
}

pub(crate) fn srgb_decode(v: f32) -> f32 {
    let a = v.abs();
    let l = if a <= 0.040_45 {
        a / 12.92
    } else {
        ((a + 0.055) / 1.055).powf(2.4)
    };
    l.copysign(v)
}

pub(crate) fn srgb_encode(v: f32) -> f32 {
    let a = v.abs();
    let e = if a <= 0.003_130_8 {
        a * 12.92
    } else {
        1.055 * a.powf(1.0 / 2.4) - 0.055
    };
    e.copysign(v)
}

fn pq_encode(y: f32) -> f32 {
    const M1: f32 = 0.159_301_76;
    const M2: f32 = 78.843_75;
    const C1: f32 = 0.835_937_5;
    const C2: f32 = 18.851_563;
    const C3: f32 = 18.687_5;
    let p = y.powf(M1);
    ((C1 + C2 * p) / (1.0 + C3 * p)).powf(M2)
}

/// Compress the brightest channel above SDR white toward `headroom`, scaling
/// all three so hue holds. Identity at or below `1.0`; a `headroom` of `1.0`
/// clips the peak to white.
pub(crate) fn tone_map(linear: [f32; 3], headroom: f32) -> [f32; 3] {
    let peak = linear[0].max(linear[1]).max(linear[2]);
    if peak <= 1.0 {
        return linear;
    }
    let room = headroom - 1.0;
    let mapped = if room <= 0.0 {
        1.0
    } else {
        let x = (peak - 1.0) / room;
        1.0 + room * x / (1.0 + x)
    };
    let scale = mapped / peak;
    linear.map(|v| v * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::{SurfaceColorSpaces as Spaces, TextureFormat as Format};

    fn caps(pairs: &[(Format, Spaces)]) -> wgpu::SurfaceCapabilities {
        wgpu::SurfaceCapabilities {
            formats: pairs.iter().map(|&(format, _)| format).collect(),
            format_capabilities: pairs
                .iter()
                .map(|&(format, color_spaces)| wgpu::SurfaceFormatCapabilities {
                    format,
                    color_spaces,
                })
                .collect(),
            ..Default::default()
        }
    }

    fn hdr_display(headroom: f32) -> wgpu::DisplayHdrInfo {
        wgpu::DisplayHdrInfo {
            headroom: Some(wgpu::DisplayHeadroom {
                current: Some(headroom),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    fn resolve(
        requested: SurfaceColor,
        pairs: &[(Format, Spaces)],
        hdr: &wgpu::DisplayHdrInfo,
    ) -> ResolvedSurfaceColor {
        ResolvedSurfaceColor::resolve(requested, &caps(pairs), None, hdr, true).expect("SDR pair")
    }

    /// [`resolve`] on a display the platform reports `display` for.
    fn resolve_on(
        display: DisplayColor,
        pairs: &[(Format, Spaces)],
        hdr: &wgpu::DisplayHdrInfo,
    ) -> ResolvedSurfaceColor {
        ResolvedSurfaceColor::resolve(SurfaceColor::Hdr, &caps(pairs), Some(display), hdr, true)
            .expect("SDR pair")
    }

    /// ADR-0256 §2: a display whose headroom is no more than white gets no HDR
    /// surface, whatever range it reports. The two cases that reach it: Windows
    /// with HDR on and the SDR brightness set above the panel's peak (a 400-nit
    /// panel, white at 480 nits), and a Wayland output whose target peak lies
    /// below its reference white.
    #[test]
    fn a_high_range_display_without_headroom_over_white_gets_no_hdr() {
        use flui_platform::ColorGamut;

        let offered = [
            SDR,
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
            (Format::Rgb10a2Unorm, Spaces::BT2100_PQ),
        ];
        let windows_slider_above_peak = DisplayColor::High(
            ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(400.0, 480.0).expect("headroom")),
        );
        let wayland_peak_below_white = DisplayColor::High(
            ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(150.0, 203.0).expect("headroom")),
        );
        for (case, display) in [
            ("Windows, white above the peak", windows_slider_above_peak),
            ("Wayland, peak below white", wayland_peak_below_white),
        ] {
            let resolved = resolve_on(display, &offered, &hdr_display(4.0));
            assert_ne!(resolved.granted(), SurfaceColor::Hdr, "{case}");
            assert_eq!(resolved.headroom(), 1.0, "{case}");
        }
    }

    /// The display's gamut decides a wide-gamut request: a display the platform
    /// reports in sRGB gets the 8-bit sRGB surface, a P3 one the wide one, and
    /// without a platform report the surface's offer decides as before.
    #[test]
    fn wide_gamut_follows_the_display_gamut() {
        use flui_platform::ColorGamut;

        let offered = [(Format::Bgra8Unorm, Spaces::SRGB.union(Spaces::DISPLAY_P3))];
        let on = |display: Option<DisplayColor>| {
            ResolvedSurfaceColor::resolve(
                SurfaceColor::WideGamut,
                &caps(&offered),
                display,
                &wgpu::DisplayHdrInfo::default(),
                true,
            )
            .expect("SDR pair")
            .granted()
        };
        assert_eq!(
            on(Some(DisplayColor::Standard(ColorGamut::Srgb))),
            SurfaceColor::Srgb8
        );
        assert_eq!(
            on(Some(DisplayColor::Standard(ColorGamut::DisplayP3))),
            SurfaceColor::WideGamut
        );
        assert_eq!(on(None), SurfaceColor::WideGamut);
    }

    #[test]
    fn the_platform_colour_decides_the_display_state_over_the_surface_report() {
        use flui_platform::{CapabilityAbsence, ColorGamut};

        let offered = [
            SDR,
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
            (Format::Bgra8Unorm, Spaces::SRGB.union(Spaces::DISPLAY_P3)),
        ];
        // The platform says HDR is off; the surface's report of headroom does
        // not turn it on.
        let sdr = resolve_on(
            DisplayColor::Standard(ColorGamut::DisplayP3),
            &offered,
            &hdr_display(4.0),
        );
        assert_eq!(sdr.granted(), SurfaceColor::WideGamut);

        // The platform reports an extended-range display with 2.5 times white
        // while the surface reports no headroom yet (Apple before a layer
        // asks for extended range): the platform decides, with its headroom.
        let platform_headroom = Headroom::try_new(2.5).expect("headroom");
        let hdr = resolve_on(
            DisplayColor::High(ColorGamut::DisplayP3, Ok(platform_headroom)),
            &offered,
            &hdr_display(1.0),
        );
        assert_eq!(hdr.granted(), SurfaceColor::Hdr);
        assert_eq!(hdr.headroom(), 2.5);
        assert_eq!(
            hdr.request().display,
            Some(DisplayColor::High(
                ColorGamut::DisplayP3,
                Ok(platform_headroom)
            )),
            "a recreated surface resolves against the same display report"
        );

        // High range without a reported peak: the surface's headroom, then
        // the default.
        let unreported = DisplayColor::High(
            ColorGamut::Rec2020,
            Err(CapabilityAbsence::NOT_ON_THIS_DEVICE),
        );
        assert_eq!(
            resolve_on(unreported, &offered, &hdr_display(3.0)).headroom(),
            3.0
        );
        assert_eq!(
            resolve_on(unreported, &offered, &wgpu::DisplayHdrInfo::default()).headroom(),
            DEFAULT_HDR_HEADROOM
        );
    }

    const SDR: (Format, Spaces) = (Format::Bgra8Unorm, Spaces::SRGB);

    #[test]
    fn srgb8_ignores_what_wider_surfaces_offer() {
        let offered = [
            SDR,
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
            (Format::Bgra8Unorm, Spaces::SRGB.union(Spaces::DISPLAY_P3)),
        ];
        let resolved = resolve(SurfaceColor::Srgb8, &offered, &hdr_display(4.0));
        assert_eq!(resolved.granted(), SurfaceColor::Srgb8);
        assert!(!resolved.is_downgraded());
        assert_eq!(resolved.output(), OutputEncoding::Identity);
        assert_eq!(resolved.working_format(), resolved.format());
    }

    #[test]
    fn hdr_takes_the_first_extended_pair_in_preference_order() {
        let display = hdr_display(3.0);
        let linear = [SDR, (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR)];
        let resolved = resolve(SurfaceColor::Hdr, &linear, &display);
        assert_eq!(resolved.granted(), SurfaceColor::Hdr);
        assert_eq!(
            resolved.color_space(),
            wgpu::SurfaceColorSpace::ExtendedSrgbLinear
        );
        assert_eq!(resolved.working_format(), Format::Rgba16Float);
        assert_eq!(resolved.headroom(), 3.0);

        let apple = [
            SDR,
            (
                Format::Rgba16Float,
                Spaces::EXTENDED_SRGB_LINEAR.union(Spaces::EXTENDED_DISPLAY_P3),
            ),
        ];
        assert_eq!(
            resolve(SurfaceColor::Hdr, &apple, &display).color_space(),
            wgpu::SurfaceColorSpace::ExtendedDisplayP3
        );

        let web = [SDR, (Format::Rgba16Float, Spaces::EXTENDED_SRGB)];
        assert_eq!(
            resolve(SurfaceColor::Hdr, &web, &display).color_space(),
            wgpu::SurfaceColorSpace::ExtendedSrgb
        );

        let hdr10 = [SDR, (Format::Rgb10a2Unorm, Spaces::BT2100_PQ)];
        let resolved = resolve(SurfaceColor::Hdr, &hdr10, &display);
        assert_eq!(resolved.format(), Format::Rgb10a2Unorm);
        assert_eq!(resolved.color_space(), wgpu::SurfaceColorSpace::Bt2100Pq);
    }

    #[test]
    fn hdr_on_a_display_without_headroom_falls_to_wide_gamut_then_srgb() {
        let offered = [
            (Format::Bgra8Unorm, Spaces::SRGB.union(Spaces::DISPLAY_P3)),
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
        ];
        let nits = |max_nits, sdr_white_nits| wgpu::DisplayHdrInfo {
            luminance: Some(wgpu::DisplayLuminance {
                max_nits: Some(max_nits),
                sdr_white_nits: Some(sdr_white_nits),
                ..Default::default()
            }),
            ..Default::default()
        };
        // No more than white, and what is no number at all: a surface that
        // reports a headroom nothing can be tone-mapped to has none.
        for sdr_display in [
            hdr_display(1.0),
            hdr_display(0.5),
            hdr_display(0.0),
            hdr_display(-0.0),
            hdr_display(-2.0),
            hdr_display(1.0e-45),
            hdr_display(f32::NAN),
            hdr_display(f32::INFINITY),
            hdr_display(f32::NEG_INFINITY),
            nits(f32::NAN, 200.0),
            nits(1000.0, f32::INFINITY),
            nits(f32::MAX, f32::MIN_POSITIVE),
            nits(1000.0, 0.0),
            nits(1000.0, -0.0),
            nits(1000.0, -200.0),
            nits(1000.0, 1.0e-45),
            nits(0.0, 200.0),
            nits(-1000.0, 200.0),
        ] {
            let resolved = resolve(SurfaceColor::Hdr, &offered, &sdr_display);
            assert_eq!(
                resolved.granted(),
                SurfaceColor::WideGamut,
                "{sdr_display:?}"
            );
            assert!(resolved.is_downgraded());
            assert_eq!(resolved.color_space(), wgpu::SurfaceColorSpace::DisplayP3);

            let resolved = resolve(SurfaceColor::Hdr, &[SDR], &sdr_display);
            assert_eq!(resolved.granted(), SurfaceColor::Srgb8, "{sdr_display:?}");
            assert!(resolved.is_downgraded());
        }
    }

    #[test]
    fn an_unreported_headroom_still_allows_hdr_with_the_default() {
        let offered = [SDR, (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR)];
        let resolved = resolve(
            SurfaceColor::Hdr,
            &offered,
            &wgpu::DisplayHdrInfo::default(),
        );
        assert_eq!(resolved.granted(), SurfaceColor::Hdr);
        assert_eq!(resolved.headroom(), DEFAULT_HDR_HEADROOM);
    }

    #[test]
    fn wide_gamut_never_picks_an_hdr_space() {
        let offered = [SDR, (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR)];
        let resolved = resolve(SurfaceColor::WideGamut, &offered, &hdr_display(4.0));
        assert_eq!(resolved.granted(), SurfaceColor::Srgb8);
        assert!(resolved.is_downgraded());
    }

    /// ADR-0470 §5: `WideGamut` takes a 10-bit, then an FP16, Display P3 pair
    /// before the 8-bit one, whatever order the surface lists them in.
    #[test]
    fn wide_gamut_prefers_a_deeper_p3_pair() {
        let p3 = Spaces::SRGB.union(Spaces::DISPLAY_P3);
        let cases = [
            (
                vec![
                    (Format::Bgra8Unorm, p3),
                    (Format::Rgba16Float, p3),
                    (Format::Rgb10a2Unorm, p3),
                ],
                Format::Rgb10a2Unorm,
            ),
            (
                vec![(Format::Bgra8Unorm, p3), (Format::Rgba16Float, p3)],
                Format::Rgba16Float,
            ),
            (
                vec![
                    (Format::Bgra8Unorm, p3),
                    (Format::Rgb10a2Unorm, Spaces::SRGB),
                ],
                Format::Bgra8Unorm,
            ),
        ];
        for (offered, expected) in cases {
            let resolved = resolve(
                SurfaceColor::WideGamut,
                &offered,
                &wgpu::DisplayHdrInfo::default(),
            );
            assert_eq!(resolved.granted(), SurfaceColor::WideGamut, "{offered:?}");
            assert_eq!(resolved.format(), expected, "{offered:?}");
            assert_eq!(
                resolved.color_space(),
                wgpu::SurfaceColorSpace::DisplayP3,
                "{offered:?}"
            );
        }
    }

    /// ADR-0470 §5: a PQ signal places SDR white at the display's reported SDR
    /// white, and at 203 nits where it reports none or a figure that is no
    /// luminance.
    #[test]
    fn pq_white_follows_the_display() {
        let offered = [SDR, (Format::Rgb10a2Unorm, Spaces::BT2100_PQ)];
        let white_of = |sdr_white_nits: Option<f32>| {
            let hdr = wgpu::DisplayHdrInfo {
                luminance: Some(wgpu::DisplayLuminance {
                    max_nits: Some(1000.0),
                    sdr_white_nits,
                    ..Default::default()
                }),
                headroom: Some(wgpu::DisplayHeadroom {
                    current: Some(4.0),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let resolved = resolve(SurfaceColor::Hdr, &offered, &hdr);
            assert_eq!(resolved.color_space(), wgpu::SurfaceColorSpace::Bt2100Pq);
            let OutputEncoding::Transform(transform) = resolved.output() else {
                panic!("a PQ surface converts in the blit");
            };
            transform.white_nits
        };
        assert_eq!(white_of(Some(240.0)), 240.0);
        assert_eq!(white_of(None), PQ_REFERENCE_WHITE_NITS);

        // The surface's figures count for nothing once the platform reports the
        // display's own headroom, so a PQ pair is taken beside a white that is no
        // luminance, which must not become the PQ white.
        let platform_hdr = DisplayColor::High(
            flui_platform::ColorGamut::Rec2020,
            Ok(Headroom::from_luminance(1000.0, 250.0).expect("headroom")),
        );
        for nits in [0.0, -5.0, f32::NAN, f32::INFINITY] {
            let hdr = wgpu::DisplayHdrInfo {
                luminance: Some(wgpu::DisplayLuminance {
                    max_nits: Some(1000.0),
                    sdr_white_nits: Some(nits),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let resolved = resolve_on(platform_hdr, &offered, &hdr);
            assert_eq!(
                resolved.color_space(),
                wgpu::SurfaceColorSpace::Bt2100Pq,
                "{nits}"
            );
            let OutputEncoding::Transform(transform) = resolved.output() else {
                panic!("a PQ surface converts in the blit");
            };
            assert_eq!(transform.white_nits, PQ_REFERENCE_WHITE_NITS, "{nits}");
        }
    }

    #[test]
    fn an_adapter_that_cannot_blend_the_working_format_gets_srgb8() {
        let offered = [
            (Format::Bgra8Unorm, Spaces::SRGB.union(Spaces::DISPLAY_P3)),
            (Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR),
        ];
        let resolved = ResolvedSurfaceColor::resolve(
            SurfaceColor::Hdr,
            &caps(&offered),
            None,
            &hdr_display(4.0),
            false,
        )
        .expect("SDR pair");
        assert_eq!(resolved.granted(), SurfaceColor::Srgb8);
    }

    #[test]
    fn a_surface_with_only_srgb_formats_is_painted_through_an_unorm_working_target() {
        for srgb_format in [Format::Bgra8UnormSrgb, Format::Rgba8UnormSrgb] {
            let resolved = resolve(
                SurfaceColor::Srgb8,
                &[(srgb_format, Spaces::SRGB)],
                &wgpu::DisplayHdrInfo::default(),
            );
            assert_eq!(resolved.granted(), SurfaceColor::Srgb8);
            assert_eq!(resolved.format(), srgb_format);
            assert_eq!(resolved.color_space(), wgpu::SurfaceColorSpace::Srgb);
            assert_eq!(resolved.working_format(), Format::Rgba8Unorm);
            assert!(matches!(resolved.output(), OutputEncoding::Transform(_)));
        }
    }

    #[test]
    fn a_plain_unorm_pair_beats_an_srgb_format_and_ten_bit_beats_neither() {
        let both = [
            (Format::Bgra8UnormSrgb, Spaces::SRGB),
            (Format::Rgb10a2Unorm, Spaces::SRGB),
            (Format::Rgba8Unorm, Spaces::SRGB),
        ];
        let resolved = resolve(SurfaceColor::Srgb8, &both, &wgpu::DisplayHdrInfo::default());
        assert_eq!(resolved.format(), Format::Rgba8Unorm);
        let without = &both[..2];
        let resolved = resolve(
            SurfaceColor::Srgb8,
            without,
            &wgpu::DisplayHdrInfo::default(),
        );
        assert_eq!(resolved.format(), Format::Rgb10a2Unorm);
        assert_eq!(resolved.output(), OutputEncoding::Identity);
    }

    /// What the painter wrote in sRGB-encoded bytes is what the `*Srgb`
    /// swapchain stores: the blit writes linear values and the hardware
    /// encodes them again.
    #[cfg(feature = "testing")]
    #[test]
    fn an_srgb_format_surface_stores_the_bytes_the_painter_wrote() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("srgb format surface")
        else {
            return;
        };
        let resolved = resolve(
            SurfaceColor::Srgb8,
            &[(Format::Rgba8UnormSrgb, Spaces::SRGB)],
            &wgpu::DisplayHdrInfo::default(),
        );
        let OutputEncoding::Transform(transform) = resolved.output() else {
            panic!("an sRGB-format surface is converted");
        };
        let width = 256u32;
        let (source, _) = crate::tests::support::create_sampleable_target(
            &device,
            "working",
            width,
            1,
            resolved.working_format(),
        );
        let texels: Vec<u8> = (0..width)
            .flat_map(|v| [v as u8, 255 - v as u8, (v as u8) / 2, 255])
            .collect();
        queue.write_texture(
            source.as_image_copy(),
            &texels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 4),
                rows_per_image: Some(1),
            },
            source.size(),
        );
        let (target, view) = crate::tests::support::create_sampleable_target(
            &device,
            "surface",
            width,
            1,
            resolved.format(),
        );
        crate::blit::SurfaceBlitter::new(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
        )
        .present_to_surface(
            &source,
            &target,
            &view,
            OutputEncoding::Transform(transform),
        )
        .expect("presentation submits");
        let stored = crate::tests::support::readback_bytes(&device, &queue, &target, width, 1);
        for (index, (stored, wrote)) in stored.iter().zip(&texels).enumerate() {
            assert!(
                stored.abs_diff(*wrote) <= 1,
                "byte {index}: stored {stored}, painter wrote {wrote}"
            );
        }
    }
    #[test]
    fn a_surface_without_the_sdr_pair_is_refused_whatever_was_asked() {
        let only_hdr = caps(&[(Format::Rgba16Float, Spaces::EXTENDED_SRGB_LINEAR)]);
        for requested in [
            SurfaceColor::Srgb8,
            SurfaceColor::WideGamut,
            SurfaceColor::Hdr,
        ] {
            let error =
                ResolvedSurfaceColor::resolve(requested, &only_hdr, None, &hdr_display(4.0), true)
                    .expect_err("no SDR pair");
            assert!(matches!(
                error,
                Error::UnsupportedSurfaceColorConfiguration { .. }
            ));
        }
    }

    #[test]
    fn tone_mapping_is_the_identity_up_to_white_and_bounded_by_the_headroom() {
        assert_eq!(tone_map([0.2, 0.9, 1.0], 4.0), [0.2, 0.9, 1.0]);
        let mapped = tone_map([8.0, 4.0, 2.0], 4.0);
        assert!(mapped[0] < 4.0 && mapped[0] > 1.0, "{mapped:?}");
        // Hue holds: the ratios between channels are kept.
        assert!((mapped[0] / mapped[1] - 2.0).abs() < 1e-5);
        assert!((mapped[1] / mapped[2] - 2.0).abs() < 1e-5);
        // Monotonic, and continuous in slope at white.
        let a = tone_map([1.5, 0.0, 0.0], 4.0)[0];
        let b = tone_map([3.0, 0.0, 0.0], 4.0)[0];
        assert!(1.0 < a && a < b && b < 4.0);
        let near = tone_map([1.001, 0.0, 0.0], 4.0)[0];
        assert!((near - 1.001).abs() < 1e-4);
        // No headroom: the peak clips to white.
        assert_eq!(tone_map([3.0, 1.5, 0.0], 1.0), [1.0, 0.5, 0.0]);
    }

    #[test]
    fn the_reference_conversion_matches_known_values() {
        let p3 = OutputTransform {
            gamut: Gamut::DisplayP3,
            transfer: Transfer::Srgb,
            headroom: 1.0,
            white_nits: PQ_REFERENCE_WHITE_NITS,
        };
        // White and black are fixed points of every gamut conversion.
        let white = convert_pixel(p3, [1.0; 4]);
        assert!(white.iter().all(|c| (c - 1.0).abs() < 1e-4), "{white:?}");
        // sRGB red is inside P3: it lands at a lower red and a little green.
        let red = convert_pixel(p3, [1.0, 0.0, 0.0, 1.0]);
        assert!(
            (red[0] - 0.917_5).abs() < 2e-3 && (red[1] - 0.200_3).abs() < 2e-3,
            "{red:?}"
        );

        let scrgb = OutputTransform {
            gamut: Gamut::Srgb,
            transfer: Transfer::Linear,
            headroom: 4.0,
            white_nits: PQ_REFERENCE_WHITE_NITS,
        };
        // Mid grey 188/255 encodes ~0.5 linear; alpha stays premultiplied.
        let grey = convert_pixel(scrgb, [0.5 * 0.735_4, 0.5 * 0.735_4, 0.5 * 0.735_4, 0.5]);
        assert!((grey[0] - 0.5 * 0.5).abs() < 2e-3, "{grey:?}");

        let pq = OutputTransform {
            gamut: Gamut::Rec2020,
            transfer: Transfer::Pq,
            headroom: 4.0,
            white_nits: PQ_REFERENCE_WHITE_NITS,
        };
        // SDR white at 203 nits is PQ 0.5807.
        let white = convert_pixel(pq, [1.0; 4]);
        assert!((white[0] - 0.580_7).abs() < 2e-3, "{white:?}");
    }

    #[cfg(feature = "testing")]
    fn f16_bits(value: f32) -> u16 {
        // Round to nearest; the samples are normal, in range and few.
        let bits = value.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
        let mantissa = bits & 0x007f_ffff;
        if value == 0.0 {
            return sign;
        }
        assert!((1..31).contains(&exponent), "{value} is not a normal f16");
        let rounded = (mantissa + 0x1000) >> 13;
        sign | (((exponent as u32) << 10) + rounded) as u16
    }

    #[cfg(feature = "testing")]
    fn f16_value(bits: u16) -> f32 {
        let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
        let exponent = i32::from((bits >> 10) & 0x1f);
        let mantissa = f32::from(bits & 0x3ff);
        match exponent {
            0 => sign * mantissa * 2f32.powi(-24),
            31 => sign * f32::INFINITY,
            _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
        }
    }

    /// The presentation blit and `convert_pixel` agree on every transfer,
    /// gamut, an over-white highlight and a translucent pixel.
    #[cfg(feature = "testing")]
    #[test]
    fn the_presentation_blit_matches_the_reference_conversion() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("present transform")
        else {
            return;
        };
        let samples: [[f32; 4]; 7] = [
            [0.0, 0.0, 0.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [0.2, 0.5, 0.8, 1.0],
            [0.5, 0.25, 0.125, 0.5],
            // A highlight above SDR white, in the working space's extended range.
            [2.5, 1.5, 1.0, 1.0],
            [-0.1, 0.4, 0.4, 1.0],
        ];
        let width = samples.len() as u32;
        let format = wgpu::TextureFormat::Rgba16Float;
        let (source, _) = crate::tests::support::create_sampleable_target(
            &device,
            "present source",
            width,
            1,
            format,
        );
        let texels: Vec<u16> = samples.iter().flatten().map(|&v| f16_bits(v)).collect();
        queue.write_texture(
            source.as_image_copy(),
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(1),
            },
            source.size(),
        );
        let mut presenter = crate::blit::SurfaceBlitter::new(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
        );
        let transforms = [
            OutputTransform {
                gamut: Gamut::DisplayP3,
                transfer: Transfer::Srgb,
                headroom: 1.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            },
            OutputTransform {
                gamut: Gamut::Srgb,
                transfer: Transfer::Linear,
                headroom: 4.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            },
            OutputTransform {
                gamut: Gamut::Srgb,
                transfer: Transfer::SrgbExtended,
                headroom: 2.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            },
            OutputTransform {
                gamut: Gamut::DisplayP3,
                transfer: Transfer::SrgbExtended,
                headroom: 4.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            },
            OutputTransform {
                gamut: Gamut::Rec2020,
                transfer: Transfer::Pq,
                headroom: 4.0,
                white_nits: PQ_REFERENCE_WHITE_NITS,
            },
            // A display whose SDR white is not the reference one (ADR-0470 §5).
            OutputTransform {
                gamut: Gamut::Rec2020,
                transfer: Transfer::Pq,
                headroom: 4.0,
                white_nits: 240.0,
            },
        ];
        for transform in transforms {
            let (target, view) = crate::tests::support::create_sampleable_target(
                &device,
                "present target",
                width,
                1,
                format,
            );
            presenter
                .present_to_surface(
                    &source,
                    &target,
                    &view,
                    OutputEncoding::Transform(transform),
                )
                .expect("presentation submits");
            let bytes =
                crate::tests::support::readback_texels(&device, &queue, &target, width, 1, 8);
            let (halves, _) = bytes.as_chunks::<2>();
            for (index, sample) in samples.iter().enumerate() {
                let expected = convert_pixel(transform, *sample);
                for channel in 0..4 {
                    let actual = f16_value(u16::from_le_bytes(halves[index * 4 + channel]));
                    let tolerance = 3e-3 + 2e-3 * expected[channel].abs();
                    assert!(
                        (actual - expected[channel]).abs() <= tolerance,
                        "{transform:?} sample {index} channel {channel}: {actual} vs {}",
                        expected[channel]
                    );
                }
            }
        }
    }

    /// ADR-0470 §5: the blit writes SDR white to a PQ surface at the display's
    /// SDR white, the PQ code of 400 nits on a display that reports 400, not of
    /// the 203-nit reference.
    #[cfg(feature = "testing")]
    #[test]
    fn the_presentation_blit_places_pq_white_at_the_display_white() {
        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("present PQ white")
        else {
            return;
        };
        let format = wgpu::TextureFormat::Rgba16Float;
        let (source, _) =
            crate::tests::support::create_sampleable_target(&device, "PQ source", 1, 1, format);
        let white: Vec<u16> = [1.0_f32; 4].iter().map(|&v| f16_bits(v)).collect();
        queue.write_texture(
            source.as_image_copy(),
            bytemuck::cast_slice(&white),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(8),
                rows_per_image: Some(1),
            },
            source.size(),
        );
        let mut presenter = crate::blit::SurfaceBlitter::new(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
        );
        let (target, view) =
            crate::tests::support::create_sampleable_target(&device, "PQ target", 1, 1, format);
        presenter
            .present_to_surface(
                &source,
                &target,
                &view,
                OutputEncoding::Transform(OutputTransform {
                    gamut: Gamut::Rec2020,
                    transfer: Transfer::Pq,
                    headroom: 4.0,
                    white_nits: 400.0,
                }),
            )
            .expect("presentation submits");
        let bytes = crate::tests::support::readback_texels(&device, &queue, &target, 1, 1, 8);
        let (halves, _) = bytes.as_chunks::<2>();
        let at_display = pq_encode(400.0 / 10_000.0);
        let at_reference = pq_encode(PQ_REFERENCE_WHITE_NITS / 10_000.0);
        assert!(at_display - at_reference > 0.02, "the two whites differ");
        for half in &halves[..3] {
            let actual = f16_value(u16::from_le_bytes(*half));
            assert!(
                (actual - at_display).abs() < 3e-3,
                "{actual} against {at_display}, the reference white is {at_reference}"
            );
        }
    }

    /// Painting in the `Rgba16Float` working target and presenting to an 8-bit
    /// Display P3 surface lands each swatch where the reference conversion
    /// puts the sRGB value the painter was given, translucent blends included.
    #[cfg(feature = "testing")]
    #[test]
    fn a_wide_gamut_frame_reaches_the_surface_through_the_working_target() {
        use flui_foundation::geometry::Rect;
        use flui_painting::paint::Paint;
        use flui_painting::styling::Color;

        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("wide gamut frame")
        else {
            return;
        };
        let size = 64;
        let working = wgpu::TextureFormat::Rgba16Float;
        let surface_format = wgpu::TextureFormat::Rgba8Unorm;
        let (source, view) = crate::tests::support::create_sampleable_target(
            &device, "working", size, size, working,
        );
        crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
        let mut painter = crate::painter::FramePainter::with_shared_device(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
            working,
            (size, size),
        );
        let swatches = [
            (
                Color::rgb(229, 57, 53),
                [229.0 / 255.0, 57.0 / 255.0, 53.0 / 255.0, 1.0],
            ),
            (Color::rgb(255, 0, 0), [1.0, 0.0, 0.0, 1.0]),
            (
                Color::rgb(30, 144, 255),
                [30.0 / 255.0, 144.0 / 255.0, 1.0, 1.0],
            ),
            // Over the black underlay: half-covered grey, premultiplied.
            (Color::rgba(128, 128, 128, 128), [0.25, 0.25, 0.25, 1.0]),
        ];
        for (index, (color, _)) in swatches.iter().enumerate() {
            painter.draw_rect(
                Rect::from_xywh(f64::from(index as f32 * 10.0), 0.0, 10.0, 64.0),
                &Paint::fill(*color),
            );
        }
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut encoder)
            .expect("paint swatches");
        queue.submit(encoder.finish());

        let (target, target_view) = crate::tests::support::create_sampleable_target(
            &device,
            "surface",
            size,
            size,
            surface_format,
        );
        let transform = OutputTransform {
            gamut: Gamut::DisplayP3,
            transfer: Transfer::Srgb,
            headroom: 1.0,
            white_nits: PQ_REFERENCE_WHITE_NITS,
        };
        crate::blit::SurfaceBlitter::new(
            std::sync::Arc::clone(&device),
            std::sync::Arc::clone(&queue),
        )
        .present_to_surface(
            &source,
            &target,
            &target_view,
            OutputEncoding::Transform(transform),
        )
        .expect("presentation submits");
        let bytes = crate::tests::support::readback_bytes(&device, &queue, &target, size, size);
        for (index, (_, painted)) in swatches.iter().enumerate() {
            let expected = convert_pixel(transform, *painted);
            let offset = (32 * size as usize + index * 10 + 5) * 4;
            for channel in 0..3 {
                let actual = f32::from(bytes[offset + channel]) / 255.0;
                assert!(
                    (actual - expected[channel]).abs() <= 2.5 / 255.0,
                    "swatch {index} channel {channel}: {actual} vs {}",
                    expected[channel]
                );
            }
        }
        // The wide-gamut conversion is not a copy: P3 red is not 255 in red alone.
        let red = 32 * size as usize * 4 + 15 * 4;
        assert!(
            bytes[red] < 250 && bytes[red + 1] > 30,
            "{:?}",
            &bytes[red..red + 4]
        );
    }
}
