//! Text span types for rich text.

use std::sync::{Arc, LazyLock};

use cursor_icon::CursorIcon;
use smallvec::SmallVec;

use super::{SharedText, TextBaseline, TextStyle};
use crate::text_boundaries::OBJECT_REPLACEMENT;
use flui_foundation::geometry::Size;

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
    /// A box in the line. Behind an `Arc` as a text span is, so that a span takes two words in
    /// its parent's children and in a painter, whichever it is.
    Placeholder(Arc<PlaceholderSpan>),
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

    /// The text of its spans in order, a placeholder as its one character: the span's own shared
    /// text where it has no children, and a new one otherwise.
    #[must_use]
    #[inline]
    pub fn to_plain_text(&self) -> SharedText {
        match self {
            Self::Text(span) => span.to_plain_text(),
            // The object replacement character stands for the placeholder.
            Self::Placeholder(_) => PlaceholderSpan::shared_text().clone(),
        }
    }

    /// Returns spoken text, replacing each span's own text with its authored
    /// accessibility label. Child spans retain their own labels and order, and a placeholder
    /// speaks nothing: what stands in it speaks for itself.
    /// This does not change shaping, selection offsets or painted text.
    #[must_use]
    pub fn to_semantics_text(&self) -> String {
        semantics_pieces(self).collect()
    }

    /// [`Self::to_semantics_text`] as a [`SharedText`]: shares the root span's
    /// existing buffer in `O(1)` without heap allocation when the span has no
    /// children and no accessibility override.
    #[must_use]
    pub fn to_semantics_shared_text(&self) -> SharedText {
        match self {
            Self::Text(span) if span.children.is_empty() => match span.semantics_label() {
                Some(label) => SharedText::from(label),
                None => span.text.clone().unwrap_or_default(),
            },
            Self::Placeholder(_) => SharedText::default(),
            Self::Text(_) => SharedText::from(self.to_semantics_text()),
        }
    }

    /// Whether [`Self::to_semantics_text`] is empty, without building it.
    #[must_use]
    pub fn semantics_text_is_empty(&self) -> bool {
        semantics_pieces(self).all(str::is_empty)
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
        semantics_pieces(self)
            .flat_map(str::bytes)
            .eq(semantics_pieces(other).flat_map(str::bytes))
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
            // A placeholder's box is layout: any change of it lays the text out again.
            (Self::Placeholder(a), Self::Placeholder(b)) => a == b,
            _ => false,
        }
    }

    /// The links of this span tree in document order: each span whose link
    /// covers some content ([`TextSpan::link_covers_content`]), before its
    /// children. A link's position in this list is the identity a paragraph
    /// routes that link's taps, focus and activation by.
    #[must_use]
    pub fn links(&self) -> Vec<&TextLink> {
        DocumentOrder::of(self)
            .filter_map(|span| match span {
                Self::Text(span) if span.link_covers_content() => span.link(),
                Self::Text(_) | Self::Placeholder(_) => None,
            })
            .collect()
    }

    /// The placeholders of this span tree in document order, each with the byte offset of its
    /// character in [`Self::to_plain_text`].
    pub fn placeholders(&self) -> impl Iterator<Item = (usize, &PlaceholderSpan)> {
        let mut end = 0;
        DocumentOrder::of(self).filter_map(move |span| {
            let offset = end;
            end += plain_piece(span).len();
            match span {
                Self::Text(_) => None,
                Self::Placeholder(placeholder) => Some((offset, &**placeholder)),
            }
        })
    }

    /// How many measured placeholders the tree holds: one box is given for each
    /// ([`TextMeasurement::placeholders`](crate::TextMeasurement::placeholders)).
    #[must_use]
    pub fn measured_placeholders(&self) -> usize {
        self.placeholders()
            .filter(|(_, placeholder)| placeholder.is_measured())
            .count()
    }

    /// The byte offset in [`Self::to_plain_text`] of each placeholder's character, in text
    /// order, with the ordinal of each measured one; `None` for a fixed one.
    #[must_use]
    pub fn placeholder_offsets(&self) -> Vec<(usize, Option<PlaceholderOrdinal>)> {
        let mut ordinals = PlaceholderOrdinal::in_order();
        self.placeholders()
            .map(|(offset, placeholder)| {
                let ordinal = placeholder.is_measured().then(|| ordinals.next()).flatten();
                (offset, ordinal)
            })
            .collect()
    }
}

