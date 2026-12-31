//! [`Text`]: displays a run of text in the style around it.

use std::rc::Rc;

use flui_foundation::{CreationSite, TextDirection};
use flui_objects::{AnchoredText, RenderParagraph, SubtreeAnchor, TextLeader, TextLinkFocus};
use flui_painting::typography::{
    Hyphens, InlineSpan, SharedText, TextAlign, TextIndent, TextLink, TextOverflow, TextSpan,
    TextStyle, TextWrap, WordBreak,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::*;
use flui_view::{
    BoxedView, ChildViews, EventContext, EventOutcome, LifecycleContext, RenderObjectContext,
    RenderView, RenderViewState, StatefulRenderView, impl_stateful_render_view,
};

use super::anchor::{AnchorClaims, AnchoredPlaces, TextAnchor};
use super::default_text_breaks::DefaultTextBreaks;
use super::default_text_limits::DefaultTextLimits;
use super::default_text_style::DefaultTextStyle;
use super::inline_content::InlineContent;
use super::linked_text::{LinkRouting, LinkedText};
use super::rich_text::RichText;
use super::selection_area::{SelectionMembership, handle_leaders};
use super::text_cut::{ReportedCut, TextCut};
use flui_view::handler::ref_callback;
use smallvec::SmallVec;

/// Displays a string, or a tree of styled spans, in the style around it.
///
/// The widget an application writes for text, as Flutter's `Text` is
/// (`flutter/flutter@3.50.1`, `packages/flutter/lib/src/widgets/text.dart:723`).
/// It is one element that owns its paragraph, and reads what is around it:
///
/// - the ambient [`DefaultTextStyle`], merged under its own style, and that
///   style's alignment where it sets none;
/// - the ambient [`DefaultTextLimits`], where it sets no line limit or
///   overflow;
/// - the ambient [`DefaultTextBreaks`], where it sets no hyphens or word break;
/// - the ambient [`MediaQuery`]'s text sizing and its bold-text weight
///   adjustment (ADR-0174), as Flutter's reads `MediaQuery.textScalerOf` and
///   `boldTextOf` (`text.dart:757` and `:729`);
/// - a [`SelectionArea`](crate::SelectionArea) above it, which it joins
///   (`text.dart:752`).
///
/// [`Text::rich`] displays a span tree, each span with its own style, under
/// the ambient one. A [`RichText`] reads none of these.
///
/// # Links
///
/// A span made a link with
/// [`TextSpan::with_link`](flui_painting::typography::TextSpan::with_link)
/// does something only through [`on_link`](Self::on_link), which makes the
/// text a [`LinkedText`]. Without it, links are plain text.
///
/// The two are different views, so a text that gains a handler or loses it is
/// mounted anew: what a selection covered of it is let go, and the focus on a
/// link too. A text whose links open only at times keeps one handler that does
/// nothing at the others.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// let _ = Text::new("Hello, world");
/// ```
///
/// A link:
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::TextSpan;
/// let _ = Text::rich(
///     TextSpan::new("Read the ").with_child(TextSpan::new("terms").with_link("app://terms")),
/// )
/// .on_link(|_ctx, link| println!("open {link}"));
/// ```
///
/// # Rebuilds
///
/// A text equal to the one its element shows is not built again with its parent (ADR-0412). A span
/// tree is compared span by span. A [`LinkedText`] equals only a copy of itself, so one made anew
/// each time is built each time, and so does a text with widgets among its words: a widget has no
/// equality, so a text made anew shows others.
#[derive(Clone)]
pub struct Text {
    content: Content,
    style: Option<TextStyle>,
    align: Option<TextAlign>,
    direction: Option<TextDirection>,
    max_lines: Option<u32>,
    wrap: TextWrap,
    overflow: Option<TextOverflow>,
    hyphens: Option<Hyphens>,
    word_break: Option<WordBreak>,
    indent: TextIndent,
    links: Option<Rc<ReachedLinks>>,
    anchors: AnchoredPlaces,
    cut: Option<TextCut>,
    site: CreationSite,
}

/// How the links of a [`LinkedText`]'s paragraph are reached.
pub(super) struct ReachedLinks {
    pub(super) routing: LinkRouting,
    /// The link holding the primary keyboard focus.
    pub(super) focus: Option<TextLinkFocus>,
    /// Where the paragraph publishes its id, for the links' focus stops to
    /// measure their glyphs by.
    pub(super) anchor: SubtreeAnchor,
}

/// What a [`Text`] displays.
#[derive(Clone, Debug, PartialEq)]
enum Content {
    /// A string, in the run's style.
    Plain(SharedText),
    /// A span tree and the widgets among its words, beneath the run's style.
    Rich(InlineContent),
}

impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Text")
            .field("content", &self.content)
            .field("style", &self.style)
            .field("align", &self.align)
            .field("direction", &self.direction)
            .field("max_lines", &self.max_lines)
            .field("wrap", &self.wrap)
            .field("overflow", &self.overflow)
            .field("hyphens", &self.hyphens)
            .field("word_break", &self.word_break)
            .field("indent", &self.indent)
            .field("links", &self.links.is_some())
            .field("anchors", &self.anchors)
            .field("cut", &self.cut)
            .finish_non_exhaustive()
    }
}

