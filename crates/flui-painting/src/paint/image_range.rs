//! What an image's pixels mean above SDR white (ADR-0477): SDR, scene-referred HDR
//! relative to 203-nit white, or an SDR or HDR base with the gain map that takes it
//! to its alternate rendition at the headroom of the window that shows it.

/// The largest magnitude a gain map's log2 gain or headroom may take: 2¹⁶ times
/// SDR white, past any display's reach. A larger value is refused, so the weighted
/// gain stays finite in `f32`.
const MAX_LOG2_GAIN: f32 = 16.0;

/// The largest magnitude of a gain map's offset, in units of SDR white.
const MAX_OFFSET: f32 = 1.0;

/// The largest gamma a gain map's samples are encoded with.
const MAX_GAMMA: f32 = 16.0;

/// What an [`Image`](super::Image)'s pixels mean above SDR white (ADR-0477).
///
/// [`Image::range`](super::Image::range) answers it; a decode sets it
/// ([`Image::decode_at`](super::Image::decode_at)).
///
/// ```
/// use flui_painting::{paint::{Image, ImageRange}, styling::Color};
///
/// assert_eq!(Image::solid_color(1, 1, Color::RED).range(), &ImageRange::Sdr);
/// ```
#[derive(Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum ImageRange {
    /// Display-referred pixels whose white is SDR white.
    #[default]
    Sdr,
    /// PQ or HLG pixels decoded scene-referred into the working encoding, `1.0` at
    /// the 203-nit reference white of ITU-R BT.2408. A window with headroom shows
    /// them through its presentation's tone curve. A window without headroom, which
    /// has no such curve, divides a texel brighter than SDR white by its brightest
    /// channel where the image is sampled, so a highlight keeps its hue instead of
    /// clipping each channel.
    Hdr,
    /// A base and the gain map (ISO 21496-1) that takes it to its alternate
    /// rendition, weighted by the headroom of the window that samples it.
    GainMapped(GainMap),
}

/// A gain map: its pixels and the metadata that turns them into a gain
/// (ISO 21496-1, Ultra HDR's XMP `hdrgm`).
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "GainMapFields"))]
pub struct GainMap {
    pixels: GainMapPixels,
    metadata: GainMapMetadata,
}

/// [`GainMap`]'s serde fields, checked by [`GainMap::try_new`] as they are read.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct GainMapFields {
    pixels: GainMapPixels,
    metadata: GainMapMetadata,
}

#[cfg(feature = "serde")]
impl TryFrom<GainMapFields> for GainMap {
    type Error = InvalidGainMap;

    fn try_from(form: GainMapFields) -> Result<Self, InvalidGainMap> {
        Self::try_new(form.pixels, form.metadata)
    }
}

impl GainMap {
    /// A gain map of `pixels` read through `metadata`.
    ///
    /// # Errors
    ///
    /// [`InvalidGainMap`] for metadata with a value that is not finite or lies
    /// outside the range a gain map can mean: a log2 gain or headroom past ±16, a
    /// minimum gain above the maximum, an offset past ±1, a gamma not in `(0, 16]`,
    /// a negative headroom, or a base headroom equal to the alternate's.
    pub fn try_new(
        pixels: GainMapPixels,
        metadata: GainMapMetadata,
    ) -> Result<Self, InvalidGainMap> {
        metadata.validate()?;
        Ok(Self { pixels, metadata })
    }

    /// The map's pixels.
    #[must_use]
    pub const fn pixels(&self) -> &GainMapPixels {
        &self.pixels
    }

    /// How the map's pixels become a gain.
    #[must_use]
    pub const fn metadata(&self) -> &GainMapMetadata {
        &self.metadata
    }
}

/// The channels a gain map stores.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum GainMapChannels {
    /// One gain for every colour channel: one byte a pixel.
    One,
    /// A gain per colour channel, stored as RGBA8 with an opaque alpha: four bytes
    /// a pixel, the layout a GPU uploads.
    Three,
}

impl GainMapChannels {
    /// The bytes one pixel takes.
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::One => 1,
            Self::Three => 4,
        }
    }
}

/// A gain map's pixels, row-major, each sample in `0..=255` before its gamma.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(try_from = "GainMapPixelsFields"))]
pub struct GainMapPixels {
    width: u32,
    height: u32,
    channels: GainMapChannels,
    data: Vec<u8>,
}

