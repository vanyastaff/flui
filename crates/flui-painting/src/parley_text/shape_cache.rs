//! Laid-out paragraphs kept by the text they were shaped from, so that a text laid out
//! again is not shaped again, whatever its colours, its box and what ends its lines.
//!
//! Flutter's text takes a similar shortcut: Skia's `ParagraphImpl::layout`
//! looks the paragraph's text, placeholders and styles up in its font
//! collection's `ParagraphCache` (128 entries, least recently used out) and
//! breaks the shaped runs it finds at the new width. Here an entry is the
//! shaping already broken into lines and aligned, with its text and span
//! records, shared through an [`Arc`], and the paragraph its first painter built for
//! the display list. The same text in the same box ([`ShapeKey`]) copies no glyph and
//! breaks no line, and neither does it in any other box its lines fit as they are: a label
//! at the left of its box is one shaping and one painting in every box it fits.
//!
//! In a box that ends the lines elsewhere the kept layout is a start ([`Held`]). Its lines
//! are added up at the new width (`shape::widths`), or a copy of its shaping is broken by
//! Parley, as Skia breaks the runs it finds; a paragraph of another alignment, line limit,
//! wrapping or ellipsis takes a copy of the shaping alone. A layout made so is kept beside
//! the first the second time it is asked for, and shared from then on.
//!
//! A colour is in no key: the shaping has none ([`GlyphFills`]), and the painting kept is
//! in the colours of the first painter, which the later ones in those share.
//!
//! A text is kept only the second time it is shaped. Text seen once (a
//! counter, a clock, a field being typed into, the rows of a long list
//! scrolled past) costs its hash and one entry in the table of remembered
//! hashes, and does not push out the paragraphs that come back.
//!
//! The bounds hold the labels of a page of a few thousand rows, where Skia's
//! 128 entries hold a screen: a page shown again (a page switch, a filter
//! cleared) shares every shaping instead of shaping its labels once more. A
//! kept paragraph whose page is mounted is the same `Arc` its painter holds,
//! so the bytes are counted against the bound but held only once.
//!
//! The entries are bounded by count and by an estimate of the bytes their
//! layouts, paintings and keys hold ([`held_bytes`]); a font registered on the
//! collection, or a [`reclaim`](crate::TextContext::reclaim), drops them all.

use std::hash::{Hash as _, Hasher as _};
use std::mem::{size_of, size_of_val};
use std::num::NonZeroUsize;
use std::sync::{Arc, OnceLock};

use flui_foundation::TextDirection;
use lru::LruCache;
use parley::Layout;
use parley::layout::BreakReason;
use smallvec::SmallVec;

use super::glyph_fills::{GlyphFills, SpanFill};
use super::line_ends::LineEnds;
use super::once_bool::OnceBool;
use super::shape::{InkBox, ParagraphLayout, ParagraphSpec, ShapedSpan, Unpainted};
use crate::display_list::{PlacedGradient, ShapedParagraph};
use crate::styling::Gradient;
use crate::typography::{TextAlign, TextFill, TextOverflow, TextStyle};

/// How many laid-out paragraphs a context keeps, twice what a table of 3000 orders of
/// a dozen labels each shows: about 7000 distinct ones (the gui-bench dashboard).
/// [`MAX_BYTES`] is reached first: a label of one letter counts for 2.8 KiB.
const MAX_ENTRIES: usize = 16 * 1024;

/// How many bytes the kept paragraphs hold at most, by [`held_bytes`]: about 8500 labels of
/// twenty characters, at 3.8 KiB each with its painting and its key.
const MAX_BYTES: usize = 32 * 1024 * 1024;

/// The largest entry kept, counted as [`held_bytes`] plus [`key_bytes`]: about
/// 500 characters of text on a few lines, with the painting, the line ends and the
/// key it keeps. A longer one is rarely laid out twice the same, and would push out
/// many short ones.
const MAX_ENTRY_BYTES: usize = 36 * 1024;

/// How many texts shaped once, or layouts of a kept text made once, are remembered by
/// hash, waiting for the second time that keeps them. One that comes back after more
/// than this many others is made each time and never kept.
const SEEN: usize = 16 * 1024;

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
/// beside them.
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

