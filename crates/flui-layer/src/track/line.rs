//! `LineTrack`: a line lit in parts whose ends move.

use std::f64::consts::TAU;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, Radius, Rect, Size};
use flui_painting::Canvas;
use flui_painting::paint::{Paint, StrokeCap};
use flui_painting::styling::Color;

use super::{PhaseKeys, RepeatTrack, TrackError, TrackTime};

/// The line a [`LitLine`] lights parts of.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum LineFigure {
    /// Level, at `y` from `from` to `to`, which may lie to the left of it: right to left. Its parts have
    /// round ends, within the shares they are lit in.
    Level {
        /// Where the middle of the line lies.
        y: f64,
        /// Where its share 0 is.
        from: f64,
        /// Where its share 1 is.
        to: f64,
    },
    /// Once round a circle, clockwise. Its parts have round ends.
    Circle {
        /// The middle of the circle.
        center: Point,
        /// From there to the middle of the line.
        radius: f64,
        /// The angle its share 0 is at, in radians from the positive x axis.
        angle: f64,
    },
}

/// A part of a line that is lit: the shares of the line it starts and ends at. One whose end is not past
/// its start shows nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct LitPart {
    start: PhaseKeys,
    end: PhaseKeys,
}

impl LitPart {
    /// Lit from `start` to `end`.
    #[must_use]
    pub const fn new(start: PhaseKeys, end: PhaseKeys) -> Self {
        Self { start, end }
    }
}

/// A line lit in one or two parts whose ends move with the phase of a round, as an indicator of work
/// shows them (ADR-0606 §2).
///
/// ```rust
/// use flui_layer::{CubicBezier, LineFigure, LitLine, LitPart, PhaseKeys, PhaseLeg};
/// use flui_painting::styling::Color;
///
/// // A bar that grows from the left over the first half and leaves to the right over the second.
/// let head = PhaseKeys::try_new(0.0, [PhaseLeg::to(0.5, 1.0, CubicBezier::LINEAR)])?;
/// let tail = PhaseKeys::try_new(0.0, [PhaseLeg::rest(0.5), PhaseLeg::to(1.0, 1.0, CubicBezier::LINEAR)])?;
/// let figure = LineFigure::Level { y: 2.0, from: 0.0, to: 100.0 };
/// let line = LitLine::try_new(figure, 4.0, Color::BLUE, [LitPart::new(tail, head)])?;
/// assert_eq!(line.lit_at(0.25).collect::<Vec<_>>(), [(0.0, 0.5)]);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct LitLine {
    figure: LineFigure,
    width: f64,
    color: Color,
    parts: Vec<LitPart>,
    shift: Option<PhaseKeys>,
    /// The colour of what is not lit, and the length left free beside each lit part.
    rest: Option<(Color, f64)>,
}

impl LitLine {
    /// `figure`, `width` wide, with `parts` lit in `color`.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a number of the figure that is not finite and [`TrackError::Line`]
    /// for no length or width, no part or more than two.
    pub fn try_new(
        figure: LineFigure,
        width: f64,
        color: Color,
        parts: impl IntoIterator<Item = LitPart>,
    ) -> Result<Self, TrackError> {
        let (numbers, length) = match figure {
            LineFigure::Level { y, from, to } => ([y, from, to, width], (to - from).abs()),
            LineFigure::Circle {
                center,
                radius,
                angle,
            } => ([center.x, center.y, angle, width], radius),
        };
        if !(numbers.iter().all(|number| number.is_finite()) && length.is_finite()) {
            return Err(TrackError::NonFinite);
        }
        let parts: Vec<_> = parts.into_iter().take(3).collect();
        if !(length > 0.0 && width > 0.0 && (1..=2).contains(&parts.len())) {
            return Err(TrackError::Line);
        }
        Ok(Self {
            figure,
            width,
            color,
            parts,
            shift: None,
            rest: None,
        })
    }

    /// The same with every part moved along the line by `shift`, in shares of it: on a circle a turn. A
    /// part that would leave a level line is cut.
    #[must_use]
    pub fn shifted(mut self, shift: PhaseKeys) -> Self {
        self.shift = Some(shift);
        self
    }

    /// The same with the rest of a level line in `color`, a `gap` in logical pixels left free beside each
    /// lit part, though no longer than the part.
    ///
    /// # Errors
    /// [`TrackError::NonFinite`] for a gap that is not finite and [`TrackError::Line`] for one below zero
    /// or a circle, whose rest is not drawn.
    pub fn try_with_rest(mut self, color: Color, gap: f64) -> Result<Self, TrackError> {
        if !gap.is_finite() {
            return Err(TrackError::NonFinite);
        }
        if gap < 0.0 || !matches!(self.figure, LineFigure::Level { .. }) {
            return Err(TrackError::Line);
        }
        self.rest = Some((color, gap));
        Ok(self)
    }

