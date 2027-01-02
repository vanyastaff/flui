//! Laid-out paragraphs kept by the text they were shaped from, so that a text laid out
//! again is not shaped again, whatever its colours, its box and what ends its lines.
//!
//! Flutter's text takes a similar shortcut: Skia's `ParagraphImpl::layout`
//! looks the paragraph's text, placeholders and styles up in its font
//! collection's `ParagraphCache` (128 entries, least recently used out) and
//! breaks the shaped runs it finds at the new width. Here a paragraph is kept as the
//! shaping already broken into lines and aligned, with its text and span
//! records, shared through an [`Arc`], and the paragraph its first painter built for
//! the display list. The same text in the same box copies no glyph and
//! breaks no line, and neither does it in any other box its lines fit as they are: a label
//! at the left of its box is one shaping and one painting in every box it fits.
//!
//! In a box that ends the lines elsewhere the kept layout is a start ([`CacheLookup`]). Its lines
//! are added up at the new width (`shape::widths`), or a copy of its shaping is broken by
//! Parley, as Skia breaks the runs it finds; a paragraph of another alignment, line limit,
//! wrapping or ellipsis, or around boxes of other sizes, takes a copy of the shaping alone. A
//! layout made so is kept beside the first the second time it is asked for, and shared from then
//! on, for as many boxes as one text is kept in ([`KeptText`]). The text is found, and
//! not shaped, while any of its layouts is kept.
//!
//! A text that a label can stand for (`shape::label`, ADR-0533) is kept as its glyphs:
//! it answers every box it fits. One in a known style has its lines counted in the others too
//! (ADR-0638); any other is shaped once more by the first box that breaks it, into lines that are kept
//! from then on beside it.
//!
//! A colour is in no key: the shaping has none (`glyph_fills`), and the painting kept is
//! in the colours of the first painter, which the later ones in those share.
//!
//! A text is kept only the second time it is shaped. Text seen once (a
//! counter, a clock, a field being typed into, the rows of a long list
//! scrolled past) costs its hash and one entry in the table of remembered
//! hashes, and does not push out the paragraphs that come back.
//!
//! What the painters hold costs the cache little: a kept paragraph whose page is mounted is
//! the same allocations its painter holds. So the bound is on the bytes nothing
//! else holds (`charge`), by an estimate of what a layout, its painting and its key hold
//! ([`held_bytes`]): those of the labels of a table of a few thousand rows, where Skia's 128
//! entries hold a screen. A page shown again (a page switch, a filter cleared) shares every
//! shaping instead of shaping its labels once more. A font registered on the collection, or a
//! [`reclaim`](crate::TextContext::reclaim), drops them all.

mod charge;
mod kept_paragraph;
mod kept_text;
mod sightings;

use std::hash::{Hash as _, Hasher as _};
use std::mem::{size_of, size_of_val};
use std::sync::{Arc, OnceLock};

use flui_foundation::TextDirection;
use parley::Layout;
use parley::layout::BreakReason;
use smallvec::SmallVec;

use super::breaks::Breaks;
use super::glyph_fills::SpanFill;
use super::indent::Indent;
use super::inline_box::{self, InlineBoxSpec};
use super::line_ends::LineEnds;
use super::once_bool::OnceBool;
use super::once_width::OnceWidth;
use super::shape::{
    Hyphenated, KeptLine, Label, NoBrush, ParagraphLayout, ParagraphSpec, ShapedSpan,
    narrowest_with_hyphens,
};
use crate::display_list::{InkBox, PlacedGradient, ShapedParagraph};
use crate::styling::Gradient;
use crate::text_layout::TextLayoutError;
use crate::typography::{
    Hyphens, SharedText, TextAlign, TextFill, TextIndent, TextLanguage, TextOverflow, TextStyle,
    TextWrap, WordBreak,
};

use charge::{Charge, KeptTotals};
use kept_paragraph::KeptParagraph;
pub(super) use kept_paragraph::{KeptShaping, LentParagraph};
use kept_text::KeptText;
use sightings::Sightings;

/// How many laid-out paragraphs a context keeps, whoever holds them: past it a text is shaped by
/// each painter that shows it. One takes under 100 bytes beside what its painter holds.
const MAX_PARAGRAPHS: usize = 64 * 1024;

/// How many texts are looked at, for one no painter holds, before another is not kept where there
/// are already [`MAX_PARAGRAPHS`].
const LOOKED_AT_FOR_ROOM: usize = 8;

/// How many bytes the kept paragraphs no painter holds are left with by a trim, by [`held_bytes`]:
/// about 17 800 labels of twenty characters, at 1.9 kB each with its painting and its key. A table of
/// 3000 orders of a dozen labels each shows about 7000 (the gui-bench dashboard).
const MAX_IDLE_BYTES: usize = 32 * 1024 * 1024;

/// The largest paragraph kept, counted as [`held_bytes`]: about
/// 500 characters of text on a few lines, with the painting, the line ends and the
/// key it keeps. A longer one is rarely laid out twice the same, and would push out
/// many short ones.
const MAX_PARAGRAPH_BYTES: usize = 36 * 1024;

/// How many texts shaped once, or layouts of a kept text made once, are remembered by
/// hash, waiting for the second time that keeps them. One that comes back after more
/// than about this many others is made each time and never kept. Each takes 8 bytes.
const SEEN: usize = 64 * 1024;

/// What Parley 0.14 keeps per character of a layout's text: a `Character`. This and the sizes
/// below are the compiler's (`-Zprint-type-sizes`) for Parley 0.14.0; a Parley upgrade measures
/// them again.
const CHARACTER_BYTES: usize = 12;

/// What Parley 0.14 keeps per cluster of its shaping: a `ShapedCluster`, which holds the glyph of
/// one that has a single glyph at its pen. It is counted for every character: the characters of a
/// ligature share one, and a mark shares its letter's only where the two are one glyph.
const CLUSTER_BYTES: usize = 24;

/// A glyph its cluster does not hold: one of several, or one set off its pen.
const GLYPH_BYTES: usize = 16;

/// What Parley 0.14 keeps per `ShapedCluster` of a run set wider or closer than its font sets it, or
/// justified: its `Gaps`.
const GAP_BYTES: usize = 8;

/// What Parley 0.14 keeps per run: its `ShapedRun` (176 bytes) and its
/// `RunData` (68), rounded up for the font instance and the per-run settings
/// beside them, or for the `LayoutInlineBox` (64) of a box in the text, which is a run of its own.
const RUN_BYTES: usize = 320;

/// What Parley 0.14 keeps per line: its `LineData`.
const LINE_BYTES: usize = 112;

/// What Parley 0.14 keeps per run on a line: its `LineItemData`.
const LINE_ITEM_BYTES: usize = 56;