/// What shaping a paragraph produced and nothing changes afterwards: the
/// Parley layout, the text it holds and the span records. It names no colour
/// ([`GlyphFills`]).
#[derive(Clone, Default)]
pub(super) struct Shaping {
    pub(super) layout: Layout<Unpainted>,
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
    pub(super) text: Arc<str>,
    pub(super) spans: Vec<ShapedSpan>,
    /// The narrowest and widest width of the text: `(min, max)`, with every soft
    /// break taken and with none.
    pub(super) content_widths: (f32, f32),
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
    /// Holds the layout in buffers as long as what it holds, and returns the ones it was in.
    ///
    /// Parley builds a layout in buffers that grow by doubling, and reserves a glyph for every
    /// character though most are held in their cluster: a label of a dozen letters fills
    /// 1.2 kB of 3.2.
    pub(super) fn fit(&mut self) -> Layout<Unpainted> {
        (self.room, self.parted) = (0, 0);
        self.spans.shrink_to_fit();
        // A clone of a `Vec` takes the room its items need.
        let fitting = self.layout.clone();
        std::mem::replace(&mut self.layout, fitting)
    }

    /// How many lines end inside a word. Parley shapes the runs on both sides of such an end again
    /// where the letters it parts join, and holds them beside the text's own.
    pub(super) fn words_parted(&self) -> u32 {
        let lines = self.layout.lines();
        let parted = lines.filter(|line| line.break_reason() == BreakReason::Emergency);
        u32::try_from(parted.count()).unwrap_or(u32::MAX)
    }

    /// How long a text would fill the buffers what is held here fills: this one's length in bytes,
    /// or that of its lines where they outweigh it, as those of a word a line do.
    fn filled(&self) -> u32 {
        let line_runs: usize = self.layout.lines().map(|line| line.len().max(1)).sum();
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
    pub(super) fn serves(&self, spans: &[(String, Option<TextStyle>)]) -> bool {
        let near = |count: usize, room: usize| count / 2 <= room && room / 2 <= count;
        let length = spans.iter().map(|(text, _)| text.len()).sum::<usize>();
        near(length, self.room.max(self.filled()) as usize)
            && near(spans.len(), self.spans.capacity())
            && !spans_text_is(spans, &self.text)
    }
}

/// What the lines of a kept paragraph were first painted as. Every layout of it that
/// has not moved its lines paints that again, whatever it is drawn with, instead
/// of collecting the glyphs once more.
#[derive(Default)]
pub(super) struct SharedPainting(OnceLock<Painted>);

struct Painted {
    fills: GlyphFills,
    paragraph: Arc<ShapedParagraph>,
}

impl SharedPainting {
    /// The painting with `fills`: the one kept where it is with those, and otherwise the one
    /// `paint` builds, which is kept where none is.
    pub(super) fn with(
        &self,
        fills: &GlyphFills,
        paint: impl FnOnce() -> ShapedParagraph,
    ) -> Arc<ShapedParagraph> {
        if let Some(painted) = self.0.get() {
            if painted.fills == *fills {
                return Arc::clone(&painted.paragraph);
            }
            return Arc::new(paint());
        }
        let paragraph = Arc::new(paint());
        // One another holder of the lines kept meanwhile stays.
        let _ = self.0.set(Painted {
            fills: fills.clone(),
            paragraph: Arc::clone(&paragraph),
        });
        paragraph
    }
}

/// What the cache holds of a paragraph asked for.
pub(super) enum Held {
    /// Nothing: its text is to be shaped.
    Nothing,
    /// The paragraph.
    Paragraph(ParagraphLayout),
    /// Its text with lines ended and placed by the same rules, in another box.
    InAnotherBox(ParagraphLayout),
    /// Its text with lines ended or placed by other rules, so that only the shaping is the
    /// paragraph's.
    ByOtherRules(ParagraphLayout),
}

/// Where a paragraph may be kept, by the hash of what it is found by.
#[derive(Clone, Copy)]
pub(super) struct Slots {
    /// Of its text and all it is shaped with: the first layout of a text stays here, so
    /// that every other box and rule finds the shaping.
    text: u64,
    /// Of the whole spec, for each further layout of it.
    spec: u64,
}

/// What a kept paragraph is found by: a [`ParagraphSpec`] but for its paint.
struct ShapeKey {
    text: TextKey,
    rules: LineRules,
    within: BoxSides,
}

/// What a text is shaped from, owned: its spans' lengths and styles, and what they are
/// laid over. Their text is the kept shaping's, so it is held once.
struct TextKey {
    spans: SmallVec<[(usize, Option<TextStyle>); 1]>,
    default_style: Option<TextStyle>,
    font_size: f32,
    font_weight_adjustment: i32,
    line_height: Option<f32>,
    direction: TextDirection,
}

/// What ends the lines of a shaped text and places them, beside the box.
#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
struct LineRules {
    text_align: TextAlign,
    max_lines: Option<usize>,
    wrap: bool,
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
            direction,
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
            direction,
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
            direction,
        } = self;
        font_size.to_bits() == spec.font_size.to_bits()
            && *font_weight_adjustment == spec.font_weight_adjustment
            && line_height.map(f32::to_bits) == spec.line_height.map(f32::to_bits)
            && *direction == spec.direction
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

impl ShapeKey {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        Self {
            text: TextKey::of(spec),
            rules: LineRules::of(spec),
            within: BoxSides::of(spec),
        }
    }
}

