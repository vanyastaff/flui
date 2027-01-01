//! A text in one style as its glyphs, which is all of it that most text a page shows ever needs
//! (ADR-0533, ADR-0637).

use std::ops::Range;
use std::sync::Arc;

use parley::layout::PositionedLayoutItem;
use parley::{Cluster, FontData, FontMetrics, Glyph, GlyphRun, Layout};

use super::line_boxes::LineBox;
use super::{ParagraphSpec, Unpainted};
use crate::parley_text::breaks::Breaks;
use crate::parley_text::line_ends::{LineEnds, LineSpan, hangs};
use crate::text_boundaries::is_line_break;
use crate::typography::TextAlign;

mod edge_space;
mod letter;

use edge_space::RowRuns;
pub(super) use edge_space::{EdgeSpace, EdgeSpaces};
pub(super) use letter::Letter;

/// The longest text Parley sets that is held as a label, in bytes. Its lines take more than twice what a
/// label does, and past [`MAX_PARAGRAPH_BYTES`](crate::parley_text::shape_cache) none would be kept: each
/// painter that breaks the label would shape it. A box a few letters wide has such lines of a shorter
/// text too.
pub(super) const MOST_TEXT: usize = 256;

/// A text as Parley sets it on one line at the left of its box: one run of a face in one style, left to
/// right, a glyph for each cluster or for the letters of a ligature.
///
/// It answers for every box the line fits. Where the shaper said which letters a line edge changes it
/// answers for the boxes that end lines at others too ([`line_ends`](Self::line_ends)). In any other box
/// the text is shaped again into a [`Layout`].
#[derive(Clone, Debug)]
pub(in crate::parley_text) struct Label {
    pub(super) font: FontData,
    pub(super) synthesis: parley::fontique::Synthesis,
    /// The weight asked for, which the face may lack.
    pub(super) weight: f32,
    pub(super) size: f32,
    pub(super) metrics: FontMetrics,
    /// Where its face stands on its variation axes, in `F2Dot14` bits, which the labels of a style share.
    coords: Option<Arc<Box<[i16]>>>,
    letters: Box<[Letter]>,
    /// The spaces a line edge after them changes, in the order of the text.
    spaces: Option<Box<EdgeSpaces>>,
    /// How long the text is, in bytes.
    len: u32,
    /// Whether its letters say what a line edge beside them does.
    tells_edges: bool,
    pub(super) line: LabelLine,
    /// What [`ParagraphLayout::first_glyph_drop`](super::ParagraphLayout::first_glyph_drop) says.
    pub(super) drop: f32,
}

/// What each line of a label is like, and how wide the one is that holds it all.
#[derive(Clone, Copy, Debug)]
pub(super) struct LabelLine {
    /// How far the line's box reaches over its baseline,
    over: f32,
    /// and under it.
    under: f32,
    /// How far under the top of the line the baseline of its glyphs is, which a style's line height may set
    /// elsewhere than the line's.
    run_over: f32,
    height: f32,
    pub(super) advance: f32,
}

/// A letter where it stands in the text.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text) struct PlacedLetter<'l> {
    pub(super) label: &'l Label,
    start: usize,
    letter: Letter,
}

impl PlacedLetter<'_> {
    pub(super) fn text_range(&self) -> Range<usize> {
        self.start..self.start + self.letter.len()
    }

    pub(super) fn advance(&self) -> f32 {
        self.letter.advance()
    }

    pub(super) fn has_glyph(&self) -> bool {
        self.letter.has_glyph()
    }
}

/// A line of a label where it stands in the paragraph.
#[derive(Clone, Copy, Debug)]
pub(in crate::parley_text) struct LabelRow<'l> {
    pub(super) label: &'l Label,
    letters: &'l [Letter],
    runs: RowRuns,
    /// The bytes of the text it holds.
    from: usize,
    to: usize,
    /// How far its letters move the pen, and the last of that which is white space that hangs.
    advance: f32,
    pub(super) hang: f32,
    /// Where its first letter stands from the left,
    start: f32,
    /// and how far down its top is.
    pub(super) top: f32,
}

impl<'l> LabelRow<'l> {
    pub(super) fn text_range(&self) -> Range<usize> {
        self.from..self.to
    }

    /// It with its first letter `start` from the left of the paragraph.
    pub(super) fn starting_at(self, start: f32) -> Self {
        Self { start, ..self }
    }

    /// Whether the text goes on below it.
    pub(super) fn is_wrapped(&self) -> bool {
        self.to < self.label.len as usize
    }

    /// How wide it is without the white space that hangs.
    pub(super) fn width(&self) -> f32 {
        self.advance - self.hang
    }

    /// How much of a box `width` wide it leaves free, subtracted in the order Parley does, which rounds
    /// alike.
    pub(super) fn free_in(&self, width: f32) -> f32 {
        width - self.advance + self.hang
    }

    pub(super) fn start(&self) -> f32 {
        self.start
    }

    pub(super) fn baseline(&self) -> f32 {
        self.top + self.label.line.over
    }

