//! SVG path data: what the `d` attribute of an SVG `path` holds, read into a [`Path`] and
//! written from one.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::fmt::{self, Write as _};

use kurbo::{BezPath, PathEl, Point, Vec2};
use svgtypes::PathSegment;

use super::Path;

/// Why a text is not SVG path data ([`Path::try_from_svg`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SvgPathError {
    /// The text does not read: an unknown command, a missing number, data that does not
    /// begin with a move.
    #[error("SVG path data is malformed: {reason}")]
    #[non_exhaustive]
    Malformed {
        /// What the reader met, and where.
        reason: Box<str>,
    },
    /// Adding up relative coordinates, reflecting a control point or cutting an arc into curves
    /// passes what an `f64` holds. A single number that does is [`Self::Malformed`].
    #[error("SVG path data holds a coordinate out of range")]
    OutOfRange,
}

impl Path {
    /// The path SVG path data draws: every command of the
    /// [SVG 2 grammar](https://www.w3.org/TR/SVG2/paths.html#PathData), relative and absolute.
    ///
    /// Empty data is an empty path. The data names no fill rule, so the path has the default
    /// one, non-zero, as SVG does; [`Self::set_fill_type`] gives it another. An elliptical arc
    /// becomes one cubic curve for each quarter turn or less, within 0.03% of its radius.
    ///
    /// The curves take up to about sixty times the bytes of their data, and three times that for
    /// a moment while they are read, so a caller that reads data it does not trust bounds the text.
    ///
    /// ```
    /// use flui_painting::paint::Path;
    ///
    /// let check = Path::try_from_svg("M4 12l5 5L20 6")?;
    /// assert_eq!(check.compute_bounds().size().width, 16.0);
    /// assert!(Path::try_from_svg("12 L 5 5").is_err());
    /// # Ok::<(), flui_painting::paint::SvgPathError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`SvgPathError`] where the data cannot be read or a coordinate overflows. SVG draws such a
    /// path up to the fault; an application that loads one is told instead. The reader is not the
    /// grammar to the letter: it also takes a comma after the last number of a command and a
    /// number that ends in its point, and refuses a form feed and white space before the comma
    /// after the flag of an arc.
    pub fn try_from_svg(data: &str) -> Result<Self, SvgPathError> {
        let mut elements = Vec::new();
        read_curves(data, |element| {
            elements.push(element);
            Ok::<(), SvgPathError>(())
        })?;
        let mut path = Self::new();
        if !elements.is_empty() {
            // An application holds its icons for as long as it runs.
            elements.shrink_to_fit();
            path.edit(|empty| *empty = BezPath::from_vec(elements));
        }
        Ok(path)
    }

    /// This path as SVG path data, in absolute commands; `None` where a coordinate is not
    /// finite, which SVG has no number for.
    ///
    /// [`Self::try_from_svg`] reads the same curves back, bit for bit but for a negative zero,
    /// which is written as zero. The data names no fill rule: a path filled
    /// [`PathFillType::EvenOdd`](crate::paint::PathFillType::EvenOdd) also needs
    /// `fill-rule="evenodd"`.
    #[must_use]
    pub fn to_svg(&self) -> Option<String> {
        self.is_finite().then(|| Data(self.geometry()).to_string())
    }
}

/// Writes curves as path data, in absolute commands.
struct Data<'a>(&'a BezPath);

impl fmt::Display for Data<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for element in self.0.elements() {
            let (command, points): (char, &[Point]) = match element {
                PathEl::MoveTo(p) => ('M', &[*p]),
                PathEl::LineTo(p) => ('L', &[*p]),
                PathEl::QuadTo(c, p) => ('Q', &[*c, *p]),
                PathEl::CurveTo(c1, c2, p) => ('C', &[*c1, *c2, *p]),
                PathEl::ClosePath => ('Z', &[]),
            };
            f.write_char(command)?;
            for (index, point) in points.iter().enumerate() {
                let gap = if index == 0 { "" } else { " " };
                write!(f, "{gap}{} {}", Number(point.x), Number(point.y))?;
            }
        }
        Ok(())
    }
}

/// Hands `put` each curve path data draws as the data is read, each coordinate finite
/// ([`Path::try_from_svg`]). What `put` refuses ends the reading, so a caller with a bound on a
/// path spends no more on one past it.
pub(crate) fn read_curves<E: From<SvgPathError>>(
    data: &str,
    put: impl FnMut(PathEl) -> Result<(), E>,
) -> Result<(), E> {
    let mut pen = Pen::new(put);
    for segment in svgtypes::PathParser::from(data) {
        let segment = segment.map_err(|error| SvgPathError::Malformed {
            reason: error.to_string().into(),
        })?;
        pen.draw(segment)?;
    }
    Ok(())
}

