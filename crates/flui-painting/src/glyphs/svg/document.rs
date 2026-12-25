//! A glyph's SVG document: the record covering the glyph, and its bytes
//! read as text within their bounds, inflated from gzip where they are
//! compressed.

use skrifa::FontRef;
use skrifa::raw::TableProvider;

use crate::paint::ktx2::{InflateFailure, inflate_within};

use super::{MAX_SVG_DOCUMENT_BYTES, MAX_SVG_INFLATED_BYTES, SvgGlyphRefusal};

/// The document a record covering a glyph names: its offset from the start
/// of the document list and its length, which records sharing the document
/// share, and its bytes as stored.
#[derive(Clone, Copy, Debug)]
pub(super) struct DocumentRecord<'a> {
    pub(super) offset: u32,
    pub(super) length: u32,
    pub(super) bytes: Result<&'a [u8], SvgGlyphRefusal>,
}

/// The record covering `glyph_id` in `font`'s `SVG ` table; `None` for a face
/// without the table or a glyph no record covers. A record whose document is
/// longer than [`MAX_SVG_DOCUMENT_BYTES`] carries [`SvgGlyphRefusal::TooLarge`]
/// in place of its bytes, and one that lies outside the table
/// [`SvgGlyphRefusal::Malformed`].
pub(super) fn record<'a>(font: &FontRef<'a>, glyph_id: u16) -> Option<DocumentRecord<'a>> {
    let list = font.svg().ok()?.svg_document_list().ok()?;
    let records = list.document_records();
    // Records are sorted by glyph range and do not overlap.
    let at = records.partition_point(|record| record.end_glyph_id().to_u16() < glyph_id);
    let record = records.get(at)?;
    if record.start_glyph_id().to_u16() > glyph_id {
        return None;
    }
    let offset = record.svg_doc_offset();
    let length = record.svg_doc_length();
    let bytes = if usize::try_from(length).map_or(true, |length| length > MAX_SVG_DOCUMENT_BYTES) {
        Err(SvgGlyphRefusal::TooLarge)
    } else {
        let data = list.offset_data().as_bytes();
        offset
            .checked_add(length)
            .and_then(|end| data.get(offset as usize..end as usize))
            .ok_or(SvgGlyphRefusal::Malformed)
    };
    Some(DocumentRecord {
        offset,
        length,
        bytes,
    })
}

/// `stored`, a document as stored, as UTF-8 text: inflated from gzip
/// (RFC 1952) into a writer that stops at [`MAX_SVG_INFLATED_BYTES`], or
/// read as it is.
pub(super) fn read(stored: Result<&[u8], SvgGlyphRefusal>) -> Result<String, SvgGlyphRefusal> {
    let stored = stored?;
    let bytes = if stored.starts_with(&[0x1F, 0x8B]) {
        inflate_gzip(stored)?
    } else {
        stored.to_vec()
    };
    String::from_utf8(bytes).map_err(|_| SvgGlyphRefusal::Malformed)
}

/// The member a gzip document holds, inflated within
/// [`MAX_SVG_INFLATED_BYTES`]: its header read field by field, its deflate
/// stream inflated, and its trailing size compared with what inflated.
fn inflate_gzip(stored: &[u8]) -> Result<Vec<u8>, SvgGlyphRefusal> {
    const FHCRC: u8 = 1 << 1;
    const FEXTRA: u8 = 1 << 2;
    const FNAME: u8 = 1 << 3;
    const FCOMMENT: u8 = 1 << 4;
    const RESERVED: u8 = 0xE0;
    let malformed = SvgGlyphRefusal::Malformed;
    // ID1, ID2, CM (8 = deflate), FLG, MTIME (4), XFL, OS.
    let header = stored.get(..10).ok_or(malformed)?;
    let flags = header[3];
    if header[2] != 8 || flags & RESERVED != 0 {
        return Err(malformed);
    }
    let mut at = 10;
    if flags & FEXTRA != 0 {
        let length = stored.get(at..at + 2).ok_or(malformed)?;
        at += 2 + usize::from(u16::from_le_bytes([length[0], length[1]]));
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            let rest = stored.get(at..).ok_or(malformed)?;
            let end = rest.iter().position(|&byte| byte == 0).ok_or(malformed)?;
            at += end + 1;
        }
    }
    if flags & FHCRC != 0 {
        at += 2;
    }
    // The deflate stream, then CRC-32 and ISIZE (the inflated size modulo
    // 2^32), little-endian.
    let body_end = stored.len().checked_sub(8).ok_or(malformed)?;
    let stream = stored.get(at..body_end).ok_or(malformed)?;
    let trailer = &stored[body_end..];
    let isize = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    // The bound holds while inflating: the writer refuses the write that
    // would pass it, which stops the stream there.
    let (inflated, _) =
        inflate_within(stream, yazi::Format::Raw, MAX_SVG_INFLATED_BYTES).map_err(|failure| {
            match failure {
                InflateFailure::PastLimit => SvgGlyphRefusal::TooLarge,
                InflateFailure::Malformed => malformed,
            }
        })?;
    #[expect(
        clippy::cast_possible_truncation,
        reason = "ISIZE is the inflated size modulo 2^32"
    )]
    if inflated.len() as u32 != isize {
        return Err(malformed);
    }
    Ok(inflated)
}
