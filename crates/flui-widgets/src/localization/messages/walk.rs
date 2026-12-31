//! The walk: a message's program over its arguments, into text (ADR-0550
//! §4, §6). It reads only tables `checked` let through, and indexes a pack
//! and its arguments with `get`, so a table shared by two contents under one
//! hash writes wrong words and never panics.

use super::message::{Integer, Value};
use super::tables::{
    ENTRY_KIND, ENTRY_MISSING, ENTRY_OFFSET, ENTRY_PROGRAM, HEADER_MARKED, KEY_CATEGORY, KEY_EXACT,
    KEY_EXACT_NEGATIVE, KEY_STAR, KEY_WORDS, OP_END, OP_INTEGER, OP_MASK, OP_STRING, OP_TEXT,
    PackTables, SELECT_EXACT, SELECT_ORDINAL,
};

/// What the walk asks of the numbers of the scope or the call.
pub(crate) trait Numbers {
    /// The plural or ordinal category of `magnitude` by the pack's rules.
    fn category(&mut self, ordinal: bool, magnitude: u64) -> u32;
    /// Write `value` with the grouping strategy `grouping`.
    fn write_integer(&mut self, value: Integer, grouping: u8, out: &mut String);
}

/// What a message is: a text of its pack, a program, or missing.
pub(crate) enum Body {
    Text(&'static str),
    Program,
    Missing,
}

/// The body of message `index` in `tables`.
pub(crate) fn body(tables: &'static PackTables, index: usize) -> Body {
    let Some(entry) = tables.entries.get(index) else {
        return Body::Missing;
    };
    match entry.head & ENTRY_KIND {
        ENTRY_MISSING => Body::Missing,
        ENTRY_PROGRAM => Body::Program,
        _ => Body::Text(
            tables
                .text
                .get((entry.head & ENTRY_OFFSET) as usize..entry.tail as usize)
                .unwrap_or_default(),
        ),
    }
}

/// Whether `index` names a message `tables` holds.
pub(crate) fn holds(tables: &PackTables, index: usize) -> bool {
    tables
        .entries
        .get(index)
        .is_some_and(|entry| entry.head & ENTRY_KIND != ENTRY_MISSING)
}

/// The ranges UAX #9 gives a right-to-left default class.
fn is_right_to_left(character: char) -> bool {
    matches!(
        u32::from(character),
        0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x1_0800..=0x1_0FFF | 0x1_E800..=0x1_EFFF
    )
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// Whether a formatted value is left to right: it holds no bidi control and
/// no code point of a right-to-left default class.
pub(crate) fn is_left_to_right(text: &str) -> bool {
    !text
        .chars()
        .any(|character| is_bidi_control(character) || is_right_to_left(character))
}

const LRI: char = '\u{2066}';
const FSI: char = '\u{2068}';
const PDI: char = '\u{2069}';

/// Isolate the value written at `start..` of `out` as a value of a message
/// whose direction is `rtl` (ADR-0550 §6): a left-to-right value bare in a
/// left-to-right message and between LRI and PDI in a right-to-left one; a
/// value of unknown direction between FSI and PDI.
fn isolate(out: &mut String, start: usize, rtl: bool, unknown: bool) {
    let left_to_right = !unknown && is_left_to_right(&out[start..]);
    if left_to_right && !rtl {
        return;
    }
    out.insert(start, if left_to_right { LRI } else { FSI });
    out.push(PDI);
}

/// Write message `index` of `tables` over `values` into `out`, the message
/// being right to left where `rtl` says.
pub(crate) fn write(
    tables: &'static PackTables,
    index: usize,
    values: &[Value<'_>],
    rtl: bool,
    numbers: &mut dyn Numbers,
    out: &mut String,
) {
    let Some(entry) = tables.entries.get(index) else {
        return;
    };
    match entry.head & ENTRY_KIND {
        ENTRY_MISSING => {}
        ENTRY_PROGRAM => program(
            tables,
            (entry.head & ENTRY_OFFSET) as usize,
            values,
            rtl,
            numbers,
            out,
        ),
        _ => {
            if let Body::Text(text) = body(tables, index) {
                out.push_str(text);
            }
        }
    }
}

fn integer_at(values: &[Value<'_>], slot: usize) -> Integer {
    match values.get(slot) {
        Some(Value::Integer(value)) => *value,
        _ => Integer::from(0u8),
    }
}

fn program(
    tables: &'static PackTables,
    start: usize,
    values: &[Value<'_>],
    rtl: bool,
    numbers: &mut dyn Numbers,
    out: &mut String,
) {
    let words = tables.program;
    let word = |at: usize| words.get(at).copied().unwrap_or(OP_END);
    let header = word(start);
    let selectors = (header & 0xF) as usize;
    let variants = ((header >> 4) & 0xFF) as usize;
    // The macro marks every message whose text holds a right-to-left code
    // point; only a left-to-right one isolates every value for it (§6).
    let marked = header & HEADER_MARKED != 0 && !rtl;
    let mut pattern = start + 1 + selectors;
    if selectors > 0 {
        // The category of each selector's value, asked once.
        let mut categories = [u32::MAX; 4];
        let mut row = start + 1 + selectors;
        let rows_end = row + variants * (1 + selectors * KEY_WORDS);
        pattern = rows_end;
        while row < rows_end {
            let mut matches = true;
            for (key, category) in categories.iter_mut().enumerate().take(selectors) {
                let selector = word(start + 1 + key);
                let value = integer_at(values, (selector & 0xF) as usize);
                let at = row + 1 + key * KEY_WORDS;
                let (kind, low, high) = (word(at), word(at + 1), word(at + 2));
                matches &= match kind {
                    KEY_STAR => true,
                    KEY_CATEGORY => {
                        let select = selector >> 4;
                        if select == SELECT_EXACT {
                            false
                        } else {
                            if *category == u32::MAX {
                                *category =
                                    numbers.category(select == SELECT_ORDINAL, value.magnitude());
                            }
                            *category == low
                        }
                    }
                    KEY_EXACT | KEY_EXACT_NEGATIVE => {
                        let magnitude = u64::from(low) | (u64::from(high) << 32);
                        (kind == KEY_EXACT_NEGATIVE) == value.is_negative()
                            && magnitude == value.magnitude()
                    }
                    _ => false,
                };
                if !matches {
                    break;
                }
            }
            if matches {
                pattern = start + word(row) as usize;
                break;
            }
            row += 1 + selectors * KEY_WORDS;
        }
    }
    let mut at = pattern;
    loop {
        let op = word(at);
        match op & OP_MASK {
            OP_TEXT => {
                let text = tables
                    .text
                    .get((op & !OP_MASK) as usize..word(at + 1) as usize)
                    .unwrap_or_default();
                out.push_str(text);
                at += 2;
            }
            OP_STRING => {
                let from = out.len();
                if let Some(Value::Str(text)) = values.get((op & 0xF) as usize) {
                    out.push_str(text);
                }
                isolate(out, from, rtl, marked);
                at += 1;
            }
            OP_INTEGER => {
                let from = out.len();
                let grouping = ((op >> 4) & 0x3) as u8;
                numbers.write_integer(integer_at(values, (op & 0xF) as usize), grouping, out);
                // A number is left to right: in a marked message it is isolated as in a
                // right-to-left one.
                isolate(out, from, rtl || marked, false);
                at += 1;
            }
            _ => return,
        }
    }
}

/// The bytes of an isolate's two controls, each three bytes of UTF-8.
const ISOLATE_BYTES: usize = 6;

/// The most bytes `value` can be written in: every digit four bytes of
/// UTF-8, a separator of four bytes between each two digits (the Indian
/// grouping's), a sign, and an isolate.
fn integer_bytes(value: Integer) -> usize {
    let digits = value
        .magnitude()
        .checked_ilog10()
        .map_or(1, |log| log as usize + 1);
    digits * 4 + digits / 2 * 4 + 4 + ISOLATE_BYTES
}

/// A bound on the bytes message `index` of `tables` writes over `values`,
/// an isolate around the whole included: every text and every value of
/// every variant, so that the output is one allocation.
pub(crate) fn capacity(tables: &'static PackTables, index: usize, values: &[Value<'_>]) -> usize {
    let Some(entry) = tables.entries.get(index) else {
        return 0;
    };
    let (start, end) = ((entry.head & ENTRY_OFFSET) as usize, entry.tail as usize);
    if entry.head & ENTRY_KIND != ENTRY_PROGRAM {
        return end.saturating_sub(start) + ISOLATE_BYTES;
    }
    let words = tables.program;
    let word = |at: usize| words.get(at).copied().unwrap_or(OP_END);
    let header = word(start);
    let selectors = (header & 0xF) as usize;
    let variants = ((header >> 4) & 0xFF) as usize;
    let rows = if selectors == 0 {
        0
    } else {
        variants * (1 + selectors * KEY_WORDS)
    };
    let mut bytes = ISOLATE_BYTES;
    let mut at = start + 1 + selectors + rows;
    while at < end {
        let op = word(at);
        match op & OP_MASK {
            OP_TEXT => {
                bytes += (word(at + 1) as usize).saturating_sub((op & !OP_MASK) as usize);
                at += 2;
            }
            OP_STRING => {
                if let Some(Value::Str(text)) = values.get((op & 0xF) as usize) {
                    bytes += text.len();
                }
                bytes += ISOLATE_BYTES;
                at += 1;
            }
            OP_INTEGER => {
                bytes += integer_bytes(integer_at(values, (op & 0xF) as usize));
                at += 1;
            }
            _ => at += 1,
        }
    }
    bytes
}
