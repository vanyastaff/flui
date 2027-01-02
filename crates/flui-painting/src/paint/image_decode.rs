//! Encoded image bytes (PNG, JPEG, GIF, `KTX 2.0`) decoded into an [`Image`] in the
//! working encoding at the source's size or reduced to a smaller one, with the decoded
//! size bounded before any pixel is decoded.

use super::image::Image;
use super::image_gain_map::{attach as attach_gain_map, is_jpeg};
use super::image_hdr::{Cicp, HdrConversion};
use super::image_orientation::Turn;
use super::image_png::is_png;
use super::image_profile::{
    SourcePixels, WorkingConversion, cicp_profile, parse_profile, profile_cicp, refuse_profile,
};
use super::image_request::DecodedImage;
use super::ktx2::{KTX2_MAGIC, Ktx2Image};

/// The largest image a decode produces, in bytes at its stored depth: 256 MiB (a
/// 64 MP RGBA8 image, a 32 MP `Rgba16Float` one), and 128 MiB on Android, iOS and the
/// web.
///
/// Checked against the header's dimensions before any pixel is decoded, both
/// at the image's own depth (the decoder's buffer: eight bytes a pixel for a
/// 16-bit RGBA PNG) and as the RGBA8 copy, and given to the decoder as its
/// allocation limit, so an image that compresses small but decodes huge is
/// refused instead of allocating. An HDR image, and one its code points or profile
/// make wider than sRGB, is checked again as its `Rgba16Float` copy, eight bytes a
/// pixel, before that copy is allocated; a JPEG's gain map is decoded only into
/// what its base leaves of the limit. The limit bounds
/// each block a decode asks for, not their sum: a decode near the limit holds
/// several at once (a decoder's working planes, its buffer, the RGBA8 copy, for a
/// photo stored on its side the copy it is turned into, and for a reduced decode its
/// premultiplied copy and one filter pass).
#[cfg(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))]
pub const MAX_DECODED_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
/// The largest image a decode produces, in bytes at its stored depth: 256 MiB (a
/// 64 MP RGBA8 image, a 32 MP `Rgba16Float` one), and 128 MiB on Android, iOS and the
/// web.
///
/// Checked against the header's dimensions before any pixel is decoded, both
/// at the image's own depth (the decoder's buffer: eight bytes a pixel for a
/// 16-bit RGBA PNG) and as the RGBA8 copy, and given to the decoder as its
/// allocation limit, so an image that compresses small but decodes huge is
/// refused instead of allocating. An HDR image, and one its code points or profile
/// make wider than sRGB, is checked again as its `Rgba16Float` copy, eight bytes a
/// pixel, before that copy is allocated; a JPEG's gain map is decoded only into
/// what its base leaves of the limit. The limit bounds
/// each block a decode asks for, not their sum: a decode near the limit holds
/// several at once (a decoder's working planes, its buffer, the RGBA8 copy, for a
/// photo stored on its side the copy it is turned into, and for a reduced decode its
/// premultiplied copy and one filter pass).
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
pub const MAX_DECODED_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

/// Why encoded bytes did not decode into an [`Image`].
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ImageDecodeError {
    /// The image would decode past [`MAX_DECODED_IMAGE_BYTES`]; nothing was
    /// decoded, or, for an HDR image or one wider than sRGB, its `Rgba16Float` copy
    /// was not allocated.
    #[error(
        "the decoded image would take {requested} bytes, larger than the {limit} a decode takes"
    )]
    TooLarge {
        /// The bytes the header's dimensions ask for, in the larger of the
        /// decoder's buffer at the image's own depth and the RGBA8 copy, or in
        /// the `Rgba16Float` copy of an HDR image or one wider than sRGB, saturated at
        /// `u64::MAX`; `u64::MAX` too when the decoder refused an allocation past
        /// the limit before the dimensions were read.
        requested: u64,
        /// [`MAX_DECODED_IMAGE_BYTES`].
        limit: u64,
    },
    /// The bytes are not an image in a format this build decodes, or are
    /// broken.
    #[error("the image does not decode: {0}")]
    Malformed(String),
}

impl Image {
    /// Decode encoded image bytes (PNG, JPEG, GIF or a `KTX 2.0` container,
    /// told apart by their content) at the source's size, as
    /// [`decode_at`](Self::decode_at) does.
    ///
    /// CPU-bound and synchronous: call it off the frame path.
    ///
    /// # Errors
    ///
    /// As [`decode_at`](Self::decode_at).
    pub fn decode(bytes: &[u8]) -> Result<Self, ImageDecodeError> {
        Self::decode_at(bytes, |source| source).map(|decoded| decoded.pixels)
    }

