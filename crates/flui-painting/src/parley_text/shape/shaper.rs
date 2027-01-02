//! Shaping a paragraph on a [`TextContext`], and laying it out again from an earlier layout.

use std::borrow::Cow;
use std::ops::Range;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, OnceLock};

use flui_foundation::TextDirection;
use parley::style::{FontFeatures, FontWeight, LineHeight, OverflowWrap, StyleProperty};
use parley::{Alignment, AlignmentOptions, BaseDirection, LineBreakOverrideFn};
use smallvec::SmallVec;

use super::balance::{balanced_width, is_balanced};
use super::bold_advance::{BoldAdvance, bold_advances};
use super::breaking::{
    WrappedLines, allocated, break_above, break_width, line_limit, placing_alignment,
};
use super::cutting::Cutting;
use super::family::{family, holds_exactly};
use super::hyphen::{Hyphenated, fit_hyphens, narrowest_with_hyphens};
use super::kept_lines::KeptLines;
use super::label::{Label, MOST_TEXT};
use super::line_boxes::LineBoxes;
use super::shifted::SpanShift;
use super::spec::{set_one_line_box, sets_closer, validate_request};
use super::style_properties::{Strut, adjusted_weight, locale, properties};
use super::validity::{validate_items, validate_lines};
use super::widths::ReflowOutcome;
use super::{NoBrush, ParagraphLayout, ParagraphSpec, ShapedSpan, ShapingBuffers};
use crate::display_list::ShapedFamily;
use crate::parley_text::breaks::{BreakHints, Breaks};
use crate::parley_text::indent::Indent;
use crate::parley_text::inline_box;
use crate::parley_text::shape_cache::{CacheLookup, ParagraphOrigin, Shaping};
use crate::parley_text::stable_widths::{StableWidths, break_lines};
use crate::text_boundaries::Dictionaries;
use crate::text_layout::{SPARE_SPAN_TEXT, TextContext, TextLayoutError};
use crate::typography::{
    FontStyle, Hyphens, SharedText, TextAlign, TextIndent, TextOverflow, TextStyle, TextWrap,
};

/// What stands for the text an ellipsis leaves out, in every script.
static ELLIPSIS: LazyLock<SharedText> = LazyLock::new(|| "…".into());

/// What an earlier shaping leaves the next one.
pub(crate) enum ReusableShaping {
    /// The buffers of a layout, to shape into.
    Buffers(ShapingBuffers),
    /// The shaping of a layout, of the text and settings the next one has but for its box and on the
    /// same fonts, to break into lines there.
    Shaping(ParagraphLayout),
}

/// What a layout is asked for, which says how its lines are held (ADR-0533 §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Purpose {
    /// To answer a question, or for a text whose next box may well break it.
    Measure,
    /// To stand in its box and be painted there.
    Commit,
}

/// What a paragraph is laid out from.
pub(super) enum Start {
    /// Its spans, to be shaped: into the buffers of a layout of others, where one is given.
    Spans {
        room: Option<Arc<Shaping>>,
        /// Whether they were shaped before into a label, which a box or its rules need the lines of.
        again: bool,
    },
    /// A layout of it in another box.
    Lines(ParagraphLayout),
    /// A layout of its text whose lines are ended or placed by other rules than its own, or
    /// around boxes of other sizes, so that it takes the shaping alone.
    Shaping(ParagraphLayout),
}

impl Start {
    /// The spans of a label that does not answer.
    const AGAIN: Self = Self::Spans {
        room: None,
        again: true,
    };

    pub(super) fn spans(room: Option<Arc<Shaping>>) -> Self {
        Self::Spans { room, again: false }
    }

    /// What `paragraph` is laid out from, given `before`.
    pub(super) fn of(paragraph: &ParagraphSpec<'_>, before: Option<ReusableShaping>) -> Self {
        match before {
            Some(ReusableShaping::Shaping(layout)) if layout.holds_whole(paragraph) => {
                if layout.is_label() {
                    Self::AGAIN
                } else if layout.has_the_boxes(paragraph.inline_boxes) {
                    Self::Lines(layout)
                } else {
                    Self::Shaping(layout)
                }
            }
            Some(ReusableShaping::Shaping(layout)) => Self::spans(Some(layout.shaping)),
            Some(ReusableShaping::Buffers(buffers)) => Self::spans(Some(buffers.0)),
            None => Self::spans(None),
        }
    }
}