/// [`GainMapPixels`]' serde fields, checked by [`GainMapPixels::try_new`] as they are
/// read.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct GainMapPixelsFields {
    width: u32,
    height: u32,
    channels: GainMapChannels,
    data: Vec<u8>,
}

#[cfg(feature = "serde")]
impl TryFrom<GainMapPixelsFields> for GainMapPixels {
    type Error = InvalidGainMap;

    fn try_from(form: GainMapPixelsFields) -> Result<Self, InvalidGainMap> {
        Self::try_new(form.width, form.height, form.channels, form.data)
    }
}

impl GainMapPixels {
    /// `width` by `height` samples of `channels` stored as `data`.
    ///
    /// # Errors
    ///
    /// [`InvalidGainMap::Empty`] for a side of zero;
    /// [`InvalidGainMap::LengthMismatch`] when `data` is not `width * height` times
    /// [`GainMapChannels::bytes_per_pixel`] long, or that count overflows `usize`.
    pub fn try_new(
        width: u32,
        height: u32,
        channels: GainMapChannels,
        data: Vec<u8>,
    ) -> Result<Self, InvalidGainMap> {
        if width == 0 || height == 0 {
            return Err(InvalidGainMap::Empty);
        }
        let expected = usize::try_from(width)
            .ok()
            .and_then(|width| width.checked_mul(usize::try_from(height).ok()?))
            .and_then(|pixels| pixels.checked_mul(channels.bytes_per_pixel()));
        if expected != Some(data.len()) {
            return Err(InvalidGainMap::LengthMismatch {
                width,
                height,
                actual: data.len(),
            });
        }
        Ok(Self {
            width,
            height,
            channels,
            data,
        })
    }

    /// The map's width in samples.
    #[must_use]
    pub const fn width(&self) -> u32 {
        self.width
    }

    /// The map's height in samples.
    #[must_use]
    pub const fn height(&self) -> u32 {
        self.height
    }

    /// The channels each sample holds.
    #[must_use]
    pub const fn channels(&self) -> GainMapChannels {
        self.channels
    }

    /// The samples, row-major, in the layout [`channels`](Self::channels) names.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

/// How a gain map's samples become a gain (ISO 21496-1 §5): per colour channel, a
/// sample `s` raised to `1 / gamma` places the log2 gain between `gain_min` and
/// `gain_max`, and at weight `W` the base's linear value `B` becomes
/// `(B + offset_base) · 2^(W · gain) − offset_alternate`.
///
/// `W` is `(log2 h − headroom_base) / (headroom_alternate − headroom_base)` clamped
/// to `0..=1`, for the headroom `h` of the window that shows the image. A base that
/// is the HDR rendition has the larger headroom, and the same formula weighs it
/// toward the SDR one as `h` falls.
///
/// The gain applies in the working space's linear sRGB, where the decode has
/// already brought the base. ISO 21496-1 applies it in the base's own primaries
/// or, when the metadata says so, the alternate's; for a map whose channels share
/// their metadata and gain the two agree, since the offset is the same on every
/// channel and a primaries matrix keeps white.
///
/// ```
/// use flui_painting::paint::GainMapMetadata;
///
/// // An SDR base whose alternate rendition reaches four times SDR white.
/// let metadata = GainMapMetadata::new(0.0, 2.0).gain_max([2.0; 3]);
/// assert_eq!(metadata.gain_min, [0.0; 3]);
/// assert_eq!(metadata.offset_base, [1.0 / 64.0; 3]);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct GainMapMetadata {
    /// The log2 gain of a sample of zero, per channel.
    pub gain_min: [f32; 3],
    /// The log2 gain of a sample of one, per channel.
    pub gain_max: [f32; 3],
    /// The gamma the samples are encoded with, per channel.
    pub gamma: [f32; 3],
    /// Added to the base's linear value before the gain, per channel.
    pub offset_base: [f32; 3],
    /// Taken from the gained value after the gain, per channel.
    pub offset_alternate: [f32; 3],
    /// The log2 headroom the base is graded for: `0` for an SDR base.
    pub headroom_base: f32,
    /// The log2 headroom the alternate rendition is graded for.
    pub headroom_alternate: f32,
}