    /// Decode encoded image bytes and keep them at the size `size_for`
    /// answers for the source's size in pixels, each axis clamped to
    /// `1..=source`: the source decodes in full under the limits below, then
    /// reduces in premultiplied alpha (ADR-0422 §7).
    ///
    /// A PNG's `cICP` chunk names its colour first, then its ICC profile, whose own
    /// `cicp` tag comes before its curves:
    ///
    /// - PQ or HLG over full-range RGB in BT.709, Display P3 or BT.2020 primaries
    ///   decodes scene-referred (ADR-0477 §1): linear light over 203-nit white, stored
    ///   as [`ImagePixels::Rgba16Float`](super::ImagePixels::Rgba16Float) with
    ///   [`ImageRange::Hdr`](super::ImageRange::Hdr) as its [`range`](Self::range).
    /// - Other code points, and a profile, convert into the working encoding
    ///   (extended-range sRGB, ADR-0470 §3): the image stays RGBA8 where every channel
    ///   lands within half a code step of `0.0..=1.0`, and is stored as `Rgba16Float`
    ///   otherwise.
    /// - An image with neither, or with sRGB, decodes as RGBA8 with no conversion; so
    ///   does one whose code points or profile a decode refuses (a narrow range, a
    ///   matrix other than RGB's, a profile over 1 MiB or one `moxcms` refuses), which
    ///   logs `image_profile_refused` at `warn` on `flui.painting`.
    ///
    /// A JPEG that carries a gain map (ISO 21496-1 or Ultra HDR's XMP) keeps it beside
    /// its base, reduced by the base's factor, as
    /// [`ImageRange::GainMapped`](super::ImageRange::GainMapped); a map the decode
    /// refuses leaves the base SDR and logs `image_gain_map_refused`.
    ///
    /// An Exif orientation, of a JPEG or of a PNG's `eXIf` chunk before its pixels, turns
    /// the image the way it is to be shown: the source's size is the shown one, for
    /// `size_for` and in [`DecodedImage::source_size`], and a gain map turns with its base.
    /// An Exif without a readable orientation leaves the pixels as they are stored, and of
    /// several Exif segments of a JPEG the last is read.
    ///
    /// `size_for` runs once, on this thread, after the source has decoded;
    /// bytes that do not decode fail before it runs.
    ///
    /// A `KTX 2.0` container keeps its source size whatever `size_for`
    /// answers: its blocks do not reduce without being encoded again. It keeps
    /// its blocks and mip levels for the GPU upload
    /// ([`ImageContent::Ktx2`](super::ImageContent::Ktx2)) and decodes none of
    /// them here, so a container whose format this build cannot decode on the
    /// CPU loads and is refused at an upload to a device without the format
    /// (ADR-0474). It carries no profile.
    ///
    /// CPU-bound and synchronous: call it off the frame path.
    ///
    /// # Errors
    ///
    /// [`ImageDecodeError::TooLarge`] when the header's dimensions ask for more
    /// than [`MAX_DECODED_IMAGE_BYTES`] at the image's own depth or as RGBA8,
    /// before any pixel is decoded, or as `Rgba16Float` for an HDR image or one wider
    /// than sRGB, before that copy is allocated (a gain map past what its base leaves
    /// is refused, not the decode);
    /// [`ImageDecodeError::Malformed`] for bytes that are not such an image.
    pub fn decode_at(
        bytes: &[u8],
        size_for: impl FnOnce((u32, u32)) -> (u32, u32),
    ) -> Result<DecodedImage, ImageDecodeError> {
        Self::decode_turned(bytes, |turn| turn, size_for)
    }

    /// Decodes `bytes` as [`decode`](Self::decode) does, but for the turn their Exif
    /// asks for: the pixels stand where the file stores them, which is where the
    /// texture coordinates of a model address them.
    pub(crate) fn decode_as_stored(bytes: &[u8]) -> Result<Self, ImageDecodeError> {
        Self::decode_turned(bytes, |_| Turn::default(), |stored| stored)
            .map(|decoded| decoded.pixels)
    }