/// An empty table of remembered hashes that holds at most `bound` (one when
/// `bound` is zero: [`ShapeCache::offer`] then remembers none). It allocates
/// no room up front: `LruCache::new` would reserve the whole bound.
fn seen_table(bound: usize) -> LruCache<u64, bool> {
    let mut seen = LruCache::unbounded();
    seen.resize(NonZeroUsize::new(bound).unwrap_or(NonZeroUsize::MIN));
    seen
}

/// Whether `spans`' texts, one after another, are `text`.
fn spans_text_is(spans: &[(String, Option<TextStyle>)], text: &str) -> bool {
    spans
        .iter()
        .try_fold(text, |rest, (span, _)| rest.strip_prefix(span.as_str()))
        .is_some_and(str::is_empty)
}

/// Whether text is shaped the same in both styles, whatever they paint: the fields
/// [`hash_text_style`] hashes.
fn shapes_alike(one: Option<&TextStyle>, other: Option<&TextStyle>) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => one.layout_affecting_eq(other),
        _ => false,
    }
}

fn style_heap_bytes(style: Option<&TextStyle>) -> usize {
    let Some(style) = style else {
        return 0;
    };
    style.font_family.as_deref().map_or(0, str::len)
        + style
            .font_family_fallback
            .iter()
            .map(|family| size_of::<String>() + family.len())
            .sum::<usize>()
        + style.font_features.len() * size_of::<crate::typography::FontFeature>()
        + style.font_variations.len() * size_of::<crate::typography::FontVariation>()
        + style.shadows.as_ref().map_or(0, |shadows| {
            shadows.len() * size_of::<crate::styling::Shadow>()
        })
}

/// The heap of the gradients `spec`'s styles are filled with: in the key each once, which the
/// spans after one another share, and in the painting kept one laid over the text for each span
/// that sets it, which shares the stops of the key's. `spec` does not say whether a span sets its
/// gradient or has it of the one it is in, so each is counted as set: never less than is held.
fn gradient_bytes(spec: &ParagraphSpec<'_>) -> usize {
    let styles = spec.spans.iter().map(|(_, style)| style.as_ref());
    let mut before: Option<&Arc<Gradient>> = None;
    let mut bytes = 0;
    for style in std::iter::once(spec.default_style).chain(styles) {
        let Some(TextFill::Gradient(gradient)) = style.and_then(|style| style.fill.as_ref()) else {
            continue;
        };
        let is_shared = before.is_some_and(|before| Arc::ptr_eq(before, gradient));
        if !is_shared {
            bytes += size_of::<Gradient>() + size_of_val(gradient.ramp().stops());
        }
        bytes += size_of::<PlacedGradient>();
        before = Some(gradient);
    }
    bytes
}

