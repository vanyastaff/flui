//! A JPEG's gain map kept beside its base at decode (ADR-0477 §1): the map is the
//! second image of the file's Multi-Picture Format index, and its metadata is the
//! ISO 21496-1 payload in its APP2 segment or, without one, the `hdrgm` attributes
//! of Ultra HDR's XMP packet.
//!
//! Every count and offset in the file is checked before it is followed, the map is
//! bounded with its base by [`MAX_DECODED_IMAGE_BYTES`](super::MAX_DECODED_IMAGE_BYTES)
//! before it is decoded, and any failure, a panic in the map's decode included,
//! keeps the base as an SDR image and logs `image_gain_map_refused` at `warn` on
//! `flui.painting`.

use zune_jpeg::JpegDecoder;
use zune_jpeg::zune_core::bytestream::ZCursor;

use super::image::Image;
use super::image_range::{GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, ImageRange};

/// The MP Entry tag of a Multi-Picture Format index (CIPA DC-007, §5.2.3.3).
const MP_ENTRY_TAG: u16 = 0xB002;

/// The bytes of one MP Entry.
const MP_ENTRY_BYTES: usize = 16;

/// The ISO 21496-1 flag of a gain map with a channel per colour.
const ISO_MULTICHANNEL: u8 = 0x80;
/// The ISO 21496-1 flag of a gain map applied in the base's colour space.
const ISO_BASE_COLOUR_SPACE: u8 = 0x40;
/// The ISO 21496-1 flag of fractions that share one denominator.
const ISO_COMMON_DENOMINATOR: u8 = 0x08;

/// Whether `bytes` open as a JPEG.
pub(super) fn is_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// The map a gain-mapped JPEG carries, decoded into RGBA8 or luma samples.
pub(super) struct DecodedMap {
    pub(super) channels: GainMapChannels,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) data: Vec<u8>,
}

/// `base`, decoded from the JPEG `jpeg` whose own size is `source_size`, with the
/// gain map the file carries, or `base` unchanged where it carries none or the map
/// is refused. `limit` bounds the base's and the map's decoded bytes together.
pub(super) fn attach(base: Image, jpeg: &[u8], source_size: (u32, u32), limit: u64) -> Image {
    attach_with(base, jpeg, source_size, limit, decode_map)
}

/// [`attach`] with the map decoded by `decode`, which a panic may leave.
pub(super) fn attach_with(
    base: Image,
    jpeg: &[u8],
    source_size: (u32, u32),
    limit: u64,
    decode: impl FnOnce(&[u8], u64) -> Result<DecodedMap, String>,
) -> Image {
    let found =
        flui_foundation::panic::catch(|| find_gain_map(&base, jpeg, source_size, limit, decode));
    let refusal = match found {
        Ok(Ok(Some(gain_map))) => match base
            .clone()
            .try_with_range(ImageRange::GainMapped(gain_map))
        {
            Ok(image) => return image,
            Err(error) => error.to_string(),
        },
        Ok(Ok(None)) => return base,
        Ok(Err(reason)) => reason,
        Err(panic) => format!(
            "the gain map's decode panicked: {}",
            panic.text().unwrap_or("a payload without text")
        ),
    };
    tracing::warn!(target: "flui.painting", reason = %refusal, "image_gain_map_refused");
    base
}

