//! What a measurement shaped of a text nothing has laid out yet, kept for the next one and
//! for the layout they come before.
//!
//! A table with an intrinsic column asks each cell for its widest and its narrowest width
//! and then lays it out, and a dry layout is asked for by the parent that lays the text out a
//! moment later. Each of them is told by one shaping: a box changes only where its lines end
//! (ADR-0491). So the first question shapes, and the others move its lines or, where only
//! Parley tells them, break them again.

use std::cell::Cell;
use std::fmt;

use super::{TextResolvedSize, TextSizing};
use crate::parley_text::ParagraphLayout;
use crate::text_layout::FontsKey;

/// A text laid out to measure it, in the last box it was measured in.
pub(super) struct Probe {
    /// The fonts and the sizing it was shaped with: another painter's measurement, or the
    /// layout, may be asked under others.
    pub(super) fonts: FontsKey,
    pub(super) sizing: TextSizing,
    /// Kept as [`TextLayoutCache::answers`](super::TextLayoutCache::answers) is.
    pub(super) answers: Box<[TextResolvedSize]>,
    pub(super) layout: ParagraphLayout,
}

/// A painter's [`Probe`], if a measurement has left one since the last layout.
///
/// What the painter says of its text, a change of it takes the probe away with the layout
/// ([`TextPainter::mark_needs_layout`](super::TextPainter::mark_needs_layout)), so what
/// stands here is of the text and the settings the painter has.
#[derive(Default)]
pub(super) struct ProbeSlot(Cell<Option<Box<Probe>>>);

impl ProbeSlot {
    /// Takes the probe away where it was shaped with `fonts` and `sizing`; drops one of
    /// others, which nothing will ask for again.
    pub(super) fn take(&self, fonts: &FontsKey, sizing: &TextSizing) -> Option<Box<Probe>> {
        self.0
            .take()
            .filter(|probe| probe.fonts.matches(fonts) && probe.sizing.matches(sizing))
    }

    /// Keeps `probe` for the next measurement or the layout.
    pub(super) fn keep(&self, probe: Box<Probe>) {
        self.0.set(Some(probe));
    }

    /// Drops the probe: the text or a setting it was shaped with has changed.
    pub(super) fn clear(&mut self) {
        self.0.take();
    }
}

impl fmt::Debug for ProbeSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProbeSlot").finish_non_exhaustive()
    }
}
