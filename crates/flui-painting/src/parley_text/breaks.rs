//! Where the lines of a text may end beside the places UAX #14 tells: inside a word, with a hyphen,
//! and not inside a word of Korean (ADR-0631).
//!
//! The text stays as it is. What a paragraph asks for is a list of the places that differ, found once
//! where the text is shaped; Parley is told of each as it analyses the text, and whatever looks for the
//! ends of lines beside it reads the same list.

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parley_data::Properties;

use super::shape::{ParagraphSpec, SOFT_HYPHEN};
use crate::text_boundaries::{line_segmenter, line_segmenter_keeping_words};
use crate::typography::{Hyphens, WordBreak};

mod hyphenation;

/// What of the ends of lines a paragraph asks for beside the box and its hard breaks.
///
/// `None` for a text whose lines end as UAX #14 says, with a hyphen at each soft one. One word wide,
/// since every label holds it.
#[derive(Clone, Debug, Default)]
pub(super) struct Breaks(Option<Arc<Tailoring>>);

#[derive(Debug)]
struct Tailoring {
    /// Whether a line that ends at a soft hyphen of the text shows none.
    hides_soft_hyphens: bool,
    /// In the order of the text.
    places: Box<[TailoredBreak]>,
}

/// A place in the text where a line may end though UAX #14 forbids it, or may not though it allows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TailoredBreak {
    byte: u32,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A line may end there, with a hyphen.
    Hyphen,
    /// A line may end there, and shows nothing.
    #[cfg_attr(
        not(feature = "english-hyphenation"),
        expect(dead_code, reason = "the patterns alone tell of one")
    )]
    Unmarked,
    /// No line ends there.
    Kept,
}

impl TailoredBreak {
    fn new(byte: usize, kind: Kind) -> Option<Self> {
        let byte = u32::try_from(byte).ok()?;
        Some(Self { byte, kind })
    }
}

impl Breaks {
    /// What `paragraph` asks for in `text`, the text of its spans.
    pub(super) fn of(paragraph: &ParagraphSpec<'_>, text: &str) -> Self {
        let mut tailored_breaks = Vec::new();
        if paragraph.hyphens == Hyphens::Auto {
            hyphenation::places(paragraph, text, |byte, kind| {
                tailored_breaks.extend(TailoredBreak::new(byte, kind));
            });
        }
        if !tailored_breaks.is_empty() {
            // Where a line may end without them it goes on to, and shows nothing (`ＳＫcompany`): each
            // place is told once.
            let mut told = line_segmenter().segment_str(text).peekable();
            tailored_breaks.retain(|place| {
                let byte = place.byte as usize;
                while told.next_if(|&told| told < byte).is_some() {}
                told.peek() != Some(&byte)
            });
        }
        let of_hyphens = tailored_breaks.len();
        kept_places(paragraph.word_break, text, |byte| {
            tailored_breaks.extend(TailoredBreak::new(byte, Kind::Kept));
        });
        if (1..tailored_breaks.len()).contains(&of_hyphens) {
            // Two runs in order, which the sort merges.
            tailored_breaks.sort_by_key(|place| place.byte);
        }
        let hides_soft_hyphens = paragraph.hyphens == Hyphens::Hidden && text.contains(SOFT_HYPHEN);
        let is_tailored = hides_soft_hyphens || !tailored_breaks.is_empty();
        Self(is_tailored.then(|| {
            Arc::new(Tailoring {
                hides_soft_hyphens,
                places: tailored_breaks.into(),
            })
        }))
    }

    fn tailored_breaks(&self) -> &[TailoredBreak] {
        self.0.as_ref().map_or(&[], |tailoring| &tailoring.places)
    }

    /// Whether a line that ends at a soft hyphen (U+00AD) shows one.
    pub(super) fn shows_soft_hyphens(&self) -> bool {
        !(self.0.as_ref()).is_some_and(|tailoring| tailoring.hides_soft_hyphens)
    }

    /// At how many places inside a word a line may end that its text says nothing of.
    pub(super) fn parted_words(&self) -> usize {
        let tailored_breaks = self.tailored_breaks().iter();
        tailored_breaks
            .filter(|place| place.kind != Kind::Kept)
            .count()
    }

    /// Whether a line may end inside a word with a hyphen its text does not hold.
    pub(super) fn may_part_a_word(&self) -> bool {
        self.tailored_breaks()
            .iter()
            .any(|place| place.kind == Kind::Hyphen)
    }

    /// Whether a line that ends at `byte` ends inside a word, with a hyphen its text does not hold.
    pub(super) fn parts_a_word_at(&self, byte: usize) -> bool {
        let tailored_breaks = self.tailored_breaks();
        let found = tailored_breaks.binary_search_by_key(&byte, |place| place.byte as usize);
        found.is_ok_and(|index| tailored_breaks[index].kind == Kind::Hyphen)
    }

    /// The bytes of `text`, the text it was made of, a line may end at: 0 first, and its length last.
    pub(super) fn places<'t>(&'t self, text: &'t str) -> impl Iterator<Item = usize> + 't {
        let mut told = line_segmenter().segment_str(text).peekable();
        let mut tailored_breaks = self.tailored_breaks().iter().peekable();
        std::iter::from_fn(move || {
            loop {
                let next = told.peek().copied();
                let ours = tailored_breaks
                    .next_if(|place| next.is_none_or(|next| place.byte as usize <= next));
                let Some(place) = ours else {
                    return told.next();
                };
                let byte = place.byte as usize;
                told.next_if_eq(&byte);
                if place.kind != Kind::Kept {
                    return Some(byte);
                }
            }
        })
    }

