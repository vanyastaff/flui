//! Text span types for rich text.

use std::sync::Arc;

use cursor_icon::CursorIcon;
use smallvec::SmallVec;

use super::{TextBaseline, TextStyle};

/// Type-erased inline span wrapper.
///
/// Allows storing different types of inline spans (text, placeholders)
/// in a uniform container.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "text layout handles each span kind, and a `_` arm would drop a span"
)]
pub enum InlineSpan {
    /// A run of styled text (with its own child spans).
    ///
    /// `Arc`-wrapped so `InlineSpan::clone` is an O(1) refcount bump rather
    /// than an O(N) deep copy of the span tree — display lists clone
    /// `DrawCommand`s freely (compositing, `with_opacity`/transform ops), and
    /// rich text can carry many child spans. The `Arc` indirection also keeps
    /// the enum small (no `large_enum_variant`).
    Text(Arc<TextSpan>),
    /// An inline placeholder reserving space for an embedded box.
    Placeholder(PlaceholderSpan),
}

impl InlineSpan {
    /// Creates an inline span from any type convertible into one — i.e.
    /// [`TextSpan`] or [`PlaceholderSpan`], the closed set of span kinds.
    #[must_use]
    #[inline]
    pub fn new(span: impl Into<InlineSpan>) -> Self {
        span.into()
    }

    /// Returns the style for this span, if any.
    #[must_use]
    #[inline]
    pub fn style(&self) -> Option<&TextStyle> {
        match self {
            Self::Text(span) => span.style(),
            Self::Placeholder(_) => None,
        }
    }

    /// Returns the plain text content.
    #[must_use]
    #[inline]
    pub fn to_plain_text(&self) -> String {
        match self {
            Self::Text(span) => span.to_plain_text(),
            // The object replacement character stands for the placeholder.
            Self::Placeholder(_) => OBJECT_REPLACEMENT.to_owned(),
        }
    }

    /// Returns spoken text, replacing each span's own text with its authored
    /// accessibility label. Child spans retain their own labels and order.
    /// This does not change shaping, selection offsets or painted text.
    #[must_use]
    pub fn to_semantics_text(&self) -> String {
        SemanticsPieces::of(self).collect()
    }

    /// Whether [`Self::to_semantics_text`] is empty, without building it.
    #[must_use]
    pub fn semantics_text_is_empty(&self) -> bool {
        SemanticsPieces::of(self).all(str::is_empty)
    }

    /// Whether `self` and `other` speak the same [`Self::to_semantics_text`], compared
    /// without building either: a paragraph asks this of its old and new text on every
    /// update.
    #[must_use]
    pub fn semantics_text_eq(&self, other: &Self) -> bool {
        if let (Self::Text(a), Self::Text(b)) = (self, other)
            && Arc::ptr_eq(a, b)
        {
            return true;
        }
        SemanticsPieces::of(self)
            .flat_map(str::bytes)
            .eq(SemanticsPieces::of(other).flat_map(str::bytes))
    }

    /// Returns true if this span has semantic labels.
    #[must_use]
    #[inline]
    pub fn has_semantics(&self) -> bool {
        match self {
            Self::Text(span) => span.has_semantics(),
            Self::Placeholder(_) => false,
        }
    }

    /// Compares only the parts that affect SHAPING/LAYOUT: text
    /// content, layout-affecting style fields
    /// ([`TextStyle::layout_affecting_eq`]), and placeholder geometry.
    ///
    /// `true` means the two span trees produce identical glyph
    /// geometry: [`TextPainter::set_text`](crate::TextPainter::set_text)
    /// keeps the shaped layout for it and repaints. Colours, backgrounds,
    /// shadows and decorations paint over the shaping, and interaction-only
    /// fields (semantic labels, cursors, links) affect neither.
    #[must_use]
    pub fn layout_affecting_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Text(a), Self::Text(b)) => a.layout_affecting_eq(b),
            // Placeholder geometry IS layout: any change re-shapes.
            (Self::Placeholder(a), Self::Placeholder(b)) => a == b,
            _ => false,
        }
    }

    /// The links of this span tree in document order: each span whose link
    /// covers some text ([`TextSpan::link_covers_text`]), before its
    /// children. A link's position in this list is the identity a paragraph
    /// routes that link's taps, focus and activation by.
    #[must_use]
    pub fn links(&self) -> Vec<&TextLink> {
        fn collect<'a>(span: &'a TextSpan, links: &mut Vec<&'a TextLink>) {
            if span.link_covers_text() {
                links.extend(span.link.as_ref());
            }
            for child in &span.children {
                collect(child, links);
            }
        }
        let mut links = Vec::new();
        if let Self::Text(root) = self {
            collect(root, &mut links);
        }
        links
    }
}

