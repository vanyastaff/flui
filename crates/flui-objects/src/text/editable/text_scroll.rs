//! How far a field's text is scrolled on the one axis it scrolls: sideways in a field of one line,
//! down in a field of many (ADR-0485).

use std::ops::Range;

use flui_foundation::panic::FirstPanic;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::view::{ScrollPosition, ViewportLayout, ViewportOffset};
use flui_rendering::{RenderResult, RenderUpdateImpact};

use crate::subscription::RenderSubscription;

/// Lengths under this are rounding of the text's `f32` extents, not text left
/// out of view.
const ROUNDING: f64 = 1e-2;

/// The offset a field's text is scrolled to, which its layout and whoever holds the position move.
#[derive(Debug)]
pub(super) struct TextScroll {
    position: ScrollPosition,
    /// Marks the field for paint when `position` moves, while it is attached.
    listening: Option<RenderSubscription>,
    /// The caret or the text changed since the last layout.
    pub(super) caret_moved: bool,
    /// The next layout starts from the text's start: the offset was one along another axis.
    from_start: bool,
}

impl TextScroll {
    pub(super) fn new() -> Self {
        Self {
            position: ScrollPosition::default(),
            listening: None,
            caret_moved: true,
            from_start: false,
        }
    }

    /// How far into the text the field shows it.
    pub(super) fn pixels(&self) -> f64 {
        self.position.pixels()
    }

    /// How much of the text the field shows, as of the last layout.
    pub(super) fn viewport_dimension(&self) -> f64 {
        self.position.viewport_dimension()
    }

    /// Has the next layout scroll from the text's start, whatever the offset is now.
    pub(super) fn start_over(&mut self) {
        self.from_start = true;
    }

    /// Scrolls through `position` from now on, marking the field through
    /// `handle` while it is attached.
    pub(super) fn set_position(
        &mut self,
        position: ScrollPosition,
        handle: Option<&LocalRenderInvalidationHandle>,
    ) -> RenderUpdateImpact {
        if self.position.ptr_eq(&position) {
            return RenderUpdateImpact::NONE;
        }
        let mut failure = FirstPanic::new();
        let outgoing = std::mem::replace(&mut self.position, position);
        self.from_start = false;
        self.listen(handle, &mut failure);
        failure.retire(outgoing);
        failure.resume();
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }

    /// Repaints the field and publishes its text's new place whenever the
    /// offset moves, for as long as `handle`'s node is attached. Nothing is
    /// listened to without a handle.
    pub(super) fn listen(
        &mut self,
        handle: Option<&LocalRenderInvalidationHandle>,
        failure: &mut FirstPanic,
    ) {
        self.close(failure);
        self.listening = RenderSubscription::subscribe(
            || Some(self.position.listenable()),
            handle,
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS,
            failure,
        );
    }

    pub(super) fn close(&mut self, failure: &mut FirstPanic) {
        if let Some(listening) = self.listening.take() {
            listening.close(failure);
        }
    }

    /// Publishes a field that shows `extent` of a text of `text` and, for a
    /// caret that takes `shown` of it, scrolls by the least that shows it.
    ///
    /// The scroll is part of the layout that moved the caret, so the frame
    /// that paints the edit paints it in view.
    pub(super) fn commit(
        &mut self,
        extent: f64,
        text: f64,
        shown: Option<Range<f64>>,
    ) -> RenderResult<()> {
        let overflow = text - extent;
        let furthest = if overflow > ROUNDING { overflow } else { 0.0 };
        let _ = self.position.apply_viewport_dimension(extent);
        let mut layout = self.position.begin_layout();
        let _ = layout.apply_content_dimensions(0.0, furthest);
        let from = if self.from_start {
            0.0
        } else {
            layout.pixels()
        };
        let to = match shown {
            Some(caret) if caret.start < from => caret.start.clamp(0.0, furthest),
            Some(caret) if caret.end > from + extent + ROUNDING => {
                (caret.end - extent).min(caret.start).clamp(0.0, furthest)
            }
            _ => from,
        };
        if to != layout.pixels() {
            layout.correct_by(to - layout.pixels());
        }
        (self.caret_moved, self.from_start) = (false, false);
        self.position.accept_layout(layout)
    }

    /// Whether any part of a caret that takes `caret` of the text was in view
    /// when the field was last laid out. A part under [`ROUNDING`] does not count: where the text
    /// is scrolled by whole lines, rounding can leave such a part of a line that is out of view.
    pub(super) fn showed(&self, caret: &Range<f64>) -> bool {
        let from = self.position.pixels();
        let to = from + self.position.viewport_dimension();
        (caret.end > from + ROUNDING || caret.start >= from) && caret.start < to - ROUNDING
    }
}
