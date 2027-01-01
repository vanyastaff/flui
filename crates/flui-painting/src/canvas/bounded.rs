//! A drawing whose painter states how far it reaches (ADR-0490 §4).

use flui_foundation::geometry::{Matrix4, Rect};

use super::Canvas;
use super::measuring::Mode;
use crate::display_list::{ClipBox, DamageExtent, TransformRefusal};

/// A bounded drawing under way on a canvas. It ends as this drops, so by a panic too.
struct BoundedDrawing<'canvas> {
    canvas: &'canvas mut Canvas,
    bound: DamageExtent,
    /// Where in the list its commands begin.
    first: usize,
    /// How many saves were open when it began.
    saves: usize,
    /// The drawing around it.
    outer: Option<usize>,
    transform: Matrix4,
    transform_refusal: Option<TransformRefusal>,
    clip: ClipBox,
    reached: Option<DamageExtent>,
    of_screen_width: Option<DamageExtent>,
    moves_with_start: bool,
    drawn_blind: bool,
}

impl<'canvas> BoundedDrawing<'canvas> {
    fn begin(canvas: &'canvas mut Canvas, bound: DamageExtent) -> Self {
        let saves = canvas.save_stack.len();
        Self {
            bound,
            first: canvas.display_list.len(),
            saves,
            outer: canvas.bounded_from.replace(saves),
            transform: canvas.transform,
            transform_refusal: canvas.transform_refusal,
            clip: canvas.clip,
            reached: canvas.display_list.damage,
            of_screen_width: canvas.display_list.of_screen_width,
            moves_with_start: canvas.moves_with_start.get(),
            drawn_blind: canvas.drawn_blind.get(),
            canvas,
        }
    }

    /// Whether what stood on the canvas when the drawing began is still on it. A painter that
    /// started it anew, or put another in its place, left one with nothing to put back: it is what
    /// the painter made of it. One put in the place of a canvas with nothing on it, by a drawing
    /// begun in that one too, passes for it: the bound counts there as it would here.
    fn stands(&self) -> bool {
        self.canvas.bounded_from == Some(self.saves) && self.canvas.display_list.len() >= self.first
    }
}

impl Drop for BoundedDrawing<'_> {
    fn drop(&mut self) {
        if !self.stands() {
            return;
        }
        let canvas = &mut *self.canvas;
        // To the saves made before it, which no restore of the drawing reaches.
        canvas.restore_to_count(1);
        canvas.bounded_from = self.outer;
        if canvas.clip.count() != self.clip.count() {
            canvas.display_list.isolate_from(self.first);
        }
        canvas.transform = self.transform;
        canvas.transform_refusal = self.transform_refusal;
        canvas.clip = self.clip;
        let list = &mut canvas.display_list;
        list.damage = self.reached;
        list.of_screen_width = self.of_screen_width;
        if list.len() > self.first {
            list.note_extent(&canvas.transform, canvas.clip, self.bound);
        }
        // Whatever the painter read, it drew inside the bound, which moves with the canvas.
        canvas.moves_with_start.set(self.moves_with_start);
        canvas.drawn_blind.set(self.drawn_blind);
    }
}

