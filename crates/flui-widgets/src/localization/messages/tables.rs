//! A pack's tables as `catalog!` and `pack!` write them, and the `const`
//! check that holds the writer in `flui-macros` and this reader to one
//! format (ADR-0550 §4).
//!
//! A pack is four `'static` slices: its text as one `str`, one 8-byte
//! [`Entry`] for each message of its catalog, and the programs as `u32`
//! words. An entry is a range of the text, the range of a program, or the
//! mark of a message the pack does not hold. A program is a header word,
//! a word for each selector, the selection rows, then the patterns:
//!
//! - header: the selector count (bits 0 to 3), the variant count (bits 4 to
//!   11) and [`HEADER_MARKED`];
//! - selector: the argument slot (bits 0 to 3) and the selection (bits 4 to
//!   5: plural, ordinal, exact);
//! - row: the pattern's offset in the program, then three words for each
//!   selector's key, its kind and a magnitude as two halves; the rows stand
//!   in the order the specification prefers them, and the last is all `*`;
//! - pattern: operations up to [`OP_END`]: a text range, a string argument,
//!   an integer argument with its grouping (bits 4 to 5).
//!
//! The walk has no jump backwards, so formatting is linear in the words.

use flui_platform::{LanguageList, Locale};

/// The format the macro writes and this module reads.
pub const FORMAT: u32 = 1;

pub(crate) const ENTRY_KIND: u32 = 3 << 30;
pub(crate) const ENTRY_TEXT: u32 = 0;
pub(crate) const ENTRY_PROGRAM: u32 = 1 << 30;
pub(crate) const ENTRY_MISSING: u32 = 2 << 30;
pub(crate) const ENTRY_OFFSET: u32 = !ENTRY_KIND;

/// A message whose text holds a right-to-left code point: the walk isolates
/// every value of it in a left-to-right pack (ADR-0550 §6).
pub(crate) const HEADER_MARKED: u32 = 1 << 12;

pub(crate) const KEY_STAR: u32 = 0;
pub(crate) const KEY_CATEGORY: u32 = 1;
pub(crate) const KEY_EXACT: u32 = 2;
pub(crate) const KEY_EXACT_NEGATIVE: u32 = 3;

pub(crate) const SELECT_ORDINAL: u32 = 1;
pub(crate) const SELECT_EXACT: u32 = 2;

pub(crate) const OP_MASK: u32 = 0xF << 28;
pub(crate) const OP_END: u32 = 0;
pub(crate) const OP_TEXT: u32 = 1 << 28;
pub(crate) const OP_STRING: u32 = 2 << 28;
pub(crate) const OP_INTEGER: u32 = 3 << 28;

/// The words of a key: its kind and a magnitude in two halves.
pub(crate) const KEY_WORDS: usize = 3;

/// What an argument of a message is given as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ArgKind {
    /// An [`Integer`](super::Integer).
    Integer,
    /// A `&str`.
    String,
}

/// One message's place in a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The kind (bits 30 to 31) and the start of the range.
    pub head: u32,
    /// The end of the range.
    pub tail: u32,
}

/// The tables of one locale of a catalog, as the macros write them.
#[derive(Clone, Copy, Debug)]
pub struct PackTables {
    /// The format the macro wrote: [`FORMAT`].
    pub format: u32,
    /// The locale, in the spelling of ADR-0550 §1.
    pub tag: &'static str,
    /// The file of the catalog this one inherits from.
    pub inherits: Option<&'static str>,
    /// The locale whose plural rules this pack selects with (ADR-0550 §3).
    pub plural_locale: &'static str,
    /// The text of every message.
    pub text: &'static str,
    /// One entry for each message of the catalog.
    pub entries: &'static [Entry],
    /// The programs.
    pub program: &'static [u32],
    /// The messages the file lists under `pending`.
    pub pending: u32,
    /// The length of the file the macro read.
    pub file_bytes: usize,
}