impl TextContext {
    /// Shapes and line-breaks `paragraph` on this context's fonts.
    pub fn shape(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        self.relayout(paragraph, None, Purpose::Measure)
    }

    /// [`shape`](Self::shape), given `before`: a layout the caller no longer reads.
    ///
    /// A box changes only where the lines break and what an ellipsis stands
    /// for, so a [`ReusableShaping::Shaping`] is broken into lines at the new width instead of
    /// the spans being shaped again (but those of a label
    /// that does not know where its lines end), as Skia's paragraph breaks its shaped runs
    /// again at a new width, and keeps its lines where that width is one of
    /// their [`StableWidths`]; a shaping the shape cache still holds is copied
    /// first, which costs far less than shaping it. A layout of other spans gives its
    /// buffers to the shaping. A text the shape
    /// cache holds in another box, or with its lines ended and placed by other rules, is
    /// laid out from there the same way.
    pub(crate) fn relayout(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<ReusableShaping>,
        purpose: Purpose,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        let paragraph = &paragraph.in_the_height_it_reads();
        // A paragraph laid out before from the same spec, on the same fonts,
        // shares that layout (`shape_cache`).
        let generation = self.fonts().generation();
        self.prepared.retire_older_than(generation);
        let (slots, cache_lookup) = self.shape_cache.find(generation, paragraph);
        let (min_width, max_width) = (paragraph.min_width, paragraph.max_width);
        let before = match before {
            // Left by a measurement in another box, or in one the cache has let go of since.
            Some(ReusableShaping::Shaping(mut label))
                if label.is_label()
                    && label.holds_whole(paragraph)
                    && !matches!(cache_lookup, CacheLookup::Paragraph(_)) =>
            {
                match label.move_to_box(min_width, max_width, paragraph.max_height) {
                    ReflowOutcome::Nothing => return Ok(label),
                    ReflowOutcome::Lines => {
                        self.shape_cache.offer(
                            slots,
                            paragraph,
                            ParagraphOrigin::Moved,
                            &mut label,
                        );
                        return Ok(label);
                    }
                    ReflowOutcome::Unknown => {}
                }
                Some(ReusableShaping::Shaping(label))
            }
            before => before,
        };
        let (start, paragraph_origin) = match (Start::of(paragraph, before), cache_lookup) {
            // Its own lines answer every box, and the label alone may be shaped again for the next.
            (start @ Start::Lines(_), CacheLookup::Paragraph(kept))
                if kept.is_label() && !self.shape_cache.has_lines_of(slots, paragraph) =>
            {
                return self.lay_out(paragraph, start, purpose);
            }
            (_, CacheLookup::Paragraph(kept)) => return Ok(kept),
            (start @ Start::Spans { .. }, CacheLookup::Nothing) => (start, ParagraphOrigin::Shaped),
            (Start::Spans { .. }, CacheLookup::InAnotherBox(mut kept)) => {
                match kept.move_to_box(min_width, max_width, paragraph.max_height) {
                    // The cache holds these lines as they are.
                    ReflowOutcome::Nothing => return Ok(kept),
                    ReflowOutcome::Lines => {
                        self.shape_cache
                            .offer(slots, paragraph, ParagraphOrigin::Moved, &mut kept);
                        return Ok(kept);
                    }
                    ReflowOutcome::Unknown if kept.is_label() => {
                        (Start::AGAIN, ParagraphOrigin::ShapedAgain)
                    }
                    ReflowOutcome::Unknown => (Start::Lines(kept), ParagraphOrigin::Moved),
                }
            }
            // Its letters are shaped alone.
            (Start::Spans { .. }, CacheLookup::ByOtherRules(kept)) if kept.breaks_itself() => {
                (Start::spans(None), ParagraphOrigin::ShapedAgain)
            }
            (Start::Spans { .. }, CacheLookup::ByOtherRules(kept)) if kept.is_label() => {
                (Start::AGAIN, ParagraphOrigin::ShapedAgain)
            }
            (Start::Spans { .. }, CacheLookup::ByOtherRules(kept)) => {
                (Start::Shaping(kept), ParagraphOrigin::Moved)
            }
            (start, _) => (start, ParagraphOrigin::Moved),
        };
        let mut layout = match self.in_a_known_style(paragraph, &start, purpose) {
            Some(label) => label,
            None => self.lay_out(paragraph, start, purpose)?,
        };
        self.shape_cache
            .offer(slots, paragraph, paragraph_origin, &mut layout);
        Ok(layout)
    }