    pub(super) fn bottom(&self) -> f32 {
        self.baseline() + self.label.line.under
    }

    pub(super) fn run_baseline(&self) -> f32 {
        self.top + self.label.line.run_over
    }

    pub(super) fn height(&self) -> f32 {
        self.label.line.height
    }

    /// Its letters, from the left.
    pub(super) fn letters(&self) -> impl Iterator<Item = PlacedLetter<'l>> + Clone + use<'l> {
        let (label, mut start) = (self.label, self.from);
        self.runs.letters(self.letters).map(move |letter| {
            let placed = PlacedLetter {
                label,
                start,
                letter,
            };
            start += letter.len();
            placed
        })
    }

    pub(super) fn glyph_count(&self) -> usize {
        let drawn = self.letters.iter().filter(|letter| letter.has_glyph());
        drawn.count()
    }

    /// Its glyphs, the pen of the first at its start: added up as Parley adds up those of its runs.
    pub(super) fn glyphs(&self) -> impl Iterator<Item = Glyph> + Clone + use<'l> {
        let (runs, start, baseline) = (self.runs, self.start, self.run_baseline());
        let (mut before, mut run, mut pen) = (0.0, 0.0, start);
        let letters = runs.letters(self.letters).enumerate();
        letters.filter_map(move |(index, letter)| {
            if runs.starts_at(index) {
                before += run;
                run = 0.0;
                pen = before + start;
            }
            let glyph = letter.has_glyph().then(|| Glyph {
                id: letter.glyph(),
                x: pen,
                y: baseline,
                advance: letter.step(),
            });
            pen += letter.step();
            run += letter.step();
            glyph
        })
    }

    /// Where the pen of its last glyph stands, as [`glyphs`](Self::glyphs) has it. None stands farther
    /// right, and none farther left than the first at [`start`](Self::start).
    pub(super) fn last_pen(&self) -> Option<f32> {
        let last = self.letters.iter().rposition(|letter| letter.has_glyph())?;
        let run = self.runs.start_of_run(last);
        // The runs before it are added up each on its own.
        let (mut before, mut from) = (0.0, 0);
        while from < run {
            let next = self.runs.next_start(from).min(run);
            before += steps_from(0.0, &self.letters[from..next]);
            from = next;
        }
        Some(steps_from(before + self.start, &self.letters[run..last]))
    }
}

