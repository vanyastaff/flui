//! A canvas that learns how far a painter's drawing reaches and keeps none of it
//! (ADR-0490 §4).

use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::panic::{catch, discard_payload, drop_contained};

use super::Canvas;
use crate::display_list::{DamageExtent, DisplayList};

/// The most commands a [`MeasuringCanvas`] keeps room for between recordings: a node that draws
/// more lets its buffer go.
const KEPT_ROOM: usize = 256;

/// What a canvas does with a draw whose extent is known before what it draws is built.
#[derive(Clone, Copy, Debug)]
pub(super) enum Mode {
    /// Records it, as every other draw.
    Draws,
    /// Adds its extent alone, and counts it among the `unbuilt`.
    Measures { unbuilt: usize },
}

impl Mode {
    /// Measures, with nothing left unbuilt so far.
    const MEASURES: Self = Self::Measures { unbuilt: 0 };
}

/// What a draw adds to a recording that leaves it unbuilt.
pub(crate) struct Outline {
    /// What it adds to [`Canvas::bounds`].
    pub(crate) bounds: Rect<f64>,
    /// What it adds to [`DisplayList::damage_extent`].
    pub(crate) extent: DamageExtent,
}

/// A [`Canvas`] a painter draws on to be measured.
///
/// [`Self::start_at`] lends the canvas and [`Self::take`] ends the recording and answers how far
/// what was drawn reaches. A draw whose extent is known before what it draws is built (a
/// paragraph's, a text shadow's) adds the extent and builds nothing, and the backgrounds and the
/// decorations of a text may be one such box. The canvas counts it and
/// its bounds ([`Canvas::len`], [`Canvas::bounds`]), and its list lacks the command, so a painter
/// that reads the list back, or takes it, does not find what it drew. A bounded drawing
/// ([`Canvas::draw_within`]) is not run: it adds its bound to the extent and counts once, whatever
/// it would record, and nothing to the bounds, so neither answers for one drawn after it.
/// [`RecordingMeasure::drawn_blind`] says whether a painter read any of these, or put another
/// canvas in the place of the one it was lent.
#[derive(Debug)]
pub struct MeasuringCanvas {
    canvas: Canvas,
    /// How far the bounded drawings made before the canvas was lent reach
    /// ([`Self::add_bound`]).
    bounded: Option<DamageExtent>,
}

/// What a [`MeasuringCanvas`] learned of one recording.
#[derive(Debug)]
#[must_use = "dropping `held` can run a caller's code"]
#[non_exhaustive]
pub struct RecordingMeasure {
    /// The [`damage_extent`](DisplayList::damage_extent) a drawing of the recording has, or one
    /// that holds it. `None` when it draws nothing.
    pub extent: Option<DamageExtent>,
    /// Whether a recording started at another origin would have the same extent, moved
    /// ([`CanvasRecording::moves_with_start`](super::CanvasRecording::moves_with_start)).
    pub moves_with_start: bool,
    /// Whether the painter drew without reading back the commands it had drawn
    /// ([`CanvasRecording::drawn_blind`](super::CanvasRecording::drawn_blind)), so that the extent
    /// is the one of its drawing: when it is not, only a drawing tells how far it reaches.
    pub drawn_blind: bool,
    /// The recording, where it holds a value whose drop can run a caller's code (a list
    /// recorded elsewhere, with a paragraph in a caller's font): the taker drops it where that
    /// code may run.
    pub held: Option<DisplayList>,
}

impl MeasuringCanvas {
    /// A measuring canvas with nothing drawn on it.
    #[must_use]
    pub fn new() -> Self {
        let mut canvas = Canvas::new();
        canvas.mode = Mode::MEASURES;
        Self {
            canvas,
            bounded: None,
        }
    }

    /// Starts a recording at `origin`, on the canvas to lend.
    pub fn start_at(&mut self, origin: Offset) -> &mut Canvas {
        // The drawings bounded before are of this recording, and nothing counts their commands.
        self.canvas.count_in_doubt = self.bounded.is_some();
        self.canvas.lend_at(origin, Mode::MEASURES)
    }

    /// The canvas to draw on.
    pub fn canvas(&mut self) -> &mut Canvas {
        &mut self.canvas
    }

