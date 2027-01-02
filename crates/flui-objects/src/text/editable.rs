//! `RenderEditable`: the visual core of an editable text field, of one line or
//! of many.
//!
//! This is the render-object half of editable text: it owns text
//! layout, paints the collapsed caret, participates in hit testing, and reports
//! text metrics. It deliberately does not own keyboard input, focus, IME
//! composition state, or the editing buffer; those stay in
//! `flui-widgets::EditableText` and `TextEditingController` (which does track
//! an IME composing region, see its "IME composition" doc section).
//!
//! The box is a viewport over the text. A field of one line lays the text out
//! on one unbounded line and scrolls it sideways; a field of many lines
//! ([`FieldLines`], ADR-0485) wraps it at the box's width and scrolls it
//! down. Either scrolls through a [`ScrollPosition`], which a scrollable or the
//! field's own widget can move too; layout scrolls by the least that shows a caret that moved,
//! and every query answers in the box's own coordinates, less the scroll.
//!
//! A child stands at each placeholder of the text (ADR-0452 §5): laid out with the lines, scrolled
//! and clipped with them, and one position to the caret, the selection and a deletion.
//!
//! The *gesture* policy that produces a selection (tap, shift-click, drag)
//! lives above this object, and so does a caret hidden while an input method
//! composes: the owning widget suppresses this object's ordinary `show_caret`
//! (`flui_widgets::EditableText`'s doc).
//!
//! **Composing-region underline** (ADR-0030, ADR-0310 §5):
//! [`RenderEditable::composing_range`] is underlined the way a span styled
//! with [`TextDecoration::UNDERLINE`] is, by the painter that lays the text out
//! ([`flui_painting::TextPainter::paint_with_decorations`],
//! [`flui_painting::LongTextPainter::paint`]): where the composing text's font
//! puts an underline, in its glyphs' fill.
//! [`RenderEditable::rect_for_composing_range`] reports the composing text's
//! selection boxes as a bounding rect for the IME cursor-area loop
//! (ADR-0030), with a caret-rect fallback.

use std::ops::Range;
use std::rc::Rc;

mod field_text;
mod inline_children;
mod lines;
mod runs;
mod text_scroll;

pub use lines::{FieldLines, LineMove, LineStep};

use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::Clip;
use flui_painting::{
    Invalidation, TextMeasurement, TextMeasurementError, paint::Paint,
    typography::TextBaseline as PainterBaseline,
};
use flui_painting::{
    styling::Color,
    typography::{
        TextAffinity, TextAlign, TextBox, TextDecoration, TextDecorationSkipInk,
        TextDecorationStyle, TextLanguage, TextPosition, TextStyle,
    },
};

use flui_foundation::panic::FirstPanic;
use flui_rendering::{
    RenderResult,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::{RenderBox, TextBaseline},
    view::ScrollPosition,
};
use flui_semantics::SemanticsConfiguration;
use smallvec::SmallVec;

use crate::shown::InlineParts;
use crate::text::inline_children::{boxes_of_widths, dry_boxes, lay_out_children};
use field_text::FieldText;
use lines::ManyLines;
use text_scroll::TextScroll;

use super::leaders::{LaidOutText, TextLeader, TextLeaders};

const DEFAULT_CARET_WIDTH: f64 = 1.0;
const DEFAULT_CARET_HEIGHT: f64 = 18.0;
const CARET_GAP: f64 = 1.0;
/// The width of the highlight on a selected line break, as a share of its
/// line's height: about a space of the text.
const BREAK_MARK_WIDTH: f64 = 0.25;

/// The line under a misspelled word. Its red has a contrast of 3.9 to white and of 5.4 to
/// black, so it is seen on the ground of either.
const MISSPELLED: TextDecoration = TextDecoration::UNDERLINE
    .with_style(TextDecorationStyle::Wavy)
    .with_color(Color::rgb(229, 72, 77))
    .with_skip_ink(TextDecorationSkipInk::None);

/// Render object that lays out editable text and paints a collapsed caret.
#[derive(Debug)]
pub struct RenderEditable {
    text: FieldText,
    /// The inline children the committed layout placed on its lines.
    inline_parts: InlineParts,
    caret_byte_offset: usize,
    show_caret: bool,
    caret_width: f64,
    caret_height: Option<f64>,
    caret_color: Color,
    force_line: bool,
    /// Which line the caret stands on where a soft wrap gives its offset two.
    caret_affinity: TextAffinity,
    /// Where the caret was laid out in the text, before [`Self::scroll`].
    caret_offset: Offset,
    /// The height of the line the caret was laid out on.
    caret_line_height: f64,
    /// How far the text is scrolled on the one axis the field scrolls.
    text_scroll: TextScroll,
    /// How many lines a field of many shows.
    many: Option<Box<ManyLines>>,
    /// Marks this object for paint when whoever holds the scroll moves its text, while it
    /// is attached.
    handle: Option<LocalRenderInvalidationHandle>,
    /// Whether a field of many lines scrolls to a caret that moved.
    reveals_caret: bool,
    /// The in-progress IME composition's byte range into [`Self::plain_text`],
    /// if any — paints an underline (ADR-0030), never a selection highlight.
    /// Always char-boundary-clamped against the current text, mirroring
    /// [`Self::caret_byte_offset`]'s own clamping — see
    /// [`Self::clamp_text_range`].
    composing_range: Option<Range<usize>>,
    /// The misspelled words of [`Self::plain_text`], in their order: a wavy line under each.
    misspelled: Rc<[Range<usize>]>,
    /// The selected byte range into [`Self::plain_text`], if any — paints the
    /// highlight behind the glyphs. Clamped through the same
    /// [`Self::clamp_text_range`] as the composing range.
    ///
    /// A *collapsed* range is the caret's business, not the highlight's:
    /// `paint` skips it. Storing it collapsed rather than
    /// normalising it to `None` keeps the setter's dedupe honest — a caller
    /// that moves a collapsed selection is not making a paint-visible change,
    /// and the impact it reports says so.
    selection: Option<Range<usize>>,
    /// Fill for the selection highlight. Fully transparent by default so a
    /// caller that sets a selection without choosing a colour paints nothing.
    selection_color: Color,
    /// The places in the text it publishes: a selection's ends for their handles among them.
    leaders: TextLeaders,
}

impl RenderEditable {
    /// Creates editable text laid out in `direction`.
    ///
    /// Defaults: `force_line = true` and a cursor width of `1.0`. The public
    /// `EditableText` widget may choose a different cursor width to preserve
    /// its own widget-level default.
    #[must_use]
    pub fn new(text: impl Into<String>, style: TextStyle, direction: TextDirection) -> Self {
        Self::new_shared(
            flui_painting::typography::SharedText::from(text.into()),
            style,
            direction,
        )
    }