/// What Parley 0.14 keeps of a run it shaped again for a line that begins or ends inside joined
/// letters, beside its clusters: its `ReshapedRun`.
const RESHAPED_RUN_BYTES: usize = 184;

/// How many letters weigh as much as a run on a line does: its [`LINE_BYTES`],
/// [`LINE_ITEM_BYTES`] and the run itself, over what a letter's character and cluster take.
const LETTERS_PER_LINE_RUN: usize = 12;

/// What Parley 0.14 keeps per resolved style: its `Style` (76 bytes) and its
/// `StyleMetrics` (36), rounded up.
const STYLE_BYTES: usize = 128;

/// How a shaping holds its lines (ADR-0533 §1).
#[derive(Clone)]
enum Form {
    /// As Parley set them. Boxed, since most shapings are labels.
    Lines {
        layout: Box<Layout<NoBrush>>,
        /// How far the lines stand in, as the layout was told. A label stands at its side.
        indent: Indent,
    },
    Label(Label),
}

impl Form {
    fn unindented(layout: Box<Layout<NoBrush>>) -> Self {
        let indent = Indent::NONE;
        Self::Lines { layout, indent }
    }
}

/// What shaping a paragraph produced and nothing changes afterwards: its
/// lines, the text they hold and the span records. It names no colour
/// ([`GlyphFills`](super::glyph_fills::GlyphFills)).
#[derive(Clone)]
pub(super) struct Shaping {
    form: Form,
    /// Whether a box has ended a line of the text inside it, or asked for a layout of it where a
    /// label was: it stays set by Parley from then on, whose lines the next box moves without a
    /// shaping.
    pub(super) has_broken: bool,
    /// How long a text would fill the layout's buffers ([`Self::filled`]), at the most they have
    /// held, where they are those of a painter whose text changes, for its next one
    /// ([`Self::serves`]). Zero where they were made as long as what they hold ([`Self::fit`]),
    /// which only the lines of another width outgrow ([`Self::lines_moved`]).
    pub(super) room: u32,
    /// How many of its lines have ended inside a word, at the most, since other lines than the
    /// buffers were fitted to came into them.
    pub(super) parted: u32,
    /// The text the layout holds, shared with every paragraph painted from the
    /// shaping.
    pub(super) text: SharedText,
    /// Where its lines may end beside the places UAX #14 tells.
    pub(super) breaks: Breaks,
    /// The language it was shaped in where its spans name none.
    pub(super) language: Option<TextLanguage>,
    /// One is held inline, as most text has.
    pub(super) spans: SmallVec<[ShapedSpan; 1]>,
    /// The narrowest width of the text, with every soft break taken, once it is known: that of a label
    /// whose style was known before it is added up where something asks.
    narrowest: OnceWidth,
    /// The widest, with no soft break taken.
    widest: f32,
    /// Whether some of the text is set closer than its font sets it.
    pub(super) set_closer: bool,
    /// Whether a cluster moves the pen back, once something has asked.
    pub(super) steps_back: OnceBool,
    /// Whether white space stands before a hard break or ends the text, once something has
    /// asked.
    pub(super) hard_white_space: OnceBool,
    /// Whether no span gives the line it is on a box of its own but by the font of its
    /// glyphs, which the layout tells ([`LineEnds::read`]).
    pub(super) one_line_box: bool,
    /// Set once a width has moved the lines: the next that does reads [`Self::ends`].
    pub(super) moved: OnceLock<()>,
    /// Where the lines may end, once a width has moved them; `None` inside where
    /// sums do not tell ([`LineEnds::read`]).
    pub(super) ends: OnceLock<Option<Arc<LineEnds>>>,
    /// The box the kept lines' glyphs ink within, once
    /// [`ink`](ParagraphLayout::ink) has asked; a breaking makes a new shaping of
    /// the same glyphs, whose lines are asked again.
    pub(super) ink: OnceLock<Option<InkBox>>,
    /// How far around its pen any glyph inks, once
    /// [`glyph_overhang`](Self::glyph_overhang) has asked.
    pub(super) overhang: OnceLock<Option<InkBox>>,
}

