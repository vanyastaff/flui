//! A cursor image as a PNG file, for the web host, which hands a cursor to the browser as a data
//! URL.
//!
//! The bytes are written here and not read back from a canvas: a browser answers a canvas's
//! `toDataURL` with changed pixels, or with none, where it guards the page against being
//! recognised by them, and the cursor would be noise or missing.

use flui_platform::CursorImage;

/// The most bytes one stored deflate block holds.
const STORED_BLOCK: usize = u16::MAX as usize;

/// `image` as the bytes of an RGBA PNG with straight alpha, its pixels stored and not compressed:
/// the largest cursor is 64 KiB of them.
pub(crate) fn encode(image: &CursorImage) -> Vec<u8> {
    let (width, height) = (image.width(), image.height());
    // Each row is preceded by its filter, 0 for none.
    let rows: Vec<u8> = image
        .rgba()
        .chunks_exact(usize::from(width) * 4)
        .flat_map(|row| std::iter::once(0).chain(row.iter().copied()))
        .collect();

    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::with_capacity(13);
    header.extend(u32::from(width).to_be_bytes());
    header.extend(u32::from(height).to_be_bytes());
    // Eight bits a channel, RGBA, and the one compression, filter method and row order most
    // files have.
    header.extend([8, 6, 0, 0, 0]);
    chunk(&mut png, *b"IHDR", &header);
    chunk(&mut png, *b"IDAT", &stored_zlib(&rows));
    chunk(&mut png, *b"IEND", &[]);
    png
}

/// `data` as a zlib stream of stored blocks.
fn stored_zlib(data: &[u8]) -> Vec<u8> {
    // A 32 KiB window, no dictionary, the fastest level.
    let mut stream = vec![0x78, 0x01];
    let mut blocks = data.chunks(STORED_BLOCK).peekable();
    while let Some(block) = blocks.next() {
        stream.push(u8::from(blocks.peek().is_none()));
        let length = u16::try_from(block.len()).expect("BUG: a chunk is at most `STORED_BLOCK`");
        stream.extend(length.to_le_bytes());
        stream.extend((!length).to_le_bytes());
        stream.extend_from_slice(block);
    }
    stream.extend(adler32(data).to_be_bytes());
    stream
}

/// Append the chunk `kind` holding `data`.
fn chunk(png: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    let length = u32::try_from(data.len()).expect("BUG: a cursor's PNG is under 4 GiB");
    png.extend(length.to_be_bytes());
    let checked = png.len();
    png.extend(kind);
    png.extend_from_slice(data);
    let sum = crc32(&png[checked..]);
    png.extend(sum.to_be_bytes());
}

/// The CRC-32 of `data` as PNG defines it, a bit at a time: a cursor is small and asked for rarely.
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ if crc & 1 == 1 { 0xEDB8_8320 } else { 0 }
        })
    })
}

/// The Adler-32 of `data`, which ends a zlib stream.
fn adler32(data: &[u8]) -> u32 {
    const MODULUS: u32 = 65_521;
    let (low, high) = data.iter().fold((1_u32, 0_u32), |(low, high), &byte| {
        let low = (low + u32::from(byte)) % MODULUS;
        (low, (high + low) % MODULUS)
    });
    (high << 16) | low
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use flui_platform::CursorImage;

    /// A decoder reads back the pixels of the smallest cursor, one of uneven sides and the
    /// largest, whose rows take a second stored block.
    #[test]
    fn a_cursor_image_reads_back_from_its_png() {
        for (width, height) in [
            (1, 1),
            (3, 2),
            (CursorImage::MAX_SIDE, CursorImage::MAX_SIDE),
        ] {
            let pixels: Vec<u8> = (0..usize::from(width) * usize::from(height) * 4)
                .map(|at| u8::try_from(at % 251).expect("under 251"))
                .collect();
            let image =
                CursorImage::try_new(width, height, (0, 0), pixels.clone()).expect("a cursor");
            let png = super::encode(&image);
            let mut decoder = png::Decoder::new(std::io::Cursor::new(png));
            // The decoder leaves the Adler-32 of the pixels unread unless asked.
            decoder.ignore_checksums(false);
            let mut reader = decoder.read_info().expect("a PNG header");
            let info = reader.info();
            assert_eq!(
                (info.width, info.height, info.color_type, info.bit_depth),
                (
                    u32::from(width),
                    u32::from(height),
                    png::ColorType::Rgba,
                    png::BitDepth::Eight
                )
            );
            let mut read = vec![0; reader.output_buffer_size().expect("a size")];
            reader.next_frame(&mut read).expect("a frame");
            assert_eq!(read, pixels, "{width} by {height}");
            reader.finish().expect("nothing after the image");
        }
    }
}
