//! A pane of glass recorded among the draws of an open segment (ADR-0230).
//!
//! The panes of a backdrop group read what stood under the first of them, so a later one may be
//! drawn before whatever it shares no pixel with: a page of cards, each a pane and what lies on it,
//! comes to its panes and one segment, where a segment sealed at each pane gives one to a card.

use super::{DrawSegment, RecordedRun};
use crate::record::ink::PixelBox;

/// The most boxes a segment is held apart by; what is drawn past them widens the last.
const MAX_BOXES: usize = 64;

/// The pixels a segment's draws may change, told between the panes recorded among them.
#[derive(Debug, Clone, Default)]
pub(crate) struct PartedDraws {
    /// The runs [`Self::boxes`] hold. No later draw joins one of them, so a box stays true.
    runs: usize,
    boxes: Vec<PixelBox>,
}

impl PartedDraws {
    /// Forgets them, for a segment whose runs were taken back or cleared.
    pub(crate) fn clear(&mut self) {
        self.runs = 0;
        self.boxes.clear();
    }

    fn hold(&mut self, drawn: PixelBox) {
        if drawn.is_empty() {
            return;
        }
        if self.boxes.len() == MAX_BOXES
            && let Some(last) = self.boxes.last_mut()
        {
            *last = last.union(drawn);
        } else {
            self.boxes.push(drawn);
        }
    }
}

impl DrawSegment {
    /// Whether no draw recorded so far may change a pixel of `pane`. A draw recorded after this
    /// starts a run of its own.
    pub(crate) fn is_apart_from(&mut self, pane: PixelBox) -> bool {
        let drawn = self.runs[self.parted.runs..]
            .iter()
            .map(|run| run.ink.unwrap_or_else(|| self.ink_of(&run.kind)))
            .fold(PixelBox::EMPTY, PixelBox::union);
        self.parted.runs = self.runs.len();
        self.parted.hold(drawn);
        !self.parted.boxes.iter().any(|drawn| drawn.meets(pane))
    }

    /// The last run, where a later draw may join it: no pane was recorded after it.
    pub(super) fn last_open_run(&self) -> Option<&RecordedRun> {
        self.runs[self.parted.runs..].last()
    }
}
