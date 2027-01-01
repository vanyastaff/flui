//! [`RichText`] — lays out and paints a tree of styled inline spans as one
//! paragraph, with the widgets that stand among them.

use std::rc::Rc;

use flui_foundation::{CreationSite, TextDirection};
use flui_objects::RenderParagraph;
use flui_painting::styling::Color;
use flui_painting::typography::{
    Hyphens, TextAlign, TextIndent, TextLanguage, TextOverflow, TextWrap, WordBreak,
};
use flui_painting::{PaintValue, TextSizing};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{BoxedView, RenderObjectContext, RenderView, impl_render_view};

use super::inline_content::InlineContent;
use crate::Directionality;

/// Lays out and paints a tree of styled spans, a
/// [`TextSpan`](flui_painting::typography::TextSpan) or an [`InlineContent`] with widgets among
/// its words, as one paragraph.
///
/// The paragraph alone, as Flutter's `RichText` is (`flutter/flutter@3.50.1`,
/// `packages/flutter/lib/src/widgets/basic.dart:6514`): each span carries its
/// own style, so a sentence mixes bold and coloured words in one paragraph.
/// It reads the ambient [`Directionality`] when it names no direction of its
/// own, as Flutter's does, while it configures its render object
/// (`basic.dart:6665` and `:6687`), so a direction change reconfigures the
/// same render object. It is drawn in the language of the nearest
/// [`Localizations`](crate::Localizations), except where a style names
/// [another](flui_painting::typography::TextStyle::with_language) (ADR-0574).
/// The ambient [`DefaultTextStyle`](crate::DefaultTextStyle), the
/// [`MediaQuery`](flui_view::environment::MediaQuery) text sizing and weight
/// adjustment, a [`SelectionArea`](crate::SelectionArea) and link handling
/// are [`Text`](crate::Text)'s: a `RichText` paints its spans at their
/// authored sizes unless it is given a [`text_sizing`](Self::text_sizing), as
/// Flutter's defaults to `TextScaler.noScaling` (`basic.dart:6535`), and its
/// links are plain text.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::{FontWeight, TextSpan, TextStyle};
/// let _ = RichText::new(
///     TextSpan::new("Hello, ").with_child(
///         TextSpan::new("world").with_style(TextStyle::new().with_font_weight(FontWeight::BOLD)),
///     ),
/// );
/// ```
#[derive(Clone, Debug)]
pub struct RichText {
    pub(super) content: InlineContent,
    pub(super) align: TextAlign,
    /// The authored direction; unset, the ambient one.
    pub(super) direction: Option<TextDirection>,
    pub(super) max_lines: Option<u32>,
    pub(super) wrap: TextWrap,
    pub(super) overflow: TextOverflow,
    pub(super) hyphens: Hyphens,
    pub(super) word_break: WordBreak,
    pub(super) indent: TextIndent,
    /// The sizing its spans are laid out at; `None` inherits the
    /// presentation's, which only [`Text`](crate::Text) asks for.
    pub(super) text_sizing: Option<TextSizing>,
    pub(super) font_weight_adjustment: i32,
    /// What draws the text that names no fill, read at paint; [`Text`](crate::Text) gives the
    /// ambient one, held once for every text below.
    pub(super) live_color: Option<Rc<PaintValue<Color>>>,
    pub(super) site: CreationSite,
}

impl RichText {
    /// Display `text`, a
    /// [`TextSpan`](flui_painting::typography::TextSpan) or an [`InlineContent`], with start
    /// alignment, in the ambient [`Directionality`]'s reading direction, at
    /// its spans' authored sizes.
    #[track_caller]
    pub fn new(text: impl Into<InlineContent>) -> Self {
        Self {
            content: text.into(),
            align: TextAlign::Start,
            direction: None,
            max_lines: None,
            wrap: TextWrap::Wrap,
            overflow: TextOverflow::Visible,
            hyphens: Hyphens::Manual,
            word_break: WordBreak::Normal,
            indent: TextIndent::None,
            text_sizing: Some(TextSizing::fixed()),
            font_weight_adjustment: 0,
            live_color: None,
            site: CreationSite::here(),
        }
    }

    /// Set the horizontal alignment of the text within its bounds.
    #[must_use]
    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    /// Set the reading direction. Unset, the ambient [`Directionality`] applies,
    /// then left-to-right.
    #[must_use]
    pub fn direction(mut self, direction: TextDirection) -> Self {
        self.direction = Some(direction);
        self
    }