/// A finite number in the shortest form that reads back as the same `f64`.
struct Number(f64);

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A negative zero is written as zero.
        let value = self.0 + 0.0;
        // Beyond these a plain decimal is a run of zeros, up to three hundred of them.
        if value != 0.0 && !(1e-5..1e16).contains(&value.abs()) {
            write!(f, "{value:e}")
        } else {
            write!(f, "{value}")
        }
    }
}

/// Lays path data down as curves: the current point, and what a smooth command reflects.
struct Pen<F> {
    put: F,
    /// The start of the contour, where a close returns to.
    start: Point,
    at: Point,
    /// The last control point of the command before, where a smooth command continues it.
    control: Option<Control>,
    /// Whether the contour is closed, so that the next segment begins another at its start.
    closed: bool,
}

/// The control point before the current point, by the kind of curve that had it: a smooth
/// command continues a curve of its own kind only.
#[derive(Clone, Copy)]
enum Control {
    Quadratic(Point),
    Cubic(Point),
}

impl<E: From<SvgPathError>, F: FnMut(PathEl) -> Result<(), E>> Pen<F> {
    fn new(put: F) -> Self {
        Self {
            put,
            start: Point::ZERO,
            at: Point::ZERO,
            control: None,
            closed: false,
        }
    }

    fn put(&mut self, element: PathEl) -> Result<(), E> {
        if !element.is_finite() {
            return Err(SvgPathError::OutOfRange.into());
        }
        (self.put)(element)
    }

    /// A point the data gives as `x`, `y`, from the current point where it is relative.
    fn point(&self, abs: bool, x: f64, y: f64) -> Point {
        let from = if abs { Point::ZERO } else { self.at };
        Point::new(from.x + x, from.y + y)
    }

    fn draw(&mut self, segment: PathSegment) -> Result<(), E> {
        match segment {
            PathSegment::MoveTo { abs, x, y } => {
                let to = self.point(abs, x, y);
                self.put(PathEl::MoveTo(to))?;
                (self.start, self.at) = (to, to);
                (self.control, self.closed) = (None, false);
            }
            PathSegment::LineTo { abs, x, y } => self.line(self.point(abs, x, y))?,
            PathSegment::HorizontalLineTo { abs, x } => {
                let x = self.point(abs, x, 0.0).x;
                self.line(Point::new(x, self.at.y))?;
            }
            PathSegment::VerticalLineTo { abs, y } => {
                let y = self.point(abs, 0.0, y).y;
                self.line(Point::new(self.at.x, y))?;
            }
            PathSegment::CurveTo {
                abs,
                x1,
                y1,
                x2,
                y2,
                x,
                y,
            } => {
                let first = self.point(abs, x1, y1);
                self.cubic(first, self.point(abs, x2, y2), self.point(abs, x, y))?;
            }
            PathSegment::SmoothCurveTo { abs, x2, y2, x, y } => {
                let first = match self.control {
                    Some(Control::Cubic(control)) => self.reflected(control),
                    _ => self.at,
                };
                self.cubic(first, self.point(abs, x2, y2), self.point(abs, x, y))?;
            }
            PathSegment::Quadratic { abs, x1, y1, x, y } => {
                self.quadratic(self.point(abs, x1, y1), self.point(abs, x, y))?;
            }
            PathSegment::SmoothQuadratic { abs, x, y } => {
                let control = match self.control {
                    Some(Control::Quadratic(control)) => self.reflected(control),
                    _ => self.at,
                };
                self.quadratic(control, self.point(abs, x, y))?;
            }
            PathSegment::EllipticalArc {
                abs,
                rx,
                ry,
                x_axis_rotation,
                large_arc,
                sweep,
                x,
                y,
            } => {
                let to = self.point(abs, x, y);
                let radii = Vec2::new(rx, ry);
                self.arc(to, radii, x_axis_rotation, large_arc, sweep)?;
            }
            PathSegment::ClosePath { .. } => {
                if !self.closed {
                    self.put(PathEl::ClosePath)?;
                }
                self.at = self.start;
                (self.control, self.closed) = (None, true);
            }
        }
        Ok(())
    }

    /// `control` on the other side of the current point.
    fn reflected(&self, control: Point) -> Point {
        self.at + (self.at - control)
    }

    /// Begins a contour where the last one closed, for a segment that follows its close.
    fn reopen(&mut self) -> Result<(), E> {
        if std::mem::take(&mut self.closed) {
            self.put(PathEl::MoveTo(self.start))?;
        }
        Ok(())
    }

    fn line(&mut self, to: Point) -> Result<(), E> {
        self.reopen()?;
        self.put(PathEl::LineTo(to))?;
        (self.at, self.control) = (to, None);
        Ok(())
    }

    fn quadratic(&mut self, control: Point, to: Point) -> Result<(), E> {
        self.reopen()?;
        self.put(PathEl::QuadTo(control, to))?;
        (self.at, self.control) = (to, Some(Control::Quadratic(control)));
        Ok(())
    }

