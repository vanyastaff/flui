//! A pack's tables as the macro writes them (ADR-0550 §4): one text, an
//! 8-byte entry for each message and the programs as `u32` words. The reader
//! is `flui-widgets`' `__catalog` module, whose `checked` holds the two to one
//! format at compile time; the constants below are that format's.

use super::plural::Category;
use super::profile::{CompiledKey, CompiledMessage, Grouping, Kind, Piece};

/// The format number `checked` compares with its own.
pub(crate) const FORMAT: u32 = 1;

pub(crate) const ENTRY_PROGRAM: u32 = 1 << 30;
pub(crate) const ENTRY_MISSING: u32 = 2 << 30;

pub(crate) const HEADER_MARKED: u32 = 1 << 12;

pub(crate) const KEY_STAR: u32 = 0;
pub(crate) const KEY_CATEGORY: u32 = 1;
pub(crate) const KEY_EXACT: u32 = 2;
pub(crate) const KEY_EXACT_NEGATIVE: u32 = 3;

pub(crate) const OP_END: u32 = 0;
pub(crate) const OP_TEXT: u32 = 1 << 28;
pub(crate) const OP_STRING: u32 = 2 << 28;
pub(crate) const OP_INTEGER: u32 = 3 << 28;

/// The most text of one pack.
pub(crate) const MAX_TEXT: usize = 1 << 20;
/// The most program words of one pack.
pub(crate) const MAX_PROGRAM: usize = 1 << 16;

/// One message's entry: a text range, a program range, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Text(u32, u32),
    Program(u32, u32),
    Missing,
}

impl Entry {
    pub(crate) fn words(self) -> (u32, u32) {
        match self {
            Self::Text(start, end) => (start, end),
            Self::Program(start, end) => (ENTRY_PROGRAM | start, end),
            Self::Missing => (ENTRY_MISSING, 0),
        }
    }
}

/// A pack being written.
#[derive(Default)]
pub(crate) struct Tables {
    pub(crate) text: String,
    pub(crate) entries: Vec<Entry>,
    pub(crate) program: Vec<u32>,
}

impl Tables {
    fn text_range(&mut self, text: &str) -> (u32, u32) {
        let start = self.text.len();
        self.text.push_str(text);
        (word(start), word(self.text.len()))
    }

    pub(crate) fn missing(&mut self) {
        self.entries.push(Entry::Missing);
    }

    /// Write `message`, whose parameters are `parameters` in slot order.
    pub(crate) fn message(&mut self, message: &CompiledMessage, parameters: &[(String, Kind)]) {
        if let Some(text) = message.text() {
            let (start, end) = self.text_range(&text);
            self.entries.push(Entry::Text(start, end));
            return;
        }
        let start = self.program.len();
        let slot = |name: &str| {
            parameters
                .iter()
                .position(|(parameter, _)| parameter == name)
                .expect("BUG: a message reads a parameter its catalog declares")
        };
        let marked = message.variants.iter().any(|(_, pieces)| {
            pieces.iter().any(|piece| match piece {
                Piece::Text(text) => text.chars().any(is_right_to_left),
                _ => false,
            })
        });
        let header = u32::try_from(message.selectors.len()).expect("BUG: four selectors at most")
            | (u32::try_from(message.variants.len()).expect("BUG: 64 variants at most") << 4)
            | if marked { HEADER_MARKED } else { 0 };
        self.program.push(header);
        for selector in &message.selectors {
            self.program
                .push(word(slot(&selector.argument)) | ((selector.select as u32) << 4));
        }
        // The rows in the order the specification prefers a key at each
        // selector: an exact key, a category, `*`; ties keep their order.
        let mut order: Vec<usize> = (0..message.variants.len()).collect();
        order.sort_by_key(|index| {
            message.variants[*index]
                .0
                .iter()
                .map(|key| match key {
                    CompiledKey::Exact(_) => 0u8,
                    CompiledKey::Category(_) => 1,
                    CompiledKey::Star => 2,
                })
                .collect::<Vec<u8>>()
        });
        let mut patches = Vec::new();
        if !message.selectors.is_empty() {
            for index in &order {
                patches.push((self.program.len(), *index));
                self.program.push(0);
                for key in &message.variants[*index].0 {
                    let (kind, low, high) = match key {
                        CompiledKey::Star => (KEY_STAR, 0, 0),
                        CompiledKey::Category(category) => {
                            (KEY_CATEGORY, category_index(*category), 0)
                        }
                        CompiledKey::Exact(exact) => (
                            if exact.negative {
                                KEY_EXACT_NEGATIVE
                            } else {
                                KEY_EXACT
                            },
                            exact.magnitude as u32,
                            (exact.magnitude >> 32) as u32,
                        ),
                    };
                    self.program.extend([kind, low, high]);
                }
            }
        }
        let mut pattern_at = Vec::new();
        for (_, pieces) in &message.variants {
            pattern_at.push(self.program.len() - start);
            for piece in pieces {
                match piece {
                    Piece::Text(text) => {
                        let (text_start, text_end) = self.text_range(text);
                        self.program.extend([OP_TEXT | text_start, text_end]);
                    }
                    Piece::String(name) | Piece::Integer(name, _) => {
                        let at = slot(name);
                        let grouping = match piece {
                            Piece::Integer(_, grouping) => Some(*grouping),
                            // A bare variable of an integer argument
                            // formats as `:integer` does by default.
                            _ if parameters[at].1 == Kind::Integer => Some(Grouping::Auto),
                            _ => None,
                        };
                        self.program.push(match grouping {
                            Some(grouping) => OP_INTEGER | word(at) | ((grouping as u32) << 4),
                            None => OP_STRING | word(at),
                        });
                    }
                }
            }
            self.program.push(OP_END);
        }
        for (place, index) in patches {
            self.program[place] = word(pattern_at[index]);
        }
        self.entries
            .push(Entry::Program(word(start), word(self.program.len())));
    }
}

fn word(value: usize) -> u32 {
    u32::try_from(value).expect("BUG: the bounds keep a pack's offsets within `u32`")
}

fn category_index(category: Category) -> u32 {
    category as u32
}

/// A code point of the ranges UAX #9 gives a right-to-left default class.
pub(crate) fn is_right_to_left(character: char) -> bool {
    matches!(
        u32::from(character),
        0x0590..=0x08FF
            | 0xFB1D..=0xFDFF
            | 0xFE70..=0xFEFF
            | 0x1_0800..=0x1_0FFF
            | 0x1_E800..=0x1_EFFF
    )
}
