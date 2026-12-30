//! RenderParagraph — lays out and paints styled text.
//!
//! Wraps [`flui_painting::TextPainter`] (the shaping and metrics authority)
//! the way [`RenderImage`](crate::RenderImage) wraps a leaf: the render
//! object owns a painter, drives its layout from box constraints, and
//! forwards intrinsics / baseline / paint to it. Every measurement goes
//! through the UI runtime's text context, lent by the layout, intrinsics and dry
//! contexts as `ctx.text()` (ADR-0416 §3). It covers
//! the renderable core of a paragraph: layout, dry layout, the four
//! intrinsics, baseline, and paint. What it does with a text its box cannot
//! show is its [`TextOverflow`] (ADR-0503).
//!
//! Its spans' links and cursors are answered from the same committed layout
//! that paints the text, so they follow the text scale (ADR-0183): a hit on
//! a link routes to that link's [`TextLinkRoute`] and asks for its cursor,
//! and a paragraph with routed links publishes one accessible node per link
//! and per stretch of text between them (`links` module).
//!
//! The boxes its spans leave to be measured
//! ([`PlaceholderSpan::measured`]) are its children, the n-th child for the n-th of them: it lays
//! each out once, breaks its lines around their sizes and places them where the lines have them
//! (ADR-0452 §5). A child with no place, behind an ellipsis or past the last line kept, is not
//! painted, hit or published. Its nodes are read among the regions of the text, at its character
//! (ADR-0452 §6).

mod inline_children;
mod interaction;
mod links;

pub use links::{ShownLinksListener, TextLinkFocus, TextLinkKey, TextLinkRoute};

use flui_foundation::ShortSort as _;
use std::cell::OnceCell;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::inspect::{FieldValue, Fields, Inspect, Payload, Seq, Untyped, Value};
use flui_foundation::{RenderId, TextDirection, Variable};
use flui_interaction::events::CursorIcon;
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::text_boundaries;
use flui_painting::typography::{
    Hyphens, InlineSpan, LineMetrics, PlaceholderSpan, SharedText, TextAffinity, TextAlign,
    TextBox, TextIndent, TextLanguage, TextOverflow, TextPosition, TextSpan, TextStyle, TextWrap,
};
use flui_painting::{
    Canvas, Invalidation, PaintValue, TextConstraints, TextPainter, paint::Paint,
    typography::TextBaseline as PainterBaseline,
};

use flui_interaction::{events::Cursor, pointer::CursorRequest};
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    pipeline::{LocalRenderInvalidationHandle, LocalRenderNode},
    traits::{ContentFit, RenderBox, TextBaseline, UnfitPart, UnfitText},
};
use flui_semantics::{SemanticsAnchor, SemanticsConfiguration, SemanticsRegions, TextContent};

use super::leaders::{LaidOutText, TextLeader};

use crate::SubtreeAnchor;
use crate::shown::InlineParts;
use crate::text::inline_children::{
    boxes_of_widths, child_constraints, dry_boxes, lay_out_children,
};
use crate::text::live_color::LiveColor;
use crate::text::runs::{LaidLines, text_runs};

use interaction::Interaction;
use links::{Ambient, Cuts, ShownGlyphs, SpanRuns, has_words};

/// How assistive technology reads a paragraph.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reading {
    /// Nothing is published for it: it says nothing and holds nothing that is read by itself.
    Nothing,
    /// One label.
    Label,
    /// Regions of its own among the nodes of its inline children.
    Regions,
}

/// Render object that lays out and paints a styled text span.
#[derive(Debug)]
pub struct RenderParagraph {
    /// The shaping + metrics authority. Owns the text, alignment, scale,
    /// what is done with what does not fit, and the cached layout.
    painter: TextPainter,
    /// What answers its links and shows a selection; `None` until the text first has either.
    interaction: Option<Box<Interaction>>,
    /// The colour of the text that names no fill, where it is read at paint,
    /// and the paragraph's node while it is mounted.
    live_color: LiveColor,
    /// What [`plain_text`](Self::plain_text) answers, once asked since the
    /// text last changed.
    plain_text: OnceCell<SharedText>,
    /// The inline children the committed layout placed on its lines.
    inline_parts: InlineParts,
}

// A page holds one for every text on it. `plain_text` holds a short text whole.
const _: () = assert!(size_of::<RenderParagraph>() <= 408);

impl RenderParagraph {
    /// Creates a paragraph for `text` laid out in `direction`.
    pub fn new(text: impl Into<InlineSpan>, direction: TextDirection) -> Self {
        let text = text.into();
        Self {
            interaction: Interaction::of(SpanRuns::of(&text)),
            painter: TextPainter::new()
                .with_text(text)
                .with_text_direction(direction),
            live_color: LiveColor::default(),
            plain_text: OnceCell::new(),
            inline_parts: InlineParts::new(),
        }
    }

    fn interaction(&self) -> &Interaction {
        self.interaction.as_deref().unwrap_or(Interaction::NONE)
    }

    /// The interaction to set a field of. A setter asks for it once it knows that the field
    /// changes: a paragraph that sets none holds none.
    fn interaction_mut(&mut self) -> &mut Interaction {
        self.interaction
            .get_or_insert_with(|| Box::new(Interaction::none()))
    }

    /// The paragraph's id while it is mounted.
    fn mounted(&self) -> Option<RenderId> {
        self.live_color.node().map(LocalRenderNode::id)
    }

    /// Paints the text that names no fill in `color`, read at each paint, so
    /// a change of it repaints the text and shapes nothing (ADR-0423 §4).
    /// `None` paints it black. A span that names a fill keeps it.
    pub fn set_live_color(&mut self, color: Option<PaintValue<Color>>) -> RenderUpdateImpact {
        self.live_color.set(color)
    }

    /// Publishes this paragraph's identity into `anchor` while it is mounted,
    /// so its owner can measure its glyphs; `None` publishes nowhere. The
    /// previous anchor stops naming this paragraph.
    pub fn set_anchor(&mut self, anchor: Option<SubtreeAnchor>) {
        if let Some(id) = self.mounted() {
            SubtreeAnchor::hand_over(self.interaction().anchor.as_ref(), anchor.as_ref(), id);
        }
        if anchor.is_some() || self.interaction().anchor.is_some() {
            self.interaction_mut().anchor = anchor;
        }
    }

    /// The text of its spans in order, which every byte offset into this
    /// paragraph counts in: the text of the one span where it has one. Read once after the text changed
    /// and shared from then on.
    #[must_use]
    pub fn plain_text(&self) -> SharedText {
        self.plain_text
            .get_or_init(|| {
                self.painter
                    .text()
                    .map_or_default(InlineSpan::to_plain_text)
            })
            .clone()
    }