    /// Creates editable text backed by an existing shared buffer without copying it.
    #[must_use]
    pub fn new_shared(
        text: flui_painting::typography::SharedText,
        style: TextStyle,
        direction: TextDirection,
    ) -> Self {
        Self {
            text: FieldText::new_shared(text, style, direction),
            inline_parts: InlineParts::new(),
            caret_byte_offset: 0,
            show_caret: false,
            caret_width: DEFAULT_CARET_WIDTH,
            caret_height: Some(DEFAULT_CARET_HEIGHT),
            caret_color: Color::BLACK,
            force_line: true,
            caret_affinity: TextAffinity::Downstream,
            caret_offset: Offset::ZERO,
            caret_line_height: 0.0,
            text_scroll: TextScroll::new(),
            many: None,
            handle: None,
            reveals_caret: false,
            composing_range: None,
            misspelled: Rc::default(),
            selection: None,
            selection_color: Color::TRANSPARENT,
            leaders: TextLeaders::NONE,
        }
    }

    /// Sets the byte offset of each placeholder in the text (builder form), as
    /// [`Self::set_text`] does.
    #[must_use]
    pub fn with_placeholders(mut self, placeholders: &[usize]) -> Self {
        if placeholders == self.text.placeholders() {
            return self;
        }
        let style = self.text.style().clone();
        if let Some(shared) = self.text.shared_text().cloned() {
            let _ = self.text.set_shared(shared, placeholders, &style);
        } else {
            let text = self.text.text().to_owned();
            let _ = self.text.set(&text, placeholders, &style);
        }
        self
    }

    /// Sets the text alignment (builder form).
    #[must_use]
    pub fn with_text_align(mut self, align: TextAlign) -> Self {
        let _ = self.text.set_text_align(align);
        self
    }

    /// Aligns each line within the field's width: where an empty line, and so
    /// its caret, starts. A change relays out and describes the text again,
    /// whose rects move with it.
    pub fn set_text_align(&mut self, align: TextAlign) -> flui_rendering::RenderUpdateImpact {
        reshaped(self.text.set_text_align(align))
    }

    /// How each line is aligned within the field's width.
    #[must_use]
    pub fn text_align(&self) -> TextAlign {
        self.text.text_align()
    }

    /// Replace the inherited sizing authority, or restore it with `None`.
    #[must_use]
    pub fn with_text_sizing(mut self, sizing: Option<flui_painting::TextSizing>) -> Self {
        let _ = self.text.set_text_sizing(sizing);
        self
    }

    /// Update text, caret and accessibility geometry with the selected authority.
    pub fn set_text_sizing(
        &mut self,
        sizing: Option<flui_painting::TextSizing>,
    ) -> flui_rendering::RenderUpdateImpact {
        reshaped(self.text.set_text_sizing(sizing))
    }

    /// Applies a signed weight adjustment without modifying the document style.
    #[must_use]
    pub fn with_font_weight_adjustment(mut self, adjustment: i32) -> Self {
        let _ = self.text.set_font_weight_adjustment(adjustment);
        self
    }

    /// Updates weight resolution and invalidates glyph, selection and caret geometry.
    pub fn set_font_weight_adjustment(
        &mut self,
        adjustment: i32,
    ) -> flui_rendering::RenderUpdateImpact {
        reshaped(self.text.set_font_weight_adjustment(adjustment))
    }

    /// Sets the collapsed caret byte offset into the plain text (builder form).
    #[must_use]
    pub fn with_caret_byte_offset(mut self, offset: usize) -> Self {
        self.caret_byte_offset = self.safe_caret_offset(offset);
        self
    }

    /// Sets which line the caret stands on where a soft wrap gives its offset
    /// two (builder form).
    #[must_use]
    pub fn with_caret_affinity(mut self, affinity: TextAffinity) -> Self {
        self.caret_affinity = affinity;
        self
    }

    /// Sets how many lines the field shows (builder form), as
    /// [`Self::set_lines`] does.
    #[must_use]
    pub fn with_lines(mut self, lines: FieldLines, position: Option<ScrollPosition>) -> Self {
        let _ = self.set_lines(lines, position);
        self
    }

    /// Sets whether a field of many lines scrolls to its caret (builder
    /// form), as [`Self::set_reveals_caret`] does.
    #[must_use]
    pub fn with_reveals_caret(mut self, reveals: bool) -> Self {
        let _ = self.set_reveals_caret(reveals);
        self
    }

    /// Sets whether the collapsed caret is painted (builder form).
    #[must_use]
    pub fn with_show_caret(mut self, show: bool) -> Self {
        self.show_caret = show;
        self
    }

    /// Sets the caret width in logical pixels (builder form).
    #[must_use]
    pub fn with_caret_width(mut self, width: f64) -> Self {
        self.caret_width = non_negative_finite(width, DEFAULT_CARET_WIDTH);
        self
    }

    /// Sets the caret height in logical pixels. `None` follows the laid-out
    /// single line, including text scaling and font metrics.
    #[must_use]
    pub fn with_caret_height(mut self, height: impl Into<Option<f64>>) -> Self {
        self.caret_height = height
            .into()
            .map(|height| non_negative_finite(height, DEFAULT_CARET_HEIGHT));
        self
    }

    /// Sets the caret fill color (builder form).
    #[must_use]
    pub fn with_caret_color(mut self, color: Color) -> Self {
        self.caret_color = color;
        self
    }

    /// Sets the composing-region byte range (builder form) — `None` when no
    /// IME composition is active. Clamped to valid UTF-8 boundaries against
    /// the current text, the same way [`Self::with_caret_byte_offset`] clamps
    /// the caret.
    #[must_use]
    pub fn with_composing_range(mut self, range: Option<Range<usize>>) -> Self {
        self.composing_range = range.map(|r| self.clamp_text_range(r));
        self
    }

    /// Sets the selected byte range (builder form) — `None` when nothing is
    /// selected. Clamped to valid UTF-8 boundaries against the current text,
    /// the same way [`Self::with_composing_range`] clamps the composing
    /// region.
    #[must_use]
    pub fn with_selection(mut self, range: Option<Range<usize>>) -> Self {
        self.selection = range.map(|r| self.clamp_text_range(r));
        self
    }

    /// Sets the selection highlight fill (builder form).
    ///
    /// Defaults to [`Color::TRANSPARENT`], so a caller that sets a selection
    /// and no colour paints nothing.
    #[must_use]
    pub fn with_selection_color(mut self, color: Color) -> Self {
        self.selection_color = color;
        self
    }

    /// Disables `force_line` sizing (builder form).
    ///
    /// With `force_line = true`, finite incoming max width becomes this box's
    /// width, the single-line editable default.
    #[must_use]
    pub fn without_force_line(mut self) -> Self {
        self.force_line = false;
        self
    }

