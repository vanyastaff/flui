//! What a painter holds for its next shaping to start from, besides the layout that is read: what
//! a measurement shaped of a text nothing has laid out yet, or that is laid out as a label and was
//! measured where that does not answer, or the buffers of a layout its text has
//! outdated.
//!
//! A table with an intrinsic column asks each cell for its widest and its narrowest width
//! and then lays it out, and a dry layout is asked for by the parent that lays the text out a
//! moment later. Each of them is told by one shaping: a box changes only where its lines end
//! (ADR-0491). So the first question shapes, and the others move its lines or, where only
//! Parley tells them, break them again.

use std::cell::Cell;
use std::fmt;

use super::sizing::Policy;
use super::{TextResolvedSize, TextSizing};
use crate::parley_text::{ParagraphLayout, ReusableShaping, ShapingBuffers};
use crate::text_layout::FontsKey;
use crate::typography::TextLanguage;

/// A text laid out to measure it, in the last box it was measured in.
pub(super) struct Probe {
    /// The fonts and the sizing it was shaped with (its layout tells the language): another
    /// painter's measurement, or the layout, may be asked under others.
    pub(super) fonts: FontsKey,
    pub(super) sizing: Policy,
    /// Kept as [`TextLayoutCache::answers`](super::TextLayoutCache::answers) is.
    pub(super) answers: Box<[TextResolvedSize]>,
    pub(super) layout: ParagraphLayout,
}

/// What a painter's next shaping starts from.
#[derive(Default)]
enum Start {
    #[default]
    Nothing,
    /// The buffers of a layout of an earlier text or setting: a text near that one in length is
    /// shaped without asking for them again.
    Buffers(ShapingBuffers),
    /// The painter's text as a measurement shaped it.
    Measured(Box<Probe>),
}

/// The one place a painter keeps what its next shaping starts from.
///
/// What is measured here is of the text and the settings the painter has: a change of them leaves
/// the buffers alone ([`TextPainter::mark_needs_layout`](super::TextPainter::mark_needs_layout)).
/// A measurement only borrows the painter, so it takes what stands here, once the sizes of the text are
/// resolved, and puts back what it made. A painter that is asked and never laid out keeps that as long
/// as another keeps its layout.
#[derive(Default)]
pub(super) struct NextShaping(Cell<Start>);

impl NextShaping {
    /// Takes the text a measurement shaped with `fonts` and `sizing` in `language`. One of others
    /// stays until the next takes its place.
    pub(super) fn take_measured(
        &self,
        fonts: &FontsKey,
        sizing: &TextSizing,
        language: Option<TextLanguage>,
    ) -> Option<Box<Probe>> {
        match self.0.take() {
            Start::Measured(probe)
                if probe.fonts.matches(fonts)
                    && probe.sizing.matches(sizing)
                    && probe.layout.language() == language =>
            {
                Some(probe)
            }
            start => {
                self.0.set(start);
                None
            }
        }
    }

    /// Takes what a shaping with `fonts` and `sizing` in `language` starts from. A text measured with
    /// others is not that: it is this same text, which is shaped in new buffers under another size,
    /// font or language (`Shaping::serves`).
    pub(super) fn take(
        &self,
        fonts: &FontsKey,
        sizing: &TextSizing,
        language: Option<TextLanguage>,
    ) -> Option<ReusableShaping> {
        if let Some(probe) = self.take_measured(fonts, sizing, language) {
            return Some(ReusableShaping::Shaping(probe.layout));
        }
        match self.0.take() {
            Start::Buffers(buffers) => Some(ReusableShaping::Buffers(buffers)),
            Start::Nothing | Start::Measured(_) => None,
        }
    }

    /// Keeps `probe` for the next measurement or the layout.
    pub(super) fn keep(&self, probe: Box<Probe>) {
        self.0.set(Start::Measured(probe));
    }

    /// The buffers of `layout`, which nothing reads any more.
    pub(super) fn of_buffers(layout: ParagraphLayout) -> Self {
        Self(Cell::new(Start::Buffers(layout.into_buffers())))
    }

    /// What is left of this where the text or a setting it was measured with has changed: the buffers.
    pub(super) fn outdated(self) -> Self {
        match self.0.into_inner() {
            Start::Measured(probe) => Self::of_buffers(probe.layout),
            start => Self(Cell::new(start)),
        }
    }
}

impl fmt::Debug for NextShaping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NextShaping").finish_non_exhaustive()
    }
}