/// Where a pen at `pen` is after `letters`.
fn steps_from(pen: f32, letters: &[Letter]) -> f32 {
    letters.iter().fold(pen, |pen, letter| pen + letter.step())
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
        if !at_the_left || metrics.block_min_coord != 0.0 {
            return None;
        }
        let letters = letters(&glyph_run)?;
        let root = layout.root_span_metrics()?;
        let face = run.font_metrics();
        let (over, below) = (metrics.baseline, metrics.block_max_coord);
        // Parley says where the line's box ends and not how far under its baseline that is, which
        // rounds.
        let under = LineBox::of_one_span(paragraph, layout)
            .filter(|line| line.over == over && line.over + line.under == below)
            .map_or(below - over, |line| line.under);
        if over + under != below {
            return None;
        }
        Some(Self {
            font: run.font().clone(),
            synthesis: run.synthesis(),
            weight: run.font_attrs().weight.value(),
            size: run.font_size(),
            metrics: *face,
            coords: {
                let coords = run.normalized_coords().iter();
                let coords: Box<[i16]> = coords.map(|coord| coord.to_bits()).collect();
                (!coords.is_empty()).then(|| Arc::new(coords))
            },
            letters,
            len: u32::try_from(text.len()).ok()?,
            spaces: None,
            tells_edges: false,
            line: LabelLine {
                over,
                under,
                run_over: glyph_run.baseline(),
                height: metrics.line_height,
                advance: metrics.advance,
            },
            drop: ((face.ascent - face.descent) - (root.ascent - root.descent)) / 2.0,
        })
    }

    /// A label in the style of this one, `len` bytes long, of `letters` and the `spaces` among them that a
    /// line edge after them changes. The letters say what one beside them does.
    pub(super) fn with_letters(
        &self,
        letters: Box<[Letter]>,
        spaces: Option<Box<EdgeSpaces>>,
        len: usize,
    ) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a text set in a known style is a few kilobytes at most"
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
            spaces,
            tells_edges: true,
            line: self.line,
            drop: self.drop,
        };
        label.line.advance = label.advances();
        label
    }

    /// Whether it is of `letters`, and as wide as they are one after another.
    pub(super) fn has_the_letters(&self, letters: &[Letter]) -> bool {
        let advance: f32 = letters.iter().map(|letter| letter.step()).sum();
        self.letters.len() == letters.len()
            && self
                .letters
                .iter()
                .zip(letters)
                .all(|(one, other)| one.is(*other))
            && self.line.advance.to_bits() == advance.to_bits()
    }

    /// The width of the widest stretch of `text`, its own, that no line ends inside.
    pub(in crate::parley_text) fn narrowest(&self, text: &str, breaks: &Breaks) -> f32 {
        letter::narrowest(&self.letters, text, breaks)
    }

    /// Where the lines of `text`, its own, may end; `None` where its letters do not say what a line edge
    /// changes.
    pub(super) fn line_ends(&self, text: &str, breaks: &Breaks) -> Option<LineEnds> {
        self.tells_edges
            .then(|| letter::line_ends(&self.letters, self.spaces.as_deref(), text, breaks))
            .flatten()
    }

    /// Whether [`line_ends`](Self::line_ends) may find any.
    pub(in crate::parley_text) fn breaks_itself(&self) -> bool {
        self.tells_edges
    }

    /// All of it on one line at the top, whose first letter stands at the left.
    pub(in crate::parley_text) fn unbroken(&self) -> LabelRow<'_> {
        LabelRow {
            label: self,
            letters: &self.letters,
            runs: RowRuns::ONE,
            from: 0,
            to: self.len as usize,
            advance: self.line.advance,
            hang: 0.0,
            start: 0.0,
            top: 0.0,
        }
    }

    /// The line `span` of it that `above` lines stand over, its first letter at the left.
    pub(super) fn row(&self, span: LineSpan, above: u32) -> LabelRow<'_> {
        // Parley adds the heights up in `f64`, where so many of one are their product.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a height in logical pixels, which Parley answers in `f32`"
        )]
        let top = (f64::from(self.line.height) * f64::from(above)) as f32;
        let Range { start, end } = span.clusters;
        let space_at = |edge: usize| self.spaces.as_ref()?.at(edge);
        let at_end = space_at(end);
        let runs = RowRuns::between(start, end, space_at(start), at_end);
        let letters = &self.letters[start..end];
        // Added up from the end of the line, as Parley adds white space up.
        let white_space = runs.letters(letters).rev().take(span.hanging);
        LabelRow {
            label: self,
            letters,
            runs,
            from: span.bytes.start,
            to: span.bytes.end,
            advance: span.advance + at_end.map_or(0.0, |space| space.further),
            hang: white_space.map(Letter::step).sum(),
            start: 0.0,
            top,
        }
    }

    /// How many glyphs draw it.
    pub(in crate::parley_text) fn glyph_count(&self) -> usize {
        self.unbroken().glyph_count()
    }

    /// Of how many letters it is.
    pub(super) fn letter_count(&self) -> usize {
        self.letters.len()
    }

    /// How far its letters move the pen, added up as a line of a layout is by
    /// [`visible_line_width`](super::ParagraphLayout::visible_line_width).
    pub(in crate::parley_text) fn advances(&self) -> f32 {
        self.letters.iter().map(|letter| letter.step()).sum()
    }

    /// What it holds beside itself, in bytes.
    pub(in crate::parley_text) fn heap_bytes(&self) -> usize {
        let spaces = self.spaces.as_ref().map_or(0, |spaces| spaces.bytes());
        size_of_val(&*self.letters) + spaces + size_of_val(self.coords())
    }

    /// Where its face stands on its variation axes, in `F2Dot14` bits.
    pub(super) fn coords(&self) -> &[i16] {
        self.coords.as_ref().map_or(&[], |coords| coords)
    }
}

/// The clusters of `glyph_run`, all of its run's; `None` where one is not a single glyph at its pen
/// that the display list can name, or its share of one, moves the pen back, or does not start where the
/// one before it ends: a label finds a letter's text by the lengths of those before it.
fn letters(glyph_run: &GlyphRun<'_, Unpainted>) -> Option<Box<[Letter]>> {
    let run = glyph_run.run();
    let mut glyphs = glyph_run.glyphs();
    let mut letters = Vec::with_capacity(run.len());
    let mut at = run.text_range().start;
    let mut clusters = run.visual_clusters().peekable();
    while let Some(cluster) = clusters.next() {
        let text = cluster.text_range();
        if text.start != at || cluster.is_hard_line_break() {
            return None;
        }
        at = text.end;
        let advance = cluster.advance();
        if cluster.is_ligature_continuation() {
            letters.push(Letter::in_a_ligature(advance, text.len())?);
            continue;
        }
        let glyph = glyphs.next()?;
        let at_its_pen = glyph.x == 0.0 && glyph.y == 0.0;
        if cluster.glyphs().count() != 1 || !at_its_pen {
            return None;
        }
        let letter = if cluster.is_ligature_start() {
            let others = clusters.clone();
            let others = others.take_while(Cluster::is_ligature_continuation);
            Letter::first_of(1 + others.count(), glyph.advance, glyph.id, text.len())
        } else {
            Letter::alone(glyph.advance, glyph.id, text.len())
        };
        // What the letters say is what Parley does.
        letters.push(letter.filter(|letter| letter.advance().to_bits() == advance.to_bits())?);
    }
    let is_whole = at == run.text_range().end && glyphs.next().is_none();
    (is_whole && !letters.is_empty()).then(|| letters.into_boxed_slice())
}

#[cfg(test)]
pub(super) mod tests;
