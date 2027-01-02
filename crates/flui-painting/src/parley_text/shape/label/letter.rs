//! The letters of a [`Label`](super::Label): what each draws, and how far it moves the pen.

use super::EdgeSpaces;
use crate::parley_text::breaks::Breaks;
use crate::parley_text::line_ends::{LineEnds, Step, hangs};

/// A cluster of a label's text, and its glyph.
///
/// The letters of a ligature share one glyph. The first of them has it, and the whole of its advance;
/// each of the others has its share of that, as Parley shares it out: an even one.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text::shape) struct Letter {
    advance: f32,
    glyph: u16,
    /// How long it is in the text, in bytes.
    len: u8,
    drawn: LetterCoverage,
}

/// How many letters a letter's glyph draws, and whether a line edge before the letter may change it or
/// the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LetterCoverage(u8);

impl LetterCoverage {
    /// With the letter before it, which has the glyph.
    const BEFORE: Self = Self(0);
    const JOINED: u8 = 0x80;

    /// By a glyph of its own, which draws `letters` from it on.
    fn from_it_on(letters: u8) -> Option<Self> {
        (1..Self::JOINED)
            .contains(&letters)
            .then_some(Self(letters))
    }

    const fn joined(self, joined: bool) -> Self {
        Self(if joined {
            self.0 | Self::JOINED
        } else {
            self.letters()
        })
    }

    const fn letters(self) -> u8 {
        self.0 & !Self::JOINED
    }

    const fn is_joined(self) -> bool {
        self.0 & Self::JOINED != 0
    }
}

impl Letter {
    /// A letter `len` bytes long that `glyph` draws alone; `None` where the pen goes back after it, or
    /// where the display list cannot name the glyph.
    pub(in crate::parley_text::shape) fn alone(
        advance: f32,
        glyph: u32,
        len: usize,
    ) -> Option<Self> {
        Self::first_of(1, advance, glyph, len)
    }

    /// The first of `letters` letters that `glyph` draws together and moves the pen past by `advance`.
    pub(in crate::parley_text::shape) fn first_of(
        letters: usize,
        advance: f32,
        glyph: u32,
        len: usize,
    ) -> Option<Self> {
        (advance >= 0.0).then_some(())?;
        Some(Self {
            advance,
            glyph: u16::try_from(glyph).ok()?,
            len: u8::try_from(len).ok()?,
            drawn: LetterCoverage::from_it_on(u8::try_from(letters).ok()?)?,
        })
    }

    /// One after the first of a ligature, which has `share` of its advance.
    pub(in crate::parley_text::shape) fn in_a_ligature(share: f32, len: usize) -> Option<Self> {
        Some(Self {
            advance: share,
            glyph: 0,
            len: u8::try_from(len).ok()?,
            drawn: LetterCoverage::BEFORE,
        })
    }

    /// This letter, where a line edge before it may change a letter beside that if `joined`.
    pub(in crate::parley_text::shape) fn joined(self, joined: bool) -> Self {
        Self {
            drawn: self.drawn.joined(joined),
            ..self
        }
    }

    /// This letter, `advance` wide.
    pub(super) fn as_wide_as(self, advance: f32) -> Self {
        Self { advance, ..self }
    }

    /// How wide it is.
    pub(in crate::parley_text::shape) fn advance(self) -> f32 {
        match self.drawn.letters() {
            0 | 1 => self.advance,
            letters => self.advance / f32::from(letters),
        }
    }

    /// By how much it moves the pen of its line, which adds a ligature up as one.
    pub(in crate::parley_text::shape) fn step(self) -> f32 {
        if self.has_glyph() { self.advance } else { 0.0 }
    }

    pub(in crate::parley_text::shape) fn has_glyph(self) -> bool {
        self.drawn.letters() > 0
    }

    pub(super) fn glyph(self) -> u32 {
        u32::from(self.glyph)
    }

    pub(in crate::parley_text::shape) fn len(self) -> usize {
        usize::from(self.len)
    }

    /// Whether its glyph draws what that of `other` does, however far each moves the pen.
    pub(in crate::parley_text::shape) fn draws_as(self, other: Self) -> bool {
        other.is(self.as_wide_as(other.advance))
    }

    /// Whether a line edge before it may change it or the one before.
    pub(in crate::parley_text::shape) fn is_joined(self) -> bool {
        self.drawn.is_joined()
    }

    /// Whether `other` is the same letter, drawn as it is. What a line edge does is not asked: Parley does
    /// not say it of a letter it set.
    pub(in crate::parley_text::shape) fn is(self, other: Self) -> bool {
        self.advance.to_bits() == other.advance.to_bits()
            && self.glyph == other.glyph
            && self.len == other.len
            && self.drawn.letters() == other.drawn.letters()
    }
}

/// The width of the widest stretch of `text`, set as `letters`, that no line ends inside, added up as
/// Parley does it (`ContentWidths`): the white space a stretch ends with is left out.
pub(super) fn narrowest(letters: &[Letter], text: &str, breaks: &Breaks) -> f32 {
    let mut places = breaks.places(text).peekable();
    let (mut widest, mut stretch, mut white_space) = (0.0_f32, 0.0_f32, 0.0_f32);
    let mut start = 0;
    for letter in letters {
        let range = start..start + letter.len();
        while places.next_if(|&place| place < range.start).is_some() {}
        if range.start > 0 && places.peek() == Some(&range.start) {
            widest = widest.max(stretch - white_space);
            stretch = 0.0;
        }
        stretch += letter.step();
        start = range.end;
        if text[range].chars().all(hangs) {
            white_space += letter.step();
        } else {
            white_space = 0.0;
        }
    }
    // No label ends with white space.
    widest.max(stretch)
}

/// Where the lines of `text`, set as `letters` with `spaces` at its edges, may end.
pub(super) fn line_ends(
    letters: &[Letter],
    spaces: Option<&EdgeSpaces>,
    text: &str,
    breaks: &Breaks,
) -> Option<LineEnds> {
    let steps = letters.iter().map(|letter| Step {
        advance: letter.step(),
        bytes: letter.len(),
        joined: letter.is_joined(),
        goes_on: !letter.has_glyph(),
    });
    LineEnds::of_steps(
        steps,
        text,
        breaks,
        spaces.map_or(0.0, EdgeSpaces::furthest),
    )
}