impl Shaping {
    /// The text, with where its lines may end.
    pub(super) fn hyphenated(&self) -> Hyphenated<'_> {
        Hyphenated {
            text: &self.text,
            breaks: &self.breaks,
        }
    }

    /// A shaping of no text, to be made in `layout`.
    pub(super) fn over(layout: Box<Layout<NoBrush>>) -> Self {
        Self::held_as(Form::unindented(layout))
    }

    /// A shaping in `form` of which nothing else is known.
    fn held_as(form: Form) -> Self {
        Self {
            form,
            has_broken: false,
            room: 0,
            parted: 0,
            text: SharedText::default(),
            breaks: Breaks::default(),
            language: None,
            spans: SmallVec::new(),
            narrowest: OnceWidth::new(),
            widest: 0.0,
            set_closer: false,
            steps_back: OnceBool::new(),
            hard_white_space: OnceBool::new(),
            one_line_box: false,
            moved: OnceLock::new(),
            ends: OnceLock::new(),
            ink: OnceLock::new(),
            overhang: OnceLock::new(),
        }
    }

    /// The text as `label`, which is all of it, in a style whose span is `span`.
    pub(super) fn of_label(
        label: Label,
        text: SharedText,
        language: Option<TextLanguage>,
        span: ShapedSpan,
        set_closer: bool,
    ) -> Self {
        let widest = label.advances();
        let mut shaping = Self::held_as(Form::Label(label));
        shaping.widest = widest;
        shaping.text = text;
        shaping.language = language;
        shaping.spans.push(span);
        shaping.set_closer = set_closer;
        // One span, of letters alone.
        shaping.one_line_box = true;
        shaping
    }

    /// The narrowest and the widest width of the text: with every soft break taken and with none.
    pub(super) fn content_widths(&self) -> (f32, f32) {
        let of_label = || {
            let of = |label: &Label| label.narrowest(&self.text, &self.breaks);
            self.label().map_or(0.0, of)
        };
        (self.narrowest.get_or_init(of_label), self.widest)
    }

    pub(super) fn set_content_widths(&mut self, (narrowest, widest): (f32, f32)) {
        self.narrowest = OnceWidth::known(narrowest);
        self.widest = widest;
    }

    /// The lines as Parley set them; `None` where they are a label.
    pub(super) fn layout(&self) -> Option<&Layout<NoBrush>> {
        match &self.form {
            Form::Lines { layout, .. } => Some(layout),
            Form::Label(_) => None,
        }
    }

    /// How far the lines stand in.
    pub(super) fn indent(&self) -> Indent {
        match &self.form {
            Form::Lines { indent, .. } => *indent,
            Form::Label(_) => Indent::NONE,
        }
    }

    /// Has the lines of the layout stand in by `amount`, once they are broken.
    pub(super) fn stand_in(&mut self, amount: Indent) {
        amount.set(self.layout_mut());
        if let Form::Lines { indent, .. } = &mut self.form {
            *indent = amount;
        }
    }

    pub(super) fn is_label(&self) -> bool {
        self.label().is_some()
    }

    /// Has the next text shaped in `layout`.
    pub(super) fn shape_in(&mut self, layout: Box<Layout<NoBrush>>) {
        self.form = Form::unindented(layout);
    }

    /// The layout, while the lines are broken and placed.
    #[expect(
        clippy::expect_used,
        reason = "asked while a shaping is laid out, which makes a label of it last"
    )]
    pub(super) fn laid_out(&self) -> &Layout<NoBrush> {
        self.layout()
            .expect("BUG: a label is made of lines that are broken and placed")
    }

    pub(super) fn label(&self) -> Option<&Label> {
        match &self.form {
            Form::Lines { .. } => None,
            Form::Label(label) => Some(label),
        }
    }

    /// The layout, to shape into or to break: one with nothing in it takes the place of a label.
    pub(super) fn layout_mut(&mut self) -> &mut Layout<NoBrush> {
        if let Form::Label(_) = self.form {
            self.form = Form::unindented(Box::default());
        }
        match &mut self.form {
            Form::Lines { layout, .. } => layout,
            Form::Label(_) => unreachable!("BUG: a label gave its place to a layout"),
        }
    }

    /// Holds `label` in place of the layout it was made of, which it answers; `None` where that
    /// was no layout.
    pub(super) fn hold(&mut self, label: Label) -> Option<Box<Layout<NoBrush>>> {
        (self.room, self.parted) = (0, 0);
        self.ends = OnceLock::new();
        self.spans.shrink_to_fit();
        match std::mem::replace(&mut self.form, Form::Label(label)) {
            Form::Lines { layout, .. } => Some(layout),
            Form::Label(_) => None,
        }
    }

    /// Forgets all that was asked and told of the text before, but for the buffers and their room.
    /// Every field is named, so that one added does not compile until it is thought of here.
    pub(super) fn forget(&mut self) {
        let Self {
            form: _,
            room: _,
            spans: _,
            has_broken,
            parted,
            text,
            breaks,
            language,
            narrowest,
            widest,
            set_closer,
            steps_back,
            hard_white_space,
            one_line_box,
            moved,
            ends,
            ink,
            overhang,
        } = self;
        (*has_broken, *parted) = (false, 0);
        *text = SharedText::default();
        *breaks = Breaks::default();
        *language = None;
        (*narrowest, *widest) = (OnceWidth::new(), 0.0);
        (*set_closer, *one_line_box) = (false, false);
        (*steps_back, *hard_white_space) = (OnceBool::new(), OnceBool::new());
        (*moved, *ends) = (OnceLock::new(), OnceLock::new());
        (*ink, *overhang) = (OnceLock::new(), OnceLock::new());
    }

    /// Whether the boxes in the text stand where `boxes` do. A label has none.
    pub(super) fn has_boxes_at_the_places_of(&self, boxes: &[InlineBoxSpec]) -> bool {
        self.layout().map_or(boxes.is_empty(), |layout| {
            inline_box::stand_as(layout, boxes)
        })
    }

    /// Whether a box stands at byte `at` of the text.
    pub(super) fn has_box_at(&self, at: usize) -> bool {
        self.layout()
            .is_some_and(|layout| inline_box::is_at(layout, &self.text, at))
    }

    /// Gives the boxes in the text the sizes and alignments of `boxes`, which stand where they
    /// do. Whether any differed: the lines are then those of the sizes before until they are
    /// broken again.
    pub(super) fn take_boxes(&mut self, boxes: &[InlineBoxSpec]) -> Result<bool, TextLayoutError> {
        if boxes.is_empty() || !inline_box::edit(self.layout_mut(), boxes) {
            return Ok(false);
        }
        let widths = self.layout_mut().calculate_content_widths();
        if !widths.min.is_finite() || !widths.max.is_finite() {
            return Err(TextLayoutError::NonFiniteGeometry);
        }
        let (text, breaks) = (self.text.clone(), self.breaks.clone());
        let widths = (widths.min, widths.max);
        let of = Hyphenated {
            text: &text,
            breaks: &breaks,
        };
        let indent = self.indent();
        let narrowest = narrowest_with_hyphens(self.layout_mut(), of, indent, widths);
        self.set_content_widths(indent.with_room((narrowest, widths.1)));
        Ok(true)
    }

    pub(super) fn is_rtl(&self) -> bool {
        self.layout().is_some_and(Layout::is_rtl)
    }

    /// Its lines, each from the left.
    pub(super) fn lines(&self) -> impl Iterator<Item = KeptLine<'_>> {
        let set = self.layout().into_iter().flat_map(Layout::lines);
        let label = self.label().map(|label| KeptLine::Label(label.unbroken()));
        set.map(KeptLine::Set).chain(label)
    }

    /// Holds the layout in buffers as long as what it holds, and returns the ones it was in.
    ///
    /// Parley builds a layout in buffers that grow by doubling, and reserves a glyph for every
    /// character though most are held in their cluster: a label of a dozen letters fills
    /// 1.2 kB of 3.2.
    pub(super) fn fit(&mut self) -> Option<Box<Layout<NoBrush>>> {
        (self.room, self.parted) = (0, 0);
        self.spans.shrink_to_fit();
        // A clone of a `Vec` takes the room its items need.
        match &mut self.form {
            Form::Lines { layout, .. } => {
                let fitting = layout.clone();
                Some(std::mem::replace(layout, fitting))
            }
            Form::Label(_) => None,
        }
    }

    /// How many lines end inside a word. Parley shapes the runs on both sides of such an end again
    /// where the letters it parts join, and holds them beside the text's own.
    pub(super) fn words_parted(&self) -> u32 {
        let lines = self.layout().into_iter().flat_map(Layout::lines);
        let parted = lines.filter(|line| line.break_reason() == BreakReason::Emergency);
        u32::try_from(parted.count()).unwrap_or(u32::MAX)
    }

    /// How long a text would fill the buffers what is held here fills: this one's length in bytes,
    /// or that of its lines where they outweigh it, as those of a word a line do.
    fn filled(&self) -> u32 {
        let lines = self.layout().into_iter().flat_map(Layout::lines);
        let line_runs = lines.map(|line| line.len().max(1)).sum::<usize>();
        let lines = LETTERS_PER_LINE_RUN * line_runs.saturating_sub(1);
        u32::try_from(self.text.len().max(lines)).unwrap_or(u32::MAX)
    }

    /// Remembers how much stands in the buffers, for as long as they are not fitted.
    pub(super) fn remember_room(&mut self) {
        self.room = self.room.max(self.filled());
    }

    /// Remembers what other lines have made of the buffers, `parted` of which ended inside a word
    /// before they came.
    pub(super) fn lines_moved(&mut self, parted: u32) {
        self.parted = self.parted.max(parted).max(self.words_parted());
        if self.room > 0 {
            self.remember_room();
        }
    }

    /// Whether the text of `spans` is laid out in this layout's buffers, now that nothing reads
    /// them: where it takes the place of another near it in length and in its number of spans,
    /// as each value of a counter and each key in a field does, since one more may follow.
    ///
    /// The same text in another font or size, and one far longer or shorter, may well stand
    /// there from now on. A copy that fits costs it a few allocations beside its shaping, and
    /// the room of these buffers would stay held.
    pub(super) fn serves(&self, spans: &[(SharedText, Option<TextStyle>)]) -> bool {
        let near = |count: usize, room: usize| count / 2 <= room && room / 2 <= count;
        let length = spans.iter().map(|(text, _)| text.len()).sum::<usize>();
        near(length, self.room.max(self.filled()) as usize)
            && near(spans.len(), self.spans.capacity())
            && !spans_text_is(spans, &self.text)
    }
}

