//! The context a [`CustomPainter`] paints through.
//!
//! A painter draws on the node's canvas at the node's laid-out size and, when
//! it draws text, shapes it through the UI runtime's text context, lent for
//! the call as layout lends it. FLUI has no process-wide font system, so a
//! painter has no other place to shape text from.

use flui_foundation::Arity;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Rect, Size};
use flui_layer::{ColorTrack, LineTrack, PictureMotionLayer, TrackTime};
use flui_painting::Canvas;
use flui_painting::paint::{Clip, ClipOp};
use flui_painting::styling::Color;

use super::{CustomPainter, InkMotion, PainterLanguage};
use crate::context::{FragmentRecorder, PaintContext};
use crate::error::{RenderError, RenderResult};
use crate::pipeline::{TextContextMut, TextSource, lend_text};

/// What a [`CustomPainter::paint`] call draws with: the canvas, the size to fill, the device pixel
/// ratio and, on demand,
/// the text context.
///
/// A render object that delegates its painting, as `RenderCustomPaint` does, hands its own
/// [`PaintContext`] to [`Self::paint_with`], so the painter's text loan is the node's: a painter
/// that calls [`Self::text`] is recorded as a text measurer and repaints when a font is
/// registered, and one that never calls it costs nothing.
pub struct CustomPaintContext<'a> {
    surface: Surface<'a>,
    /// `None` for a context built apart from a paint pass
    /// ([`Self::without_text`]), and for a painter that writes none.
    text: Option<TextSource<'a>>,
    /// The language of a text that names none; `None` without text.
    language: Option<&'a PainterLanguage>,
    size: Size,
    device_pixel_ratio: DevicePixelRatio,
    own_save: OwnSave,
    /// Tracks that rest by then have been drawn to their end.
    settled: Option<TrackTime>,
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
    /// A track that rests by `settled` was drawn to its end, and is not stated again
    /// ([`Self::draw_in_moving_color`], [`Self::draw_in_motion`]).
    ///
    /// `language` is that of the text the painter writes, and learns whether it writes: keep it as a
    /// part of the node's configuration, so that another language paints the node again.
    ///
    /// The save is made when the painter first asks for the canvas, so one that bounds all it
    /// draws ([`Self::draw_within`]) costs a paint out of view no canvas.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, if the painter leaves a save open or restores one more
    /// than it made.
    pub fn paint_with<A: Arity>(
        paint: &mut PaintContext<'_, A>,
        painter: &dyn CustomPainter,
        settled: Option<TrackTime>,
        language: &PainterLanguage,
    ) {
        let size = paint.size();
        let device_pixel_ratio = paint.device_pixel_ratio();
        let (recorder, text) = paint.recorder_and_text();
        let mut ctx = CustomPaintContext {
            surface: Surface::Node(recorder),
            text: painter.writes_text().then_some(text),
            language: Some(language),
            size,
            device_pixel_ratio,
            own_save: OwnSave::Due,
            settled,
        };
        painter.paint(&mut ctx);
        ctx.end_own_save();
    }

    /// Ends the save made for the painter; its next use of the canvas makes another.
    fn end_own_save(&mut self) {
        if let OwnSave::Made(count) = self.own_save {
            let canvas = self.canvas();
            debug_assert_eq!(
                canvas.save_count(),
                count,
                "a painter must pair every canvas.save()/save_layer() with a matching restore() \
                 before paint() returns and before it draws apart",
            );
            canvas.restore();
            self.own_save = OwnSave::Due;
        }
    }

    /// A context over `canvas` alone, with no UI runtime behind it: a test or
    /// tool that records a painter into a canvas of its own. [`Self::text`]
    /// refuses with [`RenderError::TextContextUnavailable`].
    pub fn without_text(
        canvas: &'a mut Canvas,
        size: Size,
        device_pixel_ratio: DevicePixelRatio,
    ) -> Self {
        Self {
            surface: Surface::Canvas(canvas),
            text: None,
            language: None,
            size,
            device_pixel_ratio,
            own_save: OwnSave::None,
            settled: None,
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
        let (text, size, settled) = (self.text, self.size, self.settled);
        let language = self.language;
        let device_pixel_ratio = self.device_pixel_ratio;
        let draw = |canvas: &mut Canvas| {
            draw(&mut CustomPaintContext {
                surface: Surface::Canvas(canvas),
                text,
                language,
                size,
                device_pixel_ratio,
                own_save: OwnSave::None,
                settled,
            });
        };
        match &mut self.surface {
            Surface::Node(recorder) => recorder.draw_within(bounds, draw),
            Surface::Canvas(canvas) => canvas.draw_within(bounds, draw),
        }
    }

    /// Draws with `draw`, all of it in the one colour it is handed, which moves by `track`: stated
    /// once and drawn by the raster side at each tick, with no call of the painter between
    /// (ADR-0439 §2). When the track settles the host tells the painter
    /// ([`CustomPainter::motion_settled`]) and paints again.
    ///
    /// `draw` stands apart from the rest of the painting, as in [`Self::draw_apart`]. It is handed
    /// the colour the track rests at where the track is not to be drawn: once it has settled, and
    /// on a canvas apart from a scene ([`Self::draw_within`], [`Self::without_text`]).
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, inside a save of the painter.
    pub fn draw_in_moving_color(
        &mut self,
        track: &ColorTrack,
        draw: impl FnOnce(&mut Canvas, Color),
    ) {
        let settled = self.settled.is_some_and(|at| track.settles_at() <= at);
        if !settled && matches!(self.surface, Surface::Node(_)) {
            self.end_own_save();
            if let Surface::Node(recorder) = &mut self.surface {
                recorder.with_tint(track.clone(), |recorder| {
                    draw(recorder.canvas(), Color::WHITE);
                });
            }
        } else {
            let rest = track.color_at(TrackTime::REST);
            self.draw_apart(|canvas| draw(canvas, rest));
        }
    }

    /// Draws the line `track` has at each time: stated once and drawn by the raster side at each tick, with
    /// no call of the painter between (ADR-0606). It stands apart from the rest of the painting, as
    /// in [`Self::draw_apart`]. On a canvas apart from a scene ([`Self::draw_within`],
    /// [`Self::without_text`]) it is drawn as a round starts.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, inside a save of the painter.
    pub fn draw_moving_line(&mut self, track: &LineTrack) {
        if matches!(self.surface, Surface::Node(_)) {
            self.end_own_save();
            if let Surface::Node(recorder) = &mut self.surface {
                recorder.draw_moving_picture(PictureMotionLayer::line(track.clone()));
            }
        } else {
            let line = track.line();
            self.draw_apart(|canvas| line.paint_at(track.phase_at(TrackTime::REST), canvas));
        }
    }

    /// Draws with `draw` ink that moves by `motion`: recorded once and drawn by the raster side at
    /// each tick, with no call of the painter between (ADR-0439 §2). When all of the motion has
    /// settled the host tells the painter ([`CustomPainter::motion_settled`]) and paints again.
    ///
    /// `draw` stands apart from the rest of the painting, as in [`Self::draw_apart`]. The ink is
    /// drawn as it rests where there is no motion to draw: with no track, once settled, and on a
    /// canvas apart from a scene ([`Self::draw_within`], [`Self::without_text`]). Ink that rests at no
    /// alpha is not drawn then, and `draw` is not called.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, inside a save of the painter.
    pub fn draw_in_motion(&mut self, motion: &InkMotion, draw: impl FnOnce(&mut Canvas)) {
        let settled = self.settled.is_some_and(|at| motion.settles_at() <= at);
        if motion.is_tracked() && !settled && matches!(self.surface, Surface::Node(_)) {
            self.end_own_save();
            if let Surface::Node(recorder) = &mut self.surface {
                recorder.within(motion.scopes(), |recorder| {
                    draw(recorder.canvas());
                });
            }
            return;
        }
        let alpha = motion.alpha_at_rest();
        if alpha <= 0.0 {
            self.end_own_save();
            return;
        }
        self.draw_apart(|canvas| {
            if let Some(shape) = motion.clip {
                canvas.clip_rrect_with(shape, ClipOp::Intersect, Clip::AntiAlias);
            }
            if let Some(matrix) = motion.matrix_at_rest()
                && matrix != Matrix4::IDENTITY
            {
                canvas.transform(matrix);
            }
            if alpha < 1.0 {
                canvas.save_layer_opacity(None, alpha);
                draw(canvas);
                canvas.restore();
            } else {
                draw(canvas);
            }
        });
    }

    /// Draws with `draw` from the origin of the box: a transform or a clip the painter left on
    /// [`Self::canvas`] ends before it, and one that `draw` leaves ends with it. On the canvas of
    /// [`Self::draw_within`] and of [`Self::without_text`] what was left before still holds.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, inside a save of the painter, or where `draw` leaves one.
    pub fn draw_apart(&mut self, draw: impl FnOnce(&mut Canvas)) {
        self.end_own_save();
        let canvas = match &mut self.surface {
            Surface::Node(recorder) => recorder.canvas(),
            Surface::Canvas(canvas) => canvas,
        };
        canvas.save();
        let count = canvas.save_count();
        draw(canvas);
        debug_assert_eq!(
            canvas.save_count(),
            count,
            "a painter must pair every canvas.save()/save_layer() with a matching restore() \
             before it ends drawing apart",
        );
        canvas.restore();
    }

    /// The size of the box to paint; paint stays inside it.
    #[must_use]
    pub fn size(&self) -> Size {
        self.size
    }

    /// How many device pixels one logical pixel is, where the painting is shown: what
    /// [`BoxDecoration::paint`](flui_painting::styling::BoxDecoration::paint) resolves the widths of a
    /// border at.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.device_pixel_ratio
    }

    /// The UI runtime's text context, lent for as long as the returned
    /// [`TextContextMut`] lives, to lay out a
    /// [`TextPainter`](flui_painting::TextPainter) through its
    /// [`measurement`](TextContextMut::measurement).
    ///
    /// Asking records the painting node as one that measured text, so
    /// registering a font paints it again, and so does a change of the language
    /// around it. The loan borrows this context: shape first, then draw on
    /// [`Self::canvas`].
    ///
    /// A text laid out through the loan is in the language of the application's locale where neither
    /// its painter nor its style names one. A
    /// [`ParagraphSpec`](flui_painting::parley_text::ParagraphSpec) given to
    /// [`shape_fixed`](TextContextMut::shape_fixed) has its own language alone.
    ///
    /// One laid out elsewhere and kept in the painter's own fields is as it was laid out: name its
    /// language, and answer [`should_repaint`](CustomPainter::should_repaint) for it.
    ///
    /// # Errors
    ///
    /// [`RenderError::TextContextBusy`] when an independently held loan
    /// already uses the runtime's text context, and
    /// [`RenderError::TextContextUnavailable`] for a painter that says it
    /// [writes none](CustomPainter::writes_text) and for a context built
    /// [`without_text`](Self::without_text).
    pub fn text(&mut self) -> RenderResult<TextContextMut<'_>> {
        let source = self.text.ok_or(RenderError::TextContextUnavailable)?;
        let language = self.language.and_then(PainterLanguage::ask);
        Ok(lend_text(source)?.in_language(language))
    }
}