    /// `paragraph` as a label in a style that another text was set in, where it is to be shaped and a
    /// label is all it needs ([`PreparedStyles`](super::PreparedStyles)).
    fn in_a_known_style(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        start: &Start,
        purpose: Purpose,
    ) -> Option<ParagraphLayout> {
        // A label shaped again is asked for its lines, and a text measured in the buffers of the last one
        // leaves them to the next.
        let is_new = matches!(start, Start::Spans { room, again: false }
            if room.as_ref().is_none_or(|room| room.is_label()));
        let label = (is_new && purpose == Purpose::Commit)
            .then(|| self.prepared.set(paragraph))
            .flatten()?;
        #[cfg(any(test, feature = "testing"))]
        {
            self.shaped += 1;
        }
        Some(label)
    }

    /// [`relayout`](Self::relayout) of a paragraph that no other shares, a block of a
    /// text laid out in blocks: it is neither looked for among the kept paragraphs
    /// nor offered to them, so typing in a long text pushes no label out.
    pub(crate) fn relayout_unshared(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        before: Option<ReusableShaping>,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        validate_request(paragraph)?;
        let paragraph = &paragraph.in_the_height_it_reads();
        self.lay_out(paragraph, Start::of(paragraph, before), Purpose::Measure)
    }

    /// Lays out `paragraph`, a valid request, from `start`.
    pub(super) fn lay_out(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        start: Start,
        purpose: Purpose,
    ) -> Result<ParagraphLayout, TextLayoutError> {
        let box_width = break_width(paragraph.max_width);
        let mut broken = None;
        let mut cutting = None;
        let shaped_anew = matches!(start, Start::Spans { .. });
        // Whether the boxes in the text have other sizes than the layout this one is made from has,
        // and the ellipsis that one is cut beside.
        let (mut has_new_boxes, mut ellipsis) = (false, None);
        // How many lines of the layout this one is made from end inside a word.
        let mut parted = 0;
        // Whether the text has had more than one line that stand in no layout.
        let mut was_counted = false;
        let mut shaping = match start {
            Start::Spans { room, again } => {
                let mut shaping = self.shape_spans(paragraph, room, purpose)?;
                if again {
                    Arc::make_mut(&mut shaping).has_broken = true;
                }
                shaping
            }
            Start::Lines(before) => {
                // Counted lines stand in no layout: this one was broken at a width before theirs.
                broken = Some((before.stable_widths, before.counted_lines.is_none()));
                was_counted = before
                    .counted_lines
                    .as_ref()
                    .is_some_and(|counted| counted.total > 1);
                cutting = before.cutting;
                parted = before.shaping.words_parted();
                before.shaping
            }
            Start::Shaping(kept) => {
                let ParagraphLayout {
                    shaping: mut held,
                    cutting: kept_cutting,
                    ..
                } = kept;
                parted = held.words_parted();
                let shaped = Arc::make_mut(&mut held);
                if paragraph.overflow.is_ellipsis() && kept_cutting.is_none() {
                    // Read without the units an ellipsis may hide.
                    shaped.ends = OnceLock::new();
                }
                has_new_boxes = shaped.take_boxes(paragraph.inline_boxes)?;
                // The same text is cut beside the same ellipsis.
                ellipsis = kept_cutting.map(|cutting| (cutting.ellipsis, cutting.ellipsis_width));
                // As `shape_spans` leaves it.
                let layout = shaped.layout_mut();
                layout.set_alignment(Alignment::Start, AlignmentOptions::default());
                // Wrapped lines are broken where they are cut, and what the cut reads of them
                // before is the same of any lines.
                if paragraph.ends_lines_at_breaks_alone() || !paragraph.overflow.is_ellipsis() {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.rebroken += 1;
                    }
                    layout.break_all_lines(paragraph.shaped_width());
                }
                held
            }
        };
        if paragraph.overflow.is_ellipsis() && cutting.is_none() {
            let (ellipsis, width) = match ellipsis {
                Some(ellipsis) => ellipsis,
                None => self.ellipsis(paragraph)?,
            };
            cutting = Some(Box::new(Cutting::new(paragraph, &shaping, ellipsis, width)));
        }
        // One that others share stays with them as it is.
        let is_own = Arc::strong_count(&shaping) == 1;
        let shaped = Arc::make_mut(&mut shaping);
        // `before` was aligned as `paragraph` is, which the alignment below sets
        // again for the new lines.
        let alignment = placing_alignment(shaped.is_rtl(), paragraph);
        let justified = alignment == Some(Alignment::Justify);
        // The width the lines are broken at in the end.
        let mut broken_at = if cutting.is_some() {
            box_width
        } else {
            break_width(paragraph.shaped_width())
        };
        let kept = if let Some(cutting) = &mut cutting {
            let max_lines = line_limit(paragraph.max_lines);
            let (text, breaks) = (shaped.text.clone(), shaped.breaks.clone());
            let text = Hyphenated {
                text: &text,
                breaks: &breaks,
            };
            cutting.set_height(paragraph.max_height);
            let hard = cutting.cut_hard_lines(shaped.laid_out(), text.text, box_width, max_lines);
            #[cfg(any(test, feature = "testing"))]
            {
                self.rebroken += u64::from(hard.is_none() && !shaped_anew);
            }
            let mut lines = hard.unwrap_or_else(|| {
                let layout = shaped.layout_mut();
                cutting.break_lines(layout, text, box_width, max_lines, justified)
            });
            let stable_widths = lines.stable(box_width);
            let left_out = lines.total > lines.kept || cutting.hides();
            if !cutting.is_hard() && is_balanced(paragraph.wrap, lines.total, left_out) {
                broken_at = balanced_width(shaped, box_width);
                let layout = shaped.layout_mut();
                lines = cutting.break_lines(layout, text, broken_at, max_lines, justified);
            }
            WrappedLines {
                count: lines.kept,
                dropped: lines.total > lines.kept,
                reach: lines.reach,
                text: cutting.kept_text(text.text, &lines),
                stable_widths,
            }
        } else {
            let width = broken_at;
            let placed = broken
                .as_mut()
                .is_some_and(|(stable_widths, placed)| *placed && stable_widths.move_to(width));
            let stable_widths = match broken {
                None => StableWidths::of(shaped.laid_out(), width),
                Some((stable_widths, _)) if placed => stable_widths,
                Some((stable_widths, _)) => {
                    #[cfg(any(test, feature = "testing"))]
                    {
                        self.rebroken += 1;
                    }
                    let steps_back = shaped.steps_back();
                    let (layout, em) = (shaped.layout_mut(), paragraph.font_size);
                    break_lines(layout, stable_widths, width, em, steps_back)
                }
            };
            let (text, breaks) = (shaped.text.clone(), shaped.breaks.clone());
            let of = Hyphenated {
                text: &text,
                breaks: &breaks,
            };
            // The widths beside this one were tried with no hyphen on a line.
            let stable_widths = if fit_hyphens(shaped.layout_mut(), of, width, usize::MAX, None) {
                StableWidths::only(width)
            } else {
                stable_widths
            };
            let lines = shaped.laid_out().len();
            let left_out = line_limit(paragraph.max_lines).is_some_and(|limit| lines > limit.get());
            if is_balanced(paragraph.wrap, lines, left_out) {
                broken_at = balanced_width(shaped, width);
                break_above(shaped.layout_mut(), of, broken_at, usize::MAX, None);
            }
            WrappedLines::of(
                paragraph,
                shaped,
                (width, broken_at),
                stable_widths,
                justified,
            )
        };
        let wraps = paragraph.wrap.wraps() && cutting.is_none();
        let alignment_width = allocated(paragraph.min_width, box_width, kept.reach, wraps);
        // Lines that end at hard breaks alone are cut where they are placed by the text they
        // show, and stay where the shaping put them.
        if let Some(alignment) = alignment
            && !cutting.as_ref().is_some_and(|cutting| cutting.is_hard())
        {
            // A cut line runs on to its hard break; one the box has whole is broken as the others are.
            let above = match &cutting {
                Some(cutting) if !cutting.lines.is_empty() => kept.count - cutting.lines.len(),
                _ => usize::MAX,
            };
            let aligned = Some((alignment, alignment_width));
            let (text, breaks) = (shaped.text.clone(), shaped.breaks.clone());
            let of = Hyphenated {
                text: &text,
                breaks: &breaks,
            };
            break_above(shaped.layout_mut(), of, broken_at, above, aligned);
            #[cfg(any(test, feature = "testing"))]
            {
                self.rebroken += 1;
            }
        }
        let line_height = paragraph.line_height.unwrap_or(paragraph.font_size * 1.2);
        let cuts = cutting.as_ref().map_or(&[][..], |cutting| &cutting.lines);
        let mut lines = KeptLines::of(shaped.laid_out(), kept.count, cuts, kept.reach, line_height);
        if justified {
            lines = lines.justified(shaped.laid_out(), shaped.hyphenated(), cuts);
        }
        let layout = shaped.laid_out();
        lines = lines.at_the_foot_of_the_text(layout, cuts, || match &cutting {
            Some(cutting) => cutting.boxes.clone(),
            None => LineBoxes::of(paragraph, layout, &shaped.spans),
        });
        // Its lines may be others than the ones the box was found of.
        shaped.ink = OnceLock::new();
        // A line edge shapes the clusters beside it anew, a mark away from its letter among them.
        shaped.overhang = OnceLock::new();
        shaped.has_broken |= shaped.laid_out().len() > 1;
        let mut layout = ParagraphLayout {
            shaping,
            lent: None,
            lines,
            alignment_width,
            alignment,
            max_lines: line_limit(paragraph.max_lines),
            wrap: paragraph.wrap,
            cutting,
            dropped: kept.dropped,
            stands_as_lent: false,
            kept_text: kept.text,
            placed: OnceLock::new(),
            stable_widths: kept.stable_widths,
            counted_lines: None,
            read: AtomicBool::new(false),
        };
        validate_lines(&layout)?;
        if shaped_anew || has_new_boxes {
            validate_items(&layout)?;
        }
        let shaped = Arc::make_mut(&mut layout.shaping);
        shaped.has_broken |= was_counted;
        let stands = is_own
            && purpose == Purpose::Commit
            && shaped.room == 0
            && !shaped.has_broken
            && shaped.text.len() <= MOST_TEXT;
        let label = stands
            .then(|| Label::of(paragraph, shaped.laid_out(), &shaped.text))
            .flatten();
        let spare = match label {
            Some(label) => shaped.hold(label),
            None if shaped_anew && shaped.room == 0 => shaped.fit(),
            None => {
                shaped.lines_moved(parted);
                None
            }
        };
        // One long text's buffers do not stay held.
        if shaped_anew && spare.is_some() && shaped.text.len() <= SPARE_SPAN_TEXT {
            self.working_layout = spare;
        }
        if shaped_anew {
            let host_han = self.fonts.host_han();
            self.prepared
                .learn(&mut self.font_ctx, host_han, paragraph, &layout);
        }
        Ok(layout)
    }

    /// The ellipsis that cuts `paragraph` and how wide it is: a paragraph of its own, in the
    /// paragraph's own style, which every text of that style shares through the shape cache.
    pub(super) fn ellipsis(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
    ) -> Result<(Arc<Shaping>, f32), TextLayoutError> {
        let ellipsis = self.shape(&ParagraphSpec {
            spans: &[(SharedText::clone(&ELLIPSIS), None)],
            inline_boxes: &[],
            max_width: None,
            min_width: 0.0,
            max_height: None,
            text_align: TextAlign::Left,
            direction: TextDirection::Ltr,
            max_lines: None,
            wrap: TextWrap::NoWrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: crate::typography::WordBreak::Normal,
            indent: TextIndent::None,
            ..*paragraph
        })?;
        let width = ellipsis.reach();
        Ok((Arc::clone(&ellipsis.shaping), width))
    }

    /// Shapes `paragraph`'s spans. Lines that an ellipsis cuts, or that end at hard breaks
    /// alone, are left as long as the text makes them.
    ///
    /// A run painted with synthetic bold (painting ARCHITECTURE, mapping
    /// decision 10) advances each cluster by the width its outline grows, so
    /// emboldened glyphs keep the face's side bearings instead of crowding:
    /// the spans are shaped again with that width added to their letter
    /// spacing over each such run. Text no style asks to be SemiBold or
    /// heavier is shaped once.
    ///
    /// They are shaped into the buffers of `room` where nothing else holds them and they serve
    /// this text ([`Shaping::serves`]), and otherwise into the context's own, which
    /// [`lay_out`](Self::lay_out) takes back. A label has no buffers: the text that takes its place
    /// is one again out of the context's, but for one a measurement shapes, which gets buffers of its
    /// own and stays in them.
    pub(super) fn shape_spans(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        room: Option<Arc<Shaping>>,
        purpose: Purpose,
    ) -> Result<Arc<Shaping>, TextLayoutError> {
        #[cfg(any(test, feature = "testing"))]
        {
            self.shaped += 1;
        }
        self.cover(
            paragraph.spans,
            paragraph.default_style,
            paragraph.font_weight_adjustment,
        );
        // Nothing else holds it, so there is nothing to copy.
        let mut own = room
            .filter(|room| Arc::strong_count(room) == 1)
            .filter(|room| room.is_label() || room.serves(paragraph.spans));
        if let Some(own) = &mut own {
            let own = Arc::make_mut(own);
            // A changed text that is measured is laid out next, out of what that keeps of it.
            let grows_its_own = purpose == Purpose::Measure && own.serves(paragraph.spans);
            if !own.is_label() || grows_its_own {
                own.remember_room();
            }
        }
        let mut shaping = own.unwrap_or_else(|| {
            let layout = self.working_layout.take().unwrap_or_default();
            Arc::new(Shaping::over(layout))
        });
        let shaped = Arc::make_mut(&mut shaping);
        if shaped.is_label() && shaped.room == 0 {
            shaped.shape_in(self.working_layout.take().unwrap_or_default());
        }
        self.shape_spans_spaced(paragraph, &[], None, shaped)?;
        let advances = bold_advances(
            shaped.laid_out(),
            paragraph.spans,
            paragraph.default_style,
            paragraph.font_weight_adjustment,
        );
        if !advances.is_empty() {
            let breaks = Some(shaped.breaks.clone());
            self.shape_spans_spaced(paragraph, &advances, breaks, shaped)?;
        }
        Ok(shaping)
    }

    /// [`Self::shape_spans`] with each of `advances` set over its byte range, into `into`; its lines may
    /// end as `breaks` says where that is known.
    pub(super) fn shape_spans_spaced(
        &mut self,
        paragraph: &ParagraphSpec<'_>,
        advances: &[BoldAdvance],
        breaks: Option<Breaks>,
        into: &mut Shaping,
    ) -> Result<(), TextLayoutError> {
        let spans = paragraph.spans;
        let text = self.joined_text(spans);
        let breaks = breaks.unwrap_or_else(|| Breaks::of(paragraph, &text));
        let handed = one_break_per_crlf(&text);
        let break_hints = breaks.told_of(&handed);
        let overrides = line_break_overrides(break_hints, !paragraph.inline_boxes.is_empty());

        // Families are resolved against the collection before the builder
        // borrows it (`resolve_families`).
        // The properties go into the context's scratch, so a shaping allocates
        // for them only past what an earlier one grew it to.
        let mut style_scratch = emptied(std::mem::take(&mut self.style_scratch));
        let mut span_scratch = std::mem::take(&mut self.span_scratch);
        for style in paragraph
            .default_style
            .into_iter()
            .chain(spans.iter().filter_map(|(_, style)| style.as_ref()))
        {
            let listed = style.font_family_fallback().iter();
            for name in style.font_family().into_iter().chain(listed) {
                let name = &**name;
                self.fonts.report_missing_icon_face(name, || {
                    holds_exactly(&mut self.font_ctx.collection, name)
                });
            }
        }
        let host_han = self.fonts.host_han();
        let collection = &mut self.font_ctx.collection;
        let default_family = family(collection, None);
        let default_family_name = ShapedFamily::of(collection, paragraph.default_style);
        if let Some(style) = paragraph.default_style {
            properties(
                collection,
                style,
                None,
                paragraph.font_weight_adjustment,
                host_han,
                &mut style_scratch,
            );
        }
        let defaults_end = style_scratch.len();
        let default_span = shaped_span(
            0,
            default_family_name,
            paragraph.default_style,
            None,
            paragraph.font_weight_adjustment,
        );
        let mut start = 0;
        into.spans.clear();
        into.spans.reserve_exact(spans.len());
        for (span, style) in spans {
            let range = start..start + span.len();
            start = range.end;
            if let Some(style) = style {
                properties(
                    collection,
                    style,
                    paragraph.default_style,
                    paragraph.font_weight_adjustment,
                    host_han,
                    &mut style_scratch,
                );
            }
            let shaped = match style {
                Some(style) => {
                    let name = ShapedFamily::of(collection, Some(style));
                    shaped_span(
                        span.len(),
                        name,
                        Some(style),
                        paragraph.default_style,
                        paragraph.font_weight_adjustment,
                    )
                }
                None => ShapedSpan {
                    len: span.len(),
                    ..default_span.clone()
                },
            };
            into.spans.push(shaped);
            span_scratch.push((range, style_scratch.len()));
        }

        // Read before the builder borrows the fonts.
        let mut span_shifts: SmallVec<[(Range<usize>, SpanShift); 2]> = SmallVec::new();
        for (index, (_, style)) in spans.iter().enumerate() {
            let (style, default) = (style.as_ref(), paragraph.default_style);
            let size = shaped_size(style, paragraph);
            let adjustment = paragraph.font_weight_adjustment;
            let shifted_span = SpanShift::of(&mut self.font_ctx, style, default, size, adjustment);
            if let Some(span) = shifted_span {
                span_shifts.push((span_scratch[index].0.clone(), span));
            }
        }
        // Unquantized: the layout is in logical pixels, and Parley's
        // quantization would round ascent, descent and the leading halves to
        // whole logical pixels, which at a device scale other than 1 is not
        // the device grid. Metrics stay exact, and a baseline reaches the
        // device grid once, when it is placed (`(baseline * scale).round()`);
        // `tests/parley_metrics_oracle.rs` pins the agreement.
        let mut builder = self
            .layout_ctx
            .ranged_builder(&mut self.font_ctx, &handed, 1.0, false);
        builder.set_dictionary_provider(Dictionaries::for_lines_of(&handed));
        builder.set_line_break_override(overrides.as_deref());
        // The explicit direction is the paragraph's bidi base direction, as
        // SkParagraph's `TextDirection` is: Latin-first text under `Rtl` is
        // ordered as a right-to-left paragraph (mapping decision 12).
        builder.set_base_direction(match paragraph.direction {
            TextDirection::Ltr => BaseDirection::Ltr,
            TextDirection::Rtl => BaseDirection::Rtl,
        });
        // Flutter sizes a line by its runs alone; Parley starts every line with
        // the root span's box (CSS's strut, CSS 2 §10.8), so a root font no span
        // uses would make every line taller. The root therefore takes the first
        // text's box-shaping properties, whose box that text makes anyway, and
        // the root's own values of them are pushed back over the text after it,
        // so no later span inherits the first span's from the root. A paragraph
        // of one span pushes nothing more.
        let first_text = spans.iter().position(|(text, _)| !text.is_empty());
        let span_properties = |index: usize| {
            let begin = index
                .checked_sub(1)
                .map_or(defaults_end, |previous| span_scratch[previous].1);
            begin..span_scratch[index].1
        };
        let mut strut =
            first_text.map_or_default(|index| Strut::of(&style_scratch[span_properties(index)]));
        let tail = first_text.map_or(text.len(), |index| span_scratch[index].0.end)..text.len();
        let mut properties = style_scratch.drain(..);
        {
            let mut push_root = |property: StyleProperty<'_, NoBrush>| match strut.takes(&property)
            {
                true if !tail.is_empty() => builder.push(property, tail.clone()),
                true => {}
                false => builder.push_default(property),
            };
            push_root(default_family);
            push_root(StyleProperty::FontSize(paragraph.font_size));
            if let Some(language) = paragraph.language {
                push_root(locale(language, host_han));
            }
            if let Some(weight) = adjusted_weight(
                paragraph.default_style,
                None,
                paragraph.font_weight_adjustment,
            ) {
                push_root(StyleProperty::FontWeight(FontWeight::new(weight)));
            }
            // A word wider than the line breaks between its glyphs instead of
            // overflowing the line. `BreakWord` rather than `Anywhere`: the
            // min-content width stays the widest word (flui-painting
            // `ARCHITECTURE.md`, mapping decision 15).
            push_root(StyleProperty::OverflowWrap(OverflowWrap::BreakWord));
            // No explicit height is 1.2 em of each run's own size, so a larger
            // span grows its line box; an explicit height is one absolute line
            // box for the paragraph.
            push_root(StyleProperty::LineHeight(match paragraph.line_height {
                Some(height) => LineHeight::Absolute(height),
                None => LineHeight::FontSizeRelative(1.2),
            }));
            for property in properties.by_ref().take(defaults_end) {
                push_root(property);
            }
        }
        if !tail.is_empty() {
            for property in strut.unset_by_root() {
                builder.push(property, tail.clone());
            }
        }
        let mut taken = defaults_end;
        for (index, (range, end)) in span_scratch.drain(..).enumerate() {
            for property in properties.by_ref().take(end - taken) {
                if Some(index) == first_text && Strut::shapes_the_box(&property) {
                    builder.push_default(property);
                } else {
                    builder.push(property, range.clone());
                }
            }
            taken = end;
        }
        for (range, span) in span_shifts {
            for property in span.properties() {
                builder.push(property, range.clone());
            }
        }
        for advance in advances {
            builder.push(
                StyleProperty::LetterSpacing(advance.letter_spacing),
                advance.range.clone(),
            );
            if let Some(features) = &advance.features {
                builder.push(
                    StyleProperty::FontFeatures(FontFeatures::List(Cow::Borrowed(features))),
                    advance.range.clone(),
                );
            }
        }
        drop(properties);
        self.style_scratch = emptied(style_scratch);
        self.span_scratch = span_scratch;
        inline_box::push(&mut builder, paragraph.inline_boxes, &text);
        // It clears what the layout held, and allocates only past its capacity.
        builder.build_into(into.layout_mut(), &handed);
        let indent = Indent::of(paragraph, shaped_size(None, paragraph));
        into.stand_in(indent);
        // Reject overflow before the line breaker consumes derived advances.
        let widths = into.layout_mut().calculate_content_widths();
        if !widths.min.is_finite() || !widths.max.is_finite() {
            return Err(TextLayoutError::NonFiniteGeometry);
        }
        let of_text = (widths.min, widths.max);
        let of = Hyphenated {
            text: &text,
            breaks: &breaks,
        };
        let narrowest = narrowest_with_hyphens(into.layout_mut(), of, indent, of_text);
        into.layout_mut().break_all_lines(paragraph.shaped_width());
        into.forget();
        (into.text, into.breaks) = (text, breaks);
        into.language = paragraph.language;
        into.set_content_widths(indent.with_room((narrowest, widths.max)));
        into.set_closer = sets_closer(paragraph);
        into.one_line_box = set_one_line_box(paragraph);
        Ok(())
    }
}