/// The spans of a tree in document order: a span before its children, the children in order.
/// Text offsets, links, spoken text and placeholder ordinals are all counted in it.
struct DocumentOrder<'a> {
    /// The root, not yet yielded.
    root: Option<&'a InlineSpan>,
    /// The children still to visit, innermost span last. Inline up to a
    /// nesting depth no authored paragraph reaches, so a walk allocates nothing.
    pending: SmallVec<[std::slice::Iter<'a, InlineSpan>; 8]>,
}

impl<'a> DocumentOrder<'a> {
    fn of(root: &'a InlineSpan) -> Self {
        Self {
            root: Some(root),
            pending: SmallVec::new(),
        }
    }

    /// The spans beneath `span`, without itself.
    fn beneath(span: &'a TextSpan) -> Self {
        Self {
            root: None,
            pending: smallvec::smallvec![span.children.iter()],
        }
    }
}

impl<'a> Iterator for DocumentOrder<'a> {
    type Item = &'a InlineSpan;

    fn next(&mut self) -> Option<&'a InlineSpan> {
        let span = match self.root.take() {
            Some(root) => root,
            None => loop {
                match self.pending.last_mut()?.next() {
                    Some(span) => break span,
                    None => {
                        self.pending.pop();
                    }
                }
            },
        };
        if let InlineSpan::Text(text) = span
            && !text.children.is_empty()
        {
            self.pending.push(text.children.iter());
        }
        Some(span)
    }
}

/// What `span` itself adds to the plain text, without its children.
fn plain_piece(span: &InlineSpan) -> &str {
    match span {
        InlineSpan::Text(span) => span.text.as_deref().unwrap_or_default(),
        InlineSpan::Placeholder(_) => PlaceholderSpan::TEXT,
    }
}

/// The pieces of [`InlineSpan::to_semantics_text`] in order: each span's
/// authored label, or else its text, before its children's, and nothing for a placeholder.
fn semantics_pieces(span: &InlineSpan) -> impl Iterator<Item = &str> {
    DocumentOrder::of(span).filter_map(|span| match span {
        InlineSpan::Text(span) => span.semantics_label().or(span.text.as_deref()),
        InlineSpan::Placeholder(_) => None,
    })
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
        Self::Placeholder(Arc::new(span))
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
#[derive(Default, Clone, PartialEq)]
#[non_exhaustive]
pub struct TextSpan {
    /// Text content.
    pub text: Option<SharedText>,
    /// Style for this span.
    pub style: Option<TextStyle>,
    /// Child spans.
    pub children: Vec<InlineSpan>,
    /// What few spans have: a label for accessibility, a mouse cursor, a link.
    rare: Option<Box<RareParts>>,
}

/// What few spans have, out of line: a page holds a span for every text on it.
#[derive(Default, Clone, PartialEq)]
struct RareParts {
    semantics_label: Option<String>,
    mouse_cursor: Option<CursorIcon>,
    link: Option<TextLink>,
}

/// Every part of a span under its own name: how a span prints and how it is serialized, whichever
/// of its parts are out of line.
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename = "TextSpan")
)]
struct SpanParts<'a> {
    text: &'a Option<SharedText>,
    style: &'a Option<TextStyle>,
    children: &'a [InlineSpan],
    semantics_label: Option<&'a str>,
    mouse_cursor: Option<CursorIcon>,
    link: Option<&'a TextLink>,
}

impl<'a> From<&'a TextSpan> for SpanParts<'a> {
    fn from(span: &'a TextSpan) -> Self {
        let TextSpan {
            text,
            style,
            children,
            rare,
        } = span;
        let (semantics_label, mouse_cursor, link) = match rare.as_deref() {
            Some(RareParts {
                semantics_label,
                mouse_cursor,
                link,
            }) => (semantics_label.as_deref(), *mouse_cursor, link.as_ref()),
            None => (None, None, None),
        };
        Self {
            text,
            style,
            children,
            semantics_label,
            mouse_cursor,
            link,
        }
    }
}

