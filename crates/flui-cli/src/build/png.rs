//! A PNG file the project gives a package: read with a bound and checked to
//! be one, and what its header states.

use std::io::Read as _;
use std::path::Path;

/// The eight bytes every PNG file starts with.
pub(crate) const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// The bytes of a PNG's first chunk, `IHDR`: its length (13), its type, its
/// 13 bytes of data and its CRC.
const IHDR_CHUNK_BYTES: usize = 4 + 4 + 13 + 4;

/// The checked bytes of the PNG file at `path`; `None` when there is none.
///
/// # Errors
///
/// Why the file is refused: it is not a file, is a symbolic link to nothing,
/// is larger than `limit` bytes, cannot be read, or does not start with a
/// PNG's signature and its `IHDR` chunk.
pub(crate) fn read(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        // A symbolic link to nothing names a file the project meant to have,
        // so it is refused rather than read as none.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return match std::fs::symlink_metadata(path) {
                Ok(_) => Err(format!(
                    "it is a symbolic link to {}, which does not exist",
                    std::fs::read_link(path).map_or_else(
                        |_| "a path".to_owned(),
                        |target| target.display().to_string()
                    )
                )),
                Err(_) => Ok(None),
            };
        }
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_file() {
        return Err("it is not a file".to_owned());
    }
    if metadata.len() > limit {
        return Err(format!(
            "it is {} bytes, above the {limit} it may take",
            metadata.len()
        ));
    }
    // The file may grow between the two reads: at most one byte past the
    // limit is read, which the check below refuses.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(limit.saturating_add(1)).read_to_end(&mut bytes))
        .map_err(|error| error.to_string())?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > limit) {
        return Err(format!("it is above the {limit} bytes it may take"));
    }
    if Header::of(&bytes).is_none() {
        return Err("it is not a PNG file: no PNG signature followed by an IHDR chunk".to_owned());
    }
    Ok(Some(bytes))
}

/// What the `IHDR` chunk of a PNG states of its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Header {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// Whether every pixel carries an alpha sample. A palette or a grey or
    /// colour key (`tRNS`) is not seen here ([`has_transparency`]).
    alpha_samples: bool,
}

impl Header {
    /// The header of the PNG `bytes` start with; `None` when they do not
    /// start with a PNG's signature and its 13-byte `IHDR` chunk whole.
    pub(crate) fn of(bytes: &[u8]) -> Option<Self> {
        let chunk = bytes.strip_prefix(&SIGNATURE)?.get(..IHDR_CHUNK_BYTES)?;
        let data = chunk
            .strip_prefix(&13_u32.to_be_bytes())?
            .strip_prefix(b"IHDR")?;
        let (width, data) = data.split_first_chunk::<4>()?;
        let (height, data) = data.split_first_chunk::<4>()?;
        /// The bit of the colour type that says a pixel has an alpha sample.
        const ALPHA: u8 = 4;
        Some(Self {
            width: u32::from_be_bytes(*width),
            height: u32::from_be_bytes(*height),
            alpha_samples: data.get(1)? & ALPHA != 0,
        })
    }
}

/// Whether the PNG `bytes` may hold a pixel that is not opaque: its pixels
/// carry an alpha sample, or a `tRNS` chunk stands before the first `IDAT`,
/// the one place the format gives it.
pub(crate) fn has_transparency(bytes: &[u8]) -> bool {
    let Some(header) = Header::of(bytes) else {
        return false;
    };
    if header.alpha_samples {
        return true;
    }
    let mut rest = &bytes[SIGNATURE.len()..];
    while let Some((length, after)) = rest.split_first_chunk::<4>()
        && let Some((kind, after)) = after.split_first_chunk::<4>()
    {
        match kind {
            b"tRNS" => return true,
            b"IDAT" => return false,
            _ => {}
        }
        /// The bytes of the CRC after a chunk's data.
        const CRC: usize = 4;
        let Some(next) = usize::try_from(u32::from_be_bytes(*length))
            .ok()
            .and_then(|length| length.checked_add(CRC))
            .and_then(|skipped| after.get(skipped..))
        else {
            return false;
        };
        rest = next;
    }
    false
}

/// The pixels of the PNG `bytes`, three bytes each, row by row, whatever form
/// the file keeps them in. One that may hold a transparent pixel
/// ([`has_transparency`]) is not for this.
///
/// # Errors
///
/// Why the picture cannot be decoded.
pub(crate) fn opaque_pixels(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "it is too large".to_owned())?;
    let mut pixels = vec![0; size];
    let picture = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    pixels.truncate(picture.buffer_size());
    match picture.color_type {
        png::ColorType::Rgb => Ok(pixels),
        png::ColorType::Grayscale => Ok(pixels.iter().flat_map(|grey| [*grey; 3]).collect()),
        other => Err(format!("its pixels are {other:?}")),
    }
}

/// The PNG of `side` pixels square whose `pixels` are three bytes each, row by
/// row, with `comment` in its text.
pub(crate) fn of_opaque_pixels(side: u32, pixels: &[u8], comment: Option<&str>) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, side, side);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    if let Some(comment) = comment {
        encoder
            .add_text_chunk("Comment".to_owned(), comment.to_owned())
            .expect("BUG: a picture not written yet takes a text");
    }
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(pixels))
        .expect("BUG: a square picture of three bytes a pixel, written to memory");
    bytes
}