    /// Cap the number of lines before truncating.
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

    /// What the text does with what its box cannot show. Unset, it is painted
    /// past the edge of the box ([`TextOverflow::Visible`]).
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.overflow = overflow;
        self
    }

    /// Which words a line may end inside of, and whether it shows a hyphen there. Unset, a line ends
    /// at a soft hyphen (U+00AD) with a hyphen ([`Hyphens::Manual`]).
    ///
    /// With [`Hyphens::Auto`] a word is parted by the rules of its language, which an application
    /// compiles in with the feature `english-hyphenation` or `hyphenation`.
    #[must_use]
    pub fn hyphens(mut self, hyphens: Hyphens) -> Self {
        self.hyphens = hyphens;
        self
    }

    /// Inside which words of East Asian scripts a line may end. Unset, inside each
    /// ([`WordBreak::Normal`]); [`WordBreak::KeepHangul`] keeps the words of Korean whole, as its
    /// headings and interfaces mostly have them.
    #[must_use]
    pub fn word_break(mut self, word_break: WordBreak) -> Self {
        self.word_break = word_break;
        self
    }

    /// Which lines stand in from the side they start at, and how far. Unset, none does.
    #[must_use]
    pub fn indent(mut self, indent: TextIndent) -> Self {
        self.indent = indent;
        self
    }

    /// Size each span by `sizing`, as Flutter's `RichText` takes a
    /// `textScaler` (`basic.dart:6611`). Unset, each span keeps its authored
    /// size; [`Text`](crate::Text) passes the ambient
    /// [`MediaQuery`](flui_view::environment::MediaQuery)'s.
    #[must_use]
    pub fn text_sizing(mut self, sizing: TextSizing) -> Self {
        self.text_sizing = Some(sizing);
        self
    }

    /// Shift every span's weight by `adjustment` before its face is matched
    /// (ADR-0174), as the platform's bold-text setting does through
    /// [`Text`](crate::Text). Zero keeps the authored weights.
    #[must_use]
    pub fn font_weight_adjustment(mut self, adjustment: i32) -> Self {
        self.font_weight_adjustment = adjustment;
        self
    }

    /// The direction and the language: the direction authored, else the ambient one, read with a
    /// dependency only when none is authored.
    fn resolved_reading(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
    ) -> (TextDirection, Option<TextLanguage>) {
        match self.direction {
            Some(authored) => (authored, Directionality::language_of_render_object(ctx)),
            None => Directionality::reading_of_render_object(ctx),
        }
    }

    /// Everything the paragraph takes from this view but its text and
    /// direction, which it is made with.
    fn configure(&self, paragraph: &mut RenderParagraph) -> RenderUpdateImpact {
        paragraph.set_text_align(self.align)
            | paragraph.set_max_lines(self.max_lines)
            | paragraph.set_wrap(self.wrap)
            | paragraph.set_overflow(self.overflow)
            | paragraph.set_hyphens(self.hyphens)
            | paragraph.set_word_break(self.word_break)
            | paragraph.set_indent(self.indent)
            | paragraph.set_text_sizing(self.text_sizing.clone())
            | paragraph.set_font_weight_adjustment(self.font_weight_adjustment)
            | paragraph.set_live_color(self.live_color.as_deref().cloned())
    }
}

impl RenderView for RichText {
    type Protocol = BoxProtocol;
    type RenderObject = RenderParagraph;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> RenderParagraph {
        let (direction, language) = self.resolved_reading(ctx);
        // Configured in place: each builder method moves the paragraph.
        let mut paragraph = RenderParagraph::new(self.content.span.clone(), direction);
        let _: RenderUpdateImpact = paragraph.set_language(language);
        let _: RenderUpdateImpact = self.configure(&mut paragraph);
        paragraph
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        paragraph: &mut RenderParagraph,
    ) -> RenderUpdateImpact {
        let (direction, language) = self.resolved_reading(ctx);
        paragraph.set_text(self.content.span.clone())
            | paragraph.set_text_direction(direction)
            | paragraph.set_language(language)
            | self.configure(paragraph)
    }

    fn has_children(&self) -> bool {
        !self.content.children().is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        self.content.children().iter().for_each(visitor);
    }
}

impl_render_view!(RichText, site = site);