impl Text {
    /// Display `data` in the ambient style, with its alignment, in the
    /// ambient [`Directionality`](crate::Directionality)'s reading direction.
    #[track_caller]
    pub fn new(data: impl Into<SharedText>) -> Self {
        Self::with_content(Content::Plain(data.into()))
    }

    /// Display the span tree `text` beneath the ambient style, each span
    /// merging its own style over it, as Flutter's `Text.rich` does
    /// (`text.dart:545`). An [`InlineContentBuilder`](crate::InlineContentBuilder) puts widgets
    /// among the words.
    #[track_caller]
    pub fn rich(text: impl Into<InlineContent>) -> Self {
        Self::with_content(Content::Rich(text.into()))
    }

    #[track_caller]
    fn with_content(content: Content) -> Self {
        Self {
            content,
            style: None,
            align: None,
            direction: None,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: None,
            hyphens: None,
            word_break: None,
            indent: TextIndent::None,
            links: None,
            anchors: AnchoredPlaces::default(),
            cut: None,
            site: CreationSite::here(),
        }
    }

    /// Apply a [`TextStyle`] to the whole run. Merged **over** the ambient
    /// [`DefaultTextStyle`], field by field.
    #[must_use]
    pub fn style(mut self, style: TextStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the horizontal alignment of the text within its bounds. Unset, the
    /// ambient [`DefaultTextStyle`]'s alignment applies, then start.
    #[must_use]
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = Some(align);
        self
    }

    /// Set the reading direction. Unset, the ambient
    /// [`Directionality`](crate::Directionality) applies, then left-to-right.
    #[must_use]
    pub fn direction(mut self, direction: TextDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    /// Cap the number of lines before truncating. Unset, the ambient
    /// [`DefaultTextLimits`] apply.
    #[must_use]
    pub fn max_lines(mut self, max_lines: u32) -> Self {
        self.max_lines = Some(max_lines);
        self
    }

    /// Where lines end beside the hard breaks of the text; unset, where the box has no room for
    /// one more word ([`TextWrap::Wrap`]). A heading is broken into lines of about one length with
    /// [`TextWrap::Balance`].
    #[must_use]
    pub fn wrap(mut self, wrap: TextWrap) -> Self {
        self.wrap = wrap;
        self
    }

    /// What the text does with what its box cannot show (ADR-0503). Unset, the ambient
    /// [`DefaultTextLimits`] say, and without them it
    /// is painted past the edge of the box ([`TextOverflow::Visible`]).
    ///
    /// An ellipsis keeps as many lines as [`max_lines`](Self::max_lines) allows
    /// and as the box is high for. Assistive technology reads the text it
    /// stands for, and a copy of a selection holds it.
    ///
    /// ```rust
    /// # use flui_widgets::prelude::*;
    /// use flui_painting::typography::{TextOverflow, TextWrap};
    ///
    /// // A path in a table keeps its folder and its file.
    /// let _ = Text::new("/home/user/projects/flui/README.md")
    ///     .wrap(TextWrap::NoWrap)
    ///     .overflow(TextOverflow::MiddleEllipsis);
    /// ```
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = Some(overflow);
        self
    }

