//! `Canvas` — records drawing commands into a [`DisplayList`].
//!
//! This is the surface a `CustomPaint` painter is written against: every
//! command is recorded with the current
//! transform baked in, clips are scoped by `save`/`restore`, and nothing is
//! rasterised here — `flui-engine` replays the list.
//!
//! - `state`     — save/restore/save_layer.
//! - `transform` — translate/scale/rotate/skew/transform.
//! - `clipping`  — clip_rect/clip_rrect/clip_rsuperellipse/clip_path.
//! - `drawing`   — the `draw_*` methods, one per `DrawOp` variant.
//! - `scoped`    — `with_*` helpers that pair a `save` with its `restore`.
//! - `bounded`: [`Canvas::draw_within`], a drawing whose painter states how far it reaches.
//! - `recording`: [`RecordingCanvas`], which lends a painter a canvas and keeps what it draws.
//! - `measuring`: [`MeasuringCanvas`], which lends one and keeps only how far the drawing reaches.

use std::cell::Cell;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Rect};

use crate::display_list::{
    ClipBox, DisplayList, DrawOp, Paint, Payload, PayloadId, TransformRefusal,
};

#[cfg(debug_assertions)]
mod bound_check;
mod bounded;
mod clipping;
mod drawing;
mod measuring;
mod paint_pool;
mod recording;
mod scoped;
mod state;
mod transform;

use measuring::Mode;
pub(crate) use measuring::Outline;
pub use measuring::{MeasuringCanvas, RecordingMeasure};
use paint_pool::PaintPool;
pub use recording::{CanvasRecording, RecordingCanvas};
pub(crate) use state::CanvasState;

/// Records drawing commands into a [`DisplayList`]; `flui-engine` replays
/// them.
///
/// ```rust
/// use flui_painting::{Canvas, paint::Paint};
/// use flui_foundation::geometry::Rect;
/// use flui_painting::styling::Color;
///
/// let mut canvas = Canvas::new();
/// canvas.save();
/// canvas.translate(50.0, 50.0);
/// canvas.rotate(std::f64::consts::FRAC_PI_4);
/// canvas.draw_rect(
///     Rect::from_ltrb(10.0, 10.0, 100.0, 100.0),
///     &Paint::fill(Color::RED),
/// );
/// canvas.restore();
/// let display_list = canvas.finish();
/// assert_eq!(display_list.len(), 3);
/// ```
#[derive(Debug)]
pub struct Canvas {
    /// Commands being recorded.
    pub(crate) display_list: DisplayList,

    /// Current transform matrix.
    pub(crate) transform: Matrix4,

    /// Why every op recorded under `transform` is refused, `None` when ops
    /// record: `TransformRefusal::of(&transform)`, set wherever `transform` is.
    pub(crate) transform_refusal: Option<TransformRefusal>,

    /// The box the clips open now leave open, which cuts what each draw is said to reach.
    pub(crate) clip: ClipBox,

    /// Save/restore stack (stores previous states).
    pub(crate) save_stack: Vec<CanvasState>,

    /// While a bounded drawing of this recording is made ([`Canvas::draw_within`]), how many
    /// saves were open when it began: a `restore` in it reaches none of them.
    bounded_from: Option<usize>,

    /// The paints drawn with, equal ones in one allocation, each with whether its values are
    /// finite, checked once when it was interned.
    paints: PaintPool,

    /// Whether a draw is recorded or only measured. A [`MeasuringCanvas`] sets it as it lends
    /// the canvas, and every start of a recording of the painter's own
    /// ([`Canvas::take_recording`], [`Canvas::reset`]) sets it back to draw.
    mode: Mode,

    /// Whether the recording being made is a lent one ([`Canvas::lend_at`]) that a start at
    /// another origin would have made the same, moved: outside a bounded drawing
    /// ([`Canvas::draw_within`]) its painter neither set the transform outright nor read where the
    /// canvas is or what is on it.
    moves_with_start: Cell<bool>,

    /// Whether the recording being made is a lent one whose painter has not read back, outside a
    /// bounded drawing, the commands it drew.
    drawn_blind: Cell<bool>,

    /// Whether the recording holds a draw a canvas that only measures cannot count: one that may
    /// have recorded nothing ([`Self::draw_or_measure_in_doubt`]) or several commands it tells as one
    /// ([`Self::leave_count_in_doubt`]), or a bounded drawing
    /// ([`Self::draw_within`]).
    count_in_doubt: bool,
}

/// The most saved states whose room [`Canvas::take_recording`] keeps for the
/// next recording.
const KEPT_SAVES: usize = 32;