/// The bytes the key [`ShapeKey::of`] makes from `spec` holds, counted before it is
/// made: its spans' records past the one held inline and its styles' heap.
fn key_bytes(spec: &ParagraphSpec<'_>) -> usize {
    let spans = spec.spans;
    let spilled = if spans.len() > 1 {
        spans.len() * size_of::<(usize, Option<TextStyle>)>()
    } else {
        0
    };
    size_of::<ShapeKey>()
        + spilled
        + gradient_bytes(spec)
        + style_heap_bytes(spec.default_style)
        + spans
            .iter()
            .map(|(_, style)| style_heap_bytes(style.as_ref()))
            .sum::<usize>()
}

/// Hashes a canonical `f64` option so `-0.0` and `+0.0` hash identically,
/// matching `PartialEq` in [`TextKey::matches`].
fn hash_opt_f64(hasher: &mut rustc_hash::FxHasher, value: Option<f64>) {
    match value {
        Some(v) => {
            hasher.write_u8(1);
            let canonical = if v == 0.0 { 0.0_f64 } else { v };
            hasher.write_u64(canonical.to_bits());
        }
        None => hasher.write_u8(0),
    }
}

/// Hashes the fields of `style` text is shaped with into `hasher` without allocating.
fn hash_text_style(hasher: &mut rustc_hash::FxHasher, style: Option<&TextStyle>) {
    let Some(style) = style else {
        hasher.write_u8(0);
        return;
    };
    hasher.write_u8(1);
    let TextStyle {
        // Painted: [`shapes_alike`] reads none of these either.
        fill: _,
        font_size,
        sizing,
        font_weight,
        font_style,
        letter_spacing,
        word_spacing,
        height,
        font_family,
        font_family_fallback,
        font_features,
        font_variations,
        background_color: _,
        shadows: _,
        decoration: _,
    } = style;
    if let Some(family) = font_family {
        hasher.write_usize(family.len());
        hasher.write(family.as_bytes());
    } else {
        hasher.write_usize(usize::MAX);
    }
    hasher.write_usize(font_family_fallback.len());
    for fallback in font_family_fallback {
        hasher.write_usize(fallback.len());
        hasher.write(fallback.as_bytes());
    }
    hash_opt_f64(hasher, *font_size);
    sizing.hash(hasher);
    hasher.write_u16(font_weight.map_or(u16::MAX, crate::typography::FontWeight::value));
    hasher.write_u8(font_style.map_or(u8::MAX, |s| s as u8));
    hash_opt_f64(hasher, *letter_spacing);
    hash_opt_f64(hasher, *word_spacing);
    hash_opt_f64(hasher, *height);
    hasher.write_usize(font_features.len());
    for feature in font_features {
        hasher.write(&feature.tag.to_bytes());
        hasher.write_u16(feature.value);
    }
    hasher.write_usize(font_variations.len());
    for variation in font_variations {
        hasher.write(&variation.axis.to_bytes());
        let canonical = if variation.value == 0.0 {
            0.0_f64
        } else {
            variation.value
        };
        hasher.write_u64(canonical.to_bits());
    }
}

impl Slots {
    fn of(spec: &ParagraphSpec<'_>) -> Self {
        let mut hasher = rustc_hash::FxHasher::default();
        hasher.write_usize(spec.spans.len());
        for (text, style) in spec.spans {
            hasher.write_usize(text.len());
            hasher.write(text.as_bytes());
            hash_text_style(&mut hasher, style.as_ref());
        }
        hash_text_style(&mut hasher, spec.default_style);
        hasher.write_u32(spec.font_size.to_bits());
        hasher.write_i32(spec.font_weight_adjustment);
        hasher.write_u32(spec.line_height.map_or(u32::MAX, f32::to_bits));
        hasher.write_u8(spec.direction as u8);
        let text = hasher.finish();
        LineRules::of(spec).hash(&mut hasher);
        BoxSides::of(spec).hash(&mut hasher);
        Self {
            text,
            spec: hasher.finish(),
        }
    }
}

