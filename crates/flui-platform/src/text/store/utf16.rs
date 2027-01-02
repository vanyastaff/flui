//! UTF-16 offsets, the unit every text-store call counts in.
//!
//! TSF's ACP offsets, AppKit's `NSRange` and Android's `InputConnection`
//! all count UTF-16 code units, so the store surface does too (ADR-0090 §1).
//! A field keeps its own representation (UTF-8 bytes in Rust) and converts
//! at the store boundary through these functions, once, rather than each
//! backend carrying its own converter.
//!
//! [`Utf16Offset`] is a newtype so a byte offset cannot be passed where a
//! UTF-16 offset is expected. Every conversion is checked: an offset past
//! the end, one between the two halves of a surrogate pair, or a byte offset
//! off a `char` boundary is an [`OffsetError`], never a clamp. Clamping is a
//! policy decision a field makes for untrusted input; the conversion itself
//! answers exactly or refuses.
//!
//! Each conversion counts from the start of the text, a stride of bytes at a time:
//! a text of 10 000 lines takes it microseconds.

use std::ops::Range;

/// An offset into a text, counted in UTF-16 code units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Utf16Offset(usize);

impl Utf16Offset {
    /// The start of every text.
    pub const ZERO: Self = Self(0);

    /// The offset `units` code units from the start.
    #[must_use]
    pub const fn new(units: usize) -> Self {
        Self(units)
    }

    /// The number of code units from the start.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// A span of UTF-16 code units whose start never exceeds its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Utf16Range {
    start: Utf16Offset,
    end: Utf16Offset,
}

impl Utf16Range {
    /// The span from `start` to `end`, or `None` when `start > end`.
    #[must_use]
    pub const fn try_new(start: Utf16Offset, end: Utf16Offset) -> Option<Self> {
        if start.0 > end.0 {
            None
        } else {
            Some(Self { start, end })
        }
    }

    /// The empty span at `at`.
    #[must_use]
    pub const fn collapsed(at: Utf16Offset) -> Self {
        Self { start: at, end: at }
    }

    /// Where the span begins.
    #[must_use]
    pub const fn start(self) -> Utf16Offset {
        self.start
    }

    /// Where the span ends, exclusive.
    #[must_use]
    pub const fn end(self) -> Utf16Offset {
        self.end
    }

    /// The number of code units the span covers.
    #[must_use]
    pub const fn len(self) -> usize {
        self.end.0 - self.start.0
    }

    /// Whether the span covers nothing.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.start.0 == self.end.0
    }

    /// The part of the span inside a text of `len` code units; the empty span
    /// at the text's end when it starts past it. A platform's input method
    /// counts from a copy of the text that may be longer than the field's.
    #[must_use]
    pub fn clamped_to(self, len: Utf16Offset) -> Self {
        Self {
            start: self.start.min(len),
            end: self.end.min(len),
        }
    }
}

/// Why an offset does not name a position in a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum OffsetError {
    /// The offset lies past the end. `len` is the text's length in the same
    /// unit as `offset`: code units for a UTF-16 offset, bytes for a byte
    /// offset.
    #[error("offset {offset} is past the end of a text of length {len}")]
    PastEnd {
        /// The offset that was asked for.
        offset: usize,
        /// The text's length, in the offset's unit.
        len: usize,
    },
    /// The UTF-16 offset falls between the two halves of a surrogate pair.
    #[error("UTF-16 offset {0} splits a surrogate pair")]
    SplitsSurrogatePair(usize),
    /// The byte offset is not on a `char` boundary.
    #[error("byte offset {0} is not on a char boundary")]
    NotCharBoundary(usize),
    /// A byte range whose start lies after its end.
    #[error("byte range {start}..{end} is inverted")]
    Inverted {
        /// The range's start.
        start: usize,
        /// The range's end.
        end: usize,
    },
}

/// How many bytes are counted at once: few enough for their units to fit a `u8`,
/// which is what lets the compiler count them side by side.
const STRIDE: usize = 64;

/// The code units a character takes when `byte` is its first, and none when it is
/// a later one.
const fn units_from(byte: u8) -> u8 {
    let first = byte & 0b1100_0000 != 0b1000_0000;
    let pair = byte >= 0b1111_0000;
    first as u8 + pair as u8
}

/// The code units of the characters that start in `bytes`, one stride at most.
fn units_in(bytes: &[u8]) -> usize {
    usize::from(bytes.iter().map(|&byte| units_from(byte)).sum::<u8>())
}