/// The gain map `jpeg` carries for `base`, `None` for a JPEG that names none, or why
/// a map it names is refused.
fn find_gain_map(
    base: &Image,
    jpeg: &[u8],
    source_size: (u32, u32),
    limit: u64,
    decode: impl FnOnce(&[u8], u64) -> Result<DecodedMap, String>,
) -> Result<Option<GainMap>, String> {
    let Some(primary) = headers(jpeg) else {
        return Ok(None);
    };
    let names_a_map = !primary.gain_map_info.is_empty()
        || primary
            .xmp_data
            .as_deref()
            .is_some_and(|xmp| find(xmp, b"hdrgm:").is_some());
    let second = primary
        .multi_picture_information
        .as_deref()
        .zip(primary.multi_picture_information_offset)
        .and_then(|(index, at)| second_image(index, at, jpeg));
    let Some(map_jpeg) = second else {
        return if names_a_map {
            Err(
                "the gain map's Multi-Picture Format entry is missing or lies outside the file"
                    .to_owned(),
            )
        } else {
            Ok(None)
        };
    };
    let Some(map_info) = headers(map_jpeg) else {
        return if names_a_map {
            Err("the gain map is not a JPEG".to_owned())
        } else {
            Ok(None)
        };
    };
    // Each payload is one segment's body, so a JPEG's 16-bit segment length bounds it
    // under 64 KiB; zune-jpeg joins no ISO 21496-1 or standard XMP segments.
    let metadata = if let Some(payload) = map_info
        .gain_map_info
        .iter()
        .map(|info| info.data.as_slice())
        .find(|data| data.len() > 4)
    {
        iso_metadata(payload)?
    } else if let Some(xmp) = map_info
        .xmp_data
        .as_deref()
        .filter(|xmp| find(xmp, b"hdrgm:Version").is_some())
    {
        xmp_metadata(xmp)?
    } else if names_a_map {
        return Err("the gain map carries no metadata".to_owned());
    } else {
        return Ok(None);
    };

    let (map_width, map_height) = (u32::from(map_info.width), u32::from(map_info.height));
    if map_width > source_size.0 || map_height > source_size.1 {
        return Err(format!(
            "a {map_width}x{map_height} gain map is larger than its {}x{} base",
            source_size.0, source_size.1
        ));
    }
    // The map's decode buffer, a byte per component, beside the base's pixels.
    let base_bytes = u64::try_from(base.data().len()).unwrap_or(u64::MAX);
    let map_bytes = u64::from(map_width)
        .checked_mul(u64::from(map_height))
        .and_then(|pixels| pixels.checked_mul(4))
        .unwrap_or(u64::MAX);
    let Some(remaining) = limit
        .checked_sub(base_bytes)
        .filter(|left| map_bytes <= *left)
    else {
        return Err(format!(
            "the gain map's {map_bytes} bytes and the base's {base_bytes} pass the {limit} a decode takes"
        ));
    };
    let map = decode(map_jpeg, remaining)?;
    if (map.width, map.height) != (map_width, map_height) {
        return Err("the gain map decoded at another size than its header's".to_owned());
    }
    let map = reduce_like_base(map, source_size, (base.width(), base.height()))?;
    let pixels = GainMapPixels::try_new(map.width, map.height, map.channels, map.data)
        .map_err(|error| error.to_string())?;
    GainMap::try_new(pixels, metadata)
        .map(Some)
        .map_err(|error| error.to_string())
}

/// The headers of the JPEG `bytes`, `None` where they do not parse.
fn headers(bytes: &[u8]) -> Option<zune_jpeg::ImageInfo> {
    let mut decoder = JpegDecoder::new(ZCursor::new(bytes));
    decoder.decode_headers().ok()?;
    decoder.info()
}