impl std::fmt::Debug for TextSpan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let SpanParts {
            text,
            style,
            children,
            semantics_label,
            mouse_cursor,
            link,
        } = SpanParts::from(self);
        f.debug_struct("TextSpan")
            .field("text", text)
            .field("style", style)
            .field("children", &children)
            .field("semantics_label", &semantics_label)
            .field("mouse_cursor", &mouse_cursor)
            .field("link", &link)
            .finish()
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for TextSpan {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SpanParts::from(self).serialize(serializer)
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for TextSpan {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// [`SpanParts`], owned.
        #[derive(serde::Deserialize)]
        #[serde(rename = "TextSpan")]
        struct Owned {
            text: Option<SharedText>,
            style: Option<TextStyle>,
            children: Vec<InlineSpan>,
            semantics_label: Option<String>,
            mouse_cursor: Option<CursorIcon>,
            link: Option<TextLink>,
        }
        let Owned {
            text,
            style,
            children,
            semantics_label,
            mouse_cursor,
            link,
        } = Owned::deserialize(deserializer)?;
        let has_rare = semantics_label.is_some() || mouse_cursor.is_some() || link.is_some();
        Ok(Self {
            text,
            style,
            children,
            rare: has_rare.then(|| {
                Box::new(RareParts {
                    semantics_label,
                    mouse_cursor,
                    link,
                })
            }),
        })
    }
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
            rare: _,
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
    pub fn new(text: impl Into<SharedText>) -> Self {
        Self {
            text: Some(text.into()),
            ..Default::default()
        }
    }

    /// Creates a new text span with text and style.
    #[must_use]
    #[inline]
    pub fn styled(text: impl Into<SharedText>, style: TextStyle) -> Self {
        Self {
            text: Some(text.into()),
            style: Some(style),
            ..Default::default()
        }
    }

    /// Creates a span with only children (no direct text).
    #[must_use]
    #[inline]
    pub fn with_children(children: Vec<impl Into<InlineSpan>>) -> Self {
        Self {
            text: None,
            children: children.into_iter().map(Into::into).collect(),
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
    pub fn with_child(mut self, child: impl Into<InlineSpan>) -> Self {
        self.children.push(child.into());
        self
    }

    /// The label an accessibility reader says in place of the span's own text.
    #[must_use]
    pub fn semantics_label(&self) -> Option<&str> {
        self.rare.as_ref()?.semantics_label.as_deref()
    }

    /// The mouse cursor over this span's text. Unset, a link that something
    /// handles shows [`CursorIcon::Pointer`] and other text defers to what
    /// is under it.
    #[must_use]
    pub fn mouse_cursor(&self) -> Option<CursorIcon> {
        self.rare.as_ref()?.mouse_cursor
    }

    /// Where this span's text links to.
    #[must_use]
    pub fn link(&self) -> Option<&TextLink> {
        self.rare.as_ref()?.link.as_ref()
    }

    /// Adds a semantic label for accessibility.
    #[must_use]
    #[inline]
    pub fn with_semantics_label(mut self, label: impl Into<String>) -> Self {
        self.rare.get_or_insert_default().semantics_label = Some(label.into());
        self
    }

    /// Sets the mouse cursor over this span's text.
    #[must_use]
    #[inline]
    pub fn with_mouse_cursor(mut self, cursor: CursorIcon) -> Self {
        self.rare.get_or_insert_default().mouse_cursor = Some(cursor);
        self
    }

    /// Makes this span's text a link to `link`.
    #[must_use]
    #[inline]
    pub fn with_link(mut self, link: impl Into<TextLink>) -> Self {
        self.rare.get_or_insert_default().link = Some(link.into());
        self
    }

    /// Whether this span sets a link that covers some content: its own text or a
    /// descendant's, or a placeholder of either form, with no other link in
    /// between. A link whose children all set their own, or hold neither, links
    /// nothing a reader could see, tap or focus.
    #[must_use]
    pub fn link_covers_content(&self) -> bool {
        fn has_unlinked_content(span: &TextSpan) -> bool {
            span.text.as_deref().is_some_and(|text| !text.is_empty())
                || span.children.iter().any(|child| match child {
                    InlineSpan::Text(child) => {
                        child.link().is_none() && has_unlinked_content(child)
                    }
                    InlineSpan::Placeholder(_) => true,
                })
        }
        self.link().is_some() && has_unlinked_content(self)
    }

    /// The text of this span and all its children in order: its own shared text where it has no
    /// children, and a new one otherwise.
    #[must_use]
    pub fn to_plain_text(&self) -> SharedText {
        if self.children.is_empty() {
            return self.text.clone().unwrap_or_default();
        }
        let mut result = self.text().unwrap_or_default().to_owned();
        result.extend(DocumentOrder::beneath(self).map(plain_piece));
        result.into()
    }

    /// Visits this text span and the text spans beneath it; a placeholder has no
    /// text and is not visited.
    ///
    /// The visitor returns false to leave out the spans beneath the one it was
    /// given.
    #[inline]
    pub fn visit<F>(&self, visitor: &mut F)
    where
        F: FnMut(&TextSpan) -> bool,
    {
        if !visitor(self) {
            return;
        }
        for child in &self.children {
            match child {
                InlineSpan::Text(child) => child.visit(visitor),
                InlineSpan::Placeholder(_) => {}
            }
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
        self.semantics_label().is_some()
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

/// Who gives a placeholder its box.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[expect(
    clippy::exhaustive_enums,
    reason = "text layout handles each form, and a `_` arm would give a placeholder no box"
)]
pub enum PlaceholderSize {
    /// The span states it, in logical pixels.
    Fixed {
        /// Width of the box.
        width: f64,
        /// Height of the box.
        height: f64,
        /// From the box's top down to its baseline; `None` is the bottom edge.
        baseline_offset: Option<f64>,
    },
    /// The owner of the paragraph's children measures it, and gives its
    /// [`PlaceholderDimensions`] with each measurement of the text.
    Measured,
}

/// A box in a line of text: an image, a chip or a widget between the words.
///
/// The box takes one position in the text, a U+FFFC of
/// [`InlineSpan::to_plain_text`], and is aligned against the font of the span
/// that holds it.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct PlaceholderSpan {
    /// Who gives the box its size.
    pub size: PlaceholderSize,
    /// Where the box stands against the span that holds it.
    pub alignment: PlaceholderAlignment,
    /// The baseline of a measured box that [`PlaceholderAlignment::Baseline`] reads.
    pub baseline: TextBaseline,
}

impl PlaceholderSpan {
    /// What a placeholder is in a paragraph's plain text, and the character it is
    /// shaped as: U+FFFC, the object replacement character.
    pub const TEXT: &str = {
        const UTF_8: [u8; OBJECT_REPLACEMENT.len_utf8()] = {
            let mut bytes = [0; OBJECT_REPLACEMENT.len_utf8()];
            OBJECT_REPLACEMENT.encode_utf8(&mut bytes);
            bytes
        };
        match str::from_utf8(&UTF_8) {
            Ok(text) => text,
            Err(_) => panic!("BUG: a character is encoded as UTF-8"),
        }
    };

    /// [`Self::TEXT`], as the text of a span the shaper is given.
    pub(crate) fn shared_text() -> &'static SharedText {
        static TEXT: LazyLock<SharedText> = LazyLock::new(|| PlaceholderSpan::TEXT.into());
        &TEXT
    }

    /// A box of the stated size whose baseline is its bottom edge.
    #[must_use]
    pub fn fixed(width: f64, height: f64, alignment: PlaceholderAlignment) -> Self {
        Self {
            size: PlaceholderSize::Fixed {
                width,
                height,
                baseline_offset: None,
            },
            alignment,
            baseline: TextBaseline::Alphabetic,
        }
    }

    /// A box the paragraph's child at its ordinal sizes.
    #[must_use]
    pub fn measured(alignment: PlaceholderAlignment) -> Self {
        Self {
            size: PlaceholderSize::Measured,
            alignment,
            baseline: TextBaseline::Alphabetic,
        }
    }

    pub(crate) fn is_measured(&self) -> bool {
        matches!(self.size, PlaceholderSize::Measured)
    }
}

/// What the owner of a measured placeholder's box measured, in logical pixels: the span states
/// the alignment and the baseline it is read at.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub struct PlaceholderDimensions {
    /// Width of the box.
    pub width: f64,
    /// Height of the box.
    pub height: f64,
    /// From the box's top down to its baseline; `None` is the bottom edge.
    pub baseline_offset: Option<f64>,
}