/// How a paragraph offered to the cache was made.
#[derive(Clone, Copy, Debug)]
pub(super) enum ParagraphOrigin {
    /// Of its spans.
    Shaped,
    /// Of its spans, its text being kept as a label that did not answer: its lines answer for all.
    ShapedAgain,
    /// Of a layout in another box or by other rules.
    Moved,
}

/// What the cache holds of a paragraph asked for.
pub(super) enum CacheLookup {
    /// Nothing: its text is to be shaped.
    Nothing,
    /// The paragraph.
    Paragraph(ParagraphLayout),
    /// Its text with lines ended and placed by the same rules, in another box.
    InAnotherBox(ParagraphLayout),
    /// Its text with lines ended or placed by other rules or around boxes of other sizes, so that
    /// only the shaping is the paragraph's.
    ByOtherRules(ParagraphLayout),
}

/// What a paragraph is known by: the hashes of what it is laid out from.
#[derive(Clone, Copy)]
pub(super) struct SpecHashes {
    /// Of its text and all it is shaped with, which a kept text is found by.
    text: u64,
    /// Of the whole spec, which a further layout of a kept text is remembered by.
    spec: u64,
}

/// What a text is shaped from, owned: its spans' lengths and styles, and what they are
/// laid over. Their text, and where boxes stand in it, are the kept shaping's, so they are held
/// once.
struct TextKey {
    spans: SmallVec<[(usize, Option<TextStyle>); 1]>,
    default_style: Option<TextStyle>,
    font_size: f32,
    font_weight_adjustment: i32,
    line_height: Option<f32>,
    hyphens: Hyphens,
    word_break: WordBreak,
    indent: TextIndent,
    direction: TextDirection,
    language: Option<TextLanguage>,
}

/// What ends the lines of a shaped text and places them, beside the box.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct LineRules {
    text_align: TextAlign,
    max_lines: Option<usize>,
    wrap: TextWrap,
    /// Which ellipsis cuts them, if one does: whatever else becomes of the text past the
    /// box is the painter's.
    ellipsis: Option<TextOverflow>,
}

/// The box a text is laid out in, each side by its bits: a valid one is no NaN, and the
/// bits tell 0.0 from -0.0 as the layout may.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct BoxSides {
    max_width: Option<u32>,
    min_width: u32,
    max_height: Option<u32>,
}

impl TextKey {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        let ParagraphSpec {
            spans,
            default_style,
            font_size,
            font_weight_adjustment,
            line_height,
            hyphens,
            word_break,
            indent,
            direction,
            language,
            // Where they stand is told by the kept shaping, as the text is ([`KeptParagraph::is_of`]),
            // and their sizes by its layout ([`KeptParagraph::is_by`]).
            inline_boxes: _,
            // [`LineRules`] and [`BoxSides`] read these: every field is named, so that one added
            // to the spec does not compile until it is found by.
            text_align: _,
            max_lines: _,
            wrap: _,
            overflow: _,
            max_width: _,
            min_width: _,
            max_height: _,
        } = *spec;
        Self {
            spans: spans
                .iter()
                .map(|(text, style)| (text.len(), style.clone()))
                .collect(),
            default_style: default_style.cloned(),
            font_size,
            font_weight_adjustment,
            line_height,
            hyphens,
            word_break,
            indent,
            direction,
            language,
        }
    }

    /// Whether `spec` is shaped from what the key was made from; `shaped_text` is the text
    /// of the shaping kept with it.
    fn matches(&self, spec: &ParagraphSpec<'_>, shaped_text: &str) -> bool {
        let Self {
            spans,
            default_style,
            font_size,
            font_weight_adjustment,
            line_height,
            hyphens,
            word_break,
            indent,
            direction,
            language,
        } = self;
        font_size.to_bits() == spec.font_size.to_bits()
            && *font_weight_adjustment == spec.font_weight_adjustment
            && line_height.map(f32::to_bits) == spec.line_height.map(f32::to_bits)
            && *direction == spec.direction
            && *hyphens == spec.hyphens
            && *word_break == spec.word_break
            && *indent == spec.indent
            && *language == spec.language
            && shapes_alike(default_style.as_ref(), spec.default_style)
            && spans.len() == spec.spans.len()
            && spans
                .iter()
                .zip(spec.spans)
                .all(|((len, style), (text, other))| {
                    *len == text.len() && shapes_alike(style.as_ref(), other.as_ref())
                })
            && spans_text_is(spec.spans, shaped_text)
    }

    /// The gradients its text was filled with where it was shaped. A painter that finds the text may
    /// fill it with others: a gradient shapes nothing, so the text is found whatever fills it.
    fn gradients(&self) -> impl Iterator<Item = &Arc<Gradient>> + Clone {
        let of_spans = self.spans.iter().map(|(_, style)| style.as_ref());
        gradients(std::iter::once(self.default_style.as_ref()).chain(of_spans))
    }
}

impl LineRules {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        Self {
            text_align: spec.text_align.resolve(spec.direction),
            max_lines: spec.max_lines,
            wrap: spec.wrap,
            ellipsis: spec.overflow.is_ellipsis().then_some(spec.overflow),
        }
    }
}

impl BoxSides {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        Self {
            max_width: spec.max_width.map(f32::to_bits),
            min_width: spec.min_width.to_bits(),
            max_height: spec.max_height.map(f32::to_bits),
        }
    }
}

/// Whether `spans`' texts, one after another, are `text`.
fn spans_text_is(spans: &[(SharedText, Option<TextStyle>)], text: &str) -> bool {
    spans
        .iter()
        .try_fold(text, |rest, (span, _)| rest.strip_prefix(span.as_str()))
        .is_some_and(str::is_empty)
}