/// The bytes of the second image a Multi-Picture Format index names. `index` is the
/// APP2 body after its `MPF\0` signature, which lies at `at` in `file`; an entry's
/// offset counts from there (CIPA DC-007, §5.2.3.3.3).
fn second_image<'file>(index: &[u8], at: u64, file: &'file [u8]) -> Option<&'file [u8]> {
    let big_endian = match index.get(..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let u16_at = |at: usize| -> Option<u16> {
        let bytes: [u8; 2] = index.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big_endian {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    };
    let u32_at = |at: usize| -> Option<u32> {
        let bytes: [u8; 4] = index.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big_endian {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let fields = usize::from(u16_at(ifd)?);
    let entries = (0..fields).find_map(|field| {
        let entry = ifd.checked_add(2)?.checked_add(field.checked_mul(12)?)?;
        (u16_at(entry)? == MP_ENTRY_TAG).then_some(entry)
    })?;
    let count = usize::try_from(u32_at(entries + 4)?).ok()?;
    let first = usize::try_from(u32_at(entries + 8)?).ok()?;
    if count < 2 * MP_ENTRY_BYTES {
        return None;
    }
    let second = first.checked_add(MP_ENTRY_BYTES)?;
    let size = usize::try_from(u32_at(second + 4)?).ok()?;
    let offset = usize::try_from(u32_at(second + 8)?).ok()?;
    let start = usize::try_from(at).ok()?.checked_add(offset)?;
    let image = file.get(start..start.checked_add(size)?)?;
    is_jpeg(image).then_some(image)
}

/// ISO 21496-1's binary metadata (§C.2): versions, flags, then the headrooms and
/// each channel's gain range, gamma and offsets as fractions. Headrooms and gains
/// are log2.
fn iso_metadata(payload: &[u8]) -> Result<GainMapMetadata, String> {
    let mut reader = Fields(payload);
    let short = || "the ISO 21496-1 payload ends early".to_owned();
    let minimum_version = reader.u16().ok_or_else(short)?;
    if minimum_version != 0 {
        return Err(format!(
            "ISO 21496-1 minimum version {minimum_version} is not 0"
        ));
    }
    let _writer_version = reader.u16().ok_or_else(short)?;
    let flags = reader.u8().ok_or_else(short)?;
    if flags & ISO_BASE_COLOUR_SPACE == 0 {
        return Err("the gain map applies in the alternate's colour space".to_owned());
    }
    let channels = if flags & ISO_MULTICHANNEL == 0 { 1 } else { 3 };
    let common = if flags & ISO_COMMON_DENOMINATOR == 0 {
        None
    } else {
        Some(reader.u32().ok_or_else(short)?)
    };
    let mut fraction = |signed: bool| -> Result<f32, String> {
        let numerator = if signed {
            f64::from(reader.i32().ok_or_else(short)?)
        } else {
            f64::from(reader.u32().ok_or_else(short)?)
        };
        let denominator = match common {
            Some(denominator) => denominator,
            None => reader.u32().ok_or_else(short)?,
        };
        if denominator == 0 {
            return Err("an ISO 21496-1 fraction has a denominator of zero".to_owned());
        }
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a ratio of 32-bit integers narrowed to the f32 the metadata holds"
        )]
        Ok((numerator / f64::from(denominator)) as f32)
    };
    let headroom_base = fraction(false)?;
    let headroom_alternate = fraction(false)?;
    let mut metadata = GainMapMetadata::new(headroom_base, headroom_alternate);
    for channel in 0..channels {
        metadata.gain_min[channel] = fraction(true)?;
        metadata.gain_max[channel] = fraction(true)?;
        metadata.gamma[channel] = fraction(false)?;
        metadata.offset_base[channel] = fraction(true)?;
        metadata.offset_alternate[channel] = fraction(true)?;
    }
    for channel in channels..3 {
        metadata.gain_min[channel] = metadata.gain_min[0];
        metadata.gain_max[channel] = metadata.gain_max[0];
        metadata.gamma[channel] = metadata.gamma[0];
        metadata.offset_base[channel] = metadata.offset_base[0];
        metadata.offset_alternate[channel] = metadata.offset_alternate[0];
    }
    Ok(metadata)
}

/// Big-endian fields read in order.
struct Fields<'a>(&'a [u8]);

impl Fields<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (field, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*field)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|[byte]| byte)
    }

    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_be_bytes)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.take().map(i32::from_be_bytes)
    }
}