impl Canvas {
    /// Creates a new empty canvas.
    #[must_use]
    pub fn new() -> Self {
        Self {
            display_list: DisplayList::new(),
            transform: Matrix4::identity(),
            transform_refusal: None,
            clip: ClipBox::default(),
            save_stack: Vec::new(),
            bounded_from: None,
            paints: PaintPool::default(),
            mode: Mode::Draws,
            moves_with_start: Cell::new(false),
            drawn_blind: Cell::new(false),
            count_in_doubt: false,
        }
    }

    /// Records `op` under the current transform; an op that is not finite, or one under a
    /// transform that is not finite or has a perspective row, is refused by
    /// the list (ADR-0306 §4, ADR-0465 §2).
    #[inline]
    pub(crate) fn record(&mut self, op: DrawOp) {
        let paints = &self.paints;
        self.display_list.record(
            &self.transform,
            self.transform_refusal,
            &mut self.clip,
            op,
            |paint| paints.finite(paint),
        );
    }

    /// Records the op `op` builds around the id of `payload`, which the list
    /// keeps beside its commands (ADR-0333).
    pub(crate) fn record_with<T: Payload>(
        &mut self,
        payload: T,
        op: impl FnOnce(PayloadId<T>) -> DrawOp,
    ) {
        let paints = &self.paints;
        self.display_list.record_with(
            &self.transform,
            self.transform_refusal,
            &mut self.clip,
            payload,
            op,
            |paint| paints.finite(paint),
        );
    }

    /// Counts a draw refused before constructing its [`DrawOp`], under the
    /// transform's refusal when it has one, as [`Self::record`] counts it.
    #[inline]
    pub(crate) fn refuse_non_finite_draw(&mut self) {
        self.display_list
            .refuse_non_finite_draw(self.transform_refusal);
    }

    /// The allocation that holds `paint`, shared by every draw with an equal one, or a new
    /// one where this canvas has not met it.
    pub(crate) fn intern_paint(&mut self, paint: &Paint) -> Arc<Paint> {
        self.paints.intern(paint)
    }

    /// Returns an `Option<Arc<Paint>>` interned through the canvas
    /// pool, mirroring the `Option<&Paint>` shape used by the
    /// image-family `draw_*` APIs.
    #[inline]
    pub(crate) fn intern_optional_paint(&mut self, paint: Option<&Paint>) -> Option<Arc<Paint>> {
        paint.map(|p| self.intern_paint(p))
    }

    // ===== Finalization =====

    /// Finishes recording and returns the [`DisplayList`].
    ///
    /// Consumes the canvas. On unrestored save() calls, fires
    /// `debug_assert!` (caught during tests) and `tracing::warn!`
    /// (release-build observability); release builds finalise silently.
    pub fn finish(self) -> DisplayList {
        self.report_finished();
        self.display_list
    }

    /// Finishes the recording made so far, as [`Self::finish`] does, and
    /// leaves the canvas empty at the identity transform to record the next
    /// one.
    ///
    /// The paints it interned that hold no shader stay interned, while they are few: a
    /// next recording drawing with an equal paint shares its allocation. A
    /// paint with a shader is let go, since a shader can hold a caller's
    /// image whose last drop must not wait for a later recording.
    #[must_use = "the recording is returned; dropping it discards what was drawn"]
    pub fn take_recording(&mut self) -> DisplayList {
        self.report_finished();
        let recording = std::mem::take(&mut self.display_list);
        self.start_anew();
        recording
    }

    /// Leaves everything but the list as a new recording starts with it. No caller's code runs:
    /// a paint and the shader in it are the framework's own data.
    fn start_anew(&mut self) {
        self.transform = Matrix4::identity();
        self.transform_refusal = None;
        self.mode = Mode::Draws;
        self.clip = ClipBox::default();
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        self.count_in_doubt = false;
        self.bounded_from = None;
        self.save_stack.clear();
        self.paints.end_recording();
        // The canvas lives on between recordings: one that saved far more than the next
        // needs keeps none of that room.
        if self.save_stack.capacity() > KEPT_SAVES {
            self.save_stack = Vec::new();
        }
    }

    /// Starts the recording a lender lends its painter, at `origin`.
    fn lend_at(&mut self, origin: Offset, mode: Mode) -> &mut Self {
        if origin != Offset::ZERO {
            self.translate(origin.dx, origin.dy);
        }
        self.mode = mode;
        self.moves_with_start.set(true);
        self.drawn_blind.set(true);
        self
    }

    /// The list recorded so far, for a painter to read. It lies where the canvas is, and on a
    /// canvas that only measures it lacks the commands it left unbuilt, so what the painter makes
    /// of it neither moves with the canvas ([`CanvasRecording::moves_with_start`]) nor is what a
    /// measure answers for ([`CanvasRecording::drawn_blind`]).
    fn read_back(&self) -> &DisplayList {
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        &self.display_list
    }

