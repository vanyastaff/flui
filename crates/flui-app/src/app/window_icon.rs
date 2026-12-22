//! An image file, or an `.ico` file, as the icon of a window.

use flui_painting::paint::{Image, ImageDecodeError};
use flui_platform::{IconImage, IconImageError, WindowIcon};

/// The first bytes of an `.ico` file: a reserved word, then its kind, 1 for an
/// icon (2 is a cursor).
const ICO_SIGNATURE: [u8; 4] = [0, 0, 1, 0];

/// Decode a file into the icon of a window, for
/// [`AppConfig::icon`](crate::AppConfig::icon).
///
/// The file is one square picture (PNG, JPEG or GIF), from which every size a
/// window system asks for is reduced, or an `.ico` file, whose small sizes are
/// shown as they were drawn: the file a Windows executable carries serves its
/// windows on every host. A picture larger than [`IconImage::MAX_SIDE`] is
/// reduced to it.
///
/// Decoding takes the time of the pictures' size, so it belongs at startup or
/// on a background executor, not in a frame.
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// let icon = flui_app::decode_window_icon(&std::fs::read("assets/notes.ico")?)?;
/// let _config = flui_app::AppConfig::new().title("Notes").icon(icon);
/// # Ok(())
/// # }
/// ```
///
/// An `.ico` file keeps each picture as a PNG or as a Windows bitmap. A bitmap
/// is left out, and its size is then reduced from the next larger PNG; of two
/// PNGs of one size the first is taken.
///
/// Requires the `images` feature.
///
/// # Errors
/// [`WindowIconDecodeError::NotSquare`] for a picture whose sides differ,
/// [`WindowIconDecodeError::NotSrgb`] for an HDR one and for a `KTX 2.0`
/// container, [`WindowIconDecodeError::Decode`] for bytes that are no image;
/// for an `.ico` file also [`WindowIconDecodeError::Truncated`] when it names a
/// picture past its end and [`WindowIconDecodeError::NoPng`] when it holds
/// bitmaps alone.
pub fn decode_window_icon(encoded: &[u8]) -> Result<WindowIcon, WindowIconDecodeError> {
    match encoded.strip_prefix(&ICO_SIGNATURE) {
        Some(directory) => decode_ico(encoded, directory),
        None => Ok(decode_picture(encoded)?.into()),
    }
}

/// The PNG pictures of `file`, an `.ico` whose bytes past the signature are
/// `directory`.
fn decode_ico(file: &[u8], directory: &[u8]) -> Result<WindowIcon, WindowIconDecodeError> {
    let pictures = ico_pictures(file, directory).ok_or(WindowIconDecodeError::Truncated)?;
    let mut widths = Vec::new();
    let mut images = Vec::new();
    for picture in pictures {
        let Some(width) = png_width(picture) else {
            continue;
        };
        // Before the picture is decoded: a directory has room for 65535
        // entries, which may all name one picture.
        let side = width.min(u32::from(IconImage::MAX_SIDE));
        if widths.contains(&side) {
            continue;
        }
        widths.push(side);
        images.push(decode_picture(picture)?);
    }
    if images.is_empty() {
        return Err(WindowIconDecodeError::NoPng);
    }
    Ok(WindowIcon::try_new(images)
        .expect("BUG: a PNG decodes at the width its header states, and each width is taken once"))
}

/// The width a PNG file states, `None` for another format. The header is a
/// PNG's first chunk, so its width stands at one place.
fn png_width(picture: &[u8]) -> Option<u32> {
    let header = picture.strip_prefix(b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR")?;
    header.first_chunk().copied().map(u32::from_be_bytes)
}

/// The bytes of each picture an `.ico` directory names, or `None` when the
/// file ends before one of them does.
fn ico_pictures<'a>(file: &'a [u8], directory: &[u8]) -> Option<Vec<&'a [u8]>> {
    let (count, entries) = directory.split_first_chunk::<2>()?;
    let (entries, _) = entries.as_chunks::<16>();
    entries
        .get(..usize::from(u16::from_le_bytes(*count)))?
        .iter()
        .map(|entry| {
            // An entry ends with its picture's length and offset in the file.
            let [.., l0, l1, l2, l3, o0, o1, o2, o3] = *entry;
            let length = usize::try_from(u32::from_le_bytes([l0, l1, l2, l3])).ok()?;
            let offset = usize::try_from(u32::from_le_bytes([o0, o1, o2, o3])).ok()?;
            file.get(offset..)?.get(..length)
        })
        .collect()
}

/// One picture of an icon out of an image file.
fn decode_picture(encoded: &[u8]) -> Result<IconImage, WindowIconDecodeError> {
    let largest = u32::from(IconImage::MAX_SIDE);
    let decoded = Image::decode_at(encoded, |(width, height)| {
        (width.min(largest), height.min(largest))
    })?;
    let (width, height) = decoded.source_size;
    if width != height {
        return Err(WindowIconDecodeError::NotSquare { width, height });
    }
    let rgba = decoded
        .pixels
        .srgb8_pixels()
        .ok_or(WindowIconDecodeError::NotSrgb)?;
    let side = u16::try_from(decoded.pixels.width()).unwrap_or(u16::MAX);
    Ok(IconImage::try_new(side, rgba.into_owned())?)
}

/// Why a file is not the icon of a window ([`decode_window_icon`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WindowIconDecodeError {
    /// The bytes do not decode, or decode past the size an image may take.
    #[error(transparent)]
    Decode(#[from] ImageDecodeError),
    /// The picture's sides differ.
    #[error("a window icon is square, and the image is {width}x{height}")]
    NotSquare {
        /// Its width in pixels.
        width: u32,
        /// Its height in pixels.
        height: u32,
    },
    /// The picture is HDR or a `KTX 2.0` container, which no window system
    /// shows in an icon.
    #[error("a window icon is an sRGB image, and the file is HDR or KTX 2.0")]
    NotSrgb,
    /// The `.ico` file ends before its directory or one of its pictures does.
    #[error("the .ico file names a picture past its end")]
    Truncated,
    /// The `.ico` file keeps every picture as a Windows bitmap.
    #[error("the .ico file has no picture stored as PNG")]
    NoPng,
    /// The decoded pixels are no icon image.
    #[error(transparent)]
    Image(#[from] IconImageError),
}
