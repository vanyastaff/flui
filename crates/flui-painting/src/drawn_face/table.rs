//! The table `FLdr`: which characters each glyph of a drawn face stands for.
//!
//! All numbers are big-endian, as in the tables beside it:
//!
//! | Field | Type |
//! |---|---|
//! | version, 2 | `u16` |
//! | style: 0 text, 1 bold text, 2 emoji | `u8` |
//! | zero | `u8` |
//! | the number all files of this face have, and no other | `u64` |
//! | count of blocks | `u16` |
//! | first glyph that has a string | `u16` |
//! | count of strings | `u16` |
//! | each block: first glyph, count, first character | `u16`, `u16`, `u32` |
//! | each string: where it starts, its length, its joins and colour (bit 0 before, bit 1 after, bit 2 in colour) | `u32`, `u8`, `u8` |
//! | the strings | UTF-8 |

use crate::glyphs::{HostGlyph, HostGlyphStyle};

/// The tag of the table.
pub(crate) const TAG: [u8; 4] = *b"FLdr";

const VERSION: u16 = 2;
const HEADER: usize = 18;
const BLOCK: usize = 8;
const STRING: usize = 6;

/// The most bytes of text one glyph stands for: the longest emoji sequence has 35.
pub(crate) const MAX_CLUSTER: usize = 64;

/// Characters that follow one another, each of them the glyph after the last one's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Block {
    pub(crate) first_glyph: u16,
    pub(crate) count: u16,
    pub(crate) first_char: u32,
}

/// The characters of one glyph, and how they look.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlyphText<'a> {
    pub(crate) cluster: &'a str,
    pub(crate) joins_before: bool,
    pub(crate) joins_after: bool,
    pub(crate) in_colour: bool,
}

/// What a table says of its face.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Head {
    pub(crate) style: HostGlyphStyle,
    /// One number for all files of a face that grew: the glyphs of an earlier one are those of a later.
    pub(crate) lineage: u64,
    /// The first glyph that has a string.
    pub(crate) first_string: u16,
}

/// Writes the table of a face: `head`, `blocks`, and `strings` for the glyphs from its first on.
pub(crate) fn write(head: Head, blocks: &[Block], strings: &[GlyphText<'_>]) -> Vec<u8> {
    let style = match head.style {
        HostGlyphStyle::Text => 0,
        HostGlyphStyle::BoldText => 1,
        HostGlyphStyle::Emoji => 2,
    };
    let mut table = Vec::with_capacity(HEADER + blocks.len() * BLOCK + strings.len() * STRING);
    table.extend(VERSION.to_be_bytes());
    table.extend([style, 0]);
    table.extend(head.lineage.to_be_bytes());
    table.extend(short(blocks.len()).to_be_bytes());
    table.extend(head.first_string.to_be_bytes());
    table.extend(short(strings.len()).to_be_bytes());
    for block in blocks {
        table.extend(block.first_glyph.to_be_bytes());
        table.extend(block.count.to_be_bytes());
        table.extend(block.first_char.to_be_bytes());
    }
    let mut start = 0_u32;
    for text in strings {
        let length = u8::try_from(text.cluster.len()).unwrap_or(0);
        table.extend(start.to_be_bytes());
        table.extend([
            length,
            u8::from(text.joins_before)
                | u8::from(text.joins_after) << 1
                | u8::from(text.in_colour) << 2,
        ]);
        start += u32::from(length);
    }
    for text in strings {
        if u8::try_from(text.cluster.len()).is_ok() {
            table.extend(text.cluster.as_bytes());
        }
    }
    table
}

fn short(count: usize) -> u16 {
    u16::try_from(count).unwrap_or(u16::MAX)
}

/// The glyphs of a face, read from its table.
///
/// A font file is not trusted: an application may register any. What lies outside the table, is not
/// UTF-8 or is longer than [`MAX_CLUSTER`] is a glyph that stands for nothing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct DrawnGlyphs<'a> {
    table: &'a [u8],
    style: HostGlyphStyle,
    lineage: u64,
    blocks: usize,
    first_string: u16,
    strings: usize,
}

impl<'a> DrawnGlyphs<'a> {
    /// Reads the head of `table`; `None` where it is not one of this version.
    pub(crate) fn read(table: &'a [u8]) -> Option<Self> {
        if u16_at(table, 0)? != VERSION {
            return None;
        }
        let style = match table.get(2)? {
            0 => HostGlyphStyle::Text,
            1 => HostGlyphStyle::BoldText,
            2 => HostGlyphStyle::Emoji,
            _ => return None,
        };
        Some(Self {
            table,
            style,
            lineage: u64::from_be_bytes(*table.get(4..)?.first_chunk()?),
            blocks: usize::from(u16_at(table, 12)?),
            first_string: u16_at(table, 14)?,
            strings: usize::from(u16_at(table, 16)?),
        })
    }

    /// The number all files of this face have.
    pub(crate) fn lineage(&self) -> u64 {
        self.lineage
    }

    /// How many glyphs the face has.
    pub(crate) fn count(&self) -> usize {
        usize::from(self.first_string) + self.strings
    }

    /// What to ask the host for to draw `glyph`. A character of a block is written into `room`.
    pub(crate) fn glyph<'r>(&self, glyph: u16, room: &'r mut [u8; 4]) -> Option<HostGlyph<'r>>
    where
        'a: 'r,
    {
        if let Some(nth) = glyph.checked_sub(self.first_string)
            && usize::from(nth) < self.strings
        {
            let entry = HEADER + self.blocks * BLOCK + usize::from(nth) * STRING;
            let texts = HEADER + self.blocks * BLOCK + self.strings * STRING;
            let start = texts.checked_add(usize::try_from(u32_at(self.table, entry)?).ok()?)?;
            let length = usize::from(*self.table.get(entry + 4)?);
            let joins = *self.table.get(entry + 5)?;
            if length == 0 || length > MAX_CLUSTER {
                return None;
            }
            let bytes = self.table.get(start..start.checked_add(length)?)?;
            let cluster = std::str::from_utf8(bytes).ok()?;
            let glyph = HostGlyph::new(cluster, self.style);
            let glyph = glyph.joined(joins & 1 != 0, joins & 2 != 0);
            return Some(glyph.coloured(joins & 4 != 0));
        }
        for at in 0..self.blocks {
            let at = HEADER + at * BLOCK;
            let nth = glyph.checked_sub(u16_at(self.table, at)?);
            if let Some(nth) = nth
                && nth < u16_at(self.table, at + 2)?
            {
                let code = u32_at(self.table, at + 4)?.checked_add(u32::from(nth))?;
                let cluster = char::from_u32(code)?.encode_utf8(room);
                return Some(HostGlyph::new(cluster, self.style));
            }
        }
        None
    }
}

fn u16_at(table: &[u8], at: usize) -> Option<u16> {
    let bytes = table.get(at..)?.first_chunk()?;
    Some(u16::from_be_bytes(*bytes))
}

fn u32_at(table: &[u8], at: usize) -> Option<u32> {
    let bytes = table.get(at..)?.first_chunk()?;
    Some(u32::from_be_bytes(*bytes))
}