/// The allocation of `properties`, empty, for properties that borrow of another paragraph.
///
/// A property is invariant over what it borrows, so the vector is collected again; the standard
/// library collects a vector into one of the same layout in place.
fn emptied<'to>(properties: Vec<StyleProperty<'_, NoBrush>>) -> Vec<StyleProperty<'to, NoBrush>> {
    properties.into_iter().map_while(|_| None).collect()
}

/// `text` as Parley is handed it: a CR directly before an LF becomes a
/// space, so CR LF breaks the line once, as a lone LF does, where Parley
/// breaks at the CR and again at the LF. The space is the CR's one byte, so
/// every byte offset into the layout (clusters, span lengths) still indexes
/// `text`; as trailing whitespace it adds nothing to the
/// line's width.
pub(super) fn one_break_per_crlf(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", " \n"))
    } else {
        Cow::Borrowed(text)
    }
}

/// The size a span of `paragraph` styled `style` is set at.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a style's f64 size narrows to the f32 it is shaped at"
)]
pub(super) fn shaped_size(style: Option<&TextStyle>, paragraph: &ParagraphSpec<'_>) -> f32 {
    let set = |style: Option<&TextStyle>| style.and_then(TextStyle::font_size);
    set(style)
        .or_else(|| set(paragraph.default_style))
        .map_or(paragraph.font_size, |size| size as f32)
}