/// Ultra HDR's XMP metadata (Android's Ultra HDR image format, version 1.0): the
/// `hdrgm` attributes or elements, one value or an `rdf:Seq` of three per field.
/// `GainMapMin`, `GainMapMax`, `HDRCapacityMin` and `HDRCapacityMax` are log2.
fn xmp_metadata(xmp: &[u8]) -> Result<GainMapMetadata, String> {
    if xmp_values(xmp, "BaseRenditionIsHDR")
        .and_then(|values| values.first().copied())
        .is_some_and(|value| value == XmpValue::True)
    {
        return Err("an Ultra HDR base that is the HDR rendition".to_owned());
    }
    let triple = |name: &str, default: Option<f32>| -> Result<[f32; 3], String> {
        match xmp_values(xmp, name) {
            None => default
                .map(|value| [value; 3])
                .ok_or_else(|| format!("the XMP packet has no hdrgm:{name}")),
            Some(values) => {
                let numbers: Vec<f32> = values
                    .iter()
                    .map(|value| match value {
                        XmpValue::Number(number) => Ok(*number),
                        _ => Err(format!("hdrgm:{name} is not a number")),
                    })
                    .collect::<Result<Vec<f32>, String>>()?;
                match numbers.as_slice() {
                    [one] => Ok([*one; 3]),
                    [red, green, blue] => Ok([*red, *green, *blue]),
                    _ => Err(format!("hdrgm:{name} holds {} values", numbers.len())),
                }
            }
        }
    };
    let capacity_min = triple("HDRCapacityMin", Some(0.0))?[0];
    let capacity_max = triple("HDRCapacityMax", None)?[0];
    Ok(GainMapMetadata::new(capacity_min, capacity_max)
        .gain_min(triple("GainMapMin", Some(0.0))?)
        .gain_max(triple("GainMapMax", None)?)
        .gamma(triple("Gamma", Some(1.0))?)
        .offsets(
            triple("OffsetSDR", Some(1.0 / 64.0))?,
            triple("OffsetHDR", Some(1.0 / 64.0))?,
        ))
}

/// One value of an XMP field.
#[derive(Clone, Copy, Debug, PartialEq)]
enum XmpValue {
    Number(f32),
    True,
    False,
}

impl XmpValue {
    fn parse(text: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(text).ok()?.trim();
        match text {
            "True" | "true" => Some(Self::True),
            "False" | "false" => Some(Self::False),
            number => number.parse::<f32>().ok().map(Self::Number),
        }
    }
}

/// The values of `hdrgm:<name>`: an attribute's, an element's, or each `rdf:li` of an
/// element's sequence. `None` where the packet has no such field or a value does not
/// parse.
fn xmp_values(xmp: &[u8], name: &str) -> Option<Vec<XmpValue>> {
    let attribute = format!("hdrgm:{name}=\"");
    if let Some(at) = find(xmp, attribute.as_bytes()) {
        let value = &xmp[at + attribute.len()..];
        let end = value.iter().position(|&byte| byte == b'"')?;
        return XmpValue::parse(&value[..end]).map(|value| vec![value]);
    }
    let open = format!("<hdrgm:{name}>");
    let close = format!("</hdrgm:{name}>");
    let start = find(xmp, open.as_bytes())? + open.len();
    let body = &xmp[start..];
    let body = &body[..find(body, close.as_bytes())?];
    if find(body, b"<rdf:li").is_none() {
        return XmpValue::parse(body).map(|value| vec![value]);
    }
    let mut values = Vec::new();
    let mut rest = body;
    while let Some(at) = find(rest, b"<rdf:li") {
        let item = &rest[at..];
        let content = &item[item.iter().position(|&byte| byte == b'>')? + 1..];
        let end = find(content, b"</rdf:li>")?;
        values.push(XmpValue::parse(&content[..end])?);
        if values.len() > 3 {
            return None;
        }
        rest = &content[end..];
    }
    Some(values)
}

/// Where `needle` first occurs in `haystack`.
fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// `map` reduced by the factor its base was reduced by, each side at least one sample.
fn reduce_like_base(
    map: DecodedMap,
    source: (u32, u32),
    base: (u32, u32),
) -> Result<DecodedMap, String> {
    if base == source {
        return Ok(map);
    }
    let side = |map: u32, base: u32, source: u32| {
        let scaled = u64::from(map) * u64::from(base);
        u32::try_from(scaled.div_ceil(u64::from(source.max(1))))
            .unwrap_or(map)
            .clamp(1, map)
    };
    let target = (
        side(map.width, base.0, source.0),
        side(map.height, base.1, source.1),
    );
    if target == (map.width, map.height) {
        return Ok(map);
    }
    let rgba: Vec<u8> = match map.channels {
        GainMapChannels::One => map
            .data
            .iter()
            .flat_map(|&gain| [gain, gain, gain, 255])
            .collect(),
        GainMapChannels::Three => map.data,
    };
    let rgba = image::RgbaImage::from_raw(map.width, map.height, rgba)
        .ok_or_else(|| "a gain map whose samples do not fill it".to_owned())?;
    let reduced = super::image_downscale::downscale(rgba, false, target)
        .map_err(|error| error.to_string())?;
    let data = match map.channels {
        GainMapChannels::One => reduced
            .as_raw()
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect(),
        GainMapChannels::Three => reduced.into_raw(),
    };
    Ok(DecodedMap {
        channels: map.channels,
        width: target.0,
        height: target.1,
        data,
    })
}