/// The length of `text` in UTF-16 code units.
#[must_use]
pub fn utf16_len(text: &str) -> Utf16Offset {
    let (strides, rest) = text.as_bytes().as_chunks::<STRIDE>();
    let whole: usize = strides.iter().map(|stride| units_in(stride)).sum();
    Utf16Offset(whole + units_in(rest))
}

/// The UTF-16 offset of the byte offset `byte` in `text`.
///
/// # Errors
///
/// [`OffsetError::PastEnd`] when `byte > text.len()`, and
/// [`OffsetError::NotCharBoundary`] when `byte` is inside a `char`.
pub fn utf16_offset(text: &str, byte: usize) -> Result<Utf16Offset, OffsetError> {
    if byte > text.len() {
        return Err(OffsetError::PastEnd {
            offset: byte,
            len: text.len(),
        });
    }
    if !text.is_char_boundary(byte) {
        return Err(OffsetError::NotCharBoundary(byte));
    }
    Ok(utf16_len(&text[..byte]))
}

/// The byte offset of the UTF-16 offset `offset` in `text`.
///
/// # Errors
///
/// [`OffsetError::PastEnd`] when `offset` is past the text's UTF-16 length,
/// and [`OffsetError::SplitsSurrogatePair`] when it falls inside a
/// supplementary-plane scalar.
pub fn byte_offset(text: &str, offset: Utf16Offset) -> Result<usize, OffsetError> {
    let target = offset.0;
    let bytes = text.as_bytes();
    let (mut at, mut units) = (0, 0);
    for stride in bytes.chunks(STRIDE) {
        let past = units + units_in(stride);
        if past > target {
            break;
        }
        at += stride.len();
        units = past;
    }
    for &byte in &bytes[at..] {
        let more = usize::from(units_from(byte));
        if units == target && more > 0 {
            return Ok(at);
        }
        units += more;
        if units > target {
            return Err(OffsetError::SplitsSurrogatePair(target));
        }
        at += 1;
    }
    if units == target {
        Ok(text.len())
    } else {
        Err(OffsetError::PastEnd {
            offset: target,
            len: units,
        })
    }
}

/// The byte range `range` covers in `text`.
///
/// Scans `0..range.start` once and resumes from that byte boundary to find
/// `range.end`.
///
/// # Errors
///
/// Either end's [`byte_offset`] error.
pub fn byte_range(text: &str, range: Utf16Range) -> Result<Range<usize>, OffsetError> {
    let start = byte_offset(text, range.start)?;
    if range.start == range.end {
        return Ok(start..start);
    }
    let span = Utf16Offset(range.end.0 - range.start.0);
    let rel_end = byte_offset(&text[start..], span).map_err(|err| match err {
        OffsetError::SplitsSurrogatePair(_) => OffsetError::SplitsSurrogatePair(range.end.0),
        OffsetError::PastEnd { len, .. } => OffsetError::PastEnd {
            offset: range.end.0,
            len: range.start.0 + len,
        },
        other @ (OffsetError::NotCharBoundary(_) | OffsetError::Inverted { .. }) => other,
    })?;
    Ok(start..start + rel_end)
}