    fn cubic(&mut self, first: Point, second: Point, to: Point) -> Result<(), E> {
        self.reopen()?;
        self.put(PathEl::CurveTo(first, second, to))?;
        (self.at, self.control) = (to, Some(Control::Cubic(second)));
        Ok(())
    }

    /// The arc to `to` along an ellipse of `radii` turned by `degrees`, by the rules SVG has
    /// for one its radii do not fit
    /// ([implementation notes](https://www.w3.org/TR/SVG2/implnote.html#ArcImplementationNotes)):
    /// nothing between equal ends, a line for a radius of zero or of nothing beside the other,
    /// radii scaled up until they reach.
    ///
    /// The arc is found and cut into curves where the ellipse is the unit circle, so no product of
    /// a radius and a coordinate is formed, which would overflow or vanish long before either does,
    /// and its size has no say in how many curves it takes. Its ends are taken from the middle of
    /// the chord and not from the centre: that of an all but straight arc is so far off that a
    /// difference of two places seen from it keeps nothing of the chord.
    fn arc(
        &mut self,
        to: Point,
        radii: Vec2,
        degrees: f64,
        large: bool,
        sweep: bool,
    ) -> Result<(), E> {
        let from = self.at;
        if from == to {
            self.control = None;
            return Ok(());
        }
        let widest = radii.x.abs().max(radii.y.abs());
        // The ellipse as wide as one unit. Not a number where both radii are zero.
        let shape = Vec2::new(radii.x.abs() / widest, radii.y.abs() / widest);
        if !(shape.x > 0.0 && shape.y > 0.0) {
            return self.line(to);
        }
        let (sin, cos) = axis_sin_cos(degrees);
        let chord = from - to;
        // The chord where the ellipse is a circle, towards its start.
        let chord = Vec2::new(
            (cos * chord.x + sin * chord.y) / shape.x,
            (cos * chord.y - sin * chord.x) / shape.y,
        );
        // Measured against its longer side: the square of a number this small or large is none, and a
        // length of a few of the smallest has no room for a direction.
        let side = chord.x.abs().max(chord.y.abs());
        let sides = Vec2::new(chord.x / side, chord.y / side);
        let length = side * sides.hypot();
        let radius = widest.max(length / 2.0);
        // From here on the circle has a radius of one: half the chord, how far it passes from the
        // centre, and the angle it is seen under from there.
        let half = length / 2.0 / radius;
        let passes = ((1.0 - half) * (1.0 + half)).sqrt();
        let seen = 2.0 * half.atan2(passes);
        let turn = if large { TAU - seen } else { seen };
        let turn = if sweep { turn } else { -turn };
        let toward_start = sides / sides.hypot();
        let beside = if large == sweep { 1.0 } else { -1.0 };
        // The centre, from the middle of the chord.
        let center = toward_start.turn_90() * (beside * passes);

        // One curve for each quarter turn or less, which a rounding may leave a little longer.
        let count = (1..4_u8)
            .find(|&count| turn.abs() <= f64::from(count) * (FRAC_PI_2 + 1e-6))
            .unwrap_or(4);
        let step = turn / f64::from(count);
        // How far a control point stands from its end, along the tangent there.
        let handle = 4.0 / 3.0 * (step / 4.0).tan();
        let start = (toward_start * half - center).atan2();
        // Where the curves meet: from the middle of the chord, and from the centre.
        let joint = |index: u8| {
            if index == 0 || index == count {
                let end = toward_start * if index == 0 { half } else { -half };
                (end, end - center)
            } else {
                let on = Vec2::from_angle(start + step * f64::from(index));
                (center + on, on)
            }
        };
        let middle = to + (from - to) * 0.5;
        let place = |at: Vec2| {
            let (x, y) = (at.x * shape.x * radius, at.y * shape.y * radius);
            middle + Vec2::new(cos * x - sin * y, sin * x + cos * y)
        };
        self.reopen()?;
        for index in 0..count {
            let ((first, out), (last, back)) = (joint(index), joint(index + 1));
            self.put(PathEl::CurveTo(
                place(first + out.turn_90() * handle),
                place(last - back.turn_90() * handle),
                if index + 1 == count { to } else { place(last) },
            ))?;
        }
        (self.at, self.control) = (to, None);
        Ok(())
    }
}

/// The sine and the cosine of the turn by `degrees` of an axis, which half a turn takes to itself:
/// a whole number of quarters is exact, since a flat ellipse shows what its long axis leans.
fn axis_sin_cos(degrees: f64) -> (f64, f64) {
    let within = degrees % 180.0;
    let quarters = (within / 90.0).round();
    let (sin, cos) = (within - quarters * 90.0).to_radians().sin_cos();
    if quarters.abs() == 1.0 {
        (cos, -sin)
    } else {
        (sin, cos)
    }
}