/// A PNG of `width` by `height` pixels of `color` type, its chunks after
/// `IHDR` named by `chunks`, each empty: enough for a reader of headers, not
/// a picture a decoder takes.
#[cfg(test)]
pub(crate) fn header_only(width: u32, height: u32, color: u8, chunks: &[&[u8; 4]]) -> Vec<u8> {
    let mut png = SIGNATURE.to_vec();
    png.extend_from_slice(&13_u32.to_be_bytes());
    png.extend_from_slice(b"IHDR");
    png.extend_from_slice(&width.to_be_bytes());
    png.extend_from_slice(&height.to_be_bytes());
    png.extend_from_slice(&[8, color, 0, 0, 0]);
    png.extend_from_slice(&[0; 4]);
    for chunk in chunks {
        png.extend_from_slice(&3_u32.to_be_bytes());
        png.extend_from_slice(*chunk);
        png.extend_from_slice(&[0; 3 + 4]);
    }
    png
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::read;
    use super::{Header, has_transparency, header_only, opaque_pixels};

    /// The colour types and the `tRNS` chunk are the format's two ways to a
    /// pixel that is not opaque
    /// (<https://www.w3.org/TR/png-3/#11Transparency>).
    #[test]
    fn a_picture_that_may_be_transparent_is_found_by_its_type_or_its_chunk() {
        for (color, chunks, transparent) in [
            (0, &[b"IDAT"][..], false),
            (2, &[b"pHYs", b"IDAT"], false),
            (3, &[b"PLTE", b"IDAT"], false),
            (3, &[b"PLTE", b"tRNS", b"IDAT"], true),
            (2, &[b"tRNS", b"IDAT"], true),
            (2, &[b"IDAT", b"tRNS"], false),
            (4, &[b"IDAT"], true),
            (6, &[b"IDAT"], true),
            (2, &[], false),
        ] {
            let png = header_only(1024, 512, color, chunks);
            assert_eq!(has_transparency(&png), transparent, "{color} {chunks:?}");
            let header = Header::of(&png).expect("a header");
            assert_eq!((header.width, header.height), (1024, 512));
        }
    }

    /// A picture is read as three bytes a pixel whatever form the file keeps
    /// it in: grey, sixteen bits a sample, a palette of a few bits. One with
    /// an alpha channel is no opaque picture.
    #[test]
    fn a_picture_is_read_in_any_opaque_form() {
        use png::{BitDepth, ColorType};
        let read = |color, depth, palette: &[u8], row: &[u8]| {
            let mut bytes = Vec::new();
            let mut encoder = png::Encoder::new(&mut bytes, 2, 1);
            encoder.set_color(color);
            encoder.set_depth(depth);
            if !palette.is_empty() {
                encoder.set_palette(palette.to_vec());
            }
            encoder
                .write_header()
                .and_then(|mut writer| writer.write_image_data(row))
                .expect("a PNG");
            opaque_pixels(&bytes)
        };
        let two = [10, 20, 30, 40, 50, 60];
        let wide = two.map(|sample| [sample; 2]).concat();
        for (color, depth, palette, row, pixels) in [
            (ColorType::Rgb, BitDepth::Eight, &[][..], &two[..], two),
            (ColorType::Rgb, BitDepth::Sixteen, &[], &wide, two),
            (
                ColorType::Grayscale,
                BitDepth::Eight,
                &[],
                &[7, 200],
                [7, 7, 7, 200, 200, 200],
            ),
            (
                ColorType::Grayscale,
                BitDepth::One,
                &[],
                &[0b0100_0000],
                [0, 0, 0, 255, 255, 255],
            ),
            (ColorType::Indexed, BitDepth::Two, &two, &[0b0001_0000], two),
        ] {
            assert_eq!(
                read(color, depth, palette, row),
                Ok(pixels.to_vec()),
                "{color:?} {depth:?}"
            );
        }
        let refused = read(ColorType::Rgba, BitDepth::Eight, &[], &[0; 8]);
        assert!(refused.is_err(), "{refused:?}");
    }

    /// A chunk whose length runs past the file ends the walk.
    #[test]
    fn a_chunk_longer_than_the_file_ends_the_walk() {
        let mut png = header_only(8, 8, 2, &[]);
        png.extend_from_slice(&u32::MAX.to_be_bytes());
        png.extend_from_slice(b"pHYs");
        png.extend_from_slice(b"\0\0\0\0tRNS");
        assert!(!has_transparency(&png));
    }

    /// A file that ends inside its header states no size: it is no picture.
    #[test]
    fn a_header_cut_short_is_none() {
        let whole = header_only(8, 8, 6, &[]);
        assert!(Header::of(&whole).is_some());
        for length in 0..whole.len() {
            let cut = &whole[..length];
            assert_eq!(Header::of(cut), None, "{length} bytes");
            assert!(!has_transparency(cut), "{length} bytes");
        }
    }

    /// Only a file that is not there is read as none. A path the system
    /// cannot follow is refused with what the system says of it.
    #[cfg(unix)]
    #[test]
    fn a_path_through_a_file_is_refused() {
        let dir = tempfile::tempdir().expect("a directory");
        assert_eq!(read(&dir.path().join("icon.png"), 1024), Ok(None));
        std::fs::write(dir.path().join("assets"), "a file").expect("a file");
        let through = dir.path().join("assets/icon.png");
        let said = std::fs::metadata(&through)
            .expect_err("a file holds no other")
            .to_string();
        assert_eq!(read(&through, 1024), Err(said));
    }
}
