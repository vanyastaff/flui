//! A generated font with one embedded bitmap strike, for the colour-bitmap
//! path of a consumer's tests.

use super::font_file::{GLYPH_COUNT, be_i16, be_u16, be_u32, square_glyph_font};

/// Builds a minimal spec-valid OpenType font whose `'A'` has one `sbix`
/// strike at `ppem` pixels per em: the `width × height` straight-alpha RGBA8
/// image `rgba`, stored as a PNG. Family name `SbixTest`. A consumer's tests
/// read how a renderer draws a strike at another size than its own.
///
/// # Panics
///
/// When `rgba` is not `width × height × 4` bytes.
#[must_use]
pub fn sbix_strike_font(ppem: u16, width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let png = png_rgba8(width, height, rgba);

    // sbix: version 1, flags 1, one strike.
    let mut sbix = Vec::new();
    be_u16(&mut sbix, 1); // version
    be_u16(&mut sbix, 1); // flags: bit 0 set as the format asks, outlines not drawn over
    be_u32(&mut sbix, 1); // numStrikes
    be_u32(&mut sbix, 12); // strikeOffsets[0]
    // Strike: ppem, ppi, then one glyph data offset per glyph and one past
    // the last, from the strike's start.
    let header = 4 + 4 * (u32::from(GLYPH_COUNT) + 1);
    let record = 8 + png.len() as u32;
    be_u16(&mut sbix, ppem);
    be_u16(&mut sbix, 72); // ppi
    be_u32(&mut sbix, header); // glyph 0: no data
    be_u32(&mut sbix, header); // glyph 1 starts
    be_u32(&mut sbix, header + record); // glyph 2: no data
    be_u32(&mut sbix, header + record); // past the last glyph
    // Glyph 1's record: origin offset, graphic type, the PNG.
    be_i16(&mut sbix, 0);
    be_i16(&mut sbix, 0);
    sbix.extend_from_slice(b"png ");
    sbix.extend_from_slice(&png);

    square_glyph_font("SbixTest", vec![(*b"sbix", sbix)])
}

/// `rgba` as an 8-bit RGBA PNG with unfiltered rows. No chunk carries its
/// CRC: the strike decoder reads none.
fn png_rgba8(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row = width as usize * 4;
    assert_eq!(
        rgba.len(),
        row * height as usize,
        "the image is width × height RGBA8 texels"
    );
    let mut scanlines = Vec::with_capacity((row + 1) * height as usize);
    for line in rgba.chunks_exact(row) {
        scanlines.push(0); // filter: none
        scanlines.extend_from_slice(line);
    }
    #[expect(
        clippy::expect_used,
        reason = "a test font that cannot be built fails its test where it is built"
    )]
    let idat = yazi::compress(
        &scanlines,
        yazi::Format::Zlib,
        yazi::CompressionLevel::BestSpeed,
    )
    .expect("BUG: zlib compresses any bytes");

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        be_u32(&mut png, data.len() as u32);
        png.extend_from_slice(kind);
        png.extend_from_slice(data);
        be_u32(&mut png, 0); // CRC
    };
    let mut ihdr = Vec::new();
    be_u32(&mut ihdr, width);
    be_u32(&mut ihdr, height);
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, deflate, no filter set, no interlace
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", &[]);
    png
}