impl GainMapMetadata {
    /// Metadata between a base graded for `headroom_base` and an alternate graded for
    /// `headroom_alternate`, both log2, with the defaults Ultra HDR's XMP gives an
    /// absent field: a gain from `0` to `headroom_alternate`, gamma `1` and offsets
    /// of `1/64`.
    #[must_use]
    pub const fn new(headroom_base: f32, headroom_alternate: f32) -> Self {
        Self {
            gain_min: [0.0; 3],
            gain_max: [headroom_alternate; 3],
            gamma: [1.0; 3],
            offset_base: [1.0 / 64.0; 3],
            offset_alternate: [1.0 / 64.0; 3],
            headroom_base,
            headroom_alternate,
        }
    }

    /// The log2 gain of a sample of zero, per channel.
    #[must_use]
    pub const fn gain_min(mut self, gain_min: [f32; 3]) -> Self {
        self.gain_min = gain_min;
        self
    }

    /// The log2 gain of a sample of one, per channel.
    #[must_use]
    pub const fn gain_max(mut self, gain_max: [f32; 3]) -> Self {
        self.gain_max = gain_max;
        self
    }

    /// The gamma the samples are encoded with, per channel.
    #[must_use]
    pub const fn gamma(mut self, gamma: [f32; 3]) -> Self {
        self.gamma = gamma;
        self
    }

    /// The offsets added before the gain and taken after it, per channel.
    #[must_use]
    pub const fn offsets(mut self, base: [f32; 3], alternate: [f32; 3]) -> Self {
        self.offset_base = base;
        self.offset_alternate = alternate;
        self
    }

    /// Whether every value is finite and inside the range a gain map can mean.
    fn validate(&self) -> Result<(), InvalidGainMap> {
        let within = |values: &[f32], bound: f32| {
            values
                .iter()
                .all(|value| value.is_finite() && value.abs() <= bound)
        };
        let fields: [(&'static str, bool); 7] = [
            ("gain_min", within(&self.gain_min, MAX_LOG2_GAIN)),
            ("gain_max", within(&self.gain_max, MAX_LOG2_GAIN)),
            (
                "gamma",
                self.gamma
                    .iter()
                    .all(|gamma| *gamma > 0.0 && *gamma <= MAX_GAMMA),
            ),
            ("offset_base", within(&self.offset_base, MAX_OFFSET)),
            (
                "offset_alternate",
                within(&self.offset_alternate, MAX_OFFSET),
            ),
            (
                "headroom_base",
                within(&[self.headroom_base], MAX_LOG2_GAIN) && self.headroom_base >= 0.0,
            ),
            (
                "headroom_alternate",
                within(&[self.headroom_alternate], MAX_LOG2_GAIN)
                    && self.headroom_alternate >= 0.0
                    && self.headroom_alternate != self.headroom_base,
            ),
        ];
        if let Some((field, _)) = fields.iter().find(|(_, valid)| !valid) {
            return Err(InvalidGainMap::OutOfRange { field });
        }
        if self
            .gain_min
            .iter()
            .zip(&self.gain_max)
            .any(|(min, max)| min > max)
        {
            return Err(InvalidGainMap::OutOfRange { field: "gain_min" });
        }
        Ok(())
    }
}

/// Why a gain map was refused.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum InvalidGainMap {
    /// The map has a side of zero.
    #[error("a gain map has no samples")]
    Empty,
    /// The samples are not as long as the map's size and channels ask.
    #[error("a {width}x{height} gain map does not fit {actual} bytes")]
    LengthMismatch {
        /// The map's width.
        width: u32,
        /// The map's height.
        height: u32,
        /// `data.len()`.
        actual: usize,
    },
    /// A metadata field is not finite or lies outside its range.
    #[error("the gain map's {field} is out of range")]
    OutOfRange {
        /// The field's name in [`GainMapMetadata`].
        field: &'static str,
    },
    /// The map is wider or taller than the image it belongs to.
    #[error("a {map_width}x{map_height} gain map is larger than its {width}x{height} base")]
    LargerThanBase {
        /// The map's width.
        map_width: u32,
        /// The map's height.
        map_height: u32,
        /// The base's width.
        width: u32,
        /// The base's height.
        height: u32,
    },
    /// The image holds a `KTX 2.0` container, whose blocks carry no range: an HDR
    /// or gain-mapped image is decoded pixels (ADR-0477 §1).
    #[error("a KTX 2.0 image carries no range")]
    NotPixels,
}