impl PlaceholderDimensions {
    /// A box of `size`, whose baseline is its bottom edge.
    #[must_use]
    pub const fn new(size: Size<f64>) -> Self {
        Self {
            width: size.width,
            height: size.height,
            baseline_offset: None,
        }
    }

    /// This box with its baseline `offset` down from its top, or at its bottom edge.
    #[must_use]
    pub fn with_baseline_offset(mut self, offset: impl Into<Option<f64>>) -> Self {
        self.baseline_offset = offset.into();
        self
    }
}

/// The place of a measured placeholder among the measured placeholders of a span tree, in
/// document order: a span before its children, the children in order.
///
/// The n-th belongs to the paragraph's n-th child. It is derived from the tree
/// ([`InlineSpan::placeholder_offsets`]) and names nothing beyond it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceholderOrdinal(u32);

impl PlaceholderOrdinal {
    /// The ordinals from the first on.
    pub(crate) fn in_order() -> impl Iterator<Item = Self> {
        (0..=u32::MAX).map(Self)
    }

    /// Its place in a list with one entry for each measured placeholder.
    #[must_use]
    pub fn index(self) -> usize {
        usize::try_from(self.0).unwrap_or(usize::MAX)
    }
}

/// Where a placeholder's box stands against the span that holds it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum PlaceholderAlignment {
    /// The box's baseline on the span's baseline; a box without one sits on it with its
    /// bottom edge.
    #[default]
    Baseline,
    /// Its bottom edge on the baseline.
    AboveBaseline,
    /// Its top edge on the baseline.
    BelowBaseline,
    /// Its top edge at the top of the span's ascent.
    Top,
    /// Its bottom edge at the bottom of the span's descent.
    Bottom,
    /// Its middle half an x-height above the baseline, as CSS centres an inline box: on the
    /// lowercase letters rather than on the middle of the ascent and descent.
    Middle,
}

