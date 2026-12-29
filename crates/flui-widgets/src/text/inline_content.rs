//! [`InlineContent`]: a span tree with the widgets that stand among its words, and the
//! [`InlineContentBuilder`] that puts the two together.

use std::rc::Rc;

use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderSpan, SharedText, TextBaseline, TextSpan,
    TextStyle,
};
use flui_view::{BoxedView, IntoView, ViewExt};

/// A span tree with the widget of each of its measured placeholders, in the order of the text.
///
/// [`Text::rich`](crate::Text::rich) and [`RichText::new`](crate::RichText::new) show one. A
/// span tree alone converts into content with no widgets, and an [`InlineContentBuilder`] makes
/// content with some. The two parts are built together and nothing pairs them afterwards: a
/// [`PlaceholderSpan::measured`] that comes in with a span tree has no widget to measure, and
/// the text that shows it fails to lay out.
#[derive(Clone)]
pub struct InlineContent {
    pub(super) span: InlineSpan,
    /// `None` for no widgets, as in most text.
    children: Option<Rc<[BoxedView]>>,
}

impl InlineContent {
    /// The widgets, in the order of the measured placeholders they fill.
    pub(super) fn children(&self) -> &[BoxedView] {
        self.children.as_deref().unwrap_or_default()
    }
}

/// Two are equal when their spans are and they hold the same list of widgets: a widget has no
/// equality, so lists built apart say nothing of each other.
impl PartialEq for InlineContent {
    fn eq(&self, other: &Self) -> bool {
        let same_children = match (&self.children, &other.children) {
            (Some(own), Some(others)) => Rc::ptr_eq(own, others),
            (None, None) => true,
            _ => false,
        };
        same_children && self.span == other.span
    }
}

impl std::fmt::Debug for InlineContent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InlineContent")
            .field("span", &self.span)
            .field("children", &self.children().len())
            .finish()
    }
}

impl From<InlineSpan> for InlineContent {
    fn from(span: InlineSpan) -> Self {
        Self {
            span,
            children: None,
        }
    }
}

impl From<TextSpan> for InlineContent {
    fn from(span: TextSpan) -> Self {
        InlineSpan::from(span).into()
    }
}

/// Builds text with widgets among its words: an icon in a sentence, a mention in a message.
///
/// A widget stands on the line as one character does. It is laid out no wider than the text, the
/// line breaks around it and grows as high as it needs, and a selection crosses it in one step.
/// Assistive technology reads it where it stands. It reads the ambient text sizing itself, as
/// anywhere else, so the text around it scales nothing in it.
///
/// Every method takes the builder by `&mut`, so one is chained on a temporary or filled in a
/// loop:
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::{FontWeight, TextSpan, TextStyle};
/// let bold = TextStyle::new().with_font_weight(FontWeight::BOLD);
/// let _ = Text::rich(
///     InlineContentBuilder::new()
///         .text("Signed by ")
///         .styled(bold, |name| {
///             name.widget(SizedBox::new(16.0, 16.0)).text(" Ada");
///         })
///         .build(),
/// );
///
/// let mut words = InlineContentBuilder::new();
/// for word in ["one ", "two "] {
///     words.text(word).widget(SizedBox::new(8.0, 8.0));
/// }
/// let _ = Text::rich(words.build());
/// ```
#[derive(Default)]
pub struct InlineContentBuilder {
    spans: Vec<InlineSpan>,
    children: Vec<BoxedView>,
}

impl std::fmt::Debug for InlineContentBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InlineContentBuilder")
            .field("spans", &self.spans)
            .field("children", &self.children.len())
            .finish()
    }
}

impl InlineContentBuilder {
    /// A builder of empty content.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends text in the current style.
    pub fn text(&mut self, text: impl Into<SharedText>) -> &mut Self {
        self.span(TextSpan::new(text))
    }

    /// Appends a span and its subtree as authored. A [`PlaceholderSpan::measured`] in it has no
    /// widget: [`widget`](Self::widget) appends one with its widget.
    pub fn span(&mut self, span: TextSpan) -> &mut Self {
        self.spans.push(span.into());
        self
    }

    /// Appends `child`, its baseline on that of the text around it; a widget without a baseline
    /// stands on it with its bottom edge.
    #[track_caller]
    pub fn widget(&mut self, child: impl IntoView) -> &mut Self {
        self.widget_aligned(
            PlaceholderAlignment::Baseline,
            TextBaseline::Alphabetic,
            child,
        )
    }

    /// Appends `child`, aligned to the text around it by `alignment`. `baseline` is the one
    /// [`PlaceholderAlignment::Baseline`] aligns by; no other alignment reads it.
    #[track_caller]
    pub fn widget_aligned(
        &mut self,
        alignment: PlaceholderAlignment,
        baseline: TextBaseline,
        child: impl IntoView,
    ) -> &mut Self {
        // Before anything is appended, since it is the caller's code and may panic.
        let child = child.into_view().boxed();
        let mut placeholder = PlaceholderSpan::measured(alignment);
        placeholder.baseline = baseline;
        self.spans.push(placeholder.into());
        self.children.push(child);
        self
    }

    /// Appends what `fill` appends, in `style` over the current one.
    pub fn styled(&mut self, style: TextStyle, fill: impl FnOnce(&mut Self)) -> &mut Self {
        self.nested(TextSpan::default().with_style(style), fill)
    }

    /// Appends `span` as authored, with its text, style, link, cursor and label, and what `fill`
    /// appends as its last children.
    ///
    /// A widget stands under a link this way. The link is tapped, hovered and focused over the
    /// widget's box as over text, except where the widget takes the pointer itself. A link of
    /// nothing but a widget is named by the span's
    /// [`semantics_label`](TextSpan::semantics_label), or by nothing.
    ///
    /// ```rust
    /// # use flui_widgets::prelude::*;
    /// # use flui_painting::typography::TextSpan;
    /// let profile = TextSpan::default()
    ///     .with_link("app://ada")
    ///     .with_semantics_label("Ada's profile");
    /// let _ = InlineContentBuilder::new()
    ///     .text("Ask ")
    ///     .nested(profile, |link| {
    ///         link.widget(SizedBox::new(16.0, 16.0));
    ///     })
    ///     .build();
    /// ```
    pub fn nested(&mut self, mut span: TextSpan, fill: impl FnOnce(&mut Self)) -> &mut Self {
        // A builder of its own, so a `fill` that takes its content or panics leaves this one
        // with as many widgets as placeholders.
        let mut inner = Self::new();
        fill(&mut inner);
        span.children.append(&mut inner.spans);
        self.children.append(&mut inner.children);
        self.span(span)
    }

    /// The content appended so far. It leaves the builder empty.
    pub fn build(&mut self) -> InlineContent {
        let span = TextSpan::with_children(std::mem::take(&mut self.spans));
        let children = std::mem::take(&mut self.children);
        InlineContent {
            span: span.into(),
            children: (!children.is_empty()).then(|| children.into()),
        }
    }
}
