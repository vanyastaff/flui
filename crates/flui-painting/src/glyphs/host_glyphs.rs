//! Glyphs the host draws where the page has no face for them (ADR-0644).

use super::GlyphImage;

/// Which of the host's faces a [`HostGlyph`] is drawn with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostGlyphStyle {
    /// Its text faces, at the regular weight.
    Text,
    /// Its text faces, bold.
    BoldText,
    /// Its emoji face.
    Emoji,
}

/// One glyph to ask the host for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostGlyph<'a> {
    /// The characters it stands for: a grapheme cluster, or several that are drawn as one.
    pub cluster: &'a str,
    /// The face to draw them with.
    pub style: HostGlyphStyle,
    /// Whether it joins the letter before it in the text, as most Arabic letters do.
    pub joins_before: bool,
    /// Whether it joins the letter after it in the text.
    pub joins_after: bool,
    /// Whether it is drawn in colours of its own, as it was measured to be. Not told to who measures it.
    pub in_colour: bool,
}

impl<'a> HostGlyph<'a> {
    /// `cluster` in `style`, joined to nothing.
    #[must_use]
    pub const fn new(cluster: &'a str, style: HostGlyphStyle) -> Self {
        Self {
            cluster,
            style,
            joins_before: false,
            joins_after: false,
            in_colour: false,
        }
    }

    /// This glyph, joined to the letters beside it as said.
    #[must_use]
    pub const fn joined(mut self, before: bool, after: bool) -> Self {
        self.joins_before = before;
        self.joins_after = after;
        self
    }

    /// This glyph, measured to have colours of its own or not.
    #[must_use]
    pub const fn coloured(mut self, in_colour: bool) -> Self {
        self.in_colour = in_colour;
        self
    }
}

/// What a host says of a glyph before it is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct HostGlyphMetrics {
    /// How far the pen moves past it, in ems.
    pub advance: f32,
    /// Whether the host draws it in colours of its own, as most emoji, and not in that of the text: a face
    /// of emoji may have none for a flag, and a face of text may have a picture for an arrow.
    pub in_colour: bool,
}

impl HostGlyphMetrics {
    /// A glyph in the colour of its text, or with `in_colour` in its own.
    #[must_use]
    pub const fn new(advance: f32, in_colour: bool) -> Self {
        Self { advance, in_colour }
    }
}

/// Measures and draws characters with the faces of the host, for a page that cannot have their files.
///
/// Called on the thread that lays out text and on the one that draws it, with no lock of FLUI held.
pub trait HostGlyphs: Send + Sync {
    /// What `glyph` is at any size; `None` where the host cannot tell.
    fn measure(&self, glyph: &HostGlyph<'_>) -> Option<HostGlyphMetrics>;

    /// `glyph` at `size` device pixels an em, its pen `offset` of a pixel right of a whole one, slanted
    /// to the right by `skew_degrees`.
    ///
    /// It comes as a [`GlyphContent::Mask`](super::GlyphContent::Mask), and one measured as in colour as a
    /// [`GlyphContent::Color`](super::GlyphContent::Color); an image of another kind is not drawn.
    fn draw(
        &self,
        glyph: &HostGlyph<'_>,
        size: f32,
        offset: f32,
        skew_degrees: i8,
    ) -> Option<GlyphImage>;
}
