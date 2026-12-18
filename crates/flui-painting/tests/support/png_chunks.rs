//! PNGs written chunk by chunk, for the decode tests that need a chunk no encoder
//! writes for them (an `iCCP` of any size, a `cICP`) or an image too large to
//! encode through a compressor in a test's time.

/// The CRC-32 a PNG chunk ends with, over its type and body.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// `data` as a zlib stream of stored deflate blocks.
pub(crate) fn stored_zlib(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut blocks = data.chunks(65_535).peekable();
    if blocks.peek().is_none() {
        out.extend_from_slice(&[1, 0, 0, 0xFF, 0xFF]);
    }
    while let Some(block) = blocks.next() {
        out.push(u8::from(blocks.peek().is_none()));
        let len = u16::try_from(block.len()).expect("a stored block holds at most 65535 bytes");
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(block);
    }
    let (mut a, mut b) = (1_u32, 0_u32);
    for &byte in data {
        a = (a + u32::from(byte)) % 65_521;
        b = (b + a) % 65_521;
    }
    out.extend_from_slice(&((b << 16) | a).to_be_bytes());
    out
}

/// Appends a chunk of `kind` holding `body` to `png`.
pub(crate) fn chunk(png: &mut Vec<u8>, kind: &[u8; 4], body: &[u8]) {
    png.extend_from_slice(
        &u32::try_from(body.len())
            .expect("a chunk fits u32")
            .to_be_bytes(),
    );
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(body);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

/// `width` by `height` pixels of one colour as a 1-bit palette PNG, with `chunks`
/// written between its header and its palette, and stored deflate blocks so a
/// large image stays a few MiB.
pub(crate) fn palette_png(
    width: u32,
    height: u32,
    colour: [u8; 3],
    chunks: &[(&[u8; 4], &[u8])],
) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&height.to_be_bytes());
    // One bit a pixel, palette colour, deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[1, 3, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    for (kind, body) in chunks {
        chunk(&mut png, kind, body);
    }
    chunk(&mut png, b"PLTE", &colour);
    // Each row: filter type 0, then `width` bits of palette index 0.
    let row = 1 + (width as usize).div_ceil(8);
    let rows = vec![0_u8; row * height as usize];
    chunk(&mut png, b"IDAT", &stored_zlib(&rows));
    chunk(&mut png, b"IEND", &[]);
    png
}

/// The fields of a PNG's `IHDR` past its size.
#[derive(Clone, Copy)]
pub(crate) struct PngHeader {
    /// Bits a sample, or a palette index.
    pub(crate) bit_depth: u8,
    /// 0 grey, 2 RGB, 3 palette, 4 grey and alpha, 6 RGBA.
    pub(crate) colour_type: u8,
    /// Whether the rows are in Adam7's seven passes.
    pub(crate) adam7: bool,
}

/// A `width` by `height` PNG of `header` whose filtered rows are `rows` (each its
/// filter byte, then its packed samples, in order of the passes for Adam7), with
/// `chunks` written between its header and its data.
pub(crate) fn png_of_rows(
    (width, height): (u32, u32),
    header: PngHeader,
    chunks: &[(&[u8; 4], &[u8])],
    rows: &[u8],
) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    // Deflate and adaptive filtering, the only methods the standard defines.
    ihdr.extend_from_slice(&[
        header.bit_depth,
        header.colour_type,
        0,
        0,
        u8::from(header.adam7),
    ]);
    chunk(&mut png, b"IHDR", &ihdr);
    for (kind, body) in chunks {
        chunk(&mut png, kind, body);
    }
    chunk(&mut png, b"IDAT", &stored_zlib(rows));
    chunk(&mut png, b"IEND", &[]);
    png
}

/// The body of an `iCCP` chunk holding `profile`, stored uncompressed.
pub(crate) fn iccp(profile: &[u8]) -> Vec<u8> {
    let mut body = b"profile\0\0".to_vec();
    body.extend_from_slice(&stored_zlib(profile));
    body
}

/// A 16-bit RGB PNG of `pixels`, each `[r, g, b]` a code in `0..=65535`, in one row,
/// carrying a `cICP` chunk of `cicp` (primaries, transfer, matrix, full range) and
/// an `iCCP` of `profile` where given.
pub(crate) fn rgb16_png(
    pixels: &[[u16; 3]],
    cicp: Option<[u8; 4]>,
    profile: Option<&[u8]>,
) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut header = Vec::new();
    let width = u32::try_from(pixels.len()).expect("a short row");
    header.extend_from_slice(&width.to_be_bytes());
    header.extend_from_slice(&1_u32.to_be_bytes());
    // Sixteen bits a sample, RGB, deflate, adaptive filtering, no interlace.
    header.extend_from_slice(&[16, 2, 0, 0, 0]);
    chunk(&mut png, b"IHDR", &header);
    if let Some(cicp) = cicp {
        chunk(&mut png, b"cICP", &cicp);
    }
    if let Some(profile) = profile {
        chunk(&mut png, b"iCCP", &iccp(profile));
    }
    let mut row = vec![0_u8];
    for pixel in pixels {
        for sample in pixel {
            row.extend_from_slice(&sample.to_be_bytes());
        }
    }
    chunk(&mut png, b"IDAT", &stored_zlib(&row));
    chunk(&mut png, b"IEND", &[]);
    png
}