/// Whether text is shaped the same in both styles, whatever they paint: the fields
/// [`TextStyle::hash_layout_affecting`] hashes.
pub(super) fn shapes_alike(one: Option<&TextStyle>, other: Option<&TextStyle>) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => one.layout_affecting_eq(other),
        _ => false,
    }
}

/// The styles the text of `spec` is laid out in, the paragraph's own first.
fn styles<'a>(spec: &ParagraphSpec<'a>) -> impl Iterator<Item = Option<&'a TextStyle>> + Clone {
    std::iter::once(spec.default_style).chain(spec.spans.iter().map(|(_, style)| style.as_ref()))
}

/// The gradients `styles` fill their text with, one for each that has any.
fn gradients<'a>(
    styles: impl Iterator<Item = Option<&'a TextStyle>> + Clone,
) -> impl Iterator<Item = &'a Arc<Gradient>> + Clone {
    styles.filter_map(|style| match style?.fill()? {
        TextFill::Gradient(gradient) => Some(gradient),
        TextFill::Color(_) => None,
    })
}

/// The heap `gradients` hold: each once, which the ones after one another share.
fn gradient_bytes<'a>(gradients: impl Iterator<Item = &'a Arc<Gradient>>) -> usize {
    let mut before: Option<&Arc<Gradient>> = None;
    let mut bytes = 0;
    for gradient in gradients {
        if !before.is_some_and(|before| Arc::ptr_eq(before, gradient)) {
            bytes += size_of::<Gradient>() + size_of_val(gradient.ramp().stops());
        }
        before = Some(gradient);
    }
    bytes
}

/// What a painting holds of `gradients`, which its spans set: each laid over its text, and the
/// gradients themselves.
///
/// Of a kept paragraph it is taken of its key's, though a painting in those shares them: the first
/// painter may have others, which are kept where they take no more. A style does not say whether
/// its span sets the gradient or has it of the one it is in, so each is counted as set.
fn painted_gradient_bytes<'a>(gradients: impl Iterator<Item = &'a Arc<Gradient>> + Clone) -> usize {
    gradients.clone().count() * size_of::<PlacedGradient>() + gradient_bytes(gradients)
}

/// The bytes the key [`TextKey::of`] makes from `spec` holds, counted before it is
/// made: its spans' records past the one held inline and its styles' heap.
fn key_bytes(spec: &ParagraphSpec<'_>) -> usize {
    let spans = spec.spans;
    let spilled = if spans.len() > 1 {
        spans.len() * size_of::<(usize, Option<TextStyle>)>()
    } else {
        0
    };
    size_of::<TextKey>()
        + spilled
        + gradient_bytes(gradients(styles(spec)))
        + styles(spec)
            .flatten()
            .map(TextStyle::heap_bytes)
            .sum::<usize>()
}

impl SpecHashes {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        let mut hasher = rustc_hash::FxHasher::default();
        hasher.write_usize(spec.spans.len());
        hasher.write_usize(spec.inline_boxes.len());
        for placed in spec.inline_boxes {
            hasher.write_usize(placed.offset);
        }
        for (text, style) in spec.spans {
            hasher.write_usize(text.len());
            hasher.write(text.as_bytes());
            TextStyle::hash_layout_affecting(style.as_ref(), &mut hasher);
        }
        TextStyle::hash_layout_affecting(spec.default_style, &mut hasher);
        hasher.write_u32(spec.font_size.to_bits());
        hasher.write_i32(spec.font_weight_adjustment);
        hasher.write_u32(spec.line_height.map_or(u32::MAX, f32::to_bits));
        hasher.write_u8(spec.direction as u8);
        spec.hyphens.hash(&mut hasher);
        spec.word_break.hash(&mut hasher);
        std::mem::discriminant(&spec.indent).hash(&mut hasher);
        hasher.write_u32(spec.indent.em().to_bits());
        spec.language.hash(&mut hasher);
        let text = hasher.finish();
        LineRules::of(spec).hash(&mut hasher);
        for placed in spec.inline_boxes {
            let InlineBoxSpec {
                offset: _,
                width,
                height,
                baseline_offset,
                alignment,
            } = placed;
            [Some(*width), Some(*height), *baseline_offset]
                .map(|length| length.map(f32::to_bits))
                .hash(&mut hasher);
            alignment.hash(&mut hasher);
        }
        BoxSides::of(spec).hash(&mut hasher);
        Self {
            text,
            spec: hasher.finish(),
        }
    }
}

/// What a kept paragraph holds, in bytes.
struct HeldBytes {
    /// Its shaping, which the layouts of one text made without another share, with the key the text
    /// is found by. A layout made with a shaping of its own counts the key again.
    shaping: usize,
    /// The rest: how it is laid out and cut, and its painting. The table a cut text finds its
    /// clusters by is one for all its boxes and counted in each: never less than is held.
    own: usize,
}

impl HeldBytes {
    fn all(&self) -> usize {
        self.shaping.saturating_add(self.own)
    }
}

/// The lines of a shaping in Parley's layout: what they come to, and what it holds of them.
struct SetLines {
    glyphs: usize,
    line_runs: usize,
    bytes: usize,
}

impl SetLines {
    fn of(layout: &Layout<NoBrush>, paragraph: &ParagraphLayout, spec: &ParagraphSpec<'_>) -> Self {
        let shaping = &paragraph.shaping;
        let characters = shaping.text.chars().count();
        let mut glyphs = 0;
        let mut stored_glyphs = 0;
        // A run that spans lines counts once per line it is on, as its line item
        // does: an overestimate of its run records.
        let mut line_runs = 0;
        for line in layout.lines() {
            for run in line.runs() {
                line_runs += 1;
                for cluster in run.clusters() {
                    let (mut count, mut at_its_pen) = (0, true);
                    for glyph in cluster.glyphs() {
                        count += 1;
                        at_its_pen &= glyph.x == 0.0 && glyph.y == 0.0;
                    }
                    glyphs += count;
                    if count != 1 || !at_its_pen {
                        stored_glyphs += count;
                    }
                }
            }
        }
        let reshaped = match shaping.words_parted().max(shaping.parted) as usize {
            0 => 0,
            // The runs on both sides of each, at the most the whole text once more.
            parted => {
                2 * parted * RESHAPED_RUN_BYTES
                    + characters * CLUSTER_BYTES
                    + stored_glyphs * GLYPH_BYTES
            }
        };
        // Lines that came to a layout that fitted others have grown its buffers.
        let doubled = if shaping.parted > 0 && shaping.room == 0 {
            2
        } else {
            1
        };
        let gaps = if may_have_gaps(paragraph, spec) {
            characters
        } else {
            0
        };
        let bytes = size_of::<Layout<NoBrush>>()
            + characters * CHARACTER_BYTES
            + characters * CLUSTER_BYTES
            + stored_glyphs * GLYPH_BYTES
            + gaps * GAP_BYTES
            + line_runs * (RUN_BYTES + LINE_ITEM_BYTES)
            + layout.len() * LINE_BYTES
            + doubled * reshaped
            + (shaping.spans.len() + 1) * STYLE_BYTES
            + LineEnds::bytes_for(shaping.hyphenated(), paragraph.cutting.is_some());
        Self {
            glyphs,
            line_runs,
            bytes,
        }
    }
}

