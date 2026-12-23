//! The context a [`CustomPainter`](super::CustomPainter) paints through.
//!
//! A painter draws on the node's canvas at the node's laid-out size and, when
//! it draws text, shapes it through the UI runtime's text context, lent for
//! the call as layout lends it. FLUI has no process-wide font system, so a
//! painter has no other place to shape text from.

use flui_foundation::Arity;
use flui_foundation::geometry::{Rect, Size};
use flui_painting::Canvas;

use super::CustomPainter;
use crate::context::{FragmentRecorder, PaintContext};
use crate::error::{RenderError, RenderResult};
use crate::pipeline::{TextContextMut, TextSource, lend_text};

/// What a [`CustomPainter::paint`](super::CustomPainter::paint) call draws
/// with: the canvas, the size to fill and, on demand, the text context.
///
/// A render object that delegates its painting, as `RenderCustomPaint` does, hands its own
/// [`PaintContext`] to [`Self::paint_with`], so the painter's text loan is the node's: a painter
/// that calls [`Self::text`] is recorded as a text measurer and repaints when a font is
/// registered, and one that never calls it costs nothing.
pub struct CustomPaintContext<'a> {
    surface: Surface<'a>,
    /// `None` for a context built apart from a paint pass
    /// ([`Self::without_text`]).
    text: Option<TextSource<'a>>,
    size: Size,
    own_save: OwnSave,
}

/// Where a painter's canvas comes from.
enum Surface<'a> {
    /// The node's recorder, which lends it when the painter asks.
    Node(&'a mut FragmentRecorder),
    /// It is here.
    Canvas(&'a mut Canvas),
}

/// The save a painter draws in, so that what it leaves ends with it.
#[derive(Clone, Copy)]
enum OwnSave {
    /// None: the canvas is a caller's own, or a bounded drawing's, which is a scope already.
    None,
    /// To be made before the painter's first use of the canvas.
    Due,
    /// Made, at this save count.
    Made(usize),
}

impl std::fmt::Debug for CustomPaintContext<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The canvas is the live recording; report what the painter is given.
        f.debug_struct("CustomPaintContext")
            .field("size", &self.size)
            .field("has_text", &self.text.is_some())
            .finish_non_exhaustive()
    }
}

impl<'a> CustomPaintContext<'a> {
    /// Has `painter` paint what `paint`'s node delegates to it, at the node's laid-out size, on its
    /// canvas and in a save of its own: the transform and the clips the painter leaves end with it.
    ///
    /// The save is made when the painter first asks for the canvas, so one that bounds all it
    /// draws ([`Self::draw_within`]) costs a paint out of view no canvas.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, if the painter leaves a save open or restores one more
    /// than it made.
    pub fn paint_with<A: Arity>(paint: &mut PaintContext<'_, A>, painter: &dyn CustomPainter) {
        let size = paint.size();
        let (recorder, text) = paint.recorder_and_text();
        let mut ctx = CustomPaintContext {
            surface: Surface::Node(recorder),
            text: Some(text),
            size,
            own_save: OwnSave::Due,
        };
        painter.paint(&mut ctx);
        if let OwnSave::Made(count) = ctx.own_save {
            let canvas = ctx.canvas();
            debug_assert_eq!(
                canvas.save_count(),
                count,
                "{painter:?} must pair every canvas.save()/save_layer() with a \
                 matching restore() before paint() returns",
            );
            canvas.restore();
        }
    }

    /// A context over `canvas` alone, with no UI runtime behind it: a test or
    /// tool that records a painter into a canvas of its own. [`Self::text`]
    /// refuses with [`RenderError::TextContextUnavailable`].
    pub fn without_text(canvas: &'a mut Canvas, size: Size) -> Self {
        Self {
            surface: Surface::Canvas(canvas),
            text: None,
            size,
            own_save: OwnSave::None,
        }
    }

    /// The canvas, with its origin at the top left of the box.
    ///
    /// A painter out of view may be handed one that only measures, whose
    /// [`display_list`](Canvas::display_list) lacks the texts and the bounded
    /// drawings: see [`PaintContext::canvas`] for what a painter may read back.
    pub fn canvas(&mut self) -> &mut Canvas {
        let canvas = match &mut self.surface {
            Surface::Node(recorder) => recorder.canvas(),
            Surface::Canvas(canvas) => canvas,
        };
        if matches!(self.own_save, OwnSave::Due) {
            canvas.save();
            self.own_save = OwnSave::Made(canvas.save_count());
        }
        canvas
    }

    /// Paints with `draw`, all of whose ink lies in `bounds`, stated where the canvas draws now.
    ///
    /// A painter out of view is called only to learn how far it draws, and such a call takes
    /// `bounds` for the answer: `draw` is not called, and no text it would shape is. State the
    /// bound of what is costly to build. [`Canvas::draw_within`] says what `bounds` holds and what
    /// of `draw` ends with it.
    ///
    /// ```
    /// use flui_foundation::geometry::{Point, Rect};
    /// use flui_painting::{paint::Paint, styling::Color};
    /// use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
    ///
    /// /// The points of a chart, all of them in the box.
    /// #[derive(Debug)]
    /// struct Sparkline(Vec<Point<f64>>);
    ///
    /// impl CustomPainter for Sparkline {
    ///     fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
    ///         let line = Paint::stroke(Color::BLUE, 1.0);
    ///         // Half of the stroke lies outside the box.
    ///         let bounds = Rect::from_origin_size(Point::ZERO, ctx.size()).expand(0.5);
    ///         ctx.draw_within(bounds, |ctx| {
    ///             for pair in self.0.windows(2) {
    ///                 ctx.canvas().draw_line(pair[0], pair[1], &line);
    ///             }
    ///         });
    ///     }
    ///
    ///     fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
    ///         true
    ///     }
    /// }
    /// ```
    pub fn draw_within(
        &mut self,
        bounds: Rect<f64>,
        draw: impl FnOnce(&mut CustomPaintContext<'_>),
    ) {
        let (text, size) = (self.text, self.size);
        let draw = |canvas: &mut Canvas| {
            draw(&mut CustomPaintContext {
                surface: Surface::Canvas(canvas),
                text,
                size,
                own_save: OwnSave::None,
            });
        };
        match &mut self.surface {
            Surface::Node(recorder) => recorder.draw_within(bounds, draw),
            Surface::Canvas(canvas) => canvas.draw_within(bounds, draw),
        }
    }

    /// The size of the box to paint; paint stays inside it.
    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// The UI runtime's text context, lent for as long as the returned
    /// [`TextContextMut`] lives, to lay out a
    /// [`TextPainter`](flui_painting::TextPainter) through its
    /// [`measurement`](TextContextMut::measurement).
    ///
    /// Asking records the painting node as one that measured text, so
    /// registering a font paints it again. The loan borrows this context:
    /// shape first, then draw on [`Self::canvas`].
    ///
    /// # Errors
    ///
    /// [`RenderError::TextContextBusy`] when an independently held loan
    /// already uses the runtime's text context, and
    /// [`RenderError::TextContextUnavailable`] for a context built
    /// [`without_text`](Self::without_text).
    pub fn text(&mut self) -> RenderResult<TextContextMut<'_>> {
        lend_text(self.text.ok_or(RenderError::TextContextUnavailable)?)
    }
}