impl Canvas {
    /// Draws with `draw`, all of whose ink lies in `bounds`.
    ///
    /// A render object out of view is painted only to learn how far it draws. Such a paint takes
    /// `bounds` for the answer and does not call `draw`, so what is costly to build (the points of
    /// a chart, a run of gradients) costs a row that does not show nothing. `draw` therefore only
    /// draws, on the canvas it is lent: whatever else it did would wait until the row shows, and
    /// where it starts the canvas anew ([`Self::reset`], [`Self::take_recording`]) or puts another
    /// in its place, what stands on the canvas after the call depends on whether it has shown.
    ///
    /// `bounds` is stated in the space the canvas draws in now and holds every pixel `draw`
    /// changes: half the width of a stroke, its miters and its caps, the offset and the
    /// [reach](crate::BlurSigma::reach) of a shadow. A line whose width is one of the screen
    /// ([`LineWidth::Physical`](crate::LineWidth::Physical)) is wider here the farther the drawing is
    /// shown from, so its bound holds it at the smallest scale there is to be. It need not hold the pixel an antialiased
    /// edge shares, nor what a clip on this canvas hides, made before the call or in `draw`. A clip
    /// the canvas does not know of (a clipping widget above the painter, a clip scope of its paint
    /// context) does not count, so a fill of the whole canvas needs a clip of its own. A wider
    /// bound is right. It counts as what
    /// the drawing reaches ([`DisplayList::damage_extent`](crate::DisplayList::damage_extent))
    /// where the drawing is made too, so a much wider one has a frame redraw more than changed.
    /// Ink outside a bound that is too small is missing where a clip hides the bound, and may be
    /// missing after a frame that redraws a part of the window. One that is not finite bounds
    /// nothing.
    ///
    /// The transform, the clip and the saves `draw` leaves end with it, and a
    /// [`restore`](Self::restore) in it reaches no save made before it. [`Self::len`],
    /// [`Self::is_empty`] and [`Self::bounds`] do not answer for a bounded drawing: a painter that
    /// asks for one of them after it is painted, not measured, wherever it is.
    ///
    /// # Panics
    ///
    /// In a build with debug assertions, where the canvas has lost a command or a save that stood on
    /// it when `draw` began, since `draw` started it anew or put another in its place, and where
    /// `draw` surely drew outside `bounds` under no clip on this canvas: a rect, a rounded one, an
    /// ellipse or a line in a plain colour and under no turn, or a fill of the whole canvas. A
    /// drawing that passes may still break either rule.
    ///
    /// ```
    /// use flui_foundation::geometry::{Point, Rect};
    /// use flui_painting::{Canvas, paint::Paint, styling::Color};
    ///
    /// let mut canvas = Canvas::new();
    /// let chart = Rect::from_ltrb(0.0, 0.0, 200.0, 40.0);
    /// // Half of the stroke lies outside the chart.
    /// canvas.draw_within(chart.expand(1.0), |canvas| {
    ///     let line = Paint::stroke(Color::BLUE, 2.0);
    ///     for x in 0..200 {
    ///         let at = |x: i32| Point::new(f64::from(x), f64::from(x * x % 40));
    ///         canvas.draw_line(at(x), at(x + 1), &line);
    ///     }
    /// });
    /// assert_eq!(canvas.display_list().len(), 200);
    /// ```
    pub fn draw_within(&mut self, bounds: Rect<f64>, draw: impl FnOnce(&mut Self)) {
        // A measure counts no command of the drawing.
        self.count_in_doubt = true;
        let bound = DamageExtent::of_bound(bounds);
        if let Mode::Measures { unbuilt } = &mut self.mode {
            // A drawing under a refused transform records nothing.
            if self.transform_refusal.is_none() {
                *unbuilt += 1;
                self.display_list
                    .note_extent(&self.transform, self.clip, bound);
            }
            return;
        }
        if self.transform_refusal.is_some() {
            self.refuse_non_finite_draw();
            return;
        }
        let drawing = BoundedDrawing::begin(self, bound);
        draw(&mut *drawing.canvas);
        debug_assert!(
            drawing.stands(),
            "draw_within must draw on the canvas it is lent: the drawing reset it, took its \
             recording or put another in its place",
        );
        #[cfg(debug_assertions)]
        drawing.refuse_ink_outside(bounds);
    }

    /// How many of the open saves a [`restore`](Self::restore) leaves: those made before the
    /// drawing under way.
    pub(super) fn saves_kept(&self) -> usize {
        self.bounded_from.unwrap_or(0)
    }
}

#[cfg(debug_assertions)]
impl BoundedDrawing<'_> {
    /// Panics where a command of the drawing surely inks outside `bounds`.
    fn refuse_ink_outside(&self, bounds: Rect<f64>) {
        // Under a clip or a layer opened before the drawing, what leaves the bound may be hidden.
        if self.clip.count() > 0 {
            return;
        }
        super::bound_check::refuse_ink_outside(
            self.canvas.display_list.iter().skip(self.first),
            bounds,
            &self.transform,
        );
    }
}