/// An estimate of the bytes `paragraph`, laid out from `spec`, holds once it is kept, from what
/// Parley's public API counts (characters, glyphs, runs, lines) and the record sizes
/// of Parley 0.14, with the text and span records the paragraph holds beside
/// it, and, made after it is kept, the key, the table of its line ends and the
/// [`ShapedParagraph`] of its painting. Lengths, not capacities: a kept layout is in buffers that
/// fit it ([`Shaping::fit`]), but for the lines another width has moved, which may have as much
/// room again. That is less than the records of a run on several lines are counted over their own,
/// but where a line ends inside a word, which is counted.
fn held_bytes(paragraph: &ParagraphLayout, spec: &ParagraphSpec<'_>) -> HeldBytes {
    let shaping = &paragraph.shaping;
    let SetLines {
        glyphs,
        line_runs,
        bytes,
    } = match (shaping.layout(), shaping.label()) {
        (Some(layout), _) => SetLines::of(layout, paragraph, spec),
        (None, label) => {
            // Its lines are counted from a table too, once a box ends some.
            let may_break = |label: &Label| label.breaks_itself() && spec.wrap.wraps();
            let ends = if label.is_some_and(may_break) {
                LineEnds::bytes_for(shaping.hyphenated(), false)
            } else {
                0
            };
            SetLines {
                glyphs: label.map_or(0, Label::glyph_count),
                line_runs: paragraph.kept(),
                bytes: label.map_or(0, Label::heap_bytes) + ends,
            }
        }
    };
    let of_shaping = size_of::<KeptText>()
        + key_bytes(spec)
        + size_of::<Shaping>()
        + size_of::<Charge>()
        + 4 * size_of::<usize>()
        + bytes
        + shaping.text.heap_bytes()
        + shaping.breaks.heap_bytes()
        + if shaping.spans.spilled() {
            size_of_val(shaping.spans.as_slice())
        } else {
            0
        };
    let of_gradients = paragraph.kept_shaping().map_or_else(
        || painted_gradient_bytes(gradients(styles(spec))),
        |shaping| shaping.painted_gradient_bytes(),
    );
    let own = KeptParagraph::BYTES
        + paragraph.counted_bytes()
        + paragraph
            .cutting
            .as_ref()
            .map_or(0, |cutting| cutting.held_bytes())
        + painted_bytes(paragraph, glyphs, line_runs)
        + of_gradients;
    HeldBytes {
        shaping: of_shaping,
        own,
    }
}

/// Whether some of `paragraph` may be set wider or closer than its font sets it: by its own
/// spacing, or by the advance a synthesized bold adds, which every weight that may ask for one
/// is taken to have. Parley adds the gaps into the advances it reports, so they do not tell. A
/// justified paragraph has gaps too, in place of the table of its line ends, which is counted.
fn may_have_gaps(paragraph: &ParagraphLayout, spec: &ParagraphSpec<'_>) -> bool {
    let spaced = |style: &TextStyle| {
        [style.letter_spacing(), style.word_spacing()]
            .into_iter()
            .flatten()
            .any(|spacing| spacing != 0.0)
    };
    let bold = |span: &ShapedSpan| span.weight >= crate::glyphs::Synthesis::BOLD_THRESHOLD;
    spec.default_style.is_some_and(spaced)
        || spec
            .spans
            .iter()
            .any(|(_, style)| style.as_ref().is_some_and(spaced))
        || paragraph.shaping.spans.iter().any(bold)
}

/// What the [`ShapedParagraph`] a kept paragraph is painted as holds: a
/// glyph per glyph and a run record per line run of its kept lines, a
/// description per span and a face, and the fills its spans have of their own, which
/// are also held beside it to tell whose painting it is: at most one for each. A line run is
/// painted in pieces where its spans differ in fill, which the paragraph does not know: at
/// most one more for each span after the first.
fn painted_bytes(paragraph: &ParagraphLayout, glyphs: usize, line_runs: usize) -> usize {
    use crate::display_list::{
        FontFace, GlyphFill, OwnFill, RunData, ShapedGlyph, SpanDescription,
    };
    let spans = paragraph.shaping.spans.len();
    size_of::<ShapedParagraph>()
        + 4 * size_of::<usize>()
        + glyphs * size_of::<ShapedGlyph>()
        + (line_runs + spans.saturating_sub(1)) * size_of::<RunData>()
        + spans * (size_of::<SpanDescription>() + size_of::<GlyphFill>())
        + spans * (size_of::<Option<OwnFill>>() + size_of::<SpanFill>())
        + size_of::<FontFace>()
}

/// Where the text of each hash stands among the slots.
#[expect(
    clippy::disallowed_types,
    reason = "keyed by hashes of text an application or its content supplies, so the table keeps SipHash's random seed against chosen collisions"
)]
type Places = std::collections::HashMap<u64, usize>;

/// The laid-out paragraphs of one [`TextContext`](crate::TextContext), valid
/// for one generation of its font collection.
///
/// A text stands once, by a hash of it and all it is shaped with, and each box and rules it is kept
/// laid out in beside the others: it is found while any of them is kept. Two texts of one hash
/// replace each other, which costs a shaping and nothing else, since a found text is compared with
/// the spec.
///
/// What a painter holds stays: letting it go would give nothing back. What none does is bounded by
/// its bytes when the context is trimmed ([`trim`](Self::trim)), at the end of a frame's layout.
/// Until then it may come to what the cache held in all at the last trim, painters' included, where
/// that is more: the texts of a page taken away are all there while the page shown in its place is
/// laid out. A holder that keeps its own through that, as a second window's page does, has them
/// beside as much again until the next trim.
///
/// Past the bound a hand goes round the texts, as that of a CLOCK does, and takes the layouts it
/// meets that no painter holds and nothing has found since it last had them to take. So the texts
/// that came back to a page stay, and the ones shaped for its last visit go first: of two pages
/// larger than the bound shown in turn each comes back with the bound's worth of its texts, and two
/// as large as it find all of theirs, where a table that counted both would have dropped each page
/// for the other. Three such pages share the bound.
pub(crate) struct ShapeCache {
    /// The collection generation the texts were shaped at.
    generation: u64,
    texts: Vec<KeptText>,
    places: Places,
    /// The text looked at next.
    hand: usize,
    kept: KeptTotals,
    /// What the kept paragraphs were counted for, the ones painters hold included, when the context
    /// was last trimmed.
    bytes_at_trim: usize,
    /// Hashes of texts shaped once and of layouts made once and not kept.
    seen: Sightings,
    bounds: ShapeCacheBounds,
}

