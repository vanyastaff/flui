//! A text on one line as its glyphs, which is all of it that most text a page shows ever needs
//! (ADR-0533).

use parley::layout::PositionedLayoutItem;
use parley::{FontData, FontMetrics, Glyph, GlyphRun, Layout};

use super::{ParagraphSpec, Unpainted};
use crate::parley_text::breaks::Breaks;
use crate::parley_text::line_ends::hangs;
use crate::text_boundaries::is_line_break;
use crate::typography::TextAlign;

/// The longest text held as a label, in bytes. Its lines take more than twice what a label does, and
/// past [`MAX_PARAGRAPH_BYTES`](crate::parley_text::shape_cache) none would be kept: each painter that
/// breaks the label would shape it. A box a few letters wide has such lines of a shorter text too.
pub(super) const MOST_TEXT: usize = 256;

/// The one line of a text, as Parley set it at the left of its box: one run of a face in one style,
/// left to right, a glyph for each cluster.
///
/// It answers for every box the line fits. In one that ends the line elsewhere the text is shaped
/// again into a [`Layout`], which breaks lines.
#[derive(Clone, Debug)]
pub(in crate::parley_text) struct Label {
    pub(super) font: FontData,
    pub(super) synthesis: parley::fontique::Synthesis,
    /// The weight asked for, which the face may lack.
    pub(super) weight: f32,
    pub(super) size: f32,
    pub(super) metrics: FontMetrics,
    pub(super) coords: Box<[i16]>,
    letters: Box<[Letter]>,
    /// How long the text is, in bytes.
    pub(super) len: u32,
    pub(super) line: LabelLine,
    /// What [`ParagraphLayout::first_glyph_drop`](super::ParagraphLayout::first_glyph_drop) says.
    pub(super) drop: f32,
}

/// Where the line stands, down from the top of the paragraph, and how wide it is.
#[derive(Clone, Copy, Debug)]
pub(super) struct LabelLine {
    pub(super) top: f32,
    /// The line's, and the run's own, which a style's line height may set elsewhere.
    pub(super) baseline: f32,
    pub(super) run_baseline: f32,
    pub(super) bottom: f32,
    pub(super) height: f32,
    pub(super) advance: f32,
}

/// A cluster and its glyph.
#[derive(Clone, Copy, Debug)]
pub(super) struct Letter {
    advance: f32,
    glyph: u16,
    /// How long it is in the text, in bytes.
    len: u8,
}

impl Letter {
    /// The letter `character` drawn as `glyph`; `None` where the pen goes back after it, or where the
    /// display list cannot name the glyph.
    pub(super) fn new(advance: f32, glyph: u32, character: char) -> Option<Self> {
        let glyph = u16::try_from(glyph).ok().filter(|_| advance >= 0.0)?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a character is at most 4 bytes long"
        )]
        let len = character.len_utf8() as u8;
        Some(Self {
            advance,
            glyph,
            len,
        })
    }

    fn is(self, other: Self) -> bool {
        self.advance.to_bits() == other.advance.to_bits()
            && self.glyph == other.glyph
            && self.len == other.len
    }
}

/// A letter where it stands in the text.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text) struct PlacedLetter<'l> {
    pub(super) label: &'l Label,
    pub(super) start: usize,
    letter: Letter,
}

impl PlacedLetter<'_> {
    pub(super) fn text_range(&self) -> std::ops::Range<usize> {
        self.start..self.start + usize::from(self.letter.len)
    }

    pub(super) fn advance(&self) -> f32 {
        self.letter.advance
    }
}

impl Label {
    /// `layout`, the one `paragraph` was shaped into and broken by, as a label; `None` where the
    /// paragraph needs what a label does not hold.
    ///
    /// White space at the end of a line hangs by what its box leaves of it, a line of letters set
    /// closer than they are wide reaches past its end, and an ellipsis or a justified line reads the
    /// clusters of the layout: those texts keep it.
    pub(super) fn of(
        paragraph: &ParagraphSpec<'_>,
        layout: &Layout<Unpainted>,
        text: &str,
    ) -> Option<Self> {
        if paragraph.overflow.is_ellipsis()
            || text.len() > MOST_TEXT
            || paragraph.text_align == TextAlign::Justify
            || paragraph.spans.len() != 1
            || layout.is_rtl()
            || layout.len() != 1
            || text.ends_with(|end| hangs(end) || is_line_break(end))
        {
            return None;
        }
        let line = layout.get(0)?;
        let mut items = line.items();
        let (Some(PositionedLayoutItem::GlyphRun(glyph_run)), None) = (items.next(), items.next())
        else {
            return None;
        };
        let run = glyph_run.run();
        if run.is_rtl() || run.text_range() != (0..text.len()) {
            return None;
        }
        let metrics = line.metrics();
        let at_the_left =
            metrics.inline_min_coord + metrics.indent == 0.0 && metrics.hanging_advance == 0.0;
        if !at_the_left {
            return None;
        }
        let letters = letters(&glyph_run)?;
        let root = layout.root_span_metrics()?;
        let face = run.font_metrics();
        Some(Self {
            font: run.font().clone(),
            synthesis: run.synthesis(),
            weight: run.font_attrs().weight.value(),
            size: run.font_size(),
            metrics: *face,
            coords: run
                .normalized_coords()
                .iter()
                .map(|coord| coord.to_bits())
                .collect::<Box<[i16]>>(),
            letters,
            len: u32::try_from(text.len()).ok()?,
            line: LabelLine {
                top: metrics.block_min_coord,
                baseline: metrics.baseline,
                run_baseline: glyph_run.baseline(),
                bottom: metrics.block_max_coord,
                height: metrics.line_height,
                advance: metrics.advance,
            },
            drop: ((face.ascent - face.descent) - (root.ascent - root.descent)) / 2.0,
        })
    }