/// A stop of the build, with the invariant `checked` found broken; only the
/// macro can break one.
macro_rules! refuse {
    ($message:literal) => {
        panic!(concat!("BUG: a message pack breaks its format: ", $message))
    };
}

const fn word(program: &[u32], at: usize) -> u32 {
    if at >= program.len() {
        refuse!("a program runs past the pack's program words");
    }
    program[at]
}

/// Whether `at` is a character boundary of `text`.
const fn is_boundary(text: &[u8], at: usize) -> bool {
    at == text.len() || (at < text.len() && (text[at] as i8) >= -0x40)
}

const fn check_range(text: &[u8], start: u32, end: u32) {
    let (start, end) = (start as usize, end as usize);
    if start > end || end > text.len() {
        refuse!("a text range is outside the pack's text");
    }
    if !is_boundary(text, start) || !is_boundary(text, end) {
        refuse!("a text range splits a character");
    }
}

/// Check one pattern, from `at` to its [`OP_END`]; the word after it.
const fn check_pattern(tables: &PackTables, mut at: usize, end: usize, kinds: &[ArgKind]) -> usize {
    let text = tables.text.as_bytes();
    loop {
        if at >= end {
            refuse!("a pattern runs past its program");
        }
        let op = word(tables.program, at);
        match op & OP_MASK {
            OP_END => return at + 1,
            OP_TEXT => {
                check_range(text, op & !OP_MASK, word(tables.program, at + 1));
                at += 2;
            }
            OP_STRING | OP_INTEGER => {
                let slot = (op & 0xF) as usize;
                if slot >= kinds.len() {
                    refuse!("an argument slot is past its message's arity");
                }
                let integer = op & OP_MASK == OP_INTEGER;
                let fits = match kinds[slot] {
                    ArgKind::Integer => integer,
                    ArgKind::String => !integer,
                };
                if !fits {
                    refuse!("an argument is written as another kind than its catalog gives it");
                }
                if op & !OP_MASK & !0x3F != 0 {
                    refuse!("an argument operation sets unknown bits");
                }
                at += 1;
            }
            _ => refuse!("a pattern holds an unknown operation"),
        }
    }
}

const fn check_program(tables: &PackTables, start: usize, end: usize, kinds: &[ArgKind]) {
    if start >= end || end > tables.program.len() {
        refuse!("a program range is outside the pack's program words");
    }
    let header = word(tables.program, start);
    let selectors = (header & 0xF) as usize;
    let variants = ((header >> 4) & 0xFF) as usize;
    if header & !(0xFFF | HEADER_MARKED) != 0 || selectors > 4 {
        refuse!("a program header sets unknown bits");
    }
    let mut at = start + 1;
    let mut index = 0;
    while index < selectors {
        let selector = word(tables.program, at);
        let slot = (selector & 0xF) as usize;
        let select = selector >> 4;
        if slot >= kinds.len() || !matches!(kinds[slot], ArgKind::Integer) {
            refuse!("a selector is no integer argument of its message");
        }
        if select > SELECT_EXACT {
            refuse!("a selector selects in an unknown way");
        }
        at += 1;
        index += 1;
    }
    if selectors == 0 {
        if check_pattern(tables, at, end, kinds) != end {
            refuse!("a program holds words past its pattern");
        }
        return;
    }
    if variants == 0 {
        refuse!("a selection has no row");
    }
    let rows_end = at + variants * (1 + selectors * KEY_WORDS);
    if rows_end > end {
        refuse!("the selection rows run past their program");
    }
    let mut row = 0;
    let mut last_all_star = false;
    while row < variants {
        let offset = word(tables.program, at) as usize;
        if offset < rows_end - start || start + offset >= end {
            refuse!("a row's pattern is outside its program");
        }
        check_pattern(tables, start + offset, end, kinds);
        let mut key = 0;
        last_all_star = true;
        while key < selectors {
            let kind = word(tables.program, at + 1 + key * KEY_WORDS);
            match kind {
                KEY_STAR => {}
                KEY_CATEGORY => {
                    last_all_star = false;
                    if word(tables.program, at + 2 + key * KEY_WORDS) > 5 {
                        refuse!("a key names an unknown category");
                    }
                }
                KEY_EXACT | KEY_EXACT_NEGATIVE => last_all_star = false,
                _ => refuse!("a key is of an unknown kind"),
            }
            key += 1;
        }
        at += 1 + selectors * KEY_WORDS;
        row += 1;
    }
    if !last_all_star {
        refuse!("a selection does not end in the row of `*` keys");
    }
}

