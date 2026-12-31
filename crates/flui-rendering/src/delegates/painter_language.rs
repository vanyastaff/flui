//! The language of the text a custom painter draws.

use std::cell::Cell;

use flui_painting::typography::TextLanguage;

use crate::RenderUpdateImpact;
use crate::layout::RenderConfig;

/// The language of what a [`CustomPainter`](super::CustomPainter) writes where neither the text nor
/// its [`TextPainter`](flui_painting::TextPainter) names one (ADR-0574 §2), as a part of the
/// configuration of the render object that shows the painter.
///
/// Another language paints the object again once one of its painters has asked for the text context
/// ([`CustomPaintContext::text`](super::CustomPaintContext::text)), whatever
/// [`should_repaint`](super::CustomPainter::should_repaint) says, and marks nothing before.
#[derive(Debug, Default)]
pub struct PainterLanguage {
    language: Option<TextLanguage>,
    /// Whether a painter has asked for the text context. It stays: a painter need not write in
    /// every paint.
    is_asked: Cell<bool>,
}

impl PainterLanguage {
    /// `language`, not asked for yet.
    #[must_use]
    pub const fn new(language: Option<TextLanguage>) -> Self {
        Self {
            language,
            is_asked: Cell::new(false),
        }
    }

    /// The language, for a painter that is about to write.
    pub(super) fn ask(&self) -> Option<TextLanguage> {
        self.is_asked.set(true);
        self.language
    }
}

impl RenderConfig for PainterLanguage {
    type Recall = ();
    type Left = ();

    fn update(&mut self, next: &mut Self) -> RenderUpdateImpact {
        if self.language == next.language {
            return RenderUpdateImpact::NONE;
        }
        self.language = next.language;
        if self.is_asked.get() {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::NONE
        }
    }
}