    /// [`decode_at`](Self::decode_at) of an image shown turned as `turn_of` answers for
    /// the turn its Exif asks for.
    fn decode_turned(
        bytes: &[u8],
        turn_of: impl FnOnce(Turn) -> Turn,
        size_for: impl FnOnce((u32, u32)) -> (u32, u32),
    ) -> Result<DecodedImage, ImageDecodeError> {
        // The formats this build decodes are PNG through `png`, which gives its
        // `cICP` and `iCCP`; JPEG through `zune-jpeg`, which gives its APP2 ICC
        // profile, a JPEG's gain map read beside it (`image_gain_map`); GIF through
        // `image`; and KTX2. AVIF, HEIF and JPEG XL have no decoder in the build
        // (docs/gaps.md, "No HDR, wide gamut or colour management").
        if let Some(image) = decode_ktx2(bytes) {
            let pixels = image?;
            let source_size = (pixels.width(), pixels.height());
            // Blocks do not reduce without being encoded again: the source
            // keeps its own size, which covers every size asked. `size_for`
            // still runs once, as for any source.
            let _kept_whole = size_for(source_size);
            return Ok(DecodedImage {
                pixels,
                source_size,
            });
        }
        let DecodedSource {
            image,
            translucent,
            profile,
            cicp,
            turn,
        } = decode_full(bytes)?;
        let turn = turn_of(turn);
        // Every size a caller sees is the shown one; the pixels reduce as they are
        // stored, so a turn moves no more of them than the image keeps.
        let stored = (image.width(), image.height());
        let source_size = turn.size(stored);
        let (width, height) = size_for(source_size);
        let target = turn.size((
            width.clamp(1, source_size.0.max(1)),
            height.clamp(1, source_size.1.max(1)),
        ));
        let reduced = target != stored;
        // A 16-bit source converts from its own depth, reduced at that depth, when its
        // RGBA copy fits the limit, so a PQ or HLG curve keeps its 16 bits.
        let source = |image: image::DynamicImage| -> Result<SourcePixels, ImageDecodeError> {
            let sixteen_bit = matches!(
                image.color(),
                image::ColorType::L16
                    | image::ColorType::La16
                    | image::ColorType::Rgb16
                    | image::ColorType::Rgba16
            );
            let rgba16_bytes = u64::from(source_size.0)
                .checked_mul(u64::from(source_size.1))
                .and_then(|pixels| pixels.checked_mul(8))
                .unwrap_or(u64::MAX);
            Ok(if sixteen_bit && rgba16_bytes <= MAX_DECODED_IMAGE_BYTES {
                let rgba = image.into_rgba16();
                SourcePixels::Rgba16(turn.image(if reduced {
                    super::image_downscale::downscale16(rgba, translucent, target)?
                } else {
                    rgba
                }))
            } else {
                SourcePixels::Rgba8(turn.image(rgba8_at(image, translucent, target, reduced)?))
            })
        };
        let pixels = match SourceColour::of(cicp, profile.as_deref()) {
            SourceColour::Hdr(conversion) => {
                conversion.convert(&source(image)?, MAX_DECODED_IMAGE_BYTES)?
            }
            SourceColour::Profile(conversion) => {
                conversion.convert(&source(image)?, MAX_DECODED_IMAGE_BYTES)?
            }
            SourceColour::Srgb => {
                let rgba = turn.image(rgba8_at(image, translucent, target, reduced)?);
                let (width, height) = rgba.dimensions();
                Self::try_from_rgba8(width, height, rgba.into_raw())
                    .map_err(|error| ImageDecodeError::Malformed(error.to_string()))?
            }
        };
        let pixels = if is_jpeg(bytes) {
            attach_gain_map(pixels, bytes, stored, turn, MAX_DECODED_IMAGE_BYTES)
        } else {
            pixels
        };
        Ok(DecodedImage {
            pixels,
            source_size,
        })
    }
}

/// `image` as RGBA8 at `target`, reduced when `reduced`, in premultiplied alpha where it
/// is `translucent`.
fn rgba8_at(
    image: image::DynamicImage,
    translucent: bool,
    target: (u32, u32),
    reduced: bool,
) -> Result<image::RgbaImage, ImageDecodeError> {
    if reduced {
        super::image_downscale::downscale(image.into_rgba8(), translucent, target)
    } else {
        Ok(image.into_rgba8())
    }
}

/// A source decoded at its own size and depth, as it is stored, what names its
/// colour (the ICC profile it carries and a PNG's `cICP` code points), and the turn
/// its Exif asks for.
pub(super) struct DecodedSource {
    pub(super) image: image::DynamicImage,
    /// Whether a pixel may let anything through: an opaque source decodes with an alpha
    /// channel too, and reduces without weighing by it.
    pub(super) translucent: bool,
    /// The ICC profile, inflated.
    pub(super) profile: Option<Vec<u8>>,
    /// A PNG's `cICP` code points.
    pub(super) cicp: Option<Cicp>,
    pub(super) turn: Turn,
}

/// How a decoded source reaches the working encoding.
enum SourceColour {
    /// Its pixels are sRGB already.
    Srgb,
    /// A profile, or code points that are not PQ or HLG, converted by `moxcms`
    /// (ADR-0470 §3).
    Profile(WorkingConversion),
    /// PQ or HLG, decoded scene-referred (ADR-0477 §1).
    Hdr(HdrConversion),
}