/// How much a [`ShapeCache`] keeps: [`MAX_PARAGRAPHS`], [`MAX_IDLE_BYTES`] and
/// [`SEEN`] unless a test sets smaller ones.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapeCacheBounds {
    pub(crate) paragraphs: usize,
    pub(crate) idle_bytes: usize,
    pub(crate) seen: usize,
}

impl Default for ShapeCacheBounds {
    fn default() -> Self {
        Self {
            paragraphs: MAX_PARAGRAPHS,
            idle_bytes: MAX_IDLE_BYTES,
            seen: SEEN,
        }
    }
}

impl Default for ShapeCache {
    fn default() -> Self {
        let bounds = ShapeCacheBounds::default();
        Self {
            generation: 0,
            texts: Vec::new(),
            places: Places::new(),
            hand: 0,
            kept: KeptTotals::default(),
            bytes_at_trim: 0,
            seen: Sightings::at_most(bounds.seen),
            bounds,
        }
    }
}

impl ShapeCache {
    /// What is held of the paragraph `spec` names, laid out at `generation`, and the hashes
    /// [`offer`](Self::offer) may keep it by once it is laid out.
    ///
    /// A generation other than the texts' drops them all first: a face
    /// registered since may shape the same text differently. A paragraph kept after a
    /// registration that came while it was shaped carries the generation read before it,
    /// and the next call drops it with the rest.
    pub(super) fn find(
        &mut self,
        generation: u64,
        spec: &ParagraphSpec<'_>,
    ) -> (SpecHashes, CacheLookup) {
        self.retire_older_than(generation);
        self.trim_to(self.bounds.idle_bytes.max(self.bytes_at_trim));
        let hashes = SpecHashes::of(spec);
        let held = self.text_of(hashes, spec);
        (
            hashes,
            held.map_or(CacheLookup::Nothing, |text| text.lookup(spec)),
        )
    }

    /// The text of `spec`, where it is kept.
    fn text_of(&mut self, hashes: SpecHashes, spec: &ParagraphSpec<'_>) -> Option<&mut KeptText> {
        let &at = self.places.get(&hashes.text)?;
        Some(&mut self.texts[at]).filter(|text| text.is_of(spec))
    }

    /// Whether the text [`find`](Self::find) looked for by `hashes` is kept with its lines.
    pub(super) fn has_lines_of(&mut self, hashes: SpecHashes, spec: &ParagraphSpec<'_>) -> bool {
        self.text_of(hashes, spec)
            .is_some_and(|text| text.has_lines())
    }

    /// Offers `paragraph`, just laid out from `spec` and validated, and `paragraph_origin` as it
    /// says. A text is kept the second time it is shaped, and a further layout of a kept one the
    /// second time it is laid out so, or at once where that took a shaping, within the bounds; the
    /// paragraph's layout is then shared with the cache.
    pub(super) fn offer(
        &mut self,
        hashes: SpecHashes,
        spec: &ParagraphSpec<'_>,
        paragraph_origin: ParagraphOrigin,
        paragraph: &mut ParagraphLayout,
    ) {
        if self.bounds.paragraphs == 0 || self.bounds.seen == 0 {
            return;
        }
        let is_due = match paragraph_origin {
            ParagraphOrigin::Shaped => self.seen.meet(hashes.text),
            ParagraphOrigin::Moved => self.seen.meet(hashes.spec),
            ParagraphOrigin::ShapedAgain => true,
        };
        if !is_due {
            return;
        }
        paragraph.stand();
        let bytes = held_bytes(paragraph, spec);
        if bytes.all() > MAX_PARAGRAPH_BYTES.min(self.bounds.idle_bytes) {
            return;
        }
        for _ in 0..LOOKED_AT_FOR_ROOM {
            if self.kept.paragraphs() < self.bounds.paragraphs {
                break;
            }
            self.look_at_next();
        }
        if self.kept.paragraphs() >= self.bounds.paragraphs {
            return;
        }
        let has_lines = !paragraph.is_label();
        if self
            .text_of(hashes, spec)
            .is_some_and(|text| !text.make_room(has_lines))
        {
            return;
        }
        // What is shared serves no later text.
        paragraph.fit();
        let layout = KeptParagraph::new(spec, paragraph, &bytes, &self.kept);
        *paragraph = layout.lend();
        // Looked for again: the room may have been made of it.
        if let Some(text) = self.text_of(hashes, spec) {
            text.keep(layout);
            return;
        }
        let text = KeptText::new(hashes.text, layout);
        if let Some(&at) = self.places.get(&hashes.text) {
            self.texts[at] = text;
        } else {
            self.places.insert(hashes.text, self.texts.len());
            self.texts.push(text);
        }
    }

    /// Lets go of paragraphs no painter holds until they take no more than they may between
    /// frames.
    pub(crate) fn trim(&mut self) {
        self.trim_to(self.bounds.idle_bytes);
        self.bytes_at_trim = self.kept.all();
    }

    fn trim_to(&mut self, idle_bytes: usize) {
        // The hand leaves what no painter holds the first time and takes it the next, so once round
        // without meeting any there is no more to take.
        let mut met_none = 0;
        while self.kept.idle() > idle_bytes && met_none < self.texts.len() {
            met_none = if self.look_at_next() { 0 } else { met_none + 1 };
        }
    }

    /// Has the hand look at the layouts of one text, and take the ones no painter holds and nothing
    /// has found since the last time. Whether there was any no painter holds.
    fn look_at_next(&mut self) -> bool {
        if self.hand >= self.texts.len() {
            self.hand = 0;
        }
        let Some(text) = self.texts.get_mut(self.hand) else {
            return false;
        };
        let any_idle = text.let_go_of_unused();
        if text.has_no_layout() {
            self.remove(self.hand);
        }
        // The one that took its place came last, and is looked at after the others.
        self.hand += 1;
        any_idle
    }

    /// Drops the text at `at`, whose place the last one takes.
    fn remove(&mut self, at: usize) {
        let gone = self.texts.swap_remove(at);
        self.places.remove(&gone.hash);
        if let Some(moved) = self.texts.get(at) {
            self.places.insert(moved.hash, at);
        }
    }