    /// Which words a line may end inside of, and whether it shows a hyphen there. Unset, as the
    /// ambient [`DefaultTextBreaks`] says, then at a soft hyphen (U+00AD) with one ([`Hyphens::Manual`]).
    ///
    /// With [`Hyphens::Auto`] a word is parted by the rules of its language, which an application
    /// compiles in with the feature `english-hyphenation` or `hyphenation`.
    #[must_use]
    pub fn hyphens(mut self, hyphens: Hyphens) -> Self {
        self.hyphens = Some(hyphens);
        self
    }

    /// Inside which words of East Asian scripts a line may end. Unset, as the ambient [`DefaultTextBreaks`] says, then
    /// inside each ([`WordBreak::Normal`]); [`WordBreak::KeepHangul`] keeps the words of Korean whole, as its
    /// headings and interfaces mostly have them.
    #[must_use]
    pub fn word_break(mut self, word_break: WordBreak) -> Self {
        self.word_break = Some(word_break);
        self
    }

    /// Which lines stand in from the side they start at, and how far. Unset, none does.
    #[must_use]
    pub fn indent(mut self, indent: TextIndent) -> Self {
        self.indent = indent;
        self
    }

    /// Marks `place` of this text as where `anchor` is, for a [`TextFollower`](crate::TextFollower)
    /// to stand by and a [`TextAnchorObserver`](crate::TextAnchorObserver) to report. A text takes
    /// any number of anchors, and an anchor given twice marks the later place.
    ///
    /// Its offsets count the bytes of the plain text, a widget among the words standing as the
    /// character that holds its room. The place does not follow an edit: the text and the range
    /// that means the same in it are given together.
    ///
    /// A list anchors the rows it shows: a row with an anchor is painted while its list caches it,
    /// also outside the viewport.
    #[must_use]
    pub fn anchor(mut self, anchor: &TextAnchor, place: AnchoredText) -> Self {
        self.anchors.add(anchor, place);
        self
    }

    /// Says in `cut` whether this text is cut, for a widget that shows only then: see [`TextCut`].
    #[must_use]
    pub fn report_cut(mut self, cut: &TextCut) -> Self {
        self.cut = Some(cut.clone());
        self
    }