    /// Routes the text's links (builder form): one route per link, in
    /// [`InlineSpan::links`] order.
    #[must_use]
    pub fn with_link_routes(mut self, routes: Vec<TextLinkRoute>) -> Self {
        let _: flui_rendering::RenderUpdateImpact = self.set_link_routes(routes);
        self
    }

    /// Replaces the link routes. Hit testing reads them live; the
    /// accessible link nodes and the links' input regions change only when a
    /// route reaches a different registration.
    pub fn set_link_routes(
        &mut self,
        routes: Vec<TextLinkRoute>,
    ) -> flui_rendering::RenderUpdateImpact {
        let unchanged = routes.len() == self.interaction().link_routes.len()
            && routes
                .iter()
                .zip(&self.interaction().link_routes)
                .all(|(new, old)| new.same_registration(old));
        if !(unchanged && routes.is_empty()) {
            self.interaction_mut().link_routes = routes;
        }
        if unchanged {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::SEMANTICS
                | flui_rendering::RenderUpdateImpact::PAINT
        }
    }

    /// The routes the text's links are reached through.
    pub fn link_routes(&self) -> &[TextLinkRoute] {
        &self.interaction().link_routes
    }

    /// Makes the text selectable under `anchor`, the identity a selection
    /// area registered it with, or plain static text again with `None`.
    ///
    /// Selectable text publishes its laid-out text as runs, declares
    /// `anchor` on its node and merges its own descendants, so it keeps a
    /// node of its own and its runs even inside an outer merge (ADR-0214
    /// §1-§2). Text outside a selection area publishes no runs.
    pub fn set_selectable(
        &mut self,
        anchor: Option<SemanticsAnchor>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.interaction().selectable == anchor {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.interaction_mut().selectable = anchor;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The anchor the text is selectable under, if it is.
    pub fn selectable(&self) -> Option<&SemanticsAnchor> {
        self.interaction().selectable.as_ref()
    }

    /// Highlights `selection`, bytes of the text, behind its glyphs, or no
    /// part of it with `None`. The range is clamped to the laid-out text and
    /// its ends moved to grapheme boundaries when painted; an empty range
    /// paints nothing.
    pub fn set_selection(
        &mut self,
        selection: Option<std::ops::Range<usize>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.interaction().selection == selection {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.interaction_mut().selection = selection;
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// The highlighted bytes, if any.
    pub fn selection(&self) -> Option<std::ops::Range<usize>> {
        self.interaction().selection.clone()
    }

    /// Sets the colour of the selection highlight; a transparent colour
    /// paints none.
    pub fn set_selection_color(&mut self, color: Color) -> flui_rendering::RenderUpdateImpact {
        if self.interaction().selection_color == color {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.interaction_mut().selection_color = color;
        if self
            .interaction()
            .selection
            .as_ref()
            .is_some_and(|range| !range.is_empty())
        {
            flui_rendering::RenderUpdateImpact::PAINT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// The colour of the selection highlight.
    pub fn selection_color(&self) -> Color {
        self.interaction().selection_color
    }

    /// Publishes `leaders`, places in the text that a selection handle, a marker or an observer
    /// follows, in place of the ones it published. Each has a link of its own.
    ///
    /// A caret stands where [`shown_caret`](Self::shown_caret) has it, and a range where its glyphs
    /// are, as far as the box shows them. The clip around the leaders of a paragraph that clips its
    /// text hides the follower of a place the box does not show.
    pub fn set_leaders(&mut self, leaders: &[TextLeader]) -> flui_rendering::RenderUpdateImpact {
        if self.interaction().leaders.iter().eq(leaders) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.interaction_mut().leaders.set(leaders);
        flui_rendering::RenderUpdateImpact::PAINT
    }

    /// What the box shows of the text is other than at the last paint.
    fn leaders_moved(&mut self) {
        if !self.interaction().leaders.is_empty() {
            self.interaction_mut().leaders.laid_out();
        }
    }

    fn paint_leaders(&self, ctx: &mut PaintContext<'_, Variable>) {
        let size = ctx.size();
        self.interaction()
            .leaders
            .paint(ctx, Offset::ZERO, || self.shown_text(size));
    }

    /// The laid-out text as a box of `size` shows it.
    fn shown_text(&self, size: Size) -> ShownText<'_> {
        ShownText {
            painter: &self.painter,
            text: self.plain_text(),
            lines: self.painter.line_metrics(),
            within: self.keeps_within(size),
        }
    }

    /// The selected bytes that are highlighted, their ends on grapheme boundaries of the current
    /// text; `None` where nothing is.
    fn highlighted(&self) -> Option<std::ops::Range<usize>> {
        let range = self.interaction().selection.as_ref()?;
        if range.is_empty()
            || self.interaction().selection_color.is_transparent()
            || self.painter.text().is_none()
        {
            return None;
        }
        let text = self.plain_text();
        let start = text_boundaries::grapheme_floor(&text, range.start);
        let end = text_boundaries::grapheme_floor(&text, range.end);
        (start < end).then_some(start..end)
    }

    /// Paints the selection's boxes behind the glyphs, each once: with a
    /// translucent colour an overlap would read darker. The highlight of a shown inline child is
    /// painted over it, in [`paint_inline_children`](Self::paint_inline_children).
    fn paint_selection(&self, ctx: &mut PaintContext<'_, Variable>) {
        let Some(selected) = self.highlighted() else {
            return;
        };
        let paint = Paint::fill(self.interaction().selection_color);
        let within = self.keeps_within(ctx.size());
        let mut drawn: smallvec::SmallVec<[Rect; 8]> = smallvec::SmallVec::new();
        for part in self.between_children(selected) {
            for rect in self.selection_rects(part, within) {
                if !drawn.contains(&rect) {
                    drawn.push(rect);
                    ctx.canvas().draw_rect(rect, &paint);
                }
            }
        }
    }

    /// Paints the glyphs, in the live colour where they name no fill.
    fn paint_glyphs(&self, canvas: &mut Canvas) {
        match self.live_color.get() {
            Some(color) => self
                .painter
                .paint_with_root_color(canvas, Offset::ZERO, color),
            None => self.painter.paint(canvas, Offset::ZERO),
        }
    }

    /// Paints the glyphs over the highlight of those that are selected.
    fn paint_text(&self, ctx: &mut PaintContext<'_, Variable>) {
        self.paint_selection(ctx);
        match self.painter.ink_bounds() {
            Some(ink) => ctx.draw_within(ink, |canvas| self.paint_glyphs(canvas)),
            None => self.paint_glyphs(ctx.canvas()),
        }
    }

    /// The laid-out text as runs, or `None` before layout. A run the
    /// semantics model refuses is a bug in this description: it is logged
    /// and the text publishes its label alone. No run crosses a byte of
    /// `cuts`.
    fn semantics_text_content(&self, text: &str, cuts: &[usize]) -> Option<TextContent> {
        if !self.painter.has_layout() {
            return None;
        }
        let laid = LaidLines {
            text,
            lines: self.painter.line_layouts(),
            start: 0,
            first_line: 0,
        };
        let mut runs = Vec::new();
        let described = text_runs(
            &mut runs,
            laid,
            self.painter.text_direction().unwrap_or(TextDirection::Ltr),
            Offset::ZERO,
            |start, line| {
                let caret = self
                    .painter
                    .offset_for_caret(TextPosition::new(start, TextAffinity::Downstream));
                flui_foundation::geometry::Rect::from_ltrb(
                    caret.dx,
                    line.top,
                    caret.dx,
                    line.bottom,
                )
            },
            cuts,
        );
        match described.and_then(|()| TextContent::try_new(runs)) {
            Ok(content) => Some(content),
            Err(error) => {
                tracing::error!(%error, "BUG: a paragraph's layout described a run the semantics model refuses");
                None
            }
        }
    }

    /// Whether the text, where it is selectable, is a text of the document assistive technology
    /// reads: one whose words are silenced whole is none, and neither is one that says nothing and
    /// holds no link or inline child. It is of the spans alone, so the answer is the same while no
    /// semantics is published.
    #[must_use]
    pub fn is_document_text(&self) -> bool {
        let says_nothing = self
            .painter
            .text()
            .is_none_or(InlineSpan::semantics_text_is_empty);
        let is_silenced = says_nothing && self.has_words();
        !is_silenced && self.reading() != Reading::Nothing
    }

    /// The runs selectable text publishes (ADR-0214 §2 as amended): its
    /// authored text, cut where a link or an overridden span starts or ends and after an inline
    /// child, so each region holds its own, and around each placeholder, which is a run of its
    /// own. `None` for text that is not selectable,
    /// not laid out, or whose words are silenced whole: such text publishes no run, and the links and
    /// inline children in it are read all the same. A text of placeholders alone has no words
    /// to silence.
    fn selectable_runs(&self) -> Option<TextContent> {
        self.interaction().selectable.as_ref()?;
        let span = self.painter.text()?;
        if !self.is_document_text() {
            return None;
        }
        let mut cuts = if self.reading() == Reading::Regions {
            self.interaction().runs.region_edges(self.cuts())
        } else {
            Vec::new()
        };
        let edges = cuts.len();
        cuts.extend(
            span.placeholders()
                .flat_map(|(byte, _)| [byte, byte + PlaceholderSpan::TEXT.len()]),
        );
        if cuts.len() > edges {
            cuts.sort_short();
        }
        self.semantics_text_content(&self.plain_text(), &cuts)
    }

    /// How assistive technology reads the text: what the configuration, the regions and the runs
    /// it publishes each go by.
    ///
    /// It is read through regions of its own instead of one label when it routes links, when it
    /// embeds inline children, which are read among them, or when it is selectable and a span's
    /// accessibility override reads part of it differently from its glyphs, or part of it is in
    /// another language
    /// (ADR-0282, and its amendment for overrides; ADR-0452 §6). A link and a child are read also
    /// where the text says nothing.
    ///
    /// It reads the spans and not the layout: a text whose one child an ellipsis hides at some
    /// width keeps its regions, and the nodes assistive technology is on.
    fn reading(&self) -> Reading {
        let is_read_in_parts = || {
            let runs = &self.interaction().runs;
            self.interaction().selectable.is_some()
                && (runs.override_count() > 0 || runs.is_in_several_languages(self.cuts()))
        };
        if self.routes_links() || self.embeds_children() {
            Reading::Regions
        } else if self
            .painter
            .text()
            .is_none_or(InlineSpan::semantics_text_is_empty)
        {
            Reading::Nothing
        } else if is_read_in_parts() {
            Reading::Regions
        } else {
            Reading::Label
        }
    }

    /// Where the text is cut for its reading, while its regions hold no runs.
    fn cuts(&self) -> Cuts {
        Cuts {
            hosting: false,
            routes: self.interaction().link_routes.len(),
            ambient: self.painter.language(),
        }
    }

    /// The language the text's words state, where all of them state one.
    fn language_of_words(&self) -> Option<TextLanguage> {
        let runs = &self.interaction().runs;
        if *runs != SpanRuns::NONE {
            return runs.one_language();
        }
        // No span in the text names another than the outermost one does.
        let style = self.painter.text().and_then(InlineSpan::style);
        let stated = style.and_then(TextStyle::language)?;
        has_words(&self.plain_text()).then_some(stated)
    }

    /// Whether a span of the text leaves its box to a child.
    fn embeds_children(&self) -> bool {
        self.interaction().runs.measured_placeholders() > 0
    }

    /// Whether the text holds anything but its placeholders.
    fn has_words(&self) -> bool {
        let text = self.painter.text();
        text.is_some_and(|span| {
            self.plain_text().len() > span.placeholders().count() * PlaceholderSpan::TEXT.len()
        })
    }

    /// Names the link that holds the primary keyboard focus and the ring it
    /// shows, or none.
    pub fn set_link_focus(
        &mut self,
        focus: Option<TextLinkFocus>,
    ) -> flui_rendering::RenderUpdateImpact {
        let previous = self.interaction().link_focus;
        if previous != focus {
            self.interaction_mut().link_focus = focus;
        }
        if previous.map(|focus| focus.link) != focus.map(|focus| focus.link) {
            flui_rendering::RenderUpdateImpact::PAINT
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        } else if previous != focus {
            flui_rendering::RenderUpdateImpact::PAINT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Tells `listener`, after each layout that changes it, which links have
    /// glyphs (builder form).
    #[must_use]
    pub fn with_shown_links_listener(mut self, listener: ShownLinksListener) -> Self {
        self.interaction_mut().shown_links_listener = Some(listener);
        self
    }

    /// Replaces the shown-links listener. A new listener is told at the next
    /// layout, whatever an earlier one was told.
    pub fn set_shown_links_listener(&mut self, listener: Option<ShownLinksListener>) {
        let same = match (&self.interaction().shown_links_listener, &listener) {
            (Some(current), Some(new)) => current.same(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.interaction_mut().shown_links_listener = listener;
            self.interaction_mut().shown_links.clear();
        }
    }

    /// Tells the listener which links the committed layout shows at `size`, when that
    /// changed or the text's links did.
    fn publish_shown_links(&mut self, size: Size) {
        let Some(listener) = &self.interaction().shown_links_listener else {
            return;
        };
        let shown = self
            .interaction()
            .runs
            .shown_links(&self.shown_glyphs(size));
        if shown != self.interaction().shown_links {
            listener.notify(&shown);
            self.interaction_mut().shown_links = shown;
        }
    }

    /// The bounds of link `link`'s glyphs that a box of `size` shows, in this paragraph's coordinates,
    /// from the layout it committed: what keyboard focus orders and reveals
    /// the link by. `None` before layout, for an index past the text's links,
    /// or for a link none of whose glyphs is shown.
    #[must_use]
    pub fn link_bounds(&self, link: usize, size: Size) -> Option<Rect> {
        if !self.painter.has_layout() {
            return None;
        }
        self.interaction()
            .runs
            .link_bounds(&self.shown_glyphs(size), link)
    }

    /// Where link `link` is read among the paragraph's children: the slot of the child it is read
    /// before, and its place among the texts read there, in a box of `shown`. Without a size, or
    /// before layout, it is where the link stands with its whole text shown. `None` for an index
    /// past the links that have a route.
    #[must_use]
    pub fn link_place(&self, link: usize, shown: Option<Size>) -> Option<(usize, usize)> {
        let shown = shown
            .filter(|_| self.painter.has_layout())
            .map(|size| self.shown_glyphs(size));
        let interaction = self.interaction();
        interaction
            .runs
            .link_place(shown.as_ref(), interaction.link_routes.len(), link)
    }

    /// Whether the paragraph publishes its links as accessible nodes of
    /// their own: some link has a route.
    fn routes_links(&self) -> bool {
        self.interaction().runs.link_count() > 0 && !self.interaction().link_routes.is_empty()
    }

    /// Sets the text alignment (builder form).
    #[must_use]
    pub fn with_text_align(mut self, align: TextAlign) -> Self {
        self.painter.set_text_align(align);
        self
    }

    /// Sets the maximum number of lines before truncation (builder form).
    #[must_use]
    pub fn with_max_lines(mut self, max_lines: Option<u32>) -> Self {
        self.painter.set_max_lines(max_lines);
        self
    }

    /// Sets what the text does with what its box cannot show (builder form).
    #[must_use]
    pub fn with_overflow(mut self, overflow: TextOverflow) -> Self {
        self.painter.set_overflow(overflow);
        self
    }

    /// Sets whether a line that ends at a soft hyphen (U+00AD) shows one (builder form).
    #[must_use]
    pub fn with_hyphens(mut self, hyphens: Hyphens) -> Self {
        self.painter.set_hyphens(hyphens);
        self
    }

    /// Sets which lines stand in from the side they start at, and how far (builder form).
    #[must_use]
    pub fn with_indent(mut self, indent: TextIndent) -> Self {
        self.painter.set_indent(indent);
        self
    }

    /// Sets where lines end beside the hard breaks (builder form).
    #[must_use]
    pub fn with_wrap(mut self, wrap: TextWrap) -> Self {
        self.painter.set_wrap(wrap);
        self
    }

    /// Sets the accessibility text scale factor (builder form).
    #[must_use]
    pub fn with_text_scale_factor(mut self, factor: f64) -> Self {
        self.painter.set_text_scale_factor(factor);
        self
    }

    /// Updates accessibility sizing and invalidates paragraph geometry.
    pub fn set_text_scale_factor(&mut self, factor: f64) -> flui_rendering::RenderUpdateImpact {
        let previous = self.painter.text_sizing().cloned();
        self.painter.set_text_scale_factor(factor);
        if self.painter.text_sizing() == previous.as_ref() {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::LAYOUT
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        }
    }

    /// Replace the inherited sizing authority, or restore it with `None`.
    #[must_use]
    pub fn with_text_sizing(mut self, sizing: Option<flui_painting::TextSizing>) -> Self {
        self.painter.set_text_sizing(sizing);
        self
    }

    /// Update glyph geometry and accessibility with the selected authority.
    pub fn set_text_sizing(
        &mut self,
        sizing: Option<flui_painting::TextSizing>,
    ) -> flui_rendering::RenderUpdateImpact {
        let previous = self.painter.text_sizing().cloned();
        self.painter.set_text_sizing(sizing);
        if self.painter.text_sizing() == previous.as_ref() {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::LAYOUT
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        }
    }

    /// Applies a signed weight adjustment without modifying authored spans.
    #[must_use]
    pub fn with_font_weight_adjustment(mut self, adjustment: i32) -> Self {
        self.painter.set_font_weight_adjustment(adjustment);
        self
    }

    /// Updates weight resolution and invalidates paragraph geometry.
    pub fn set_font_weight_adjustment(
        &mut self,
        adjustment: i32,
    ) -> flui_rendering::RenderUpdateImpact {
        let previous = self.painter.font_weight_adjustment();
        self.painter.set_font_weight_adjustment(adjustment);
        if previous == self.painter.font_weight_adjustment() {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::LAYOUT
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        }
    }

    /// Replaces the text span and returns what the change invalidates.
    ///
    /// - [`RenderUpdateImpact::LAYOUT`](flui_rendering::RenderUpdateImpact::LAYOUT)
    ///   with `SEMANTICS`: the glyph geometry changed (text content, font
    ///   selection, sizes, spacing).
    /// - [`RenderUpdateImpact::PAINT`](flui_rendering::RenderUpdateImpact::PAINT):
    ///   only colours, of the root or of any span, or a field shaping does not
    ///   read, changed.
    /// - [`RenderUpdateImpact::NONE`](flui_rendering::RenderUpdateImpact::NONE):
    ///   no observable change.
    ///
    /// A change to the span runs or the semantics text adds
    /// [`RenderUpdateImpact::SEMANTICS`](flui_rendering::RenderUpdateImpact::SEMANTICS)
    /// to any of them, and a change to the span runs or to what a link links
    /// to adds `LAYOUT` while a [`ShownLinksListener`] is set, since layout is
    /// what tells it which links have glyphs.
    pub fn set_text(&mut self, text: impl Into<InlineSpan>) -> flui_rendering::RenderUpdateImpact {
        let text = text.into();
        let runs = SpanRuns::of(&text);
        // The runs decide the link nodes' boundaries and labels.
        let semantics_changed = runs != self.interaction().runs
            || !self
                .painter
                .text()
                .is_some_and(|old| old.semantics_text_eq(&text));
        // The listener was told by place in the text, so what it heard says
        // nothing of other links; layout is what tells it.
        let links_changed = self.interaction().shown_links_listener.is_some()
            && (runs != self.interaction().runs
                || !self
                    .painter
                    .text()
                    .is_some_and(|old| old.links() == text.links()));
        if runs != self.interaction().runs {
            self.interaction_mut().runs = runs;
        }
        self.plain_text.take();
        let mut impact = text_invalidation_impact(self.painter.set_text(Some(text)), true);
        if semantics_changed {
            impact |= flui_rendering::RenderUpdateImpact::SEMANTICS;
        }
        if links_changed {
            self.interaction_mut().shown_links.clear();
            impact |= flui_rendering::RenderUpdateImpact::LAYOUT;
        }
        impact
    }

    /// Sets the text alignment. The caller is responsible for marking the node
    /// layout-dirty.
    pub fn set_text_align(&mut self, align: TextAlign) -> flui_rendering::RenderUpdateImpact {
        text_invalidation_impact(self.painter.set_text_align(align), false)
    }

    /// Updates the resolved text direction.
    pub fn set_text_direction(
        &mut self,
        direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.painter.text_direction() == Some(direction) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.painter.set_text_direction(Some(direction));
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// The language of the text no span names one for: the ambient one.
    pub fn set_language(
        &mut self,
        language: Option<TextLanguage>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.painter.set_language(language) == Invalidation::None {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Updates the maximum line count. `Some(0)` is no limit, as `None` is.
    pub fn set_max_lines(&mut self, max_lines: Option<u32>) -> flui_rendering::RenderUpdateImpact {
        let previous = self.painter.max_lines();
        self.painter.set_max_lines(max_lines);
        if self.painter.max_lines() == previous {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Sets what the text does with what its box cannot show.
    ///
    /// Between `Visible` and `Clip` the text keeps its layout. The links and the inline children
    /// the box then shows may be others: layout is what tells a [`ShownLinksListener`].
    pub fn set_overflow(&mut self, overflow: TextOverflow) -> flui_rendering::RenderUpdateImpact {
        let invalidation = self.painter.set_overflow(overflow);
        let mut impact = text_invalidation_impact(invalidation, true);
        if invalidation == Invalidation::None {
            return impact;
        }
        self.leaders_moved();
        if self.interaction().runs.link_count() > 0 || self.embeds_children() {
            impact |= flui_rendering::RenderUpdateImpact::SEMANTICS;
        }
        if self.interaction().runs.link_count() > 0
            && self.interaction().shown_links_listener.is_some()
        {
            impact |= flui_rendering::RenderUpdateImpact::LAYOUT;
        }
        impact
    }

    /// Sets whether a line that ends at a soft hyphen (U+00AD) shows one.
    pub fn set_hyphens(&mut self, hyphens: Hyphens) -> flui_rendering::RenderUpdateImpact {
        text_invalidation_impact(self.painter.set_hyphens(hyphens), true)
    }

    /// Sets which lines stand in from the side they start at, and how far.
    pub fn set_indent(&mut self, indent: TextIndent) -> flui_rendering::RenderUpdateImpact {
        text_invalidation_impact(self.painter.set_indent(indent), true)
    }

    /// Sets where lines end beside the hard breaks.
    pub fn set_wrap(&mut self, wrap: TextWrap) -> flui_rendering::RenderUpdateImpact {
        text_invalidation_impact(self.painter.set_wrap(wrap), true)
    }

    /// Read access to the underlying painter (cursor / selection geometry).
    pub fn painter(&self) -> &TextPainter {
        &self.painter
    }

    /// Where a paragraph laid out at `size` shows its text, in its own coordinates: the box its
    /// lines take together, as far as the paragraph does not clip them.
    ///
    /// # Panics
    ///
    /// Before layout, as [`TextPainter::size`].
    #[must_use]
    pub fn shown_bounds(&self, size: Size) -> Rect {
        let lines = Rect::from_origin_size(Point::ZERO, self.painter.size());
        self.clip(size)
            .map_or(lines, |clip| lines.intersect(&clip).unwrap_or(Rect::ZERO))
    }

    /// The caret of `position` as a paragraph laid out at `size` shows it, in its own
    /// coordinates: a rectangle of no width, as high as its line.
    ///
    /// With an overflow other than `Visible` the caret is as high as what the box shows of the line.
    /// Past a side of the box it stands at that side while the box shows some of the character it
    /// is beside: the one before it where it is upstream, the one after it where it is downstream
    /// or starts the line. Behind white space that ends the line that is the last character before
    /// it, and on a line of nothing else a caret always stands at the side. An ellipsis is one
    /// character. Any other caret stays where the text has it, outside: its character is not
    /// shown, or the box cuts text of the other direction that lies between the two.
    ///
    /// # Panics
    ///
    /// Before layout, as [`TextPainter::offset_for_caret`].
    #[must_use]
    pub fn shown_caret(&self, position: TextPosition, size: Size) -> Rect {
        self.shown_text(size).shown_caret(position)
    }

    /// The position in the text nearest to `at`, a point in the paragraph's coordinates, as far as
    /// a paragraph laid out at `size` shows it: one it clips has none past its box.
    ///
    /// # Panics
    ///
    /// Before layout, as [`TextPainter::position_for_offset`].
    #[must_use]
    pub fn shown_position(&self, at: Offset<f64>, size: Size) -> TextPosition {
        let at = if self.clip(size).is_some() {
            let shown = self.shown_bounds(size);
            let bottom = (shown.bottom() - ROUNDING).max(shown.top());
            Offset::new(
                at.dx.clamp(shown.left(), shown.right()),
                at.dy.clamp(shown.top(), bottom),
            )
        } else {
            at
        };
        self.painter.position_for_offset(at)
    }

    /// The box of `size` this paragraph is laid out in, where it is to show nothing past it: the
    /// marks of a selection stay inside, and what overflows it is clipped ([`clip`](Self::clip)).
    fn keeps_within(&self, size: Size) -> Option<Rect> {
        (self.painter.overflow() != TextOverflow::Visible)
            .then(|| Rect::from_origin_size(Point::ZERO, size))
    }

    /// The box of `size` this paragraph is laid out in, where it clips the text:
    /// some of it stands outside and is not to be seen there, nor is what an inline child has outside.
    ///
    /// # Panics
    ///
    /// Before layout with an overflow other than `Visible`, as [`TextPainter::overflows`].
    #[must_use]
    pub fn clip(&self, size: Size) -> Option<Rect> {
        self.keeps_within(size)
            .filter(|_| self.painter.overflows(size))
    }

    /// The glyphs a paragraph laid out at `size` shows.
    fn shown_glyphs(&self, size: Size) -> ShownGlyphs<'_> {
        ShownGlyphs {
            painter: &self.painter,
            clip: self.clip(size),
        }
    }
}

/// The box `constraints` give a text.
fn text_constraints(constraints: &BoxConstraints) -> TextConstraints {
    TextConstraints::of_width(constraints.min_width, constraints.max_width)
        .with_max_height(constraints.max_height)
}

fn text_invalidation_impact(
    invalidation: Invalidation,
    semantics_may_change: bool,
) -> flui_rendering::RenderUpdateImpact {
    match invalidation {
        Invalidation::None => flui_rendering::RenderUpdateImpact::NONE,
        Invalidation::Paint => flui_rendering::RenderUpdateImpact::PAINT,
        Invalidation::Layout => {
            let impact = flui_rendering::RenderUpdateImpact::LAYOUT;
            if semantics_may_change {
                impact | flui_rendering::RenderUpdateImpact::SEMANTICS
            } else {
                impact
            }
        }
    }
}

/// How far apart two lengths are at most that differ by a rounding alone: the `f32` lines of a
/// text can end a hair past a box made of the same lines.
const ROUNDING: f64 = 0.01;

/// The line `position` caret sits on: with upstream affinity, the line a
/// soft wrap at it ends.
fn line_of(lines: &[LineMetrics], position: TextPosition) -> Option<&LineMetrics> {
    let byte = position.offset;
    let ending = || {
        lines
            .iter()
            .find(|line| line.start_index < byte && line.end_index == byte)
    };
    (position.affinity == TextAffinity::Upstream)
        .then(ending)
        .flatten()
        .or_else(|| {
            lines
                .iter()
                .take_while(|line| line.start_index <= byte)
                .last()
                .or_else(|| lines.first())
        })
}

impl Inspect for RenderParagraph {
    fn kind(&self) -> &'static str {
        "RenderParagraph"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("text_align", &self.painter.text_align());
        out.field("text_direction", &self.painter.text_direction());
        let language = self.painter.language().map(|language| language.to_string());
        out.field("language", &language);
        out.field("wrap", &self.painter.wrap());
        out.field(
            "selection_start",
            &self
                .interaction()
                .selection
                .as_ref()
                .map(|range| range.start),
        );
        out.field(
            "selection_end",
            &self.interaction().selection.as_ref().map(|range| range.end),
        );
        out.field("selection_color", &self.interaction().selection_color);
        out.field("leaders", &self.interaction().leaders);
        out.field("live_color", &self.live_color.get());
        out.field("max_lines", &self.painter.max_lines());
        out.field("overflow", &self.painter.overflow());
        out.field("hyphens", &self.painter.hyphens());
        out.field("indent", &self.painter.indent());
        out.field("indent_em", &self.painter.indent().em());
        // The plain text lets a test find a paragraph by its content without walking the
        // `InlineSpan` tree, and the style lets it read a resolved text color back out. The text
        // is borrowed from the span: one run is the `text` field, several are the `text_runs`
        // sequence in reading order, so describing a paragraph allocates only in the sink.
        if let Some(span) = self.painter.text() {
            match span {
                InlineSpan::Text(root) if root.children.is_empty() => {
                    if let Some(text) = root.text.as_deref() {
                        out.field("text", text);
                    }
                }
                InlineSpan::Text(root) => {
                    out.field("text_runs", &TextRuns(root));
                }
                InlineSpan::Placeholder(_) => {}
            }
            #[expect(
                deprecated,
                reason = "TextStyle is a many-field record with no typed value"
            )]
            out.value("style", Value::Debug(Untyped::new(&span.style())));
        }
    }
}

/// A laid-out paragraph as its box shows it.
struct ShownText<'a> {
    painter: &'a TextPainter,
    text: SharedText,
    lines: Vec<LineMetrics>,
    within: Option<Rect>,
}

impl ShownText<'_> {
    /// What [`RenderParagraph::shown_caret`] answers for `position`.
    fn shown_caret(&self, position: TextPosition) -> Rect {
        let caret = self.painter.offset_for_caret(position);
        let Some(line) = line_of(&self.lines, position) else {
            return Rect::from_ltwh(caret.dx, caret.dy, 0.0, 0.0);
        };
        let whole = Rect::from_ltwh(caret.dx, caret.dy, 0.0, line.height);
        let Some(clip) = self.within else {
            return whole;
        };
        let (top, bottom) = (
            whole.top().max(clip.top()),
            whole.bottom().min(clip.bottom()),
        );
        let x = caret.dx.clamp(clip.left(), clip.right());
        if bottom - top <= ROUNDING
            || (x != caret.dx && !self.shows_beside(line, position, x, caret.dx, &clip))
        {
            return whole;
        }
        Rect::from_ltrb(x, top, x, bottom)
    }

    /// Whether some of the character `position` is beside on `line` lies in `clip`, the one
    /// [`shown_caret`](Self::shown_caret) names, and no other lies between the `side` of
    /// the box and the `caret` past it: text of the other direction can put one there.
    fn shows_beside(
        &self,
        line: &LineMetrics,
        position: TextPosition,
        side: f64,
        caret: f64,
        clip: &Rect,
    ) -> bool {
        let (byte, ink_end) = (position.offset, line.end_excluding_whitespace);
        if ink_end <= line.start_index {
            return true;
        }
        let behind = position.affinity == TextAffinity::Upstream || byte >= ink_end;
        let beside = if behind && byte > line.start_index {
            let end = byte.min(ink_end);
            text_boundaries::previous_grapheme_boundary(&self.text, end)..end
        } else {
            byte..text_boundaries::next_grapheme_boundary(&self.text, byte)
        };
        // An ellipsis is one character, whichever of those it hides is asked for.
        let beside = self
            .painter
            .hidden_text()
            .find(|hidden| hidden.start < beside.end && beside.start < hidden.end)
            .unwrap_or(beside);
        let any_across = |range: std::ops::Range<usize>, left: f64, right: f64| {
            let boxes = self.painter.boxes_for_selection(range.start, range.end);
            boxes.iter().any(|text_box| {
                text_box.rect.right().min(right) - text_box.rect.left().max(left) > ROUNDING
            })
        };
        let (left, right) = (side.min(caret), side.max(caret));
        any_across(beside.start..beside.end, clip.left(), clip.right())
            && !any_across(line.start_index..beside.start, left, right)
    }
}

impl LaidOutText for ShownText<'_> {
    fn text(&self) -> &str {
        &self.text
    }

    fn direction(&self) -> TextDirection {
        self.painter.text_direction().unwrap_or(TextDirection::Ltr)
    }

    fn caret(&self, position: TextPosition) -> Rect {
        self.shown_caret(position)
    }

    fn boxes(&self, range: std::ops::Range<usize>) -> Vec<TextBox> {
        self.painter.boxes_for_selection(range.start, range.end)
    }

    fn laid_end(&self) -> usize {
        let last = self.lines.last();
        let kept = last.filter(|line| line.end_including_newline < self.text.len());
        kept.map_or(self.text.len(), |line| {
            let hidden = self.hidden().map(|hidden| hidden.end).last();
            line.end_index.max(hidden.unwrap_or(0))
        })
    }

    fn hidden(&self) -> impl Iterator<Item = std::ops::Range<usize>> {
        self.painter.hidden_text()
    }

    fn shown(&self) -> Option<Rect> {
        self.within
    }
}

/// The text of every run of a span tree, in reading order: a placeholder is its one character.
struct TextRuns<'a>(&'a TextSpan);

impl Seq for TextRuns<'_> {
    fn each(&self, item: &mut dyn FnMut(Value<'_>)) {
        fn walk(span: &TextSpan, item: &mut dyn FnMut(Value<'_>)) {
            if let Some(text) = span.text.as_deref() {
                item(Value::Str(text));
            }
            for child in &span.children {
                match child {
                    InlineSpan::Text(child) => walk(child, item),
                    InlineSpan::Placeholder(_) => item(Value::Str(PlaceholderSpan::TEXT)),
                }
            }
        }
        walk(self.0, item);
    }
}

impl FieldValue for TextRuns<'_> {
    fn payload(&self) -> Payload<'_> {
        Payload::Seq(self)
    }
}

impl RenderBox for RenderParagraph {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        let id = handle.id();
        self.live_color.attach(&handle);
        if let Some(anchor) = &self.interaction().anchor {
            anchor.publish(id);
        }
    }

    fn detach(&mut self) {
        if let Some(id) = self.mounted()
            && let Some(anchor) = &self.interaction().anchor
        {
            anchor.withdraw(id);
        }
        self.live_color.detach();
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        self.inline_parts.begin();
        let constraints = *ctx.constraints();
        let of_child = child_constraints(constraints.max_width);
        let boxes = lay_out_children(ctx, of_child, self.child_baselines())?;
        ctx.text()?
            .measurement()
            .placeholders(&boxes)
            .layout(&mut self.painter, text_constraints(&constraints))?;
        self.place_inline_children(ctx);
        // The text's own size, then clamped into the box constraints.
        let size = constraints.constrain(self.painter.size());
        self.leaders_moved();
        self.publish_shown_links(size);
        Ok(size)
    }

    /// A text whose lines stand past the box, or past the most it may keep, has no room, unless an
    /// ellipsis stands for the rest: then whoever reads it sees that there is more.
    ///
    /// A line may lose a tenth of its height below and still be shown: the room under a line's
    /// glyphs is its leading and the empty part of its descent, so a style of 16.8 px lines in a
    /// row 16 px high loses nothing anyone reads.
    fn content_fit(&self, size: Size) -> ContentFit {
        /// The part of a line's height it may lose.
        const EMPTY_BELOW: f64 = 0.1;
        /// How far past a side a line may stand, in logical pixels: less than anyone sees.
        const BESIDE: f64 = 0.5;
        if !self.painter.has_layout() {
            return ContentFit::AwaitsLayout;
        }
        let drops_lines =
            self.painter.did_exceed_max_lines() && !self.painter.overflow().is_ellipsis();
        if !drops_lines && !self.painter.overflows(size) {
            return ContentFit::Unjudged;
        }
        let mut lines = Rect::ZERO;
        let mut loses_a_line = false;
        for line in self.painter.line_metrics() {
            let bottom = line.baseline + line.descent;
            lines.min.x = lines.min.x.min(line.left);
            lines.max.x = lines.max.x.max(line.left + line.width);
            lines.max.y = lines.max.y.max(bottom);
            loses_a_line |= bottom - size.height > line.height * EMPTY_BELOW;
        }
        let stands_past_a_side = lines.min.x < -BESIDE || lines.max.x > size.width + BESIDE;
        if !drops_lines && !loses_a_line && !stands_past_a_side {
            return ContentFit::Unjudged;
        }
        let text = self.plain_text();
        if text.trim().is_empty() {
            return ContentFit::Unjudged;
        }
        let spills = loses_a_line || stands_past_a_side;
        let rest = if spills && self.keeps_within(size).is_none() {
            UnfitPart::PaintedPast
        } else if drops_lines {
            UnfitPart::LeftOut
        } else {
            UnfitPart::Clipped
        };
        ContentFit::Text(UnfitText::new(text, lines.size(), rest))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let boxes = dry_boxes!(
            ctx,
            child_constraints(constraints.max_width),
            self.child_baselines()
        )?;
        let text_size = ctx
            .text()?
            .measurement()
            .placeholders(&boxes)
            .dry_size(&self.painter, text_constraints(&constraints))?;
        Ok(constraints.constrain(text_size))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let painter_baseline = match baseline {
            TextBaseline::Alphabetic => PainterBaseline::Alphabetic,
            TextBaseline::Ideographic => PainterBaseline::Ideographic,
        };
        let boxes = dry_boxes!(
            ctx,
            child_constraints(constraints.max_width),
            self.child_baselines()
        )?;
        Ok(ctx
            .text()?
            .measurement()
            .placeholders(&boxes)
            .dry_baseline(
                &self.painter,
                text_constraints(&constraints),
                painter_baseline,
            )?)
    }

    // Width intrinsics ignore the height extent (text width does not depend on
    // available height); height intrinsics lay the text out at the given width.

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = boxes_of_widths(ctx.child_count(), |slot| {
            ctx.child_min_intrinsic_width(slot, f64::INFINITY)
        })?;
        Ok(ctx
            .text()?
            .measurement()
            .placeholders(&boxes)
            .min_intrinsic_width(&self.painter)?)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = boxes_of_widths(ctx.child_count(), |slot| {
            ctx.child_max_intrinsic_width(slot, f64::INFINITY)
        })?;
        Ok(ctx
            .text()?
            .measurement()
            .placeholders(&boxes)
            .max_intrinsic_width(&self.painter)?)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        self.compute_max_intrinsic_height(width, ctx)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        let boxes = dry_boxes!(ctx, child_constraints(width), self.child_baselines())?;
        Ok(ctx
            .text()?
            .measurement()
            .placeholders(&boxes)
            .intrinsic_height(&self.painter, width)?)
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        // Map the render-side baseline enum onto the painting-side one (two
        // parallel definitions, consolidation tracked). Valid only after
        // `perform_layout` populated the painter's cache; the baseline phase
        // always runs after layout, but guard so a stray pre-layout query
        // returns None instead of panicking.
        let painter_baseline = match baseline {
            TextBaseline::Alphabetic => PainterBaseline::Alphabetic,
            TextBaseline::Ideographic => PainterBaseline::Ideographic,
        };
        Ok(self.painter.has_layout().then(|| {
            self.painter
                .compute_distance_to_actual_baseline(painter_baseline)
        }))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        // The recorder pre-translates the canvas to this node's origin, so the
        // text paints in local coordinates. Skipped before layout (no cache).
        if !self.painter.has_layout() {
            return;
        }
        match self.clip(ctx.size()) {
            // A child records its own drawing, which a clip of the canvas does not reach.
            Some(rect) if ctx.child_count() > 0 => {
                ctx.with_clip_rect(rect, Clip::HardEdge, |ctx| {
                    self.paint_text(ctx);
                    self.paint_inline_children(ctx);
                    self.paint_leaders(ctx);
                });
            }
            Some(rect) => {
                ctx.canvas().save();
                ctx.canvas().clip_rect(rect);
                self.paint_selection(ctx);
                self.paint_glyphs(ctx.canvas());
                ctx.canvas().restore();
                if !self.interaction().leaders.is_empty() {
                    ctx.with_clip_rect(rect, Clip::HardEdge, |ctx| {
                        self.paint_leaders(ctx);
                    });
                }
            }
            None => {
                self.paint_text(ctx);
                self.paint_inline_children(ctx);
                self.paint_leaders(ctx);
            }
        }
        // The ring follows each line of the focused link, just outside its
        // glyphs, so it covers none of them.
        if let Some(TextLinkFocus {
            link,
            ring: Some(style),
        }) = self.interaction().link_focus
        {
            for text_box in self
                .interaction()
                .runs
                .link_boxes(&self.shown_glyphs(ctx.size()), link)
            {
                style.paint_around(ctx.canvas(), text_box.rect);
            }
        }
    }

    /// The whole box is hit, as for any leaf, after the shown inline children from the last to the
    /// first. Over a routed link the hit
    /// routes to that link and asks for its cursor (a pointing hand unless
    /// the span sets another); over a span that sets a cursor it asks for
    /// that cursor. Elsewhere the paragraph routes nowhere and defers the
    /// cursor.
    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // The topmost child first. What it takes, the link of its span is still routed: a press the
        // child leaves alone is the link's.
        for slot in (0..ctx.child_count()).rev() {
            if self.inline_parts.shows(slot) && ctx.hit_test_child_at_layout_offset(slot) {
                break;
            }
        }
        if (self.interaction().link_routes.is_empty() && !self.interaction().runs.has_cursor())
            || !self.painter.has_layout()
        {
            return true;
        }
        let shown = self.shown_glyphs(ctx.own_size());
        let Some(run) = self.interaction().runs.run_at(&shown, ctx.offset()) else {
            return true;
        };
        let route = run
            .link
            .and_then(|link| self.interaction().link_routes.get(link));
        if let Some(route) = route {
            ctx.set_self_hit_pointer_target(route.pointer_target());
        }
        if let Some(cursor) = run.cursor.or(route.map(|_| CursorIcon::Pointer)) {
            ctx.set_self_hit_cursor(CursorRequest::Show(Cursor::Icon(cursor)));
        }
        true
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.inline_parts.shows(child_slot)
    }

    /// Where the paragraph clips its text it clips its children by the same box.
    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.painter.has_layout().then(|| self.clip(size)).flatten()
    }

    /// A routed link takes presses on its glyphs, as hit testing routes them to it: under an
    /// application's title bar the link is pressed and the rest of the text moves the window.
    fn describe_input_regions(
        &self,
        size: Size,
        regions: &mut flui_rendering::input_regions::InputRegionSink,
    ) {
        if !self.routes_links() || !self.painter.has_layout() {
            return;
        }
        let shown = self.shown_glyphs(size);
        for link in 0..self
            .interaction()
            .runs
            .link_count()
            .min(self.interaction().link_routes.len())
        {
            for text_box in self.interaction().runs.link_boxes(&shown, link) {
                regions.claim_presses_over(text_box.rect);
            }
        }
    }

    /// A paragraph with routed links or inline children publishes one region per link and per
    /// stretch of text between them, bounded by their glyphs and read before the child whose
    /// character ends it. Every region is among the children, with a child or without, so the first
    /// child a text gains changes the identity of none before it. Selectable,
    /// each region holds the paragraph's runs in its bytes, and each span
    /// whose accessibility override replaces its text is a region too.
    ///
    /// A text that is one label and is written in several languages publishes a part of the label
    /// for each stretch in one, which is read where the label has a node of its own (ADR-0590 §2).
    fn semantics_regions(&self, size: Size) -> SemanticsRegions {
        let reading = self.reading();
        let ambient = Ambient {
            direction: self.painter.text_direction(),
            language: self.painter.language(),
        };
        let interaction = self.interaction();
        let is_in_parts = match reading {
            Reading::Nothing => false,
            Reading::Label => interaction.runs.is_in_several_languages(self.cuts()),
            Reading::Regions => true,
        };
        if !is_in_parts || !self.painter.has_layout() {
            return SemanticsRegions::default();
        }
        let run_ranges: Vec<std::ops::Range<usize>> =
            self.selectable_runs().map_or_default(|content| {
                content
                    .runs()
                    .iter()
                    .map(flui_semantics::TextRun::byte_range)
                    .collect()
            });
        let regions = interaction.runs.semantics_regions(
            &self.shown_glyphs(size),
            &interaction.link_routes,
            interaction.link_focus.map(|focus| focus.link),
            ambient,
            flui_foundation::geometry::Rect::from_ltwh(0.0, 0.0, size.width, size.height),
            &run_ranges,
        );
        if reading == Reading::Label {
            // Each stop has its language, and a button takes the label for its name.
            SemanticsRegions {
                label_parts: regions.into_iter().map(|entry| entry.region).collect(),
                ..SemanticsRegions::default()
            }
        } else {
            SemanticsRegions {
                among_children: regions,
                ..SemanticsRegions::default()
            }
        }
    }

    /// The label uses each span's accessibility override in place of its own text,
    /// preserving children. The text direction is the paragraph's.
    ///
    /// A paragraph with inline children, with routed links, or selectable with words in several
    /// languages or a span's
    /// accessibility override, is instead a boundary whose children are its
    /// [`semantics_regions`](Self::semantics_regions) and the nodes of its inline children: its
    /// links, overridden spans and the text between them, read in order, so no text is read
    /// twice.
    ///
    /// Mapping decision (see `crates/flui-objects/ARCHITECTURE.md` "Mapping
    /// decisions"): an EMPTY plain-text span sets neither `label` nor
    /// `text_direction`, so the paragraph stays un-annotated and contributes
    /// no semantics node of its own. `SemanticsConfiguration::set_text_direction`
    /// alone marks the configuration annotated (see that
    /// setter's doc comment), which would otherwise publish an empty,
    /// unlabelled node for every text-less paragraph in the tree.
    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        let reading = self.reading();
        match (reading, self.painter.text()) {
            (Reading::Label, Some(span)) => {
                config.set_label(span.to_semantics_text());
                if let Some(language) = self.language_of_words() {
                    config.set_words_language(language.to_string());
                }
            }
            (Reading::Regions, _) => {
                config.set_semantics_boundary(true);
                config.set_explicit_child_nodes(true);
            }
            _ => return,
        }
        // Selectable text is a nested merger with its runs: a node of its own
        // inside any merge, read and selected by character (ADR-0214). Its
        // runs are its authored text. Read through regions (routed links, a
        // span's accessibility override), it is a merge boundary instead, so
        // each region keeps its own node and reading and holds the runs in
        // its bytes (`semantics_regions`). Either way it names its anchor.
        if let Some(anchor) = &self.interaction().selectable {
            config.add_anchor(anchor.clone());
            config.set_semantics_boundary(true);
            if let Some(content) = self.selectable_runs() {
                if reading == Reading::Regions {
                    // Kept out of an outer merge without merging its link
                    // regions into it (ADR-0282).
                    config.set_merge_boundary(true);
                } else {
                    config.set_merging_semantics_of_descendants(true);
                }
                config.set_text_content(content);
            }
        }
        if let Some(direction) = self.painter.text_direction() {
            config.set_text_direction(direction);
        }
    }
}