/// What a placeholder contributes to a paragraph's plain and spoken text.
const OBJECT_REPLACEMENT: &str = "\u{FFFC}";

/// The pieces of [`InlineSpan::to_semantics_text`] in order: each span's
/// authored label, or else its text, before its children's.
struct SemanticsPieces<'a> {
    /// The root's piece, not yet yielded.
    root: Option<&'a str>,
    /// The children still to visit, innermost span last. Inline up to a
    /// nesting depth no authored paragraph reaches, so a walk allocates nothing.
    pending: SmallVec<[std::slice::Iter<'a, TextSpan>; 8]>,
}

impl<'a> SemanticsPieces<'a> {
    fn of(span: &'a InlineSpan) -> Self {
        match span {
            InlineSpan::Text(root) => Self {
                root: Self::piece(root),
                pending: smallvec::smallvec![root.children.iter()],
            },
            InlineSpan::Placeholder(_) => Self {
                root: Some(OBJECT_REPLACEMENT),
                pending: SmallVec::new(),
            },
        }
    }

    fn piece(span: &TextSpan) -> Option<&str> {
        span.semantics_label.as_deref().or(span.text.as_deref())
    }
}

impl<'a> Iterator for SemanticsPieces<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        if let Some(root) = self.root.take() {
            return Some(root);
        }
        loop {
            let siblings = self.pending.last_mut()?;
            match siblings.next() {
                Some(span) => {
                    self.pending.push(span.children.iter());
                    if let Some(piece) = Self::piece(span) {
                        return Some(piece);
                    }
                }
                None => {
                    self.pending.pop();
                }
            }
        }
    }
}

impl From<TextSpan> for InlineSpan {
    #[inline]
    fn from(span: TextSpan) -> Self {
        Self::Text(Arc::new(span))
    }
}

impl From<PlaceholderSpan> for InlineSpan {
    #[inline]
    fn from(span: PlaceholderSpan) -> Self {
        Self::Placeholder(span)
    }
}

/// Where a link span leads: a URL or a tag the app defines.
///
/// A span carries its link as data. The widget that shows the paragraph
/// owns what activating it does: `flui_widgets::Text::on_link` receives
/// the link of the span a tap or assistive technology activated.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(transparent)
)]
pub struct TextLink(Arc<str>);

impl TextLink {
    /// A link to `target`.
    #[must_use]
    pub fn new(target: impl Into<Arc<str>>) -> Self {
        Self(target.into())
    }

    /// The link's target, as authored.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for TextLink {
    fn from(target: &str) -> Self {
        Self::new(target)
    }
}

impl From<String> for TextLink {
    fn from(target: String) -> Self {
        Self::new(target)
    }
}

impl AsRef<str> for TextLink {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl std::fmt::Display for TextLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// A span of styled text with optional children, a link and a cursor.
///
/// Represents a portion of text with associated styling, child spans,
/// an optional semantic label for accessibility, and the link and mouse
/// cursor its text has. A link and a cursor cover the span's children too,
/// unless a child sets its own.
#[derive(Debug, Default, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct TextSpan {
    /// Text content.
    pub text: Option<String>,
    /// Style for this span.
    pub style: Option<TextStyle>,
    /// Child spans.
    pub children: Vec<TextSpan>,
    /// Semantic label for accessibility.
    pub semantics_label: Option<String>,
    /// Mouse cursor over this span's text. Unset, a link that something
    /// handles shows [`CursorIcon::Pointer`] and other text defers to what
    /// is under it.
    pub mouse_cursor: Option<CursorIcon>,
    /// Where this span's text links to.
    pub link: Option<TextLink>,
}

