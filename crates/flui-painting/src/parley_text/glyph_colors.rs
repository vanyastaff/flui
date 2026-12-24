//! The colours a paragraph's spans paint their glyphs in, held beside its shaping,
//! which has none: a colour moves no glyph, so texts that differ in colour alone
//! share one shaping.

use crate::styling::Color;
use crate::text_layout::paint_color;
use crate::typography::TextStyle;

/// The colour of each span's glyphs, in shaping order, where it is not the one the
/// paragraph is drawn in. Two texts that paint alike have equal ones, whatever
/// either is drawn in.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GlyphColors {
    /// Empty where every span takes the paragraph's.
    spans: Box<[Option<Color>]>,
}

impl GlyphColors {
    /// The colours of spans styled `styles`, each merged over its ancestors', in a
    /// paragraph drawn in `drawn`.
    ///
    /// A span that names the very colour `drawn` is takes the paragraph's, so the painting
    /// they are collected into is drawn in `drawn` and in no other colour.
    pub(crate) fn of<'a>(
        styles: impl Iterator<Item = Option<&'a TextStyle>> + Clone,
        drawn: Color,
    ) -> Self {
        let own = styles.map(|style| style.and_then(paint_color).filter(|own| *own != drawn));
        // Most paragraphs are of one colour: they ask the heap for nothing here.
        if own.clone().all(|color| color.is_none()) {
            return Self::default();
        }
        Self {
            spans: own.collect::<Box<[Option<Color>]>>(),
        }
    }

    /// Whether every span takes the paragraph's colour.
    pub(crate) fn is_uniform(&self) -> bool {
        self.spans.is_empty()
    }

    /// How many spans take another colour than the one before them.
    pub(crate) fn changes(&self) -> usize {
        self.spans.windows(2).filter(|two| two[0] != two[1]).count()
    }

    /// The colour of span `span`, `None` where it takes the paragraph's.
    pub(crate) fn at(&self, span: usize) -> Option<Color> {
        self.spans.get(span).copied().flatten()
    }
}
