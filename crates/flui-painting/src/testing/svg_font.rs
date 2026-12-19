//! Generated fonts with an OpenType `SVG ` table, for the SVG glyph paths of
//! a consumer's tests.

use std::ops::RangeInclusive;

use super::bitmap_font::{SbixStrike, sbix_table};
use super::colr_font::large_red_square_tables;
use super::font_file::{be_u16, be_u32, square_glyph_font};

/// One document record of a generated `SVG ` table: the glyph ids it covers
/// and the bytes it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SvgDocument {
    glyphs: RangeInclusive<u16>,
    stored: Stored,
}

/// What a record names.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Stored {
    /// Bytes of its own, written after the records.
    Bytes(Vec<u8>),
    /// The first `length` bytes of the document of the record before it, at
    /// that document's offset.
    PrefixOfPrevious(u32),
}

impl SvgDocument {
    /// `text` stored as it is, for the glyphs `glyphs`.
    #[must_use]
    pub fn plain(glyphs: RangeInclusive<u16>, text: &str) -> Self {
        Self::stored(glyphs, text.as_bytes().to_vec())
    }

    /// `text` stored gzip-compressed as [`gzip_member`] writes it, for the
    /// glyphs `glyphs`.
    ///
    /// # Panics
    ///
    /// If `text` is 4 GiB or longer, which a gzip member cannot record.
    #[must_use]
    pub fn gzip(glyphs: RangeInclusive<u16>, text: &str) -> Self {
        Self::stored(glyphs, gzip_member(text.as_bytes()))
    }

    /// `stored` as the table's bytes for the glyphs `glyphs`, whatever they
    /// hold: a document a test damages or builds past a bound.
    #[must_use]
    pub const fn stored(glyphs: RangeInclusive<u16>, stored: Vec<u8>) -> Self {
        Self {
            glyphs,
            stored: Stored::Bytes(stored),
        }
    }

    /// A record for the glyphs `glyphs` at the offset of the document before
    /// it in the table, naming its first `length` bytes: two records of one
    /// offset and two lengths, as an untrusted face may write them. It
    /// stores no bytes of its own.
    #[must_use]
    pub const fn prefix_of_previous(glyphs: RangeInclusive<u16>, length: u32) -> Self {
        Self {
            glyphs,
            stored: Stored::PrefixOfPrevious(length),
        }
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
/// If the table outgrows the 32-bit offsets of its format, or a
/// [`SvgDocument::prefix_of_previous`] record comes first.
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

/// [`svg_glyph_font`] whose `'A'` also has the `COLRv1` paint of
/// [`colrv1_large_font`](super::colrv1_large_font): a red square of the
/// palette's one entry, about 3.2 em wide, which fits a colour image up to
/// about 160 pixels per em and is too large to draw above. Family name
/// `SvgTest`. A consumer's tests read which form a renderer draws where a
/// face carries both, and what it keys the glyph with.
///
/// # Panics
///
/// As [`svg_glyph_font`].
#[must_use]
pub fn svg_glyph_font_over_colr(documents: &[SvgDocument]) -> Vec<u8> {
    let mut tables = vec![(*b"SVG ", svg_table(documents))];
    tables.extend(large_red_square_tables());
    square_glyph_font("SvgTest", tables)
}

/// [`svg_glyph_font`] whose glyph 1 is `paths` small closed paths of a line
/// and a curve each, in rows of 40, each its own colour: the glyph a
/// consumer's test or bench times a conversion on.
///
/// # Panics
///
/// As [`svg_glyph_font`].
#[must_use]
pub fn svg_paths_font(paths: u32) -> Vec<u8> {
    use std::fmt::Write as _;

    let mut body = String::new();
    for index in 0..paths {
        let (x, y) = (index % 40 * 20, index / 40 * 30);
        #[expect(
            clippy::expect_used,
            reason = "a test font that cannot be built fails its test where it is built"
        )]
        write!(
            body,
            r##"<path d="M{x} -{y} h15 v-20 c-5 -5 -10 -5 -15 0 z" fill="#{:06x}"/>"##,
            index.wrapping_mul(4_099) % 0x00FF_FFFF
        )
        .expect("BUG: a String takes every write");
    }
    let text =
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg"><g id="glyph1">{body}</g></svg>"#);
    svg_glyph_font(&[SvgDocument::plain(1..=1, &text)], &[])
}

/// The `SVG ` table: its header, then the document list, whose records'
/// offsets count from the list's start.
#[expect(
    clippy::expect_used,
    reason = "a test font that cannot be built fails its test where it is built"
)]
fn svg_table(documents: &[SvgDocument]) -> Vec<u8> {
    let count = u16::try_from(documents.len()).expect("BUG: a document list counts in 16 bits");
    let mut list = Vec::new();
    be_u16(&mut list, count); // numEntries
    let mut offset = 2 + 12 * documents.len();
    let mut previous = None;
    for document in documents {
        let (at, length) = match &document.stored {
            Stored::Bytes(bytes) => {
                let at = offset;
                offset += bytes.len();
                let length = u32::try_from(bytes.len()).expect("BUG: a 32-bit length");
                previous = Some(at);
                (at, length)
            }
            Stored::PrefixOfPrevious(length) => (
                previous.expect("BUG: a prefix record follows a stored document"),
                *length,
            ),
        };
        be_u16(&mut list, *document.glyphs.start()); // startGlyphID
        be_u16(&mut list, *document.glyphs.end()); // endGlyphID
        be_u32(&mut list, u32::try_from(at).expect("BUG: a 32-bit offset"));
        be_u32(&mut list, length);
    }
    for document in documents {
        if let Stored::Bytes(bytes) = &document.stored {
            list.extend_from_slice(bytes);
        }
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
    let count = u16::try_from(entries.len()).expect("BUG: a palette counts in 16 bits");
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

/// `data` as one gzip member (RFC 1952): the 10-byte header without
/// optional fields (`FLG` at byte 3 is zero), a deflate stream, then its
/// CRC-32 and its length, little-endian. A consumer's test sets a flag and
/// inserts its field after byte 10, or damages the trailer, to read how a
/// renderer takes a member a font writes otherwise.
///
/// # Panics
///
/// If `data` is 4 GiB or longer, which a gzip member cannot record.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "a test font that cannot be built fails its test where it is built"
)]
pub fn gzip_member(data: &[u8]) -> Vec<u8> {
    let deflated = yazi::compress(data, yazi::Format::Raw, yazi::CompressionLevel::BestSize)
        .expect("BUG: deflating into a vector does not fail");
    let length = u32::try_from(data.len()).expect("BUG: a gzip member records 32 bits of length");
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