#[cfg(test)]
mod tests {
    use super::{InlineSpan, PlaceholderAlignment, PlaceholderSpan, SharedText, TextSpan};

    #[test]
    fn to_semantics_shared_text_shares_leaf_buffer_and_matches_semantics_text() {
        let long = "a".repeat(128);
        let shared = SharedText::from(long.as_str());
        let ptr = shared.as_ptr();
        let leaf: InlineSpan = TextSpan::new(shared).into();
        let out = leaf.to_semantics_shared_text();
        assert_eq!(out.as_str(), long);
        assert_eq!(
            out.as_ptr(),
            ptr,
            "leaf TextSpan without override shares the existing heap buffer"
        );

        let labeled: InlineSpan = TextSpan::new("raw")
            .with_semantics_label("spoken override")
            .into();
        assert_eq!(
            labeled.to_semantics_shared_text().as_str(),
            labeled.to_semantics_text()
        );

        let placeholder: InlineSpan =
            PlaceholderSpan::measured(PlaceholderAlignment::Baseline).into();
        assert!(placeholder.to_semantics_shared_text().is_empty());

        let nested: InlineSpan = TextSpan::new("Hello ")
            .with_child(TextSpan::new("world").with_semantics_label("planet"))
            .with_child(PlaceholderSpan::measured(PlaceholderAlignment::Baseline))
            .into();
        assert_eq!(
            nested.to_semantics_shared_text().as_str(),
            nested.to_semantics_text()
        );
    }
}