    /// Call `handler` with a link's [`TextLink`] when a tap, a key or
    /// assistive technology activates that link. It receives the activation's
    /// [`EventContext`], so it writes signals as any event callback does.
    ///
    /// The [`LinkedText`] this makes displays the text as it is configured
    /// here, so `on_link` comes last.
    #[must_use]
    #[track_caller]
    pub fn on_link<F, R>(self, handler: F) -> LinkedText
    where
        F: Fn(&mut EventContext<'_>, &TextLink) -> R + 'static,
        R: EventOutcome,
    {
        LinkedText::new(self, ref_callback(handler))
    }

    /// This text, with its links reached through `links`.
    pub(super) fn reached(&self, links: ReachedLinks) -> Self {
        Self {
            links: Some(Rc::new(links)),
            ..self.clone()
        }
    }

    pub(super) fn site(&self) -> CreationSite {
        self.site
    }

    /// The links of its spans, in text order.
    pub(super) fn links(&self) -> Vec<TextLink> {
        match &self.content {
            Content::Plain(_) => Vec::new(),
            Content::Rich(content) => content.span.links().into_iter().cloned().collect(),
        }
    }

    /// The widgets among its words, in text order.
    fn inline_children(&self) -> &[BoxedView] {
        match &self.content {
            Content::Plain(_) => &[],
            Content::Rich(content) => content.children(),
        }
    }

    /// The span the paragraph displays: the content under `style`. An
    /// all-unset style leaves it as authored.
    fn span(&self, style: TextStyle) -> InlineSpan {
        let unstyled = style == TextStyle::default();
        match &self.content {
            Content::Plain(data) if unstyled => TextSpan::new(data.clone()).into(),
            Content::Plain(data) => TextSpan::styled(data.clone(), style).into(),
            Content::Rich(content) if unstyled => content.span.clone(),
            Content::Rich(content) => TextSpan::styled("", style)
                .with_child(content.span.clone())
                .into(),
        }
    }
}

/// Two texts are equal when they show the same thing, and reach the links of it the same way. Where
/// each was created is not compared, since an element keeps the place of the view that mounted it.
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.content == other.content
            && self.style == other.style
            && self.align == other.align
            && self.direction == other.direction
            && self.max_lines == other.max_lines
            && self.wrap == other.wrap
            && self.overflow == other.overflow
            && self.hyphens == other.hyphens
            && self.word_break == other.word_break
            && self.indent == other.indent
            && self.anchors == other.anchors
            && self.cut == other.cut
            && match (&self.links, &other.links) {
                (Some(links), Some(others)) => Rc::ptr_eq(links, others),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Text {
    /// The paragraph this text is in the style and at the sizes around `ctx`.
    fn paragraph(&self, ctx: &RenderObjectContext<'_>) -> RichText {
        // No scope above behaves as an empty style with no alignment or cap.
        let ambient = ctx
            .depend_on::<DefaultTextStyle, _>(DefaultTextStyle::ambient)
            .unwrap_or_default();
        let limits = ctx
            .depend_on::<DefaultTextLimits, _>(DefaultTextLimits::limits)
            .unwrap_or_default();
        let breaks = ctx
            .depend_on::<DefaultTextBreaks, _>(DefaultTextBreaks::breaks)
            .unwrap_or_default();
        let (sizing, weight) = ctx
            .depend_on_field::<MediaQuery, _>(
                MediaQueryData::FIELD_TEXT_SIZING | MediaQueryData::FIELD_FONT_WEIGHT_ADJUSTMENT,
                |media| {
                    let data = media.data();
                    (Some(data.text_sizing.clone()), data.font_weight_adjustment)
                },
            )
            .unwrap_or_default();

        // `TextStyle` has no `inherit` flag, so the merge is unconditional (all
        // fields optional).
        let style = match &self.style {
            Some(own) => ambient.style.merge(own),
            None => ambient.style,
        };
        // Left out where the merged style names a fill: the paragraph draws in that, and would listen
        // to the colour for nothing.
        let live_color = ambient.live_color.filter(|_| style.fill().is_none());
        RichText {
            content: self.span(style).into(),
            live_color,
            align: self
                .align
                .or(ambient.text_align)
                .unwrap_or(TextAlign::Start),
            direction: self.direction,
            max_lines: self.max_lines.or(limits.max_lines),
            wrap: self.wrap,
            overflow: self.overflow.or(limits.overflow).unwrap_or_default(),
            hyphens: self.hyphens.or(breaks.hyphens).unwrap_or_default(),
            word_break: self.word_break.or(breaks.word_break).unwrap_or_default(),
            indent: self.indent,
            text_sizing: sizing,
            font_weight_adjustment: weight,
            site: self.site,
        }
    }

    /// Configures what a [`RichText`]'s paragraph has none of: the links that
    /// are reached, the selection of the area around the text and the places
    /// that are anchored.
    fn configure(
        &self,
        state: &TextState,
        ctx: &RenderObjectContext<'_>,
        paragraph: &mut RenderParagraph,
    ) -> RenderUpdateImpact {
        let links = self.links.as_deref();
        let routing = links.map(|links| &links.routing);
        let routes = LinkRouting::sync(routing, ctx, paragraph.link_routes());
        paragraph.set_shown_links_listener(
            routing.map(|routing| routing.shown_links_listener().clone()),
        );
        paragraph.set_anchor(state.anchor());
        let impact = paragraph.set_link_routes(routes)
            | paragraph.set_link_focus(links.and_then(|links| links.focus));
        let impact = impact | paragraph.set_cut_listener(state.cut.listener());
        let anchored = state.claims.leaders(&self.anchors);
        let Some(selection) = &state.selection else {
            return impact
                | paragraph.set_selectable(None)
                | paragraph.set_selection(None)
                | paragraph.set_leaders(&anchored.collect::<SmallVec<[TextLeader; 2]>>());
        };
        let placeholders = paragraph
            .painter()
            .text()
            .map_or_default(InlineSpan::placeholder_offsets);
        selection.set_text(paragraph.plain_text(), placeholders);
        let highlight = selection.highlight();
        let mut leaders = highlight
            .as_ref()
            .map_or_default(|shown| handle_leaders(&shown.range, shown.handles));
        leaders.extend(anchored);
        impact
            | paragraph.set_selectable(Some(selection.anchor().clone()))
            | highlight
                .as_ref()
                .map_or(RenderUpdateImpact::NONE, |shown| {
                    paragraph.set_selection_color(shown.color)
                })
            | paragraph.set_selection(highlight.map(|shown| shown.range))
            | paragraph.set_leaders(&leaders)
    }
}

/// What a mounted [`Text`] keeps: its place in the selection area around it.
#[doc(hidden)]
pub struct TextState {
    /// Where the links' owner reads the paragraph's id, when the text is a
    /// [`LinkedText`]'s.
    links_anchor: Option<SubtreeAnchor>,
    /// Boxed: every text has room for it, and few stand in an area.
    selection: Option<Box<SelectionMembership>>,
    /// Kept with the view's anchors.
    claims: AnchorClaims,
    /// Kept with the view's [`TextCut`].
    cut: ReportedCut,
}

impl std::fmt::Debug for TextState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextState")
            .field("selectable", &self.selection.is_some())
            .finish_non_exhaustive()
    }
}