/// An estimate of the bytes the layout of `paragraph`, laid out from `spec`, holds, from what
/// Parley's public API counts (characters, glyphs, runs, lines) and the record sizes
/// of Parley 0.14, with the text and span records the paragraph holds beside
/// it, and, made after it is kept, the table of its line ends and the
/// [`ShapedParagraph`] of its painting. Lengths, not capacities: a kept layout is in buffers that
/// fit it ([`Shaping::fit`]), but for the lines another width has moved, which may have as much
/// room again. That is less than the records of a run on several lines are counted over their own,
/// but where a line ends inside a word, which is counted.
fn held_bytes(paragraph: &ParagraphLayout, spec: &ParagraphSpec<'_>) -> usize {
    let layout: &Layout<Unpainted> = &paragraph.shaping.layout;
    let characters = paragraph.shaping.text.chars().count();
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
    let shaping = &paragraph.shaping;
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
    size_of::<Shaping>()
        + 2 * size_of::<usize>()
        + characters * CHARACTER_BYTES
        + characters * CLUSTER_BYTES
        + stored_glyphs * GLYPH_BYTES
        + gaps * GAP_BYTES
        + line_runs * (RUN_BYTES + LINE_ITEM_BYTES)
        + layout.len() * LINE_BYTES
        + doubled * reshaped
        + (paragraph.shaping.spans.len() + 1) * STYLE_BYTES
        + size_of::<ParagraphLayout>()
        + paragraph.shaping.text.len()
        + size_of_val(paragraph.shaping.spans.as_slice())
        + LineEnds::bytes_for(&paragraph.shaping.text, paragraph.cutting.is_some())
        + paragraph
            .cutting
            .as_ref()
            .map_or(0, |cutting| cutting.held_bytes())
        + painted_bytes(paragraph, glyphs, line_runs)
}