    /// The parts lit at `phase`, each from one share of the line to another past it. One of a circle may lie
    /// past a round, and is no longer than one; those of a level line lie within it.
    pub fn lit_at(&self, phase: f64) -> impl Iterator<Item = (f64, f64)> {
        let shift = self.shift.as_ref().map_or(0.0, |keys| keys.value_at(phase));
        let parts = self.parts.iter().map(move |part| {
            let (start, end) = (part.start.value_at(phase), part.end.value_at(phase));
            (start + shift, end + shift)
        });
        let is_level = matches!(self.figure, LineFigure::Level { .. });
        parts
            .map(move |(start, end)| {
                if is_level {
                    (start.clamp(0.0, 1.0), end.clamp(0.0, 1.0))
                } else {
                    (start, end.min(start + 1.0))
                }
            })
            .filter(|(start, end)| end > start)
    }

    /// What is left of a line around two lit `parts`, in either order and one of no length left out, each with
    /// a share of `gap` free on both sides, no longer than the part: a sliver of a part opens no hole wider
    /// than itself.
    pub fn unlit(parts: [(f64, f64); 2], gap: f64) -> impl Iterator<Item = (f64, f64)> {
        let [one, other] = parts;
        let ordered = if other.0 < one.0 { [other, one] } else { parts };
        let mut from = 0.0;
        ordered
            .into_iter()
            .filter(|(start, end)| end > start)
            .map(move |(start, end)| (start, end, gap.min(end - start)))
            // The end of the line closes the last piece.
            .chain([(1.0, 1.0, 0.0)])
            .filter_map(move |(start, end, gap)| {
                let piece = (from, start - gap);
                from = f64::max(from, end + gap);
                (piece.1 > piece.0).then_some(piece)
            })
    }

    /// Draws the line as it is at `phase`: the one way it is drawn, whichever side does.
    pub fn paint_at(&self, phase: f64, canvas: &mut Canvas) {
        self.paint_from(Offset::ZERO, phase, canvas);
    }

    pub(crate) fn paint_from(&self, origin: Offset, phase: f64, canvas: &mut Canvas) {
        match self.figure {
            LineFigure::Level { y, from, to } => {
                let top = origin.dy + y - self.width / 2.0;
                let mut bar = |(start, end): (f64, f64), paint: &Paint| {
                    let (one, other) = (from + (to - from) * start, from + (to - from) * end);
                    let left = origin.dx + one.min(other);
                    let size = Size::new((other - one).abs(), self.width);
                    let bar = Rect::from_origin_size(Point::new(left, top), size);
                    let end = Radius::circular(size.width.min(size.height) / 2.0);
                    canvas.draw_rrect(RRect::from_rect_and_radius(bar, end), paint);
                };
                if let Some((color, gap)) = self.rest {
                    let paint = Paint::fill(color);
                    let mut lit = self.lit_at(phase);
                    let parts = [(); 2].map(|()| lit.next().unwrap_or_default());
                    for piece in Self::unlit(parts, gap / (to - from).abs()) {
                        bar(piece, &paint);
                    }
                }
                let paint = Paint::fill(self.color);
                for part in self.lit_at(phase) {
                    bar(part, &paint);
                }
            }
            LineFigure::Circle {
                center,
                radius,
                angle,
            } => {
                let corner = Point::new(center.x - radius, center.y - radius) + origin;
                let oval = Rect::from_origin_size(corner, Size::new(2.0 * radius, 2.0 * radius));
                let paint = Paint::stroke(self.color, self.width).with_stroke_cap(StrokeCap::Round);
                for (start, end) in self.lit_at(phase) {
                    let from = angle + start.rem_euclid(1.0) * TAU;
                    canvas.draw_arc(oval, from, (end - start) * TAU, false, &paint);
                }
            }
        }
    }

    /// The bounds of all it draws at any phase.
    #[must_use]
    pub fn reach(&self) -> Rect<f64> {
        let half = self.width / 2.0;
        match self.figure {
            LineFigure::Level { y, from, to } => {
                Rect::from_ltwh(from.min(to), y - half, (to - from).abs(), self.width)
            }
            LineFigure::Circle { center, radius, .. } => {
                let side = 2.0 * (radius + half);
                Rect::from_ltwh(
                    center.x - radius - half,
                    center.y - radius - half,
                    side,
                    side,
                )
            }
        }
    }
}

/// A [`LitLine`] by the phase of a motion that repeats without end, for the raster side to draw at each
/// tick (ADR-0606 §3).
#[derive(Debug, Clone, PartialEq)]
pub struct LineTrack(Arc<(LitLine, RepeatTrack)>);

impl LineTrack {
    /// `line` at the phase `phase` has at each time.
    #[must_use]
    pub fn new(line: LitLine, phase: RepeatTrack) -> Self {
        Self(Arc::new((line, phase)))
    }

    /// The line.
    #[must_use]
    pub fn line(&self) -> &LitLine {
        &self.0.0
    }

    /// The phase at `at`.
    #[must_use]
    pub fn phase_at(&self, at: TrackTime) -> f64 {
        self.0.1.evaluate(at).value
    }

    /// Never: [`TrackTime::REST`].
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.0.1.settles_at()
    }

    /// Whether the line shows otherwise at `to` than at `from`: not while it rests.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        let (from, to) = (self.phase_at(from), self.phase_at(to));
        !self.line().lit_at(from).eq(self.line().lit_at(to))
    }
}