    /// Keeps at most what `bounds` allows from now on, dropping every kept
    /// paragraph and remembered hash.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn bound(&mut self, bounds: ShapeCacheBounds) {
        self.clear();
        self.seen = Sightings::at_most(bounds.seen);
        self.bounds = bounds;
    }

    /// How many bytes the kept paragraphs are counted for, and how many of them no painter holds.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn bytes(&self) -> (usize, usize) {
        (self.kept.all(), self.kept.idle())
    }

    /// Drops every kept paragraph.
    pub(crate) fn drop_kept(&mut self) {
        self.texts = Vec::new();
        self.places.clear();
        self.hand = 0;
        self.bytes_at_trim = 0;
    }

    /// Drops every kept paragraph and remembered hash.
    pub(crate) fn clear(&mut self) {
        self.seen.clear();
        self.drop_kept();
    }

    fn retire_older_than(&mut self, generation: u64) {
        if generation != self.generation {
            self.generation = generation;
            self.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::TextDirection;

    use super::{
        InlineBoxSpec, KeptParagraph, KeptTotals, ParagraphSpec, TextKey, held_bytes, key_bytes,
        painted_gradient_bytes,
    };
    use crate::display_list::PlacedGradient;
    use crate::styling::{Color, ColorStop, Gradient, LinearGradient};
    use crate::text_layout::{FontCollection, TextContext};
    use crate::typography::{
        FontWeight, Hyphens, PlaceholderAlignment, PlaceholderDimensions, SharedText, TextAlign,
        TextIndent, TextOverflow, TextStyle, TextWrap,
    };

    fn spec(spans: &[(SharedText, Option<TextStyle>)]) -> ParagraphSpec<'_> {
        ParagraphSpec {
            spans,
            inline_boxes: &[],
            default_style: None,
            font_size: 16.0,
            font_weight_adjustment: 0,
            max_width: Some(400.0),
            min_width: 0.0,
            text_align: TextAlign::Start,
            line_height: None,
            language: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            max_height: None,
        }
    }

    fn spans(texts: &[&str]) -> Vec<(SharedText, Option<TextStyle>)> {
        texts.iter().map(|&text| (text.into(), None)).collect()
    }

    /// A key holds none of its text, and matches its spec over the shaping's text and
    /// no other.
    #[test]
    fn a_key_reads_its_text_from_the_shaping_that_holds_it() {
        let kept = spans(&["Some ", "words"]);
        let key = TextKey::of(&spec(&kept));
        let one = spans(&["Some words"]);
        assert_eq!(
            key_bytes(&spec(&one)),
            size_of::<TextKey>(),
            "a key over the shaping's text counts none"
        );
        assert_eq!(
            key_bytes(&spec(&kept)),
            size_of::<TextKey>() + 2 * size_of::<(usize, Option<TextStyle>)>(),
            "a key counts the span records it cannot hold inline"
        );
        assert!(key.matches(&spec(&kept), "Some words"));
        assert!(
            !key.matches(&spec(&kept), "Some wordz"),
            "over another text"
        );
    }

    /// A key counts the heap its styles hold, beside its own size.
    #[test]
    fn a_key_counts_its_styles() {
        let family = |name: &str| TextStyle::new().with_font_family(name);
        let default_style = family("Inter");
        let kept = vec![("Some words".into(), Some(family("Mono")))];
        let spec = ParagraphSpec {
            default_style: Some(&default_style),
            ..spec(&kept)
        };
        assert_eq!(
            key_bytes(&spec),
            size_of::<TextKey>() + "Inter".len() + "Mono".len()
        );
        let listed = TextStyle::new().with_font_family_fallback(["Noto Sans"]);
        let listed = vec![("Some words".into(), Some(listed))];
        assert!(
            key_bytes(&self::spec(&listed)) >= size_of::<TextKey>() + 100 + "Noto Sans".len(),
            "what few styles set is counted with the block that holds it"
        );
        let gradient = LinearGradient::horizontal([Color::RED, Color::GREEN, Color::BLUE]);
        let of_key = size_of::<Gradient>() + 3 * size_of::<ColorStop>();
        let placed = size_of::<PlacedGradient>();
        let style = TextStyle::new().with_gradient(gradient);
        let filled = vec![("Some words".into(), Some(style.clone()))];
        assert_eq!(
            key_bytes(&self::spec(&filled)),
            size_of::<TextKey>() + of_key,
            "a gradient is the key's"
        );
        assert_eq!(
            painted_gradient_bytes(TextKey::of(&self::spec(&filled)).gradients()),
            placed + of_key,
            "and a painting in others than the key's holds as many, laid over the text"
        );
        let words = ["Some ", "more ", "words"];
        let sharing = words.map(|word| (word.into(), Some(style.clone())));
        let spec = ParagraphSpec {
            default_style: Some(&style),
            ..self::spec(&sharing)
        };
        assert_eq!(
            key_bytes(&spec),
            size_of::<TextKey>() + 3 * size_of::<(usize, Option<TextStyle>)>() + of_key,
            "the key holds one for the spans that share it"
        );
        assert_eq!(
            painted_gradient_bytes(TextKey::of(&spec).gradients()),
            4 * placed + of_key,
            "laid over the text of each"
        );
    }

    /// A spec whose spans differ from the key's in their text, their
    /// boundaries, their count or their style does not match it over the
    /// key's shaping, though its text may be that shaping's.
    #[test]
    fn a_key_matches_only_its_own_spans() {
        let kept = spans(&["Some ", "words"]);
        let key = TextKey::of(&spec(&kept));
        let bold = TextStyle::new().with_font_weight(FontWeight::W700);
        let mut styled = kept;
        styled[1].1 = Some(bold);
        let others = [
            ("text", spans(&["Same ", "words"])),
            ("boundaries", spans(&["Some", " words"])),
            ("one span", spans(&["Some words"])),
            ("an empty span", spans(&["Some ", "words", ""])),
            ("style", styled),
        ];
        for (what, other) in others {
            assert!(!key.matches(&spec(&other), "Some words"), "{what}");
        }
    }

    /// Texts of one hash are told apart by all they are shaped from: also by where their boxes
    /// stand, which the kept shaping says.
    #[test]
    fn a_kept_paragraph_is_of_the_places_its_boxes_stand_at() {
        let spans = spans(&["a\u{FFFC}\u{FFFC}"]);
        let boxed = |offset: usize| {
            let dimensions = PlaceholderDimensions {
                width: 10.0,
                height: 10.0,
                baseline_offset: None,
            };
            InlineBoxSpec::try_new(offset, dimensions, PlaceholderAlignment::Baseline)
                .expect("a box")
        };
        let (first, second) = ([boxed(1)], [boxed(4)]);
        let spec = |inline_boxes| ParagraphSpec {
            inline_boxes,
            ..self::spec(&spans)
        };
        let paragraph = TextContext::new(&FontCollection::new())
            .shape(&spec(&first))
            .expect("the fixture shapes");
        let bytes = held_bytes(&paragraph, &spec(&first));
        let kept = KeptParagraph::new(&spec(&first), &paragraph, &bytes, &KeptTotals::default());
        assert!(kept.is_of(&spec(&first)));
        assert!(!kept.is_of(&spec(&second)), "a box at the other character");
        assert!(!kept.is_of(&spec(&[])), "a text without a box");
    }
}
