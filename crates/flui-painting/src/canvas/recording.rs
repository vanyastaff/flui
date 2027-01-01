//! A canvas lent to a painter to keep what it draws.

use flui_foundation::geometry::Offset;

use super::Canvas;
use super::measuring::Mode;
use crate::display_list::DisplayList;

/// A [`Canvas`] a recorder lends a painter to draw on.
///
/// [`Self::start_at`] lends the canvas at a place and [`Self::take`] ends the recording and answers
/// what the painter drew and what it learned of the canvas while it drew. No method of the
/// [`Canvas`] the painter holds starts a lent recording, so none takes back what it learned.
#[derive(Debug, Default)]
pub struct RecordingCanvas(Canvas);

/// What a [`RecordingCanvas`] recorded.
#[derive(Debug)]
#[must_use = "dropping `list` discards what was drawn"]
#[non_exhaustive]
pub struct CanvasRecording {
    /// What the painter drew.
    pub list: DisplayList,
    /// Whether a recording started at another origin would be this one, moved: since the start
    /// nothing set the transform outright ([`Canvas::set_transform`]), read where the canvas is
    /// ([`Canvas::transform_matrix`]) or what is drawn there ([`Canvas::bounds`],
    /// [`Canvas::display_list`]), or began a recording of its own ([`Canvas::take_recording`],
    /// [`Canvas::reset`], another canvas in its place). What it set or read inside a bounded
    /// drawing ([`Canvas::draw_within`]) does not count: the bound holds whatever was drawn by it.
    pub moves_with_start: bool,
    /// Whether the painter drew without reading back the commands it had drawn
    /// ([`Canvas::display_list`]), asking how many there are or where they lie
    /// ([`Canvas::len`], [`Canvas::bounds`]) after a bounded drawing, or after a text with a background,
    /// a decoration or a shadow of some of its spans, which may
    /// have recorded nothing, or beginning a recording of its own, so that a
    /// [`MeasuringCanvas`](super::MeasuringCanvas) would have answered for it. What it read inside
    /// a bounded drawing does not count.
    pub drawn_blind: bool,
}

impl RecordingCanvas {
    /// A canvas with nothing drawn on it.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts a recording at `origin`, on the canvas to lend.
    pub fn start_at(&mut self, origin: Offset) -> &mut Canvas {
        self.0.lend_at(origin, Mode::Draws)
    }

    /// The canvas to draw on.
    pub fn canvas(&mut self) -> &mut Canvas {
        &mut self.0
    }

    /// Whether no command was recorded since the last [`Self::take`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.display_list.is_empty()
    }

    /// Ends the recording, as [`Canvas::take_recording`] does.
    pub fn take(&mut self) -> CanvasRecording {
        let moves_with_start = self.0.moves_with_start.get();
        let drawn_blind = self.0.drawn_blind.get();
        CanvasRecording {
            list: self.0.take_recording(),
            moves_with_start,
            drawn_blind,
        }
    }

    /// Ends a recording its painter did not finish, a panic having cut it short, and hands back
    /// what was drawn: a save it left open is not told of.
    pub fn abandon(self) -> DisplayList {
        self.0.display_list
    }

    /// Gives the canvas `buffer`'s room for its next recording ([`Canvas::record_into`]).
    pub fn record_into(&mut self, buffer: DisplayList) {
        self.0.record_into(buffer);
    }
}