/// Whether some of `paragraph` may be set wider or closer than its font sets it: by its own
/// spacing, or by the advance a synthesized bold adds, which every weight that may ask for one
/// is taken to have. Parley adds the gaps into the advances it reports, so they do not tell. A
/// justified paragraph has gaps too, in place of the table of its line ends, which is counted.
fn may_have_gaps(paragraph: &ParagraphLayout, spec: &ParagraphSpec<'_>) -> bool {
    let spaced = |style: &TextStyle| {
        [style.letter_spacing, style.word_spacing]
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
/// glyph per glyph and a run record per line run of its kept lines, the
/// text, a description per span and a face, and the fills its spans have of their own, which
/// are also held beside it to tell whose painting it is: at most one for each. A line run is
/// painted in pieces where its spans differ in fill, which the paragraph does not know: at
/// most one more for each span after the first.
fn painted_bytes(paragraph: &ParagraphLayout, glyphs: usize, line_runs: usize) -> usize {
    use crate::display_list::{
        FontFace, GlyphFill, OwnFill, RunData, ShapedGlyph, SpanDescription,
    };
    let spans = paragraph.shaping.spans.len();
    size_of::<SharedPainting>()
        + size_of::<ShapedParagraph>()
        + 4 * size_of::<usize>()
        + glyphs * size_of::<ShapedGlyph>()
        + (line_runs + spans.saturating_sub(1)) * size_of::<RunData>()
        + paragraph.shaping.text.len()
        + spans * (size_of::<SpanDescription>() + size_of::<GlyphFill>())
        + spans * (size_of::<Option<OwnFill>>() + size_of::<SpanFill>())
        + size_of::<FontFace>()
}

struct Entry {
    key: ShapeKey,
    /// Laid out and validated; its layout is shared.
    paragraph: ParagraphLayout,
    /// [`held_bytes`] of the paragraph and the key's bytes.
    bytes: usize,
}

impl Entry {
    /// Whether it is a layout of the text of `spec`, shaped as `spec` says.
    fn holds_text(&self, spec: &ParagraphSpec<'_>) -> bool {
        self.key.text.matches(spec, &self.paragraph.shaping.text)
    }
}

/// The laid-out paragraphs of one [`TextContext`](crate::TextContext), valid
/// for one generation of its font collection.
///
/// Both tables are keyed by [`Slots`] under the `lru` crate's randomly
/// seeded hasher, so text an application shows cannot choose colliding
/// buckets. A text whose hash a kept one has is kept by its whole spec, so it is found in
/// the box it was laid out in alone; two specs of one hash replace each other. Either costs
/// a shaping and nothing else, since a found entry is compared with the spec.
pub(crate) struct ShapeCache {
    /// The collection generation the entries were shaped at.
    generation: u64,
    entries: LruCache<u64, Entry>,
    bytes: usize,
    /// Hashes of texts shaped once and of layouts made once and not kept, the least recently
    /// seen forgotten first, each with whether it is still remembered. Grown
    /// as hashes come, so a context that lays out a few paragraphs holds room
    /// for a few; its capacity is the bound, so at the bound a new hash takes
    /// the node of a forgotten one instead of freeing it and allocating
    /// another. A hash found again is forgotten in place, as the least
    /// recently seen, so its node is the next one taken.
    seen: LruCache<u64, bool>,
    bounds: ShapeCacheBounds,
}

/// How much a [`ShapeCache`] keeps: [`MAX_ENTRIES`], [`MAX_BYTES`] and
/// [`SEEN`] unless a test sets smaller ones.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapeCacheBounds {
    pub(crate) entries: usize,
    pub(crate) bytes: usize,
    pub(crate) seen: usize,
}

impl Default for ShapeCacheBounds {
    fn default() -> Self {
        Self {
            entries: MAX_ENTRIES,
            bytes: MAX_BYTES,
            seen: SEEN,
        }
    }
}

impl Default for ShapeCache {
    fn default() -> Self {
        Self {
            generation: 0,
            entries: LruCache::unbounded(),
            bytes: 0,
            seen: seen_table(SEEN),
            bounds: ShapeCacheBounds::default(),
        }
    }
}

impl ShapeCache {
    /// What is held of the paragraph `spec` names, laid out at `generation`, and the slots
    /// [`offer`](Self::offer) may keep it in once it is laid out.
    ///
    /// A generation other than the entries' drops them all first: a face
    /// registered since may shape the same text differently. A paragraph kept after a
    /// registration that came while it was shaped carries the generation read before it,
    /// and the next call drops it with the rest.
    pub(super) fn find(&mut self, generation: u64, spec: &ParagraphSpec<'_>) -> (Slots, Held) {
        self.retire_older_than(generation);
        let slots = Slots::of(spec);
        (slots, self.held(slots, spec))
    }

    fn held(&mut self, slots: Slots, spec: &ParagraphSpec<'_>) -> Held {
        let (rules, within) = (LineRules::of(spec), BoxSides::of(spec));
        // Most texts are laid out one way, and are kept as their text alone.
        let near = match self.entries.get_mut(&slots.text) {
            Some(entry) if entry.holds_text(spec) => {
                let kept = entry.paragraph.share();
                if entry.key.rules != rules {
                    Held::ByOtherRules(kept)
                } else if entry.key.within != within {
                    Held::InAnotherBox(kept)
                } else {
                    return Held::Paragraph(kept);
                }
            }
            _ => Held::Nothing,
        };
        if let Some(entry) = self.entries.get_mut(&slots.spec)
            && entry.key.rules == rules
            && entry.key.within == within
            && entry.holds_text(spec)
        {
            let paragraph = entry.paragraph.share();
            self.keep_text_longest(slots);
            return Held::Paragraph(paragraph);
        }
        near
    }

    /// Offers `paragraph`, just laid out from `spec` and validated, for one of `slots`:
    /// `shaped` where its text was shaped for it. A text is kept the second time it is
    /// shaped, and a further layout of a kept one the second time it is laid out so,
    /// within the bounds, evicting the least recently used; the paragraph's layout is
    /// then shared with the cache.
    pub(super) fn offer(
        &mut self,
        slots: Slots,
        spec: &ParagraphSpec<'_>,
        shaped: bool,
        paragraph: &mut ParagraphLayout,
    ) {
        if self.bounds.entries == 0 || self.bounds.seen == 0 {
            return;
        }
        if !self.remember(if shaped { slots.text } else { slots.spec }) {
            return;
        }
        paragraph.stand();
        let paragraph_bytes = held_bytes(paragraph, spec);
        let entry_cap = MAX_ENTRY_BYTES.min(self.bounds.bytes);
        if paragraph_bytes > entry_cap {
            return;
        }
        let bytes = paragraph_bytes.saturating_add(key_bytes(spec));
        if bytes > entry_cap {
            return;
        }
        let key = ShapeKey::of(spec);
        // What is shared serves no later text.
        paragraph.fit();
        let paragraph = paragraph.share();
        // `held` found nothing for this spec, so what stands in its slot is another's of its hash.
        if let Some(replaced) = self.entries.pop(&slots.spec) {
            self.release(&replaced);
        }
        while self.entries.len() >= self.bounds.entries
            || self.bytes.saturating_add(bytes) > self.bounds.bytes
        {
            let Some((_, oldest)) = self.entries.pop_lru() else {
                break;
            };
            self.release(&oldest);
        }
        // Read after the room is made: where that took the text's own entry, this layout is
        // the one its others are found by.
        let slot = if self.entries.contains(&slots.text) {
            slots.spec
        } else {
            slots.text
        };
        self.bytes += bytes;
        self.entries.put(
            slot,
            Entry {
                key,
                paragraph,
                bytes,
            },
        );
        self.keep_text_longest(slots);
    }

    /// Has the text's own entry leave after every other layout of it: they are looked for by
    /// it, and the text is shaped again without it.
    fn keep_text_longest(&mut self, slots: Slots) {
        self.entries.promote(&slots.text);
    }

    /// Whether `hash` was seen since it was last forgotten, forgetting it if
    /// so, its node kept for the next new hash; otherwise it is remembered,
    /// the least recently seen hash forgotten at the bound.
    fn remember(&mut self, hash: u64) -> bool {
        let Some(remembered) = self.seen.peek_mut(&hash) else {
            self.seen.put(hash, true);
            return false;
        };
        let found = *remembered;
        *remembered = !found;
        if found {
            self.seen.demote(&hash);
        } else {
            self.seen.promote(&hash);
        }
        found
    }

    /// Keeps at most what `bounds` allows from now on, dropping every kept
    /// paragraph and remembered hash.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn bound(&mut self, bounds: ShapeCacheBounds) {
        self.clear();
        self.seen = seen_table(bounds.seen);
        self.bounds = bounds;
    }

    /// How many bytes the kept paragraphs are counted for.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    /// Drops every kept paragraph.
    pub(crate) fn drop_kept(&mut self) {
        self.entries.clear();
        self.bytes = 0;
    }

    /// Drops every kept paragraph and remembered hash.
    pub(crate) fn clear(&mut self) {
        self.drop_kept();
        self.seen.clear();
    }

    fn retire_older_than(&mut self, generation: u64) {
        if generation != self.generation {
            self.clear();
            self.generation = generation;
        }
    }

    /// Takes `entry`'s bytes off the count.
    fn release(&mut self, entry: &Entry) {
        self.bytes -= entry.bytes;
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::TextDirection;

    use super::{ParagraphSpec, ShapeCache, ShapeCacheBounds, ShapeKey, TextKey, key_bytes};
    use crate::display_list::PlacedGradient;
    use crate::styling::{Color, ColorStop, Gradient, LinearGradient};
    use crate::typography::{FontWeight, TextAlign, TextOverflow, TextStyle};

    fn spec(spans: &[(String, Option<TextStyle>)]) -> ParagraphSpec<'_> {
        ParagraphSpec {
            spans,
            default_style: None,
            font_size: 16.0,
            font_weight_adjustment: 0,
            max_width: Some(400.0),
            min_width: 0.0,
            text_align: TextAlign::Start,
            line_height: None,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: true,
            overflow: TextOverflow::Visible,
            max_height: None,
        }
    }

    fn spans(texts: &[&str]) -> Vec<(String, Option<TextStyle>)> {
        texts
            .iter()
            .map(|text| ((*text).to_owned(), None))
            .collect()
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
            size_of::<ShapeKey>(),
            "a key over the shaping's text counts none"
        );
        assert_eq!(
            key_bytes(&spec(&kept)),
            size_of::<ShapeKey>() + 2 * size_of::<(usize, Option<TextStyle>)>(),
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
        let family = |name: &str| TextStyle {
            font_family: Some(name.into()),
            ..TextStyle::default()
        };
        let default_style = family("Inter");
        let kept = vec![("Some words".to_owned(), Some(family("Mono")))];
        let spec = ParagraphSpec {
            default_style: Some(&default_style),
            ..spec(&kept)
        };
        assert_eq!(
            key_bytes(&spec),
            size_of::<ShapeKey>() + "Inter".len() + "Mono".len()
        );
        let gradient = LinearGradient::horizontal([Color::RED, Color::GREEN, Color::BLUE]);
        let of_key = size_of::<Gradient>() + 3 * size_of::<ColorStop>();
        let placed = size_of::<PlacedGradient>();
        let style = TextStyle::new().with_gradient(gradient);
        let filled = vec![("Some words".to_owned(), Some(style.clone()))];
        assert_eq!(
            key_bytes(&self::spec(&filled)),
            size_of::<ShapeKey>() + of_key + placed,
            "a gradient is the key's and, laid over the text, the kept painting's"
        );
        let words = ["Some ", "more ", "words"];
        let sharing = words.map(|word| (word.to_owned(), Some(style.clone())));
        let spec = ParagraphSpec {
            default_style: Some(&style),
            ..self::spec(&sharing)
        };
        assert_eq!(
            key_bytes(&spec),
            size_of::<ShapeKey>()
                + 3 * size_of::<(usize, Option<TextStyle>)>()
                + of_key
                + 4 * placed,
            "the key holds one for the spans that share it, the painting one for each"
        );
    }

    /// The remembered hashes hold their bound and no more, the least
    /// recently seen forgotten first, a hash seen again forgotten as it is
    /// found; their capacity is the bound, so that a hash past it takes the
    /// forgotten one's node.
    #[test]
    fn the_seen_hashes_forget_the_least_recently_seen_at_their_bound() {
        let mut cache = ShapeCache::default();
        assert_eq!(cache.seen.cap().get(), super::SEEN);
        assert_eq!(cache.seen.len(), 0, "no room is taken up front");
        cache.bound(ShapeCacheBounds {
            seen: 3,
            ..ShapeCacheBounds::default()
        });
        assert_eq!(cache.seen.cap().get(), 3);
        for hash in 1..=4 {
            assert!(!cache.remember(hash), "{hash} is new");
        }
        assert_eq!(cache.seen.len(), 3);
        assert!(!cache.remember(1), "1 was forgotten for 4");
        assert!(cache.remember(3), "3 is remembered");
        assert!(!cache.remember(3), "3 was forgotten when it was found");
    }

    /// A hash found again is forgotten but keeps its node, as the least
    /// recently seen, so a new hash at the bound takes that node and not a
    /// remembered hash's, and a table at its bound asks the heap for nothing
    /// however many hashes are found. A forgotten hash seen again before its
    /// node is taken is remembered as the most recently seen.
    #[test]
    fn a_found_hash_leaves_its_node_to_the_next_new_hash() {
        let mut cache = ShapeCache::default();
        cache.bound(ShapeCacheBounds {
            seen: 3,
            ..ShapeCacheBounds::default()
        });
        for hash in 1..=3 {
            assert!(!cache.remember(hash), "{hash} is new");
        }
        assert!(cache.remember(2), "2 is remembered");
        assert_eq!(cache.seen.len(), 3, "2's node is kept");
        assert!(!cache.remember(4), "4 is new");
        assert_eq!(cache.seen.len(), 3);
        assert!(cache.remember(1), "4 took 2's node, not 1's");
        assert!(!cache.remember(1), "1 was forgotten when it was found");
        assert!(!cache.remember(5), "5 is new");
        assert!(
            cache.remember(1),
            "1 is remembered again, after 5's node was taken"
        );
        assert!(
            !cache.remember(3),
            "3 was the least recently seen when 5 came"
        );
    }

    /// A spec whose spans differ from the key's in their text, their
    /// boundaries, their count or their style does not match it over the
    /// key's shaping, though its text may be that shaping's.
    #[test]
    fn a_key_matches_only_its_own_spans() {
        let kept = spans(&["Some ", "words"]);
        let key = TextKey::of(&spec(&kept));
        let bold = TextStyle {
            font_weight: Some(FontWeight::W700),
            ..TextStyle::default()
        };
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
}