impl TextSpan {
    /// Recursive layout-affecting comparison: text content, the
    /// layout-affecting style fields, and the children pairwise.
    ///
    /// Average and worst case O(total spans + total text bytes) — one
    /// walk over both trees, short-circuiting on the first difference.
    /// See [`InlineSpan::layout_affecting_eq`] for the contract.
    #[must_use]
    pub fn layout_affecting_eq(&self, other: &Self) -> bool {
        let Self {
            text,
            style,
            children,
            // Neither shaping nor paint reads these; `RenderParagraph::set_text`
            // diffs them through its span runs and the semantics text.
            semantics_label: _,
            mouse_cursor: _,
            link: _,
        } = self;
        if *text != other.text || children.len() != other.children.len() {
            return false;
        }
        let style_eq = match (style, &other.style) {
            (None, None) => true,
            (Some(a), Some(b)) => a.layout_affecting_eq(b),
            // A style appearing/disappearing can change font selection
            // via inheritance — conservatively a layout change.
            _ => false,
        };
        style_eq
            && children
                .iter()
                .zip(&other.children)
                .all(|(a, b)| a.layout_affecting_eq(b))
    }

    /// Creates a new text span with the given text.
    #[must_use]
    #[inline]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: Some(text.into()),
            ..Default::default()
        }
    }

    /// Creates a new text span with text and style.
    #[must_use]
    #[inline]
    pub fn styled(text: impl Into<String>, style: TextStyle) -> Self {
        Self {
            text: Some(text.into()),
            style: Some(style),
            ..Default::default()
        }
    }

    /// Creates a span with only children (no direct text).
    #[must_use]
    #[inline]
    pub fn with_children(children: Vec<TextSpan>) -> Self {
        Self {
            text: None,
            children,
            ..Default::default()
        }
    }

    /// Adds a style to this span.
    #[must_use]
    #[inline]
    pub fn with_style(mut self, style: TextStyle) -> Self {
        self.style = Some(style);
        self
    }

    /// Adds a child span.
    #[must_use]
    #[inline]
    pub fn with_child(mut self, child: TextSpan) -> Self {
        self.children.push(child);
        self
    }

    /// Adds a semantic label for accessibility.
    #[must_use]
    #[inline]
    pub fn with_semantics_label(mut self, label: impl Into<String>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// Sets the mouse cursor over this span's text.
    #[must_use]
    #[inline]
    pub fn with_mouse_cursor(mut self, cursor: CursorIcon) -> Self {
        self.mouse_cursor = Some(cursor);
        self
    }

    /// Makes this span's text a link to `link`.
    #[must_use]
    #[inline]
    pub fn with_link(mut self, link: impl Into<TextLink>) -> Self {
        self.link = Some(link.into());
        self
    }

    /// Whether this span sets a link that covers some text: its own, or a
    /// descendant's that sets no link in between. A link whose children
    /// all set their own, or carry no text, links nothing a reader could
    /// see, tap or focus.
    #[must_use]
    pub fn link_covers_text(&self) -> bool {
        fn has_unlinked_text(span: &TextSpan) -> bool {
            span.text.as_deref().is_some_and(|text| !text.is_empty())
                || span
                    .children
                    .iter()
                    .any(|child| child.link.is_none() && has_unlinked_text(child))
        }
        self.link.is_some() && has_unlinked_text(self)
    }

    /// Returns the plain text content of this span and all children.
    #[must_use]
    #[inline]
    pub fn to_plain_text(&self) -> String {
        let mut result = String::new();
        let mut stack = vec![self];
        while let Some(span) = stack.pop() {
            if let Some(text) = &span.text {
                result.push_str(text);
            }
            for child in span.children.iter().rev() {
                stack.push(child);
            }
        }
        result
    }

    /// Visits this span and its children.
    ///
    /// The visitor returns false to stop traversal.
    #[inline]
    pub fn visit<F>(&self, visitor: &mut F)
    where
        F: FnMut(&TextSpan) -> bool,
    {
        if !visitor(self) {
            return;
        }
        for child in &self.children {
            child.visit(visitor);
        }
    }

    /// Returns the number of direct children.
    #[must_use]
    #[inline]
    pub fn child_count(&self) -> usize {
        self.children.len()
    }

    /// Returns true if this span has no children.
    #[must_use]
    #[inline]
    pub fn is_leaf(&self) -> bool {
        self.children.is_empty()
    }

    /// Returns true if this span has semantic labels.
    #[must_use]
    #[inline]
    pub fn has_semantics(&self) -> bool {
        self.semantics_label.is_some()
    }

    /// Returns the text content, if any.
    #[must_use]
    #[inline]
    pub fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// Returns the style, if any.
    #[must_use]
    #[inline]
    pub fn style(&self) -> Option<&TextStyle> {
        self.style.as_ref()
    }
}