/// The gain map JPEG `bytes` decoded by `image` under an allocation limit of
/// `limit`: one channel for a grey map, RGBA8 with an opaque alpha for a colour one.
fn decode_map(bytes: &[u8], limit: u64) -> Result<DecodedMap, String> {
    let mut reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(limit);
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| error.to_string())?;
    let (width, height) = (decoded.width(), decoded.height());
    Ok(if decoded.color().has_color() {
        DecodedMap {
            channels: GainMapChannels::Three,
            width,
            height,
            data: decoded.into_rgba8().into_raw(),
        }
    } else {
        DecodedMap {
            channels: GainMapChannels::One,
            width,
            height,
            data: decoded.into_luma8().into_raw(),
        }
    })
}

#[cfg(test)]
#[cfg(feature = "testing")]
mod tests {
    use super::*;
    use crate::styling::Color;
    use crate::testing::{GainMapForm, gain_mapped_jpeg};

    fn gain_mapped() -> (Image, Vec<u8>) {
        let base = Image::solid_color(8, 8, Color::rgba(100, 120, 140, 255));
        let map = GainMapPixels::try_new(4, 4, GainMapChannels::One, vec![200; 16])
            .expect("sixteen samples");
        let jpeg = gain_mapped_jpeg(
            &base,
            &map,
            &GainMapMetadata::new(0.0, 2.0),
            GainMapForm::Iso21496,
        );
        (base, jpeg)
    }

    /// A panic in the map's decode is contained: the base comes back SDR, and the
    /// next decode finds its map.
    #[test]
    #[expect(
        clippy::panic,
        reason = "a map decode that panics is the failure under test"
    )]
    fn a_refused_gain_map_keeps_its_base_when_its_decode_panics() {
        let (base, jpeg) = gain_mapped();
        let kept = attach_with(base.clone(), &jpeg, (8, 8), u64::MAX, |_, _| {
            panic!("a map decoder that fails")
        });
        assert_eq!(kept.range(), &ImageRange::Sdr);
        assert_eq!(kept, base, "the base itself comes back");
        let mapped = attach(base, &jpeg, (8, 8), u64::MAX);
        assert!(matches!(mapped.range(), ImageRange::GainMapped(_)));
    }

    /// The map counts against the limit with its base: a limit the base fills leaves
    /// no room for the map, which is refused before its decode runs.
    #[test]
    fn a_gain_map_past_the_budget_is_refused_before_its_decode() {
        let (base, jpeg) = gain_mapped();
        let base_bytes = u64::try_from(base.data().len()).expect("small");
        let decoded = std::cell::Cell::new(None);
        let decode = |_: &[u8], limit: u64| {
            decoded.set(Some(limit));
            Ok(DecodedMap {
                channels: GainMapChannels::One,
                width: 4,
                height: 4,
                data: vec![200; 16],
            })
        };
        let kept = attach_with(base.clone(), &jpeg, (8, 8), base_bytes + 63, decode);
        assert_eq!(kept.range(), &ImageRange::Sdr);
        assert_eq!(
            decoded.get(),
            None,
            "the map's 64 bytes pass the limit before it decodes"
        );
        let mapped = attach_with(base, &jpeg, (8, 8), base_bytes + 64, decode);
        assert!(matches!(mapped.range(), ImageRange::GainMapped(_)));
        assert_eq!(
            decoded.get(),
            Some(64),
            "the decode takes what the base leaves"
        );
    }
}