/// The UTF-16 range the byte range `bytes` covers in `text`.
///
/// Scans `0..bytes.start` once and counts `bytes.start..bytes.end` directly.
///
/// # Errors
///
/// Either end's [`utf16_offset`] error, or [`OffsetError::Inverted`] when
/// `bytes.start > bytes.end`.
pub fn utf16_range(text: &str, bytes: Range<usize>) -> Result<Utf16Range, OffsetError> {
    if bytes.start > bytes.end {
        return Err(OffsetError::Inverted {
            start: bytes.start,
            end: bytes.end,
        });
    }
    let start = utf16_offset(text, bytes.start)?;
    if bytes.start == bytes.end {
        return Ok(Utf16Range { start, end: start });
    }
    if bytes.end > text.len() {
        return Err(OffsetError::PastEnd {
            offset: bytes.end,
            len: text.len(),
        });
    }
    if !text.is_char_boundary(bytes.end) {
        return Err(OffsetError::NotCharBoundary(bytes.end));
    }
    let end = Utf16Offset(start.0 + utf16_len(&text[bytes.start..bytes.end]).0);
    Ok(Utf16Range { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "a", a grinning face (U+1F600, two units, four bytes), "e" with a
    /// combining acute (one unit and two bytes for the mark), a ZWJ family
    /// (man, ZWJ, woman, ZWJ, girl: eight units) and a regional-indicator
    /// flag (two supplementary scalars: four units).
    const CORPUS: &str = "a😀e\u{301}👨‍👩‍👧🇯🇵";

    fn at(units: usize) -> Utf16Offset {
        Utf16Offset::new(units)
    }

    #[test]
    fn offsets_round_trip_on_char_boundaries_and_refuse_a_split_surrogate_pair() {
        assert_eq!(
            byte_offset(CORPUS, at(2)),
            Err(OffsetError::SplitsSurrogatePair(2))
        );
        let range = Utf16Range::try_new(at(0), at(2)).expect("ordered");
        assert_eq!(
            byte_range(CORPUS, range),
            Err(OffsetError::SplitsSurrogatePair(2))
        );
        every_char_boundary_round_trips();
        a_range_past_the_text_is_cut_at_its_end();
    }

    fn a_range_past_the_text_is_cut_at_its_end() {
        for ((start, end), cut) in [((1, 3), (1, 3)), ((1, 9), (1, 4)), ((7, 9), (4, 4))] {
            let range = Utf16Range::try_new(at(start), at(end)).expect("ordered");
            let cut = Utf16Range::try_new(at(cut.0), at(cut.1)).expect("ordered");
            assert_eq!(range.clamped_to(at(4)), cut, "{start}..{end} of 4 units");
        }
    }

    fn every_char_boundary_round_trips() {
        let long = CORPUS.repeat(9);
        for text in [CORPUS, &long, "مرحبا بالعالم", "東京タワー", ""] {
            for (byte, _) in text.char_indices().chain([(text.len(), ' ')]) {
                let offset = utf16_offset(text, byte).expect("a char boundary");
                assert_eq!(byte_offset(text, offset), Ok(byte), "{text:?} at {byte}");
            }
            let whole = utf16_range(text, 0..text.len()).expect("the whole text");
            assert_eq!(whole.len(), utf16_len(text).get());
            assert_eq!(byte_range(text, whole), Ok(0..text.len()));
        }
    }

    #[test]
    fn single_pass_range_conversions_match_endpoint_conversions_and_errors() {
        let boundaries: Vec<usize> = CORPUS
            .char_indices()
            .map(|(byte, _)| byte)
            .chain([CORPUS.len()])
            .collect();
        for (i, &start_byte) in boundaries.iter().enumerate() {
            let start_u16 = utf16_offset(CORPUS, start_byte).expect("boundary");
            for &end_byte in &boundaries[i..] {
                let end_u16 = utf16_offset(CORPUS, end_byte).expect("boundary");
                let u16_span = Utf16Range::try_new(start_u16, end_u16).expect("ordered");
                assert_eq!(utf16_range(CORPUS, start_byte..end_byte), Ok(u16_span));
                assert_eq!(byte_range(CORPUS, u16_span), Ok(start_byte..end_byte));
            }
        }

        // Non-zero start followed by a split surrogate pair or past-end UTF-16 offset
        // reports document-absolute offsets and lengths.
        let total_u16 = utf16_len(CORPUS).get();
        let split_after_prefix = Utf16Range::try_new(at(1), at(2)).expect("ordered");
        assert_eq!(
            byte_range(CORPUS, split_after_prefix),
            Err(OffsetError::SplitsSurrogatePair(2))
        );
        let past_end_after_prefix = Utf16Range::try_new(at(3), at(total_u16 + 5)).expect("ordered");
        assert_eq!(
            byte_range(CORPUS, past_end_after_prefix),
            Err(OffsetError::PastEnd {
                offset: total_u16 + 5,
                len: total_u16,
            })
        );

        // Non-zero start followed by an off-boundary or past-end byte offset.
        assert_eq!(
            utf16_range(CORPUS, 1..2),
            Err(OffsetError::NotCharBoundary(2))
        );
        assert_eq!(
            utf16_range(CORPUS, 1..(CORPUS.len() + 3)),
            Err(OffsetError::PastEnd {
                offset: CORPUS.len() + 3,
                len: CORPUS.len(),
            })
        );
        #[expect(
            clippy::reversed_empty_ranges,
            reason = "tests inverted byte range error"
        )]
        let inverted = 5..1;
        assert_eq!(
            utf16_range(CORPUS, inverted),
            Err(OffsetError::Inverted { start: 5, end: 1 })
        );
    }
}