    /// Replaces the text, the byte offset of each placeholder in it and its style, and returns
    /// the invalidation level.
    ///
    /// The n-th child stands at the n-th placeholder, a U+FFFC of the text, and is laid out with
    /// its baseline on that of the words beside it. A caret, a selection and an input method
    /// count it as that one character. Offsets that are out of order, or of which one is at no
    /// U+FFFC, place no child, and a layout with another number of children than placeholders
    /// fails with [`PlaceholderCount`](flui_painting::TextLayoutError::PlaceholderCount).
    pub fn set_text(
        &mut self,
        text: &str,
        placeholders: &[usize],
        style: &TextStyle,
    ) -> flui_rendering::RenderUpdateImpact {
        let edited = text != self.plain_text();
        let invalidation = self.text.set(text, placeholders, style);
        self.finish_text_update(edited, invalidation)
    }

    /// [`Self::set_text`] from an already-shared buffer: short-circuits non-edit updates by
    /// buffer pointer equality in `O(1)` without scanning the document string.
    pub fn set_shared_text(
        &mut self,
        text: flui_painting::typography::SharedText,
        placeholders: &[usize],
        style: &TextStyle,
    ) -> flui_rendering::RenderUpdateImpact {
        let (edited, invalidation) = self.text.set_shared(text, placeholders, style);
        self.finish_text_update(edited, invalidation)
    }

    fn finish_text_update(
        &mut self,
        edited: bool,
        invalidation: Invalidation,
    ) -> flui_rendering::RenderUpdateImpact {
        if edited {
            self.mark_caret_moved();
            self.caret_byte_offset = self.safe_caret_offset(self.caret_byte_offset);
            // Defense in depth, mirroring the caret re-clamp just above: a
            // composing range or selection that outlived a text replacement
            // degrades to an in-bounds (if wrong) slice instead of a
            // `boxes_for_selection` out-of-range read.
            self.composing_range = self
                .composing_range
                .take()
                .map(|range| self.clamp_text_range(range));
            self.selection = self
                .selection
                .take()
                .map(|range| self.clamp_text_range(range));
        }
        match invalidation {
            Invalidation::None => flui_rendering::RenderUpdateImpact::NONE,
            Invalidation::Paint => flui_rendering::RenderUpdateImpact::PAINT,
            Invalidation::Layout => reshaped(true),
        }
    }

    /// Lays the text out in `direction`: the line's base direction, which
    /// side its start is aligned to, and so where the caret, the selection
    /// and an input method's rects fall. A change relays out and describes
    /// the text again, whose runs carry the direction and their rects.
    pub fn set_text_direction(
        &mut self,
        direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        reshaped(self.text.set_text_direction(direction))
    }

    /// The language of the text where its style names none: the ambient one.
    pub fn set_language(
        &mut self,
        language: Option<TextLanguage>,
    ) -> flui_rendering::RenderUpdateImpact {
        reshaped(self.text.set_language(language))
    }

    /// Replaces the composing-region range and returns the invalidation
    /// level — always paint-only: the composing region changes what gets an
    /// underline, never glyph shaping.
    pub fn set_composing_range(
        &mut self,
        range: Option<Range<usize>>,
    ) -> flui_rendering::RenderUpdateImpact {
        let clamped = range.map(|r| self.clamp_text_range(r));
        if clamped == self.composing_range {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            self.composing_range = clamped;
            flui_rendering::RenderUpdateImpact::PAINT
        }
    }

