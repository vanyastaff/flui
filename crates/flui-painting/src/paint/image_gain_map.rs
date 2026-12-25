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
use super::image_orientation::Turn;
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

/// `base`, decoded from the JPEG `jpeg` whose pixels are stored at `stored` and turned
/// by `turn` to be shown, with the gain map the file carries, turned as its base is, or
/// `base` unchanged where it carries none or the map is refused. `limit` bounds the
/// base's and the map's decoded bytes together.
pub(super) fn attach(
    base: Image,
    jpeg: &[u8],
    stored: (u32, u32),
    turn: Turn,
    limit: u64,
) -> Image {
    attach_with(base, jpeg, stored, turn, limit, decode_map)
}

/// [`attach`] with the map decoded by `decode`, which a panic may leave.
pub(super) fn attach_with(
    base: Image,
    jpeg: &[u8],
    stored: (u32, u32),
    turn: Turn,
    limit: u64,
    decode: impl FnOnce(&[u8], u64) -> Result<DecodedMap, String>,
) -> Image {
    let found =
        flui_foundation::panic::catch(|| find_gain_map(&base, jpeg, stored, turn, limit, decode));
    let refusal = match found {
        Ok(Ok(Some(gain_map))) => {
            // Checked before the base moves, so the refusal keeps it and the success
            // takes its pixels without a copy.
            let range = ImageRange::GainMapped(gain_map);
            match base.fits_range(&range) {
                Ok(()) => return base.with_fitting_range(range),
                Err(error) => error.to_string(),
            }
        }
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
    stored: (u32, u32),
    turn: Turn,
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
    if map_width > stored.0 || map_height > stored.1 {
        return Err(format!(
            "a {map_width}x{map_height} gain map is larger than its {}x{} base",
            stored.0, stored.1
        ));
    }
    // The map's decode buffer, a byte per component, beside the base's pixels.
    let base_bytes = u64::try_from(base.held_bytes()).unwrap_or(u64::MAX);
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
    let kept = turn.size((base.width(), base.height()));
    let map = turned(reduce_like_base(map, stored, kept)?, turn);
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
    match xmp_values(xmp, "BaseRenditionIsHDR")?.as_deref() {
        None | Some([XmpValue::False]) => {}
        Some([XmpValue::True]) => {
            return Err("an Ultra HDR base that is the HDR rendition".to_owned());
        }
        Some(_) => return Err("hdrgm:BaseRenditionIsHDR is not one boolean".to_owned()),
    }
    let triple = |name: &str, default: Option<f32>| -> Result<[f32; 3], String> {
        match xmp_values(xmp, name)? {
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

/// The values of `hdrgm:<name>`: an attribute's (either quote, space around its
/// `=`), an element's, or each `rdf:li` of an element's sequence. `Ok(None)` where
/// the packet does not name the field, and an error where it names it in a form or
/// with a value that does not read, so a field the file states never takes its
/// default.
fn xmp_values(xmp: &[u8], name: &str) -> Result<Option<Vec<XmpValue>>, String> {
    let qualified = format!("hdrgm:{name}");
    let close = format!("</{qualified}>");
    let mut from = 0;
    while let Some(found) = find(&xmp[from..], qualified.as_bytes()) {
        let at = from + found;
        from = at + qualified.len();
        let rest = &xmp[from..];
        let longer_name = rest
            .first()
            .is_some_and(|&byte| byte.is_ascii_alphanumeric() || byte == b'_');
        let closing_tag = xmp[..at].ends_with(b"</");
        if longer_name || closing_tag {
            continue;
        }
        let values = if xmp[..at].ends_with(b"<") {
            element_values(rest, close.as_bytes())
        } else {
            attribute_value(rest)
        };
        return values
            .map(Some)
            .ok_or_else(|| format!("hdrgm:{name} does not read as a value"));
    }
    Ok(None)
}

/// The value of an attribute whose name `rest` follows: `="…"` or `='…'`.
fn attribute_value(rest: &[u8]) -> Option<Vec<XmpValue>> {
    let rest = rest
        .trim_ascii_start()
        .strip_prefix(b"=")?
        .trim_ascii_start();
    let (&quote, value) = rest.split_first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let end = value.iter().position(|&byte| byte == quote)?;
    XmpValue::parse(&value[..end]).map(|value| vec![value])
}

/// The values of an element whose name `rest` follows, up to its `close` tag: one
/// value, or each `rdf:li` of a sequence, at most three.
fn element_values(rest: &[u8], close: &[u8]) -> Option<Vec<XmpValue>> {
    let body = &rest[rest.iter().position(|&byte| byte == b'>')? + 1..];
    let body = &body[..find(body, close)?];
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
    let data: Vec<u8> = match map.channels {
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

/// `map` turned as its base is: a file stores both as the sensor read them.
fn turned(map: DecodedMap, turn: Turn) -> DecodedMap {
    let stored = (map.width, map.height);
    let (width, height) = turn.size(stored);
    let data = match map.channels {
        GainMapChannels::One => turn.samples::<1, u8>(map.data, stored),
        GainMapChannels::Three => turn.samples::<4, u8>(map.data, stored),
    };
    DecodedMap {
        channels: map.channels,
        width,
        height,
        data,
    }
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
        let kept = attach_with(
            base.clone(),
            &jpeg,
            (8, 8),
            Turn::default(),
            u64::MAX,
            |_, _| panic!("a map decoder that fails"),
        );
        assert_eq!(kept.range(), &ImageRange::Sdr);
        assert_eq!(kept, base, "the base itself comes back");
        let mapped = attach(base, &jpeg, (8, 8), Turn::default(), u64::MAX);
        assert!(matches!(mapped.range(), ImageRange::GainMapped(_)));
    }

    /// The map counts against the limit with its base: a limit the base fills leaves
    /// no room for the map, which is refused before its decode runs.
    #[test]
    fn a_gain_map_past_the_budget_is_refused_before_its_decode() {
        let (base, jpeg) = gain_mapped();
        let base_bytes = u64::try_from(base.held_bytes()).expect("small");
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
        let kept = attach_with(
            base.clone(),
            &jpeg,
            (8, 8),
            Turn::default(),
            base_bytes + 63,
            decode,
        );
        assert_eq!(kept.range(), &ImageRange::Sdr);
        assert_eq!(
            decoded.get(),
            None,
            "the map's 64 bytes pass the limit before it decodes"
        );
        let mapped = attach_with(
            base,
            &jpeg,
            (8, 8),
            Turn::default(),
            base_bytes + 64,
            decode,
        );
        assert!(matches!(mapped.range(), ImageRange::GainMapped(_)));
        assert_eq!(
            decoded.get(),
            Some(64),
            "the decode takes what the base leaves"
        );
    }

    /// An accepted map takes its base's pixels where they lie: no second copy of
    /// the base lives beside the first.
    #[test]
    fn an_accepted_gain_map_moves_its_base_without_a_copy() {
        let (base, jpeg) = gain_mapped();
        let pixels = |image: &Image| image.content().pixel_bytes().map(<[u8]>::as_ptr);
        let base_pixels = pixels(&base);
        let mapped = attach(base, &jpeg, (8, 8), Turn::default(), u64::MAX);
        assert!(matches!(mapped.range(), ImageRange::GainMapped(_)));
        assert_eq!(
            pixels(&mapped),
            base_pixels,
            "the mapped image holds the base's own pixels"
        );
    }

    /// An ISO 21496-1 payload of `flags` (after the two versions) and `fields`.
    fn iso(minimum_version: u16, flags: u8, fields: &[u32]) -> Vec<u8> {
        let mut payload = minimum_version.to_be_bytes().to_vec();
        payload.extend_from_slice(&[0, 0, flags]);
        for field in fields {
            payload.extend_from_slice(&field.to_be_bytes());
        }
        payload
    }

    /// `numerator / denominator` as ISO 21496-1 writes a signed fraction.
    fn signed(numerator: i32, denominator: u32) -> [u32; 2] {
        [u32::from_be_bytes(numerator.to_be_bytes()), denominator]
    }

    /// A payload whose every fraction carries its own denominator reads each over
    /// its own, a channel per colour included.
    #[test]
    fn an_iso_payload_reads_a_denominator_per_fraction() {
        let mut fields = vec![1, 2, 9, 4];
        for channel in 0..3_i32 {
            fields.extend_from_slice(&signed(-1 - channel, 4));
            fields.extend_from_slice(&signed(5 + channel, 2));
            fields.extend_from_slice(&[3 + u32::try_from(channel).expect("small"), 2]);
            fields.extend_from_slice(&signed(1, 64 << channel));
            fields.extend_from_slice(&signed(1, 8));
        }
        let metadata = iso_metadata(&iso(0, ISO_BASE_COLOUR_SPACE | ISO_MULTICHANNEL, &fields))
            .expect("a payload of per-fraction denominators reads");
        assert_eq!(metadata.headroom_base, 0.5);
        assert_eq!(metadata.headroom_alternate, 2.25);
        assert_eq!(metadata.gain_min, [-0.25, -0.5, -0.75]);
        assert_eq!(metadata.gain_max, [2.5, 3.0, 3.5]);
        assert_eq!(metadata.gamma, [1.5, 2.0, 2.5]);
        assert_eq!(metadata.offset_base, [1.0 / 64.0, 1.0 / 128.0, 1.0 / 256.0]);
        assert_eq!(metadata.offset_alternate, [0.125; 3]);
    }

    /// A payload this reader is not meant for, or one with a fraction over zero, is
    /// refused rather than read as numbers.
    #[test]
    fn an_iso_payload_past_its_version_or_over_zero_is_refused() {
        let one_channel = [1, 1, 2, 1, 0, 1, 1, 1, 1, 1, 1, 64, 1, 64];
        assert!(iso_metadata(&iso(0, ISO_BASE_COLOUR_SPACE, &one_channel)).is_ok());
        assert!(iso_metadata(&iso(1, ISO_BASE_COLOUR_SPACE, &one_channel)).is_err());
        let mut over_zero = one_channel;
        over_zero[3] = 0;
        assert!(iso_metadata(&iso(0, ISO_BASE_COLOUR_SPACE, &over_zero)).is_err());
        assert!(
            iso_metadata(&iso(0, ISO_BASE_COLOUR_SPACE, &one_channel[..13])).is_err(),
            "a payload one field short"
        );
    }

    /// A little-endian MPF index whose entries say `entries_bytes` and name a second
    /// image of `size` bytes at `offset`.
    fn little_endian_index(entries_bytes: u32, size: u32, offset: u32) -> Vec<u8> {
        let mut index = b"II*\0".to_vec();
        index.extend_from_slice(&8_u32.to_le_bytes());
        index.extend_from_slice(&1_u16.to_le_bytes());
        index.extend_from_slice(&MP_ENTRY_TAG.to_le_bytes());
        index.extend_from_slice(&7_u16.to_le_bytes());
        index.extend_from_slice(&entries_bytes.to_le_bytes());
        // The entries follow the one field and the next-IFD offset: 8 + 2 + 12 + 4.
        index.extend_from_slice(&26_u32.to_le_bytes());
        index.extend_from_slice(&0_u32.to_le_bytes());
        for (entry_size, entry_offset) in [(0, 0), (size, offset)] {
            index.extend_from_slice(&0_u32.to_le_bytes());
            index.extend_from_slice(&u32::to_le_bytes(entry_size));
            index.extend_from_slice(&u32::to_le_bytes(entry_offset));
            index.extend_from_slice(&[0; 4]);
        }
        index
    }

    /// A little-endian index names its second image as a big-endian one does, and an
    /// index of fewer than two entries names none.
    #[test]
    fn a_little_endian_mpf_index_names_its_second_image() {
        let second = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];
        let mut file = vec![0; 40];
        file.extend_from_slice(&second);
        let size = u32::try_from(second.len()).expect("small");
        let index = little_endian_index(32, size, 30);
        assert_eq!(second_image(&index, 10, &file), Some(&second[..]));
        assert_eq!(
            second_image(&little_endian_index(31, size, 30), 10, &file),
            None,
            "entries too short for two images"
        );
        assert_eq!(
            second_image(&little_endian_index(32, size, 31), 10, &file),
            None,
            "an entry that does not point at a JPEG"
        );
        assert_eq!(
            second_image(&little_endian_index(32, size + 1, 30), 10, &file),
            None,
            "an entry past the file's end"
        );
    }

    /// The forms of Ultra HDR's XMP a writer may use, and fields left out, which
    /// take their defaults.
    #[test]
    fn ultra_hdr_xmp_reads_each_form_of_a_field() {
        let metadata = xmp_metadata(
            b"<rdf:Description hdrgm:Version=\"1.0\" hdrgm:HDRCapacityMax = '2.5' \
              hdrgm:GainMapMax='3'><hdrgm:Gamma>2</hdrgm:Gamma>\
              <hdrgm:OffsetSDR><rdf:Seq><rdf:li>0.25</rdf:li><rdf:li>0.5</rdf:li>\
              <rdf:li>0.75</rdf:li></rdf:Seq></hdrgm:OffsetSDR></rdf:Description>",
        )
        .expect("each form reads");
        assert_eq!(metadata.headroom_alternate, 2.5);
        assert_eq!(metadata.gain_max, [3.0; 3]);
        assert_eq!(metadata.gamma, [2.0; 3]);
        assert_eq!(metadata.offset_base, [0.25, 0.5, 0.75]);
        assert_eq!(metadata.headroom_base, 0.0, "HDRCapacityMin's default");
        assert_eq!(metadata.gain_min, [0.0; 3], "GainMapMin's default");
        assert_eq!(
            metadata.offset_alternate,
            [1.0 / 64.0; 3],
            "OffsetHDR's default"
        );
    }

    /// A field the packet states but that does not read refuses the map, where a
    /// field left out takes its default.
    #[test]
    fn an_ultra_hdr_field_that_does_not_read_refuses_the_map() {
        let packet = |extra: &str| {
            format!(
                "<rdf:Description hdrgm:Version=\"1.0\" hdrgm:HDRCapacityMax=\"2\" \
                 hdrgm:GainMapMax=\"2\" {extra}/>"
            )
        };
        assert!(xmp_metadata(packet("").as_bytes()).is_ok());
        for refused in [
            "hdrgm:Gamma=\"2,2\"",
            "hdrgm:Gamma=2.2",
            "hdrgm:OffsetSDR=\"\"",
            "hdrgm:BaseRenditionIsHDR='True'",
            "hdrgm:BaseRenditionIsHDR = \"yes\"",
        ] {
            assert!(
                xmp_metadata(packet(refused).as_bytes()).is_err(),
                "{refused} refuses the map"
            );
        }
        let sequence = "<rdf:Description hdrgm:HDRCapacityMax=\"2\" hdrgm:GainMapMax=\"2\">\
             <hdrgm:Gamma><rdf:Seq><rdf:li>1</rdf:li><rdf:li>x</rdf:li><rdf:li>1</rdf:li>\
             </rdf:Seq></hdrgm:Gamma></rdf:Description>";
        assert!(
            xmp_metadata(sequence.as_bytes()).is_err(),
            "one item of a sequence that does not read"
        );
    }
}