/// Placeholder for inline objects (images, widgets, etc.) in text.
///
/// Reserves space in a text layout for non-text content with specified
/// dimensions and alignment.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct PlaceholderSpan {
    /// Width of the placeholder.
    pub width: f64,
    /// Height of the placeholder.
    pub height: f64,
    /// Alignment of the placeholder.
    pub alignment: PlaceholderAlignment,
    /// Baseline to align to.
    pub baseline: Option<TextBaseline>,
    /// Offset from baseline.
    pub baseline_offset: f64,
}

impl PlaceholderSpan {
    /// Creates a new placeholder span.
    #[must_use]
    #[inline]
    pub fn new(width: f64, height: f64, alignment: PlaceholderAlignment) -> Self {
        Self {
            width,
            height,
            alignment,
            baseline: None,
            baseline_offset: 0.0,
        }
    }

    /// Sets the baseline alignment.
    #[must_use]
    #[inline]
    pub fn with_baseline(mut self, baseline: TextBaseline, offset: f64) -> Self {
        self.baseline = Some(baseline);
        self.baseline_offset = offset;
        self
    }

    /// Returns the width.
    #[must_use]
    #[inline]
    pub const fn width(&self) -> f64 {
        self.width
    }

    /// Returns the height.
    #[must_use]
    #[inline]
    pub const fn height(&self) -> f64 {
        self.height
    }

    /// Returns the alignment.
    #[must_use]
    #[inline]
    pub const fn alignment(&self) -> PlaceholderAlignment {
        self.alignment
    }

    /// Returns the area (width * height).
    #[must_use]
    #[inline]
    pub const fn area(&self) -> f64 {
        self.width * self.height
    }

    /// Returns the aspect ratio (width / height).
    #[must_use]
    #[inline]
    pub fn aspect_ratio(&self) -> f64 {
        if self.height == 0.0 {
            f64::INFINITY
        } else {
            self.width / self.height
        }
    }
}

/// Computed dimensions for a placeholder in laid-out text.
///
/// Similar to `PlaceholderSpan`, but used to represent the actual
/// computed dimensions after text layout.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct PlaceholderDimensions {
    /// Width of the placeholder.
    pub width: f64,
    /// Height of the placeholder.
    pub height: f64,
    /// Alignment of the placeholder.
    pub alignment: PlaceholderAlignment,
    /// Baseline to align to.
    pub baseline: Option<TextBaseline>,
    /// Offset from baseline.
    pub baseline_offset: f64,
}

impl PlaceholderDimensions {
    /// Creates new placeholder dimensions.
    #[must_use]
    #[inline]
    pub fn new(
        width: f64,
        height: f64,
        alignment: PlaceholderAlignment,
        baseline: Option<TextBaseline>,
        baseline_offset: f64,
    ) -> Self {
        Self {
            width,
            height,
            alignment,
            baseline,
            baseline_offset,
        }
    }

    /// Returns the width.
    #[must_use]
    #[inline]
    pub const fn width(&self) -> f64 {
        self.width
    }

    /// Returns the height.
    #[must_use]
    #[inline]
    pub const fn height(&self) -> f64 {
        self.height
    }

    /// Returns the alignment.
    #[must_use]
    #[inline]
    pub const fn alignment(&self) -> PlaceholderAlignment {
        self.alignment
    }

    /// Returns the area (width * height).
    #[must_use]
    #[inline]
    pub const fn area(&self) -> f64 {
        self.width * self.height
    }

    /// Returns the aspect ratio (width / height).
    #[must_use]
    #[inline]
    pub fn aspect_ratio(&self) -> f64 {
        if self.height == 0.0 {
            f64::INFINITY
        } else {
            self.width / self.height
        }
    }
}

/// Vertical alignment for placeholders in text.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum PlaceholderAlignment {
    /// Align to baseline.
    #[default]
    Baseline,
    /// Align above baseline.
    AboveBaseline,
    /// Align below baseline.
    BelowBaseline,
    /// Align to top of text.
    Top,
    /// Align to bottom of text.
    Bottom,
    /// Align to middle of text.
    Middle,
}