impl PackTables {
    /// These tables, checked against the catalog's `shape` (each message's
    /// argument kinds), or a stop of the build: the format number is the
    /// reader's; the tag is in the spelling of ADR-0550 §1; the plural locale
    /// is a tag of that spelling of the tag's language; every entry and text
    /// run is a range of the text on character boundaries; every program
    /// holds known operations within the programs; every argument slot is
    /// below its message's arity and of the kind the shape gives it; every
    /// selection ends in the row of `*` keys.
    #[must_use]
    pub const fn checked(self, shape: &[&[ArgKind]]) -> Self {
        if self.format != FORMAT {
            refuse!("its format number is not this reader's");
        }
        if !Locale::is_preferred_tag(self.tag) {
            refuse!("its tag is not in the spelling of a pack's tag");
        }
        if !Locale::is_preferred_tag(self.plural_locale)
            || !Locale::same_language(self.plural_locale, self.tag)
        {
            refuse!("its plural locale is no tag of its language");
        }
        if self.entries.len() != shape.len() {
            refuse!("it has another number of entries than its catalog has messages");
        }
        let text = self.text.as_bytes();
        let mut index = 0;
        while index < self.entries.len() {
            let entry = self.entries[index];
            match entry.head & ENTRY_KIND {
                ENTRY_TEXT => {
                    if !shape[index].is_empty() {
                        refuse!("a message with arguments is written as text alone");
                    }
                    check_range(text, entry.head & ENTRY_OFFSET, entry.tail);
                }
                ENTRY_PROGRAM => check_program(
                    &self,
                    (entry.head & ENTRY_OFFSET) as usize,
                    entry.tail as usize,
                    shape[index],
                ),
                ENTRY_MISSING => {}
                _ => refuse!("an entry is of an unknown kind"),
            }
            index += 1;
        }
        self
    }
}

/// How many of `all` a build links: the source's always, every pack with no
/// declaration, and with one the packs whose language a declared tag names
/// (ADR-0550 §4). `declared` is `option_env!("FLUI_APP_LANGUAGES")`; a list
/// in another spelling is no declaration.
#[must_use]
pub const fn linked_len(all: &[&PackTables], source: &str, declared: Option<&str>) -> usize {
    let mut count = 0;
    let mut at = 0;
    while at < all.len() {
        if is_linked(all[at], source, declared) {
            count += 1;
        }
        at += 1;
    }
    count
}

const fn is_linked(pack: &PackTables, source: &str, declared: Option<&str>) -> bool {
    if eq(pack.tag, source) {
        return true;
    }
    let Some(list) = declared else {
        return true;
    };
    match LanguageList::parse(list) {
        Some(list) => list.names(pack.tag),
        None => true,
    }
}

const fn eq(left: &str, right: &str) -> bool {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    if left.len() != right.len() {
        return false;
    }
    let mut at = 0;
    while at < left.len() {
        if left[at] != right[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The packs [`linked_len`] counts, in their order.
#[must_use]
pub const fn linked<const N: usize>(
    all: &[&'static PackTables],
    source: &str,
    declared: Option<&str>,
) -> [&'static PackTables; N] {
    let mut out = [all[0]; N];
    let mut filled = 0;
    let mut at = 0;
    while at < all.len() {
        if is_linked(all[at], source, declared) {
            out[filled] = all[at];
            filled += 1;
        }
        at += 1;
    }
    assert!(
        filled == N,
        "BUG: `linked` fills the length `linked_len` counted"
    );
    out
}