    /// A label in the style of this one, `len` bytes long, of `letters`.
    pub(super) fn with_letters(&self, letters: Box<[Letter]>, len: usize) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a label's text is at most `MOST_TEXT` long"
        )]
        let len = len as u32;
        let mut label = Self {
            font: self.font.clone(),
            synthesis: self.synthesis,
            weight: self.weight,
            size: self.size,
            metrics: self.metrics,
            coords: self.coords.clone(),
            letters,
            len,
            line: self.line,
            drop: self.drop,
        };
        label.line.advance = label.advances();
        label
    }

    /// Whether it is of `letters`, and as wide as they are one after another.
    pub(super) fn has_the_letters(&self, letters: &[Letter]) -> bool {
        let advance: f32 = letters.iter().map(|letter| letter.advance).sum();
        self.letters.len() == letters.len()
            && self
                .letters
                .iter()
                .zip(letters)
                .all(|(one, other)| one.is(*other))
            && self.line.advance.to_bits() == advance.to_bits()
    }

    /// The width of the widest stretch of `text`, its own, that no line ends inside, added up as Parley
    /// does it (`ContentWidths`): the white space a stretch ends with is left out.
    pub(in crate::parley_text) fn narrowest(&self, text: &str, breaks: &Breaks) -> f32 {
        let mut places = breaks.places(text).peekable();
        let (mut widest, mut stretch, mut white_space) = (0.0_f32, 0.0_f32, 0.0_f32);
        for letter in self.letters() {
            let range = letter.text_range();
            while places.next_if(|&place| place < range.start).is_some() {}
            if range.start > 0 && places.peek() == Some(&range.start) {
                widest = widest.max(stretch - white_space);
                stretch = 0.0;
            }
            stretch += letter.advance();
            if text[range].chars().all(hangs) {
                white_space += letter.advance();
            } else {
                white_space = 0.0;
            }
        }
        widest.max(stretch - white_space)
    }

    /// Its letters, from the left.
    pub(super) fn letters(&self) -> impl Iterator<Item = PlacedLetter<'_>> + Clone {
        let mut start = 0;
        self.letters.iter().map(move |&letter| {
            let placed = PlacedLetter {
                label: self,
                start,
                letter,
            };
            start += usize::from(letter.len);
            placed
        })
    }

    pub(in crate::parley_text) fn count(&self) -> usize {
        self.letters.len()
    }

    /// How far its letters move the pen, added up as a line of a layout is by
    /// [`visible_line_width`](super::ParagraphLayout::visible_line_width).
    pub(in crate::parley_text) fn advances(&self) -> f32 {
        self.letters.iter().map(|letter| letter.advance).sum()
    }

    /// Its glyphs, the pen of the first at `start`: added up as Parley adds up a run's.
    pub(super) fn glyphs(&self, start: f32) -> impl Iterator<Item = Glyph> + Clone {
        let mut pen = start;
        self.letters.iter().map(move |letter| {
            let glyph = Glyph {
                id: u32::from(letter.glyph),
                x: pen,
                y: self.line.run_baseline,
                advance: letter.advance,
            };
            pen += letter.advance;
            glyph
        })
    }

    /// What it holds beside itself, in bytes.
    pub(in crate::parley_text) fn heap_bytes(&self) -> usize {
        size_of_val(&*self.letters) + size_of_val(&*self.coords)
    }
}

/// The clusters of `glyph_run`, all of its run's; `None` where one is not a single glyph at its pen
/// that the display list can name, moves the pen back, or does not start where the one before it
/// ends: a label finds a letter's text by the lengths of those before it.
fn letters(glyph_run: &GlyphRun<'_, Unpainted>) -> Option<Box<[Letter]>> {
    let run = glyph_run.run();
    let mut glyphs = glyph_run.glyphs();
    let mut letters = Vec::with_capacity(run.len());
    let mut at = run.text_range().start;
    for cluster in run.visual_clusters() {
        let glyph = glyphs.next()?;
        let alone = cluster.glyphs().count() == 1;
        let at_its_pen = glyph.x == 0.0 && glyph.y == 0.0;
        let advance = cluster.advance();
        let text = cluster.text_range();
        let is_letter = alone
            && text.start == at
            && at_its_pen
            && advance >= 0.0
            && glyph.advance.to_bits() == advance.to_bits()
            && !cluster.is_hard_line_break();
        if !is_letter {
            return None;
        }
        letters.push(Letter {
            advance,
            glyph: u16::try_from(glyph.id).ok()?,
            len: u8::try_from(text.len()).ok()?,
        });
        at = text.end;
    }
    let is_whole = at == run.text_range().end && glyphs.next().is_none();
    (is_whole && !letters.is_empty()).then(|| letters.into_boxed_slice())
}

#[cfg(test)]
pub(super) mod tests;