    /// Before an answer that counts what is drawn: where a draw may have recorded nothing, or any
    /// number of commands, what a canvas that only measures answers is not what a drawing does, so
    /// the painter is one that read back. A canvas that draws tells of it too, or a paint would say
    /// of the painter that a measure answers for it.
    fn tell_of_doubt(&self) {
        if self.count_in_doubt {
            self.drawn_blind.set(false);
        }
    }

    /// Gives the canvas `buffer`'s room for its next recording: a list a
    /// scene let go of, or one appended to another, is recorded into again instead of a new
    /// one growing from nothing. The canvas takes what has more room than its own, and only
    /// while it has recorded nothing (no command, no refused op, no measured extent);
    /// otherwise `buffer` drops.
    pub fn record_into(&mut self, mut buffer: DisplayList) {
        let untouched = self.display_list.is_empty()
            && self.display_list.refused().is_empty()
            && self.display_list.damage_extent().is_none();
        if untouched {
            buffer.clear();
            self.display_list.take_room(&mut buffer);
        }
    }

    /// What [`Self::finish`] and [`Self::take_recording`] report about the
    /// recording they end.
    fn report_finished(&self) {
        debug_assert!(
            self.save_stack.is_empty(),
            "Canvas finished with {} unrestored save() calls",
            self.save_stack.len()
        );

        if !self.save_stack.is_empty() {
            tracing::warn!(
                unrestored_saves = self.save_stack.len(),
                "Canvas finished with unrestored save() calls"
            );
        }

        let refused = self.display_list.refused();
        if !refused.is_empty() {
            tracing::warn!(
                transform = refused.transform,
                geometry = refused.geometry,
                perspective = refused.perspective,
                dropped_mask_filters = refused.dropped_mask_filters,
                "Canvas refused ops for non-finite values or a perspective row (which a Transform3d layer draws), or kept draws without their mask filter: an image, an atlas, a vertex mesh, an arc or a double rounded rectangle draws sharp"
            );
        }

        tracing::trace!(
            commands = self.display_list.len(),
            bounds = ?self.display_list.bounds(),
            "Canvas finalized"
        );
    }

    /// Returns a reference to the inner display list without consuming
    /// the canvas.
    ///
    /// A render object out of view may be painted only to learn how far it draws. The list then
    /// lacks the texts it drew, though [`Self::len`] and [`Self::bounds`] count them, and the
    /// commands of its bounded drawings ([`Self::draw_within`]), which neither counts.
    pub fn display_list(&self) -> &DisplayList {
        self.read_back()
    }

    /// Resets the canvas to its initial state, clearing all commands and
    /// state. More efficient than `Canvas::new()` when reusing.
    ///
    /// Every field is reset before the recorded ops are dropped: an op's
    /// destructor can run user code (a paragraph's font bytes are a caller's
    /// `Arc<dyn AsRef<[u8]>>`), and one that panics leaves an empty canvas
    /// with no cached extent (ADR-0306 §7).
    pub fn reset(&mut self) {
        let commands = std::mem::take(&mut self.display_list);
        let paints = std::mem::take(&mut self.paints);
        self.transform = Matrix4::identity();
        self.transform_refusal = None;
        self.mode = Mode::Draws;
        self.clip = ClipBox::default();
        self.moves_with_start.set(false);
        self.drawn_blind.set(false);
        self.count_in_doubt = false;
        self.bounded_from = None;
        self.save_stack.clear();
        drop(paints);
        drop(commands);
    }

    // ===== Query Methods =====

    /// The room, in paints and in saved states, the canvas holds for its next
    /// recording: a probe for the crate's tests, outside the public API.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    #[doc(hidden)]
    pub fn kept_room(&self) -> (usize, usize) {
        (self.paints.room(), self.save_stack.capacity())
    }

    /// Whether nothing was drawn or clipped so far.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The number of drawing commands recorded so far, the ones a canvas that only measures left
    /// unbuilt included.
    #[inline]
    #[must_use]
    pub fn len(&self) -> usize {
        self.tell_of_doubt();
        self.draws()
    }

    /// The union of every recorded command that contributes bounds, or
    /// `None` when none has yet. It lies where the canvas is, so what is drawn by it does not
    /// move with the canvas ([`CanvasRecording::moves_with_start`]).
    #[inline]
    #[must_use]
    pub fn bounds(&self) -> Option<Rect<f64>> {
        self.moves_with_start.set(false);
        self.tell_of_doubt();
        self.display_list.bounds()
    }
}

impl Default for Canvas {
    fn default() -> Self {
        Self::new()
    }
}

/// Allow zero-cost conversion from Canvas to DisplayList reference.
///
/// This enables generic functions that accept `impl AsRef<DisplayList>`
/// to work with Canvas.
impl AsRef<DisplayList> for Canvas {
    fn as_ref(&self) -> &DisplayList {
        self.read_back()
    }
}