    /// Adds to the recording about to start at `origin` what [`Canvas::draw_within`] would of a
    /// drawing within `bounds`, for a painter that may draw nothing else: then the canvas is not
    /// lent, and [`Self::take_bounded`] ends the recording.
    pub fn add_bound(&mut self, origin: Offset, bounds: Rect<f64>) {
        if !origin.is_finite() {
            // A canvas there refuses everything drawn on it.
            return;
        }
        let extent = DamageExtent::of_bound(bounds).moved(origin);
        self.bounded = Some(self.bounded.map_or(extent, |other| other.union(extent)));
    }

    /// Ends a recording no canvas was lent for, and answers how far its bounded drawings reach.
    pub fn take_bounded(&mut self) -> Option<DamageExtent> {
        self.bounded.take()
    }

    /// Whether nothing was drawn since the last [`Self::take`].
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.bounded.is_none() && self.canvas.draws() == 0
    }

    /// Ends the recording, as [`Canvas::take_recording`] does, and answers what it learned.
    ///
    /// The recording is dropped here, unless it is handed back ([`RecordingMeasure::held`]), and
    /// its room stays the canvas's up to a bound. A panic out of that drop is discarded: nothing
    /// asked for what it held, so no paint failed with it.
    pub fn take(&mut self) -> RecordingMeasure {
        self.canvas.report_finished();
        self.learned()
    }

    /// Ends a recording its painter did not finish, a panic having cut it short: a save it left
    /// open is not told of.
    pub fn abandon(mut self) -> RecordingMeasure {
        self.learned()
    }

    fn learned(&mut self) -> RecordingMeasure {
        let Self { canvas, bounded } = self;
        let extent = match (bounded.take(), canvas.display_list.extent_at_any_scale()) {
            (Some(bounded), Some(drawn)) => Some(bounded.union(drawn)),
            (bounded, drawn) => bounded.or(drawn),
        };
        let moves_with_start = canvas.moves_with_start.get();
        let drawn_blind = canvas.drawn_blind.get();
        let list = &mut canvas.display_list;
        let held = list.holds_callers_value().then(|| std::mem::take(list));
        if list.room() > KEPT_ROOM {
            drop_contained(std::mem::take(list));
        }
        canvas.start_anew();
        canvas.mode = Mode::MEASURES;
        if let Err(panic) = catch(|| canvas.display_list.clear()) {
            discard_payload(panic.into_payload());
        }
        RecordingMeasure {
            extent,
            moves_with_start,
            drawn_blind,
            held,
        }
    }
}

impl Default for MeasuringCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl Canvas {
    /// Draws with `draw`, or on a canvas that only measures adds `outline`, what the drawing
    /// reaches, and leaves the drawing unbuilt. `None` where it would draw nothing.
    pub(crate) fn draw_or_measure(
        &mut self,
        outline: impl FnOnce() -> Option<Outline>,
        draw: impl FnOnce(&mut Self),
    ) {
        let Mode::Measures { unbuilt } = &mut self.mode else {
            draw(self);
            return;
        };
        // A drawing under a refused transform records nothing.
        if self.transform_refusal.is_none()
            && let Some(outline) = outline()
        {
            *unbuilt += 1;
            self.display_list
                .note(&self.transform, self.clip, outline.bounds, outline.extent);
        }
    }

    /// [`Self::draw_or_measure`] of a drawing that may record nothing, which building it tells:
    /// a measure counts it, so from here on neither canvas answers for the count and the box
    /// ([`CanvasRecording::drawn_blind`](super::CanvasRecording::drawn_blind)).
    pub(crate) fn draw_or_measure_in_doubt(
        &mut self,
        outline: impl FnOnce() -> Option<Outline>,
        draw: impl FnOnce(&mut Self),
    ) {
        self.count_in_doubt = true;
        self.draw_or_measure(outline, draw);
    }

    /// Leaves the count and the box of this recording untold, as after
    /// [`Self::draw_or_measure_in_doubt`]: a measure of what is about to be drawn may add it as one.
    pub(crate) fn leave_count_in_doubt(&mut self) {
        self.count_in_doubt = true;
    }

    /// Whether what is drawn is only measured.
    pub(crate) fn only_measures(&self) -> bool {
        matches!(self.mode, Mode::Measures { .. })
    }

    /// How many draws were recorded or, on a canvas that only measures, left unbuilt.
    pub(super) fn draws(&self) -> usize {
        let unbuilt = match self.mode {
            Mode::Draws => 0,
            Mode::Measures { unbuilt } => unbuilt,
        };
        self.display_list.len() + unbuilt
    }
}