    /// Replaces the misspelled words, which are in the order of the text and apart from each
    /// other, and returns the invalidation level: paint alone. Each has a wavy red line under
    /// it, but for one the composing region touches, which has the region's.
    pub fn set_misspelled(
        &mut self,
        words: Rc<[Range<usize>]>,
    ) -> flui_rendering::RenderUpdateImpact {
        if Rc::ptr_eq(&words, &self.misspelled) || *words == *self.misspelled {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.misspelled = words;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// The misspelled words that have a line under them.
    #[must_use]
    pub fn misspelled(&self) -> &[Range<usize>] {
        &self.misspelled
    }

    /// Replaces the selected range and returns the invalidation level —
    /// paint and semantics: a selection changes what gets a highlight and the
    /// selection the field publishes, never glyph shaping or the box's size.
    pub fn set_selection(
        &mut self,
        range: Option<Range<usize>>,
    ) -> flui_rendering::RenderUpdateImpact {
        let clamped = range.map(|r| self.clamp_text_range(r));
        if clamped == self.selection {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            self.selection = clamped;
            flui_rendering::RenderUpdateImpact::PAINT
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        }
    }

    /// Replaces the selection highlight fill and returns the invalidation
    /// level.
    pub fn set_selection_color(&mut self, color: Color) -> flui_rendering::RenderUpdateImpact {
        if self.selection_color == color {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            self.selection_color = color;
            flui_rendering::RenderUpdateImpact::PAINT
        }
    }

    /// Publishes `leaders`, places in the text that a selection handle, a marker or an observer
    /// follows, in place of the ones it published. Each has a link of its own.
    ///
    /// Their offsets count in [`plain_text`](Self::plain_text), the mask of an obscured field. A
    /// caret is as tall as the field's own. The leaders are painted inside the field's clip, so one
    /// scrolled out of the field is clipped out with its glyphs.
    pub fn set_leaders(&mut self, leaders: &[TextLeader]) -> flui_rendering::RenderUpdateImpact {
        if self.leaders.set(leaders) {
            flui_rendering::RenderUpdateImpact::PAINT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Updates the caret byte position.
    pub fn set_caret_byte_offset(&mut self, offset: usize) -> flui_rendering::RenderUpdateImpact {
        let offset = self.safe_caret_offset(offset);
        if self.caret_byte_offset == offset {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.caret_byte_offset = offset;
        self.mark_caret_moved();
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Updates which line the caret stands on where a soft wrap gives its
    /// offset two.
    pub fn set_caret_affinity(
        &mut self,
        affinity: TextAffinity,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.caret_affinity == affinity {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.caret_affinity = affinity;
        self.mark_caret_moved();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Shows `lines` of the text.
    ///
    /// The text scrolls through `position`, sideways in a field of one line and
    /// down in a field of many, and shares it with whoever else moves it, such
    /// as a scrollable around the field. Without one the field keeps the
    /// position it has, and takes one nothing but its own layout moves where it
    /// turns from one axis to the other.
    pub fn set_lines(
        &mut self,
        lines: FieldLines,
        position: Option<ScrollPosition>,
    ) -> flui_rendering::RenderUpdateImpact {
        use flui_rendering::RenderUpdateImpact;

        let turns = lines.is_one() == self.many.is_some();
        let position = position.or_else(|| turns.then(ScrollPosition::default));
        let mut impact = position.map_or(RenderUpdateImpact::NONE, |position| {
            self.text_scroll
                .set_position(position, self.handle.as_ref())
        });
        if turns {
            if impact == RenderUpdateImpact::NONE {
                // The position it had, whose offset is one along the other axis.
                self.text_scroll.start_over();
            }
            self.many = (!lines.is_one()).then(|| Box::new(ManyLines::new(lines, &self.text)));
            self.text.set_many(self.many.is_some());
            self.mark_caret_moved();
            impact |= RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS;
        } else if let Some(many) = &mut self.many {
            impact |= many.set_lines(lines);
        }
        impact
    }

    /// How many lines the field shows.
    #[must_use]
    pub fn lines(&self) -> FieldLines {
        self.many
            .as_ref()
            .map_or(FieldLines::ONE, |many| many.lines())
    }

    /// Whether a field of many lines scrolls to its caret when the caret or
    /// the text changes: a field that takes input does, and one that only
    /// shows its text stays where it is.
    ///
    /// A field of one line always scrolls to a caret or a text that changed.
    /// This one alone also keeps a caret in view when a layout moves it: a field
    /// that takes no input stays where a focused child of it was scrolled to.
    /// Turning this on shows the caret in either.
    pub fn set_reveals_caret(&mut self, reveals: bool) -> flui_rendering::RenderUpdateImpact {
        if self.reveals_caret == reveals {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.reveals_caret = reveals;
        let line_shows_it =
            self.text_scroll.caret_moved || self.text_scroll.showed(&self.caret_extent());
        if !reveals || self.many.is_none() && line_shows_it {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.mark_caret_moved();
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Has the next layout show the caret.
    fn mark_caret_moved(&mut self) {
        self.text_scroll.caret_moved = true;
    }

    /// Updates caret visibility.
    pub fn set_show_caret(&mut self, show_caret: bool) -> flui_rendering::RenderUpdateImpact {
        if self.show_caret == show_caret {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.show_caret = show_caret;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// Updates caret dimensions. `None` height follows the laid-out line.
    pub fn set_caret_size(
        &mut self,
        width: f64,
        height: impl Into<Option<f64>>,
    ) -> flui_rendering::RenderUpdateImpact {
        let width = non_negative_finite(width, DEFAULT_CARET_WIDTH);
        let height = height
            .into()
            .map(|height| non_negative_finite(height, DEFAULT_CARET_HEIGHT));
        if self.caret_width == width && self.caret_height == height {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.caret_width = width;
        self.caret_height = height;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the caret fill color.
    pub fn set_caret_color(&mut self, color: Color) -> flui_rendering::RenderUpdateImpact {
        if self.caret_color == color {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.caret_color = color;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// The composing region's bounding rect in this object's local painted
    /// coordinate space — one rect per selection box, folded via
    /// [`Rect::union`]. `None` whenever there is nothing meaningful to
    /// report: no active composing range, an empty range, no layout yet, or
    /// zero boxes — **never [`Rect::ZERO`]**, which would read to a caller
    /// as "the composing region is at the origin" instead of "there is no
    /// composing region." `flui_widgets::EditableText`'s IME cursor-area
    /// loop (ADR-0030) prefers this over [`Self::caret_local_rect`] and
    /// falls back to it on `None`.
    #[must_use]
    pub fn rect_for_composing_range(&self) -> Option<Rect> {
        let range = self.composing_range.clone()?;
        if range.is_empty() {
            return None;
        }
        self.local_rect_for_range(range)
    }

    /// The bounding rect of the byte range `range` of [`Self::plain_text`]
    /// in this object's local painted coordinates: the union of its
    /// selection boxes, or — for an empty range — the caret at that offset,
    /// `caret_width` × `caret_height`.
    ///
    /// `None` before layout, and for a non-empty range that covers no glyph.
    /// A range inside a grapheme of several scalars is a proportional slice of
    /// its box: the layout gives each scalar an even share of the cluster's
    /// advance, and caret placement reads the same edges. This is the geometry
    /// a text store answers an input method's rect queries with (ADR-0090).
    #[must_use]
    pub fn local_rect_for_range(&self, range: Range<usize>) -> Option<Rect> {
        if !self.text.has_layout() {
            return None;
        }
        let range = self.clamp_text_range(range);
        if range.is_empty() {
            return self.caret_rect_at(TextPosition::downstream(range.start));
        }
        self.boxes_for_range(range)
            .into_iter()
            .map(|text_box| text_box.rect)
            .reduce(|acc, rect| acc.union(&rect))
    }

    /// The plain text used for caret byte offsets.
    #[must_use]
    pub fn plain_text(&self) -> &str {
        self.text.text()
    }

    /// The caret's position, its offset clamped to a valid UTF-8 boundary.
    #[must_use]
    pub fn caret_position(&self) -> TextPosition {
        TextPosition::new(
            self.safe_caret_offset(self.caret_byte_offset),
            self.caret_affinity,
        )
    }

    /// The current caret byte offset, clamped to a valid UTF-8 boundary.
    #[must_use]
    pub fn caret_byte_offset(&self) -> usize {
        self.caret_byte_offset
    }

    /// Where the last layout put the caret, in this object's local painted
    /// coordinates.
    #[must_use]
    pub fn caret_offset(&self) -> Offset {
        self.caret_offset - self.scroll()
    }

    /// Whether the collapsed caret is currently painted. Visibility for the
    /// *geometry* is a separate question — see
    /// [`caret_local_rect`](Self::caret_local_rect)'s doc.
    #[must_use]
    pub fn show_caret(&self) -> bool {
        self.show_caret
    }

    /// The collapsed caret's rect in this object's local painted coordinate
    /// space: origin at [`caret_offset`](Self::caret_offset), sized
    /// `caret_width` × `caret_height`.
    ///
    /// **Visibility-independent**: this returns geometry regardless of
    /// `show_caret` — composition is exactly when the platform IME
    /// candidate window should track the caret (see `flui_widgets::
    /// EditableText`'s IME cursor-area tracking loop), which is also when
    /// `show_caret` may be `false` — this object still has no rendering
    /// state of its own for "hidden because composing"; the owning widget
    /// achieves it by passing `show_caret = false` through the ordinary
    /// flag, driven by `TextEditingController::caret_hidden_by_ime`
    /// (ADR-0030). A caller that also wants the *painted* caret must check
    /// `show_caret` itself; `paint` does exactly that around its own use of
    /// this same rect.
    ///
    /// Local painted coordinates: relative to this render object's own
    /// origin, pre-transform and less what the field scrolled.
    #[must_use]
    pub fn caret_local_rect(&self) -> Rect {
        Rect::from_origin_size(
            Point::new(self.caret_offset().dx, self.caret_offset().dy),
            Size::new(self.caret_width, self.resolved_caret_height()),
        )
    }

    /// Where a caret at `position` (a byte offset into
    /// [`Self::plain_text`]) would paint, in the same local, scrolled
    /// coordinates as [`Self::caret_local_rect`]: what a handle following a
    /// selection end measures. `None` before layout.
    #[must_use]
    pub fn caret_rect_at(&self, position: TextPosition) -> Option<Rect> {
        if !self.text.has_layout() {
            return None;
        }
        let (caret, line_height) = self.caret_in_text(self.clamped(position));
        let caret = caret - self.scroll();
        (caret.dx.is_finite() && caret.dy.is_finite()).then(|| {
            Rect::from_origin_size(
                Point::new(caret.dx, caret.dy),
                Size::new(self.caret_width, self.caret_height.unwrap_or(line_height)),
            )
        })
    }

    /// The position in [`Self::plain_text`] that a point in this render
    /// object's local coordinates falls on.
    ///
    /// The query a gesture layer needs to turn a tap or a drag into a caret
    /// position, minus the global-to-local conversion, which happens above
    /// this object. Its affinity keeps a caret put past the end of a wrapped
    /// line on that line.
    ///
    /// Returns `None` before layout, because there is no geometry to ask.
    /// Callers that know layout has run may treat that as the start of the
    /// text; this does not decide it for them, since "the caret belongs at 0"
    /// and "there is nothing laid out" are different facts and only one of
    /// them should move a caret.
    ///
    /// The offset is a grapheme boundary: a point over `e` and its combining
    /// mark answers before or after both, never between them. It is also
    /// clamped to a char boundary the same way [`Self::with_caret_byte_offset`]
    /// clamps.
    #[must_use]
    pub fn position_at_local_offset(&self, point: Offset) -> Option<TextPosition> {
        if !self.text.has_layout() {
            return None;
        }
        let position = self.text.position_for_offset(point + self.scroll());
        Some(self.clamped(position))
    }

    /// The word surrounding the byte offset a point falls on, as a byte range.
    ///
    /// Backs double-tap word selection. Returns `None` before layout, for the
    /// reason [`Self::position_at_local_offset`] gives.
    #[must_use]
    pub fn word_range_at_local_offset(&self, point: Offset) -> Option<Range<usize>> {
        let offset = self.position_at_local_offset(point)?.offset;
        let word = self
            .text
            .word_boundary(TextPosition::new(offset, TextAffinity::Downstream));
        Some(self.clamp_text_range(word.start..word.end))
    }

    /// The selected byte range, if any.
    ///
    /// In the same space as [`Self::plain_text`], which for an obscured field
    /// is masked space — this object never sees the source characters.
    #[must_use]
    pub fn selection(&self) -> Option<&Range<usize>> {
        self.selection.as_ref()
    }

    /// Whether the text is laid out as it is now: whether the geometry queries
    /// have an answer.
    #[must_use]
    pub fn has_layout(&self) -> bool {
        self.text.has_layout()
    }

    /// The direction the text is laid out in, which each paragraph starts from.
    #[must_use]
    pub fn text_direction(&self) -> TextDirection {
        self.text.text_direction()
    }

    /// The boxes the bytes `range` of [`Self::plain_text`] are painted in, in this
    /// object's local, scrolled coordinates: one for each stretch of one direction
    /// on one line, in visual order. None before layout.
    #[must_use]
    pub fn boxes_for_range(&self, range: Range<usize>) -> Vec<TextBox> {
        if !self.text.has_layout() {
            return Vec::new();
        }
        let scroll = self.scroll();
        let mut boxes = self.text.boxes_for_selection(self.clamp_text_range(range));
        for text_box in &mut boxes {
            text_box.rect = text_box.rect.translate_offset(-scroll);
        }
        boxes
    }

    fn caret_margin(&self) -> f64 {
        CARET_GAP + self.caret_width
    }

    /// How wide the text may be in a field at most `width` wide, short of the
    /// room a caret after the last glyph takes.
    fn text_width(&self, width: f64) -> f64 {
        (width - self.caret_margin()).max(0.0)
    }

    /// The least and the greatest width the text is laid out at. A field of
    /// one line shapes the whole line: the allocated width is a viewport it
    /// scrolls, not a wrapping limit. A field of many lines wraps at it, short
    /// of the room a caret after the last glyph takes.
    fn text_width_constraints(&self, constraints: &BoxConstraints) -> (f64, f64) {
        let available_max_width = self.text_width(constraints.max_width);
        let available_min_width = if available_max_width.is_finite() {
            constraints.min_width.min(available_max_width)
        } else {
            constraints.min_width
        };

        let min_width = if self.force_line && available_max_width.is_finite() {
            available_max_width
        } else {
            available_min_width
        };

        (min_width, self.break_width(constraints.max_width))
    }

    fn resolved_caret_height(&self) -> f64 {
        self.caret_height.unwrap_or(self.caret_line_height)
    }

    /// How far the text is scrolled out of the box, on the one axis the field
    /// scrolls.
    fn scroll(&self) -> Offset {
        let pixels = self.text_scroll.pixels();
        if self.many.is_some() {
            Offset::new(0.0, pixels)
        } else {
            Offset::new(pixels, 0.0)
        }
    }

    /// What the caret takes of the laid-out text on the axis the field scrolls.
    fn caret_extent(&self) -> Range<f64> {
        let (start, length) = if self.many.is_some() {
            (self.caret_offset.dy, self.caret_line_height)
        } else {
            (self.caret_offset.dx, self.caret_width)
        };
        start..start + length
    }

    /// Settles how far the text just laid out is scrolled in a field of `size`: by the least
    /// that shows the caret where the field `reveal`s it.
    fn scroll_to_caret(&mut self, size: Size, reveal: bool) -> RenderResult<()> {
        let (text, caret) = (self.text.size(), self.caret_extent());
        let (extent, content) = if self.many.is_some() {
            (size.height, text.height)
        } else {
            (size.width, text.width.max(caret.end))
        };
        self.text_scroll
            .commit(extent, content, reveal.then_some(caret))
    }

    /// Where the caret at `position` stands in the laid-out text, before
    /// [`Self::scroll`], and the height of its line.
    ///
    /// The spaces a line ends in hang past the width it was wrapped at; the
    /// caret after them stays inside the field.
    fn caret_in_text(&self, position: TextPosition) -> (Offset, f64) {
        let mut caret = self.text.offset_for_caret(position);
        if self.many.is_some() {
            caret.dx = caret.dx.clamp(0.0, self.text.size().width + CARET_GAP);
        }
        let line = self.text.line_of(position);
        let height = self
            .text
            .line_bounds(line)
            .map_or(0.0, |line| line.bottom - line.top);
        (caret, height)
    }

    /// `position` with its offset clamped into the text.
    fn clamped(&self, position: TextPosition) -> TextPosition {
        TextPosition {
            offset: self.safe_caret_offset(position.offset),
            ..position
        }
    }

    /// The field's height over text `text` tall whose lines are `line` tall.
    fn height_for_text(&self, text: f64, line: f64, room: f64) -> f64 {
        let text = text.max(self.caret_height.unwrap_or(0.0));
        self.lines().height(text, line, room)
    }

    fn size_for_text(&self, constraints: &BoxConstraints, text_size: Size, line: f64) -> Size {
        let natural_width = text_size.width + self.caret_margin();
        let width = if self.force_line && constraints.max_width.is_finite() {
            constraints.max_width
        } else {
            natural_width
        };
        let height = self.height_for_text(text_size.height, line, constraints.max_height);
        constraints.constrain(Size::new(width, height))
    }

    /// The height of one line, for a layout that commits nothing.
    fn dry_line_height(
        &self,
        measurement: &mut TextMeasurement<'_>,
    ) -> Result<f64, TextMeasurementError> {
        match &self.many {
            Some(_) => ManyLines::dry_line_height(&self.text, measurement),
            None => Ok(0.0),
        }
    }

    /// The width the lines break at in a field at most `width` wide: none for
    /// one line, which is shaped whole and scrolled.
    fn break_width(&self, width: f64) -> f64 {
        if self.many.is_some() {
            self.text_width(width)
        } else {
            f64::INFINITY
        }
    }

    fn intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = dry_boxes!(ctx, self.child_constraints(width), Self::child_baselines())?;
        let mut text = ctx.text()?;
        let mut measurement = text.measurement();
        let line = self.dry_line_height(&mut measurement)?;
        let height = self
            .text
            .dry_size(
                &mut measurement.placeholders(&boxes),
                0.0,
                self.break_width(width),
            )?
            .height;
        Ok(self.height_for_text(height, line, f64::INFINITY))
    }

    fn safe_caret_offset(&self, offset: usize) -> usize {
        self.text.text().ceil_char_boundary(offset)
    }

    /// Clamp a byte range to `plain_text`'s current bounds and
    /// char boundaries, the same way [`Self::safe_caret_offset`] clamps a
    /// single index. A range whose start outlived the text (`start > end`
    /// after clamping) collapses to a zero-width range at the clamped
    /// start — matching an empty composing region rather than reordering
    /// the bounds.
    fn clamp_text_range(&self, range: Range<usize>) -> Range<usize> {
        let start = self.safe_caret_offset(range.start);
        let end = self.safe_caret_offset(range.end);
        if start > end {
            start..start
        } else {
            start..end
        }
    }
}

impl LaidOutText for &RenderEditable {
    fn text(&self) -> &str {
        self.plain_text()
    }

    fn direction(&self) -> TextDirection {
        self.text.text_direction()
    }

    fn caret(&self, position: TextPosition) -> Rect {
        let (caret, line_height) = self.caret_in_text(self.clamped(position));
        Rect::from_ltwh(
            caret.dx,
            caret.dy,
            0.0,
            self.caret_height.unwrap_or(line_height),
        )
    }

    fn boxes(&self, range: Range<usize>) -> Vec<TextBox> {
        self.text.boxes_for_selection(range)
    }

    fn laid_end(&self) -> usize {
        self.plain_text().len()
    }

    fn hidden(&self) -> impl Iterator<Item = Range<usize>> {
        std::iter::empty()
    }

    /// The scroll decides what the field shows, and its clip cuts it.
    fn shown(&self) -> Option<Rect> {
        None
    }
}

impl Inspect for RenderEditable {
    fn kind(&self) -> &'static str {
        "RenderEditable"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("text", &self.text.text());
        out.field("text_align", &self.text.text_align());
        out.field("text_direction", &self.text.text_direction());
        let language = self.text.language().map(|language| language.to_string());
        out.field("language", &language);
        out.field("caret_byte_offset", &self.caret_byte_offset);
        out.field("show_caret", &self.show_caret);
        out.field("caret_width", &self.caret_width)
            .unit(Unit::LogicalPx);
        out.field("caret_height", &self.resolved_caret_height())
            .unit(Unit::LogicalPx);
        out.field("caret_color", &self.caret_color);
        out.field("force_line", &self.force_line);
        out.field("lines", &self.lines());
        out.field(
            "composing_start",
            &self.composing_range.as_ref().map(|range| range.start),
        );
        out.field(
            "composing_end",
            &self.composing_range.as_ref().map(|range| range.end),
        );
        out.field(
            "selection_start",
            &self.selection.as_ref().map(|range| range.start),
        );
        out.field(
            "selection_end",
            &self.selection.as_ref().map(|range| range.end),
        );
        out.field("selection_color", &self.selection_color);
        out.field("leaders", &self.leaders);
    }
}

impl RenderBox for RenderEditable {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    /// Scrolls the text the way its field does, by the least that shows the
    /// caret. While the field takes input ([`Self::set_reveals_caret`]) it does
    /// so when the caret or the text changed, and when a layout that changed
    /// neither would push a caret in view out of it: a caret someone scrolled
    /// away from stays away. Otherwise a field of one line does so when the
    /// caret or the text changed, and one of many never.
    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        self.inline_parts.begin();
        let constraints = *ctx.constraints();
        let of_child = self.child_constraints(constraints.max_width);
        let boxes = lay_out_children(ctx, of_child, Self::child_baselines())?;
        let (min_width, max_width) = self.text_width_constraints(&constraints);
        let moved = self.text_scroll.caret_moved;
        let reveal = if self.reveals_caret {
            moved || self.text_scroll.showed(&self.caret_extent())
        } else {
            self.many.is_none() && moved
        };
        let mut line_height = 0.0;
        let mut text = ctx.text()?;
        let mut measurement = text.measurement();
        if let Some(many) = &mut self.many {
            line_height = many.line_height(&self.text, &mut measurement)?;
        }
        self.text
            .layout(&mut measurement.placeholders(&boxes), min_width, max_width)?;
        drop(text);
        self.leaders.laid_out();
        let size = self.size_for_text(&constraints, self.text.size(), line_height);
        (self.caret_offset, self.caret_line_height) = self.caret_in_text(self.caret_position());
        self.scroll_to_caret(size, reveal)?;
        self.place_inline_children(ctx);
        Ok(size)
    }

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        if self.many.is_some() {
            out.field("scroll_offset", &self.text_scroll.pixels())
                .unit(Unit::LogicalPx);
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        let mut failure = FirstPanic::new();
        self.text_scroll.listen(Some(&handle), &mut failure);
        self.handle = Some(handle);
        failure.resume();
    }

    fn detach(&mut self) {
        self.handle = None;
        let mut failure = FirstPanic::new();
        self.text_scroll.close(&mut failure);
        failure.resume();
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let (min_width, max_width) = self.text_width_constraints(&constraints);
        let boxes = dry_boxes!(
            ctx,
            self.child_constraints(constraints.max_width),
            Self::child_baselines()
        )?;
        let mut text = ctx.text()?;
        let mut measurement = text.measurement();
        let line = self.dry_line_height(&mut measurement)?;
        let text_size =
            self.text
                .dry_size(&mut measurement.placeholders(&boxes), min_width, max_width)?;
        Ok(self.size_for_text(&constraints, text_size, line))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let (min_width, max_width) = self.text_width_constraints(&constraints);
        let painter_baseline = match baseline {
            TextBaseline::Alphabetic => PainterBaseline::Alphabetic,
            TextBaseline::Ideographic => PainterBaseline::Ideographic,
        };
        let boxes = dry_boxes!(
            ctx,
            self.child_constraints(constraints.max_width),
            Self::child_baselines()
        )?;
        let mut text = ctx.text()?;
        Ok(self.text.dry_baseline(
            &mut text.measurement().placeholders(&boxes),
            min_width,
            max_width,
            painter_baseline,
        )?)
    }

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = boxes_of_widths(ctx.child_count(), |slot| {
            ctx.child_min_intrinsic_width(slot, f64::INFINITY)
        })?;
        let mut text = ctx.text()?;
        let width = self
            .text
            .min_intrinsic_width(&mut text.measurement().placeholders(&boxes))?;
        Ok(width + self.caret_margin())
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = boxes_of_widths(ctx.child_count(), |slot| {
            ctx.child_max_intrinsic_width(slot, f64::INFINITY)
        })?;
        let mut text = ctx.text()?;
        let width = self
            .text
            .max_intrinsic_width(&mut text.measurement().placeholders(&boxes))?;
        Ok(width + self.caret_margin())
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.intrinsic_height(width, ctx)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.intrinsic_height(width, ctx)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        let painter_baseline = match baseline {
            TextBaseline::Alphabetic => PainterBaseline::Alphabetic,
            TextBaseline::Ideographic => PainterBaseline::Ideographic,
        };
        Ok(self
            .text
            .has_layout()
            .then(|| self.text.first_baseline(painter_baseline)))
    }

    /// The field's text as runs, with its selection, for the field node the
    /// `Semantics` above it declares: the value itself is that annotation's
    /// to declare, so a field that hides its input publishes the mask its
    /// render object holds and nothing else.
    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        if let Some(content) = self.semantics_text_content() {
            config.set_text_content(content);
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        // What a child takes, the field still answers for: it is under the pointer too.
        ctx.is_within_own_size() && {
            let _ = self.hit_test_inline_children(ctx);
            true
        }
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.inline_parts.shows(child_slot)
    }

    /// The field clips its children by the box it clips its text by.
    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        Some(Rect::from_origin_size(Point::ZERO, size))
    }

    /// A child's offset is its place in the text, and the field shows the text scrolled.
    fn apply_paint_transform(
        &self,
        _child: usize,
        child_offset: Offset,
        _size: Size,
        transform: &mut Matrix4,
    ) {
        let place = child_offset - self.scroll();
        *transform *= Matrix4::translation(place.dx, place.dy, 0.0);
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        if !self.text.has_layout() {
            return;
        }

        let bounds = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.with_clip_rect(bounds, Clip::HardEdge, |ctx| {
            self.paint_visible_content(ctx);
            self.leaders
                .paint(ctx, Offset::ZERO - self.scroll(), || self);
        });
    }
}

impl RenderEditable {
    fn paint_visible_content(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.paint_selection(ctx);

        // The composing region is underlined as a span would be: where its
        // font puts an underline, in its glyphs' fill (ADR-0310 §5).
        let scroll = self.scroll();
        let shown = scroll.dy..scroll.dy + ctx.size().height;
        let mut underlined = self.misspelled_between(shown.clone());
        if let Some(composing) = self.composing_range.clone() {
            underlined.retain(|(word, _)| word.end < composing.start || word.start > composing.end);
            let at = underlined.partition_point(|(word, _)| word.end < composing.start);
            underlined.insert(at, (composing, TextDecoration::UNDERLINE));
        }
        self.text.paint(ctx.canvas(), -scroll, shown, &underlined);
        self.paint_inline_children(ctx);

        if self.show_caret && self.caret_width > 0.0 && self.resolved_caret_height() > 0.0 {
            ctx.canvas()
                .draw_rect(self.caret_local_rect(), &Paint::fill(self.caret_color));
        }
    }
}

impl RenderEditable {
    /// The misspelled words of the lines between two heights of the text, each with its line: a
    /// frame costs the words it shows, not those of the text.
    fn misspelled_between(
        &self,
        shown: Range<f64>,
    ) -> SmallVec<[(Range<usize>, TextDecoration); 2]> {
        if self.misspelled.is_empty() {
            return SmallVec::new();
        }
        let lines = self.text.lines_between(shown.start, shown.end);
        let line = |at| self.text.line_bounds(at);
        let ends = lines
            .end
            .checked_sub(1)
            .filter(|last| lines.contains(last))
            .and_then(|last| line(lines.start).zip(line(last)));
        let Some((first, last)) = ends else {
            return SmallVec::new();
        };
        let from = self
            .misspelled
            .partition_point(|word| word.end <= first.text.start);
        self.misspelled[from..]
            .iter()
            .take_while(|word| word.start < last.text.end)
            .map(|word| (self.clamp_text_range(word.clone()), MISSPELLED))
            .collect()
    }

    /// The selected bytes that are to be highlighted: `None` for a caret and in a colour that
    /// shows nothing.
    fn highlighted(&self) -> Option<Range<usize>> {
        self.selection
            .clone()
            .filter(|range| !range.is_empty() && !self.selection_color.is_transparent())
    }

    /// Paints the selection highlight behind the glyphs.
    ///
    /// The fill runs before the text is painted, so it sits under the text
    /// rather than over it. The highlight of a shown inline child is painted over it, in
    /// [`paint_inline_children`](Self::paint_inline_children).
    ///
    /// # No clip to the text box
    ///
    /// Intersecting every highlight box with the text's size is only needed
    /// when a box query can return boxes larger than the glyphs (up to the
    /// strut). FLUI's
    /// `boxes_for_selection` takes no box-style parameter: every
    /// box comes from the same layout that measured the text, as
    /// tall as its line, so none reaches above or below the text. A selected
    /// trailing space does reach past the measured width, which leaves
    /// trailing whitespace out, by that space's advance. The intersection was
    /// written and then removed, because reverting it changed no test and no
    /// measured output — it is unreachable here, and shipping it would have
    /// been dead code with a green test that could not fail. It comes back
    /// with the box-style parameters, if they ever land.
    ///
    /// The viewport clip in `paint` applies equally to text, highlights,
    /// composing underlines and the caret.
    ///
    /// # What the early returns are for
    ///
    /// The collapsed-range and transparent-colour checks are short-circuits,
    /// not the thing that makes those cases safe: a collapsed range yields no
    /// boxes downstream anyway, and removing the check leaves every test
    /// green. They are here because the collapsed case is the *common* one —
    /// a caret with no selection is the steady state of a focused field — and
    /// it should not reach a box query on every frame.
    ///
    /// The box **deduplication** is different: it is unpinned, because no
    /// input FLUI's layout accepts produces a duplicate box today. With a translucent highlight a
    /// duplicate blends twice and reads as a darker rectangle, so it is kept
    /// as cheap insurance against a layout change, not as a proven guard.
    fn paint_selection(&self, ctx: &mut PaintContext<'_, Variable>) {
        let Some(mut range) = self.highlighted() else {
            return;
        };
        let scroll = self.scroll();
        let paint = Paint::fill(self.selection_color);
        if self.many.is_some() {
            // Only the lines in view: selecting all of a long text costs a
            // frame what it shows, not what it holds.
            let shown = self
                .text
                .lines_between(scroll.dy, scroll.dy + ctx.size().height);
            if let (Some(first), Some(last)) = (
                self.text.line_bounds(shown.start),
                self.text.line_bounds(shown.end.saturating_sub(1)),
            ) {
                range = range.start.max(first.text.start)..range.end.min(last.text.end);
            }
            for rect in self.selected_breaks(shown) {
                ctx.canvas()
                    .draw_rect(rect.translate_offset(-scroll), &paint);
            }
        }
        let mut drawn: Vec<Rect> = Vec::new();
        let parts = self.between_children(range).into_iter();
        for text_box in parts.flat_map(|part| self.text.boxes_for_selection(part)) {
            if text_box.rect.is_empty() || drawn.contains(&text_box.rect) {
                continue;
            }
            drawn.push(text_box.rect);
            ctx.canvas()
                .draw_rect(text_box.rect.translate_offset(-scroll), &paint);
        }
    }

    /// A mark after each line of `lines` whose hard break is selected. The
    /// break paints nothing and so has no selection box; without the mark a
    /// selection over an empty line would show as a hole.
    fn selected_breaks(&self, lines: Range<usize>) -> impl Iterator<Item = Rect> {
        let selection = self.selection.clone().unwrap_or_default();
        let rtl = self.text.text_direction() == TextDirection::Rtl;
        lines.filter_map(move |index| {
            let line = self.text.line_bounds(index)?;
            let end = line.text.end;
            let breaks = self.text.line_bounds(index + 1)?.text.start > end;
            if !breaks || !selection.contains(&end) {
                return None;
            }
            let x = self.text.offset_for_caret(TextPosition::downstream(end)).dx;
            let width = (line.bottom - line.top) * BREAK_MARK_WIDTH;
            let left = if rtl { x - width } else { x };
            Some(Rect::from_ltrb(left, line.top, left + width, line.bottom))
        })
    }
}

fn non_negative_finite(value: f64, fallback: f64) -> f64 {
    if value.is_finite() && value >= 0.0 {
        value
    } else {
        fallback
    }
}

/// What a setting that shapes the text asks for when it `changed`: layout, and the
/// runs assistive technology reads again.
fn reshaped(changed: bool) -> flui_rendering::RenderUpdateImpact {
    if changed {
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    } else {
        flui_rendering::RenderUpdateImpact::NONE
    }
}

#[cfg(test)]
mod align_tests {
    use super::*;
    use flui_rendering::RenderUpdateImpact;

    #[test]
    fn a_new_alignment_relays_out_and_the_same_one_changes_nothing() {
        for lines in [FieldLines::ONE, FieldLines::many(..)] {
            let mut field = RenderEditable::new("a line", TextStyle::default(), TextDirection::Ltr)
                .with_lines(lines, None);
            assert_eq!(field.text_align(), TextAlign::Start, "{lines:?}");
            assert_eq!(
                field.set_text_align(TextAlign::End),
                RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
                "{lines:?}"
            );
            assert_eq!(field.text_align(), TextAlign::End, "{lines:?}");
            assert_eq!(
                field.set_text_align(TextAlign::End),
                RenderUpdateImpact::NONE,
                "{lines:?}"
            );
            let other = if lines == FieldLines::ONE {
                FieldLines::many(..)
            } else {
                FieldLines::ONE
            };
            let _ = field.set_lines(other, None);
            assert_eq!(
                field.text_align(),
                TextAlign::End,
                "{lines:?}: kept across lines"
            );
        }
    }

    #[test]
    fn a_new_language_relays_out_and_is_kept_across_lines() {
        let language = "ja".parse::<TextLanguage>().ok();
        assert!(language.is_some());
        for (lines, other) in [
            (FieldLines::ONE, FieldLines::many(..)),
            (FieldLines::many(..), FieldLines::ONE),
        ] {
            let mut field = RenderEditable::new("a line", TextStyle::default(), TextDirection::Ltr)
                .with_lines(lines, None);
            assert_eq!(
                field.set_language(language),
                RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
                "{lines:?}"
            );
            assert_eq!(
                field.set_language(language),
                RenderUpdateImpact::NONE,
                "{lines:?}"
            );
            let _ = field.set_lines(other, None);
            assert_eq!(field.text.language(), language, "{lines:?}: across lines");
        }
    }

    #[test]
    fn shared_text_short_circuits_identical_buffer_and_relays_out_on_edit() {
        use flui_painting::typography::SharedText;

        let initial = SharedText::from("shared document text exceeding inline smolstr");
        let style = TextStyle::default();
        for lines in [FieldLines::ONE, FieldLines::many(..)] {
            let mut field =
                RenderEditable::new_shared(initial.clone(), style.clone(), TextDirection::Ltr)
                    .with_lines(lines, None);
            assert_eq!(
                field.set_shared_text(initial.clone(), &[], &style),
                RenderUpdateImpact::NONE,
                "{lines:?}: identical SharedText pointer must short-circuit"
            );
            let distinct_equal = SharedText::from(String::from(
                "shared document text exceeding inline smolstr",
            ));
            assert_eq!(
                field.set_shared_text(distinct_equal.clone(), &[], &style),
                RenderUpdateImpact::NONE,
                "{lines:?}: equal text in a new allocation reports no impact and updates cached pointer"
            );
            assert_eq!(
                field.set_shared_text(distinct_equal, &[], &style),
                RenderUpdateImpact::NONE,
                "{lines:?}: second pass hits pointer fast path"
            );
            let bigger = style.clone().with_font_size(24.0);
            assert_eq!(
                field.set_shared_text(initial.clone(), &[], &bigger),
                RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
                "{lines:?}: style change with unchanged SharedText pointer still relays out"
            );
            let edited = SharedText::from("edited document");
            assert_eq!(
                field.set_shared_text(edited, &[], &bigger),
                RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS,
                "{lines:?}: text edit relays out"
            );
            assert_eq!(field.plain_text(), "edited document");
        }
    }
}