/// What a span of `len` bytes styled `style` in `family` was shaped with.
pub(super) fn shaped_span(
    len: usize,
    family: ShapedFamily,
    style: Option<&TextStyle>,
    default: Option<&TextStyle>,
    adjustment: i32,
) -> ShapedSpan {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a style's f64 size narrows to the f32 it is shaped at"
    )]
    ShapedSpan {
        len,
        family,
        weight: adjusted_weight(style, default, adjustment).unwrap_or_else(|| {
            style
                .and_then(TextStyle::font_weight)
                .map_or(400.0, |weight| f32::from(weight.value()))
        }),
        italic: style
            .and_then(TextStyle::font_style)
            .is_some_and(|font_style| font_style == FontStyle::Italic),
        size: style.and_then(TextStyle::font_size).map(|size| size as f32),
    }
}

/// What Parley asks at each pair of characters whether a line may end between them: `break_hints`
/// first, and beside a box, where the text `has_boxes`, UAX #14 for its U+FFFC, since Parley's own
/// answer for a box is a break on each side whatever stands there. `None` where neither says
/// anything.
fn line_break_overrides(
    break_hints: Option<BreakHints>,
    has_boxes: bool,
) -> Option<Box<LineBreakOverrideFn>> {
    let beside_a_box = inline_box::breaks_beside_an_object;
    match (break_hints, has_boxes) {
        (None, false) => None,
        (None, true) => Some(Box::new(beside_a_box)),
        (Some(break_hints), false) => Some(Box::new(move |_| break_hints.answer())),
        (Some(break_hints), true) => Some(Box::new(move |pair| {
            break_hints.answer().or_else(|| beside_a_box(pair))
        })),
    }
}