impl SourceColour {
    /// The conversion a source's `cICP` code points and ICC profile ask for. The code
    /// points come first, as the PNG standard orders them; ones a decode does not
    /// convert leave the profile to decide. A profile's own `cicp` tag naming PQ or
    /// HLG makes the image HDR. Each refusal logs `image_profile_refused`.
    fn of(cicp: Option<Cicp>, icc: Option<&[u8]>) -> Self {
        let from_profile = |profile: &moxcms::ColorProfile| {
            WorkingConversion::of(profile).map_or(Self::Srgb, Self::Profile)
        };
        if let Some(cicp) = cicp {
            if let Some(hdr) = HdrConversion::of(cicp) {
                return Self::Hdr(hdr);
            }
            if let Some(profile) = cicp_profile(cicp) {
                return from_profile(&profile);
            }
        }
        let Some(profile) = icc.and_then(parse_profile) else {
            return Self::Srgb;
        };
        if let Some(cicp) = profile_cicp(&profile) {
            if let Some(hdr) = HdrConversion::of(cicp) {
                return Self::Hdr(hdr);
            }
            if HdrConversion::names_hdr(cicp) {
                refuse_profile(&format_args!(
                    "the profile's cicp tag names PQ or HLG over samples a decode does not \
                     read as HDR, so its curves decide: {cicp:?}"
                ));
            }
        }
        from_profile(&profile)
    }
}

/// The source decoded at its own size and depth, bounded before any pixel is
/// decoded, with what names its colour. A PNG decodes through `png`, a JPEG through
/// `zune-jpeg`, and every other format, with the JPEGs `image_jpeg` leaves, through
/// `image`.
fn decode_full(bytes: &[u8]) -> Result<DecodedSource, ImageDecodeError> {
    use image::ImageDecoder as _;

    let limit = MAX_DECODED_IMAGE_BYTES;
    if is_png(bytes) {
        return super::image_png::decode(bytes, limit);
    }
    if is_jpeg(bytes)
        && let Some(decoded_source) = super::image_jpeg::decode(bytes, limit)
    {
        return decoded_source;
    }
    let malformed = |error: image::ImageError| match error {
        image::ImageError::Limits(_) => ImageDecodeError::TooLarge {
            requested: u64::MAX,
            limit,
        },
        error => ImageDecodeError::Malformed(error.to_string()),
    };
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| ImageDecodeError::Malformed(error.to_string()))?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(malformed)?;
    let (width, height) = decoder.dimensions();
    // `u32::MAX² × 4` does not fit in a u64: it saturates.
    let rgba8 = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .unwrap_or(u64::MAX);
    // `from_decoder` first allocates one block of `total_bytes` (saturated
    // at `u64::MAX` by the decoder) for the pixels at their own depth,
    // which the decoder's allocation limit does not count: a 16-bit RGBA
    // PNG takes twice its RGBA8 copy there.
    let requested = rgba8.max(decoder.total_bytes());
    if requested > limit {
        return Err(ImageDecodeError::TooLarge { requested, limit });
    }
    // A profile the decoder fails to read is no profile: the pixels still decode.
    let profile = decoder.icc_profile().ok().flatten();
    // An Exif the decoder fails to read asks for no turn, for the same reason.
    let turn = decoder.orientation().map_or_default(Turn::from);
    let translucent = decoder.color_type().has_alpha();
    let image = image::DynamicImage::from_decoder(decoder).map_err(malformed)?;
    Ok(DecodedSource {
        image,
        translucent,
        profile,
        cicp: None,
        turn,
    })
}

/// The image a `KTX 2.0` container holds, or `None` for bytes that are not one: its blocks
/// and mip levels, kept for the GPU upload with no pixels ([`ImageContent::Ktx2`](super::ImageContent::Ktx2),
/// ADR-0474). The header's size is checked against [`MAX_DECODED_IMAGE_BYTES`] before any
/// level is read, so a level a reader decodes later stays under it too.
fn decode_ktx2(bytes: &[u8]) -> Option<Result<Image, ImageDecodeError>> {
    if !bytes.starts_with(&KTX2_MAGIC) {
        return None;
    }
    let header = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|field| <[u8; 4]>::try_from(field).ok())
            .map(u32::from_le_bytes)
    };
    let limit = MAX_DECODED_IMAGE_BYTES;
    Some((|| {
        let malformed =
            |error: super::ktx2::Ktx2Error| ImageDecodeError::Malformed(error.to_string());
        let (Some(width), Some(height)) = (header(20), header(24)) else {
            return Err(malformed(super::ktx2::Ktx2Error::InvalidHeader));
        };
        let requested = u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .unwrap_or(u64::MAX);
        if requested > limit {
            return Err(ImageDecodeError::TooLarge { requested, limit });
        }
        let ktx2 = Ktx2Image::parse(bytes).map_err(malformed)?;
        Ok(Image::from_ktx2(ktx2))
    })())
}
