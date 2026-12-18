//! Generated fonts with an OpenType `SVG ` table, for the SVG glyph paths of
//! a consumer's tests.

use std::ops::RangeInclusive;

use super::bitmap_font::{SbixStrike, sbix_table};
use super::font_file::{be_u16, be_u32, square_glyph_font};

/// One document of a generated `SVG ` table: the glyph ids its record
/// covers and its bytes as the table stores them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgDocument {
    glyphs: RangeInclusive<u16>,
    stored: Vec<u8>,
}

impl SvgDocument {
    /// `text` stored as it is, for the glyphs `glyphs`.
    #[must_use]
    pub fn plain(glyphs: RangeInclusive<u16>, text: &str) -> Self {
        Self::stored(glyphs, text.as_bytes().to_vec())
    }

    /// `text` stored gzip-compressed (RFC 1952: a header without optional
    /// fields, a deflate stream, its CRC-32 and its length), for the glyphs
    /// `glyphs`.
    ///
    /// # Panics
    ///
    /// If `text` is 4 GiB or longer, which a gzip member cannot record.
    #[must_use]
    pub fn gzip(glyphs: RangeInclusive<u16>, text: &str) -> Self {
        Self::stored(glyphs, gzip(text.as_bytes()))
    }

    /// `stored` as the table's bytes for the glyphs `glyphs`, whatever they
    /// hold: a document a test damages or builds past a bound.
    #[must_use]
    pub const fn stored(glyphs: RangeInclusive<u16>, stored: Vec<u8>) -> Self {
        Self { glyphs, stored }
    }
}

/// Builds a minimal spec-valid OpenType font whose `SVG ` table holds
/// `documents`, one record each, in the order given (the format asks for
/// ascending glyph ranges), and whose `CPAL` table, where `palette` is not
/// empty, is one palette of those straight-alpha RGBA entries. Glyph 1 is
/// the square (50,0)..(850,800) mapped from `'A'` and glyph 2 the empty
/// space, so a glyph the subset refuses draws that outline; family name
/// `SvgTest`. A consumer's tests draw an SVG glyph whatever fonts the host
/// has.
///
/// # Panics
///
/// If the table outgrows the 32-bit offsets of its format.
#[must_use]
pub fn svg_glyph_font(documents: &[SvgDocument], palette: &[[u8; 4]]) -> Vec<u8> {
    let mut tables = vec![(*b"SVG ", svg_table(documents))];
    if !palette.is_empty() {
        tables.push((*b"CPAL", cpal(palette)));
    }
    square_glyph_font("SvgTest", tables)
}

/// [`svg_glyph_font`] without a palette whose `'A'` also has the `sbix`
/// strike `strike`, as a face that carries both forms does. Family name
/// `SvgTest`. A consumer's tests read which form a renderer prefers and how
/// it places a glyph of such a face.
///
/// # Panics
///
/// When `strike.rgba` is not `width × height × 4` bytes.
#[must_use]
pub fn svg_glyph_font_over_strike(documents: &[SvgDocument], strike: SbixStrike<'_>) -> Vec<u8> {
    square_glyph_font(
        "SvgTest",
        vec![
            (*b"SVG ", svg_table(documents)),
            (*b"sbix", sbix_table(&[strike])),
        ],
    )
}

/// The `SVG ` table: its header, then the document list, whose records'
/// offsets count from the list's start.
#[expect(
    clippy::expect_used,
    reason = "a test font that cannot be built fails its test where it is built"
)]
fn svg_table(documents: &[SvgDocument]) -> Vec<u8> {
    let count = u16::try_from(documents.len()).expect("a document list counts in 16 bits");
    let mut list = Vec::new();
    be_u16(&mut list, count); // numEntries
    let mut offset = 2 + 12 * documents.len();
    for document in documents {
        be_u16(&mut list, *document.glyphs.start()); // startGlyphID
        be_u16(&mut list, *document.glyphs.end()); // endGlyphID
        be_u32(&mut list, u32::try_from(offset).expect("a 32-bit offset"));
        be_u32(
            &mut list,
            u32::try_from(document.stored.len()).expect("a 32-bit length"),
        );
        offset += document.stored.len();
    }
    for document in documents {
        list.extend_from_slice(&document.stored);
    }

    let mut table = Vec::new();
    be_u16(&mut table, 0); // version
    be_u32(&mut table, 10); // svgDocumentListOffset
    be_u32(&mut table, 0); // reserved
    table.extend_from_slice(&list);
    table
}

/// A `CPAL` table of one palette holding `entries`, written BGRA.
#[expect(
    clippy::expect_used,
    reason = "a test font that cannot be built fails its test where it is built"
)]
fn cpal(entries: &[[u8; 4]]) -> Vec<u8> {
    let count = u16::try_from(entries.len()).expect("a palette counts in 16 bits");
    let mut cpal = Vec::new();
    be_u16(&mut cpal, 0); // version
    be_u16(&mut cpal, count); // numPaletteEntries
    be_u16(&mut cpal, 1); // numPalettes
    be_u16(&mut cpal, count); // numColorRecords
    be_u32(&mut cpal, 14); // colorRecordsArrayOffset
    be_u16(&mut cpal, 0); // colorRecordIndices[0]
    for [red, green, blue, alpha] in entries {
        cpal.extend_from_slice(&[*blue, *green, *red, *alpha]);
    }
    cpal
}

/// `data` as one gzip member.
#[expect(
    clippy::expect_used,
    reason = "a test font that cannot be built fails its test where it is built"
)]
fn gzip(data: &[u8]) -> Vec<u8> {
    let deflated = yazi::compress(data, yazi::Format::Raw, yazi::CompressionLevel::BestSize)
        .expect("deflating into a vector does not fail");
    let length = u32::try_from(data.len()).expect("a gzip member records 32 bits of length");
    // ID1, ID2, CM = deflate, FLG none, MTIME 0, XFL 0, OS unknown.
    let mut out = vec![0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 255];
    out.extend_from_slice(&deflated);
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&length.to_le_bytes());
    out
}

/// The CRC-32 of `data` (ISO-HDLC, the polynomial gzip records).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let low_bit = crc & 1;
            crc = (crc >> 1) ^ (0xEDB8_8320 & low_bit.wrapping_neg());
        }
    }
    !crc
}