impl TextState {
    /// Where the paragraph publishes its id: one anchor serves the links and
    /// the selection area, and a text with neither publishes nowhere.
    fn anchor(&self) -> Option<SubtreeAnchor> {
        self.links_anchor.clone().or_else(|| {
            self.selection
                .as_ref()
                .map(|selection| selection.subtree().clone())
        })
    }
}

impl StatefulRenderView for Text {
    type Protocol = BoxProtocol;
    type RenderObject = RenderParagraph;
    type State = TextState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> TextState {
        TextState {
            links_anchor: self.links.as_ref().map(|links| links.anchor.clone()),
            selection: None,
            claims: AnchorClaims::of(&self.anchors),
            cut: ReportedCut::of(self.cut.as_ref()),
        }
    }

    fn create_render_object(
        &self,
        state: &TextState,
        ctx: &RenderObjectContext<'_>,
    ) -> RenderParagraph {
        let mut paragraph = self.paragraph(ctx).create_render_object(ctx);
        let _: RenderUpdateImpact = self.configure(state, ctx, &mut paragraph);
        paragraph
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        paragraph: &mut RenderParagraph,
    ) {
        let routing = self.links.as_deref().map(|links| &links.routing);
        LinkRouting::release(routing, ctx, paragraph.link_routes());
        let _: RenderUpdateImpact = paragraph.set_link_routes(Vec::new());
    }
}

impl RenderViewState<Text> for TextState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        SelectionMembership::follow(&mut self.selection, self.links_anchor.as_ref(), ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        SelectionMembership::follow(&mut self.selection, self.links_anchor.as_ref(), ctx);
    }

    fn update_render_object(
        &self,
        view: &Text,
        ctx: &RenderObjectContext<'_>,
        paragraph: &mut RenderParagraph,
    ) -> RenderUpdateImpact {
        view.paragraph(ctx).update_render_object(ctx, paragraph)
            | view.configure(self, ctx, paragraph)
    }

    /// The widgets among the text's words. In a selection area each is told which text it stands
    /// in and where, for the texts inside it (ADR-0452 §6).
    fn children(&self, view: &Text, _ctx: &dyn BuildContext) -> ChildViews {
        let children = view.inline_children();
        let (false, Some(selection)) = (children.is_empty(), &self.selection) else {
            return children.to_vec().into();
        };
        let Content::Rich(content) = &view.content else {
            return ChildViews::none();
        };
        content
            .span
            .placeholder_offsets()
            .into_iter()
            .filter_map(|(_, ordinal)| ordinal)
            .zip(children)
            .map(|(ordinal, child)| selection.host(ordinal, child.clone()))
            .collect::<Vec<_>>()
            .into()
    }

    fn did_update_view(&mut self, _old: &Text, new: &Text) {
        self.claims.follow(&new.anchors);
        self.cut.follow(new.cut.as_ref());
    }

    fn dispose(&mut self) {
        self.claims.withdraw();
        self.cut.follow(None);
        if let Some(selection) = self.selection.take() {
            selection.leave();
        }
    }
}

impl_stateful_render_view!(Text, site = site, compared);