    /// What Parley is told where it analyses `handed`, the text as it is handed over: as long as the
    /// one this was made of, character for character. `None` where nothing is.
    pub(super) fn told_of(&self, handed: &str) -> Option<BreakHints> {
        let mut tailored_breaks = self.tailored_breaks().iter().peekable();
        tailored_breaks.peek()?;
        let mut places = Vec::with_capacity(tailored_breaks.len());
        let (mut pairs, mut after_hard_break) = (0, true);
        for (byte, c) in handed.char_indices() {
            let is_hard_break = Properties::get(c).is_mandatory_linebreak();
            let asked = !(is_hard_break || after_hard_break);
            after_hard_break = is_hard_break;
            while let Some(place) = tailored_breaks.next_if(|place| place.byte as usize <= byte) {
                if asked && place.byte as usize == byte {
                    places.push((pairs, place.kind != Kind::Kept));
                }
            }
            if tailored_breaks.peek().is_none() {
                break;
            }
            pairs += u32::from(asked);
        }
        Some(BreakHints {
            places,
            pair: AtomicU32::new(0),
            next: AtomicU32::new(0),
        })
    }

    /// How many bytes it takes on the heap.
    pub(super) fn heap_bytes(&self) -> usize {
        (self.0.as_ref()).map_or(0, |tailoring| {
            size_of::<Tailoring>() + size_of_val(&*tailoring.places)
        })
    }
}

/// The places Parley is told of, each by how many pairs of characters it asks about before.
///
/// Parley's `LineBreakOverrideFn` is told the characters on both sides of a place and not where it is.
/// It asks about each pair of the text once and in order, but for the pairs a hard break is one of, so
/// the pairs are counted. After the text it asks again about those beside an inline box, past every
/// place here.
pub(super) struct BreakHints {
    places: Vec<(u32, bool)>,
    /// How many pairs it has asked about. An atomic, since Parley's function is `Sync`; one thread asks.
    pair: AtomicU32,
    /// The first of the places it has not come to.
    next: AtomicU32,
}

impl BreakHints {
    /// Whether a line may end between the pair Parley asks about now; `None` where UAX #14 says.
    pub(super) fn answer(&self) -> Option<bool> {
        let pair = self.pair.fetch_add(1, Ordering::Relaxed);
        let next = self.next.load(Ordering::Relaxed);
        let &(at, may_end) = self.places.get(next as usize)?;
        (at == pair).then(|| {
            self.next.store(next + 1, Ordering::Relaxed);
            may_end
        })
    }
}

/// Tells `found` the places UAX #14 lets a line of `text` end at and `word_break` does not, in order.
///
/// Where Korean is broken at its spaces, UAX #14 (LB27) has its syllables taken for the letters of an
/// alphabet, so that a bracket or a particle stays on the line of its word (`한국(韓國)은`), which the
/// segmenter's `keep-all` parts. That lets a line end between a syllable and an ideograph, which `keep-all`
/// does not, and beside the brackets of East Asian width (`《기생충》은`), which neither keeps.
fn kept_places(word_break: WordBreak, text: &str, mut found: impl FnMut(usize)) {
    // A line ends inside a word only beside a character past them.
    const FIRST_HANGUL: char = '\u{1100}';
    if word_break == WordBreak::Normal || !text.contains(|c| c >= FIRST_HANGUL) {
        return;
    }
    let has_hangul = text.contains(is_hangul);
    if word_break == WordBreak::KeepHangul && !has_hangul {
        return;
    }
    let of_letters = if has_hangul {
        Cow::Owned(with_letters_for_hangul(text))
    } else {
        Cow::Borrowed(text)
    };
    let mut of_letters = line_segmenter().segment_str(&of_letters).peekable();
    let mut of_words = line_segmenter_keeping_words().segment_str(text).peekable();
    for place in line_segmenter().segment_str(text) {
        while of_letters.next_if(|&other| other < place).is_some() {}
        while of_words.next_if(|&other| other < place).is_some() {}
        let before = text[..place].chars().next_back();
        let after = text[place..].chars().next();
        let is_in_a_word = of_letters.peek() != Some(&place)
            || of_words.peek() != Some(&place)
                && (word_break == WordBreak::KeepAll
                    || before.into_iter().chain(after).any(is_hangul))
            || before.zip(after).is_some_and(|(before, after)| {
                is_hangul(before) && closes_or_opens(after)
                    || closes_or_opens(before) && is_hangul(after)
            });
        if is_in_a_word {
            found(place);
        }
    }
}

/// Whether `c` is a bracket or a quotation mark, which belongs to the word beside it. What ends a sentence is
/// not: the next one often follows without a space (`좋아요!감사합니다`).
fn closes_or_opens(c: char) -> bool {
    use icu_properties::props::GeneralCategory as Category;
    let category = Properties::get(c).general_category();
    matches!(
        category,
        Category::OpenPunctuation
            | Category::ClosePunctuation
            | Category::InitialPunctuation
            | Category::FinalPunctuation
    )
}

fn is_hangul(c: char) -> bool {
    Properties::get(c).script() == icu_properties::props::Script::Hangul
}

/// `text` with a letter of an alphabet in place of each of Hangul, and every place where it was.
fn with_letters_for_hangul(text: &str) -> String {
    /// A letter of Cherokee: of the class AL, and as long as every letter of Hangul.
    const LETTER: char = '\u{13a0}';
    let in_place = |c: char| {
        let is_letter = c.is_alphabetic() && c.len_utf8() == LETTER.len_utf8() && is_hangul(c);
        if is_letter { LETTER } else { c }
    };
    text.chars().map(in_place).collect()
}
