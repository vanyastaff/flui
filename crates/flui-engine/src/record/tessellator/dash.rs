//! The cut of a stroked path into the dashes of its pattern.
//!
//! [`DashCut::cut`] walks the path's segments by arc length, restarting the
//! pattern at each contour as Skia and the HTML canvas do, and writes every
//! dash as one subpath of a single event stream, which lyon strokes in one
//! call. A dash keeps its curves: the part of a quadratic or cubic a dash
//! covers is that curve split at the dash's ends, so lyon flattens it at the
//! stroke's own tolerance and a dash lies on the solid stroke of the same
//! path. The walk measures a curve on its flattening at that tolerance, which
//! places each cut within the chord error of the arc length.
//!
//! A pattern that is not valid, more dashes than [`MAX_DASH_SEGMENTS`] or
//! more interval ends than [`MAX_DASH_INTERVAL_TRANSITIONS`] make the stroke
//! draw solid, which the caller counts and traces ([`Cut::Solid`]).

use std::ops::Range;

use flui_painting::paint::{DashPattern, StrokeCap};
use lyon::geom::{CubicBezierSegment, LineSegment, QuadraticBezierSegment};
use lyon::math::Point;
use lyon::path::PathEvent;

use super::TessellationError;

/// The dashes one dashed stroke may cut before it draws solid, bounding the
/// event stream lyon strokes.
pub(super) const MAX_DASH_SEGMENTS: usize = 4_096;

/// The interval ends one dashed stroke may walk before it draws solid,
/// bounding the walk where dashes too short for `f32` emit nothing.
pub(super) const MAX_DASH_INTERVAL_TRANSITIONS: usize = MAX_DASH_SEGMENTS * 4;

/// Why a dashed stroke drew solid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SolidDash {
    /// The pattern is not valid ([`DashPattern::is_valid`]).
    InvalidPattern,
    /// The path cut into more than [`MAX_DASH_SEGMENTS`] dashes.
    TooManyDashes,
    /// The walk ended more than [`MAX_DASH_INTERVAL_TRANSITIONS`] intervals.
    TooManyIntervals,
}

/// What [`DashCut::cut`] produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cut {
    /// [`DashCut::events`] holds the dashes.
    Dashes,
    /// The stroke draws solid, for this reason.
    Solid(SolidDash),
}

/// One segment of the walked path, in lyon's `f32` space.
#[derive(Clone, Copy)]
enum Segment {
    Line(LineSegment<f32>),
    Quadratic(QuadraticBezierSegment<f32>),
    Cubic(CubicBezierSegment<f32>),
}

impl Segment {
    /// The point at `t`; a line's in `f64`, so a far line's dashes keep their
    /// spacing where an `f32` interpolation would round them together.
    fn sample(self, t: f64) -> Point {
        match self {
            Self::Line(line) => {
                let (fx, fy) = (f64::from(line.from.x), f64::from(line.from.y));
                let (dx, dy) = (f64::from(line.to.x) - fx, f64::from(line.to.y) - fy);
                if t >= 1.0 {
                    return line.to;
                }
                lyon::geom::point((fx + dx * t) as f32, (fy + dy * t) as f32)
            }
            Self::Quadratic(curve) => curve.sample(t as f32),
            Self::Cubic(curve) => curve.sample(t as f32),
        }
    }
}

/// The state of the pattern at one point of the walk.
#[derive(Clone, Copy)]
struct PatternState {
    index: usize,
    remaining: f64,
}

/// Reusable storage for the dashes of one stroke at a time.
#[derive(Default)]
pub(super) struct DashCut {
    /// The pattern's intervals, an odd count repeated to an even one.
    intervals: Vec<f64>,
    /// Every dash cut so far, each `Begin`, its segments and `End`.
    events: Vec<PathEvent>,
    /// The contour's first dash, begun at its start, without its `End`: a
    /// closed contour that also ends on a dash joins its last dash to it.
    first_dash: Vec<PathEvent>,
    /// The flattening of the curve being walked, each chord with its range
    /// of the curve's parameter.
    chords: Vec<(LineSegment<f32>, Range<f32>)>,
}

/// The walk over one stroke: the pattern's position and the open dash.
struct Walk<'a> {
    cut: &'a mut DashCut,
    cap: StrokeCap,
    tolerance: f32,
    start: PatternState,
    pattern: PatternState,
    transitions: usize,
    dashes: usize,
    /// The contour's first point.
    contour_start: Point,
    /// The events written before the contour began.
    contour_events: usize,
    /// Whether a dash of the contour has begun.
    contour_has_dash: bool,
    /// The open dash has emitted its `Begin`.
    begun: bool,
    /// The open dash is the contour's first, begun at its start.
    in_first_dash: bool,
    /// The contour's first dash ended before the contour did.
    first_done: bool,
    /// Where the open dash began.
    dash_start: Point,
    /// The last point emitted.
    pen: Point,
}

impl DashCut {
    /// The dashes the last [`Self::cut`] that returned [`Cut::Dashes`] wrote.
    pub(super) fn events(&self) -> &[PathEvent] {
        &self.events
    }

    /// Cuts `events` into the dashes of `pattern`, stroked with `cap`, its
    /// curves measured at `tolerance` in the path's space.
    ///
    /// # Errors
    ///
    /// A non-finite segment length, and an interval or phase that does not
    /// move the walk at `f64` precision (a stall that would never end).
    pub(super) fn cut(
        &mut self,
        events: impl Iterator<Item = PathEvent>,
        pattern: &DashPattern,
        cap: StrokeCap,
        tolerance: f32,
    ) -> Result<Cut, TessellationError> {
        self.events.clear();
        self.first_dash.clear();
        if !pattern.is_valid() {
            return Ok(Cut::Solid(SolidDash::InvalidPattern));
        }
        self.intervals.clear();
        if pattern.intervals.len().is_multiple_of(2) {
            self.intervals.extend_from_slice(&pattern.intervals);
        } else {
            self.intervals
                .extend(pattern.intervals.iter().chain(&pattern.intervals).copied());
        }
        let start = self.phase_start(pattern.phase)?;
        let origin = lyon::geom::point(0.0, 0.0);
        let mut walk = Walk {
            cut: self,
            cap,
            tolerance,
            start,
            pattern: start,
            transitions: 0,
            dashes: 0,
            contour_start: origin,
            contour_events: 0,
            contour_has_dash: false,
            begun: false,
            in_first_dash: false,
            first_done: false,
            dash_start: origin,
            pen: origin,
        };
        for event in events {
            let outcome = match event {
                PathEvent::Begin { at } => {
                    walk.begin_contour(at);
                    None
                }
                PathEvent::Line { from, to } => {
                    walk.segment(Segment::Line(LineSegment { from, to }))?
                }
                PathEvent::Quadratic { from, ctrl, to } => {
                    walk.segment(Segment::Quadratic(QuadraticBezierSegment {
                        from,
                        ctrl,
                        to,
                    }))?
                }
                PathEvent::Cubic {
                    from,
                    ctrl1,
                    ctrl2,
                    to,
                } => walk.segment(Segment::Cubic(CubicBezierSegment {
                    from,
                    ctrl1,
                    ctrl2,
                    to,
                }))?,
                PathEvent::End { last, first, close } => {
                    let closing = if close {
                        walk.segment(Segment::Line(LineSegment {
                            from: last,
                            to: first,
                        }))?
                    } else {
                        None
                    };
                    closing.or_else(|| walk.end_contour(close))
                }
            };
            if let Some(reason) = outcome {
                self.events.clear();
                self.first_dash.clear();
                return Ok(Cut::Solid(reason));
            }
        }
        Ok(Cut::Dashes)
    }

    /// The interval the walk starts in and what is left of it, `phase` into
    /// the pattern; a non-finite phase starts at the pattern's start.
    fn phase_start(&self, phase: f64) -> Result<PatternState, TessellationError> {
        let intervals = &self.intervals;
        let cycle: f64 = intervals.iter().sum();
        let mut phase = phase % cycle;
        if phase < 0.0 {
            phase += cycle;
        }
        if !phase.is_finite() || phase >= cycle {
            phase = 0.0;
        }
        let mut consumed = 0.0_f64;
        for (index, &length) in intervals.iter().enumerate() {
            let next = consumed + length;
            if !next.is_finite() || (length > 0.0 && next <= consumed) {
                return Err(TessellationError::StrokeFailed(
                    "dashed phase interval does not advance at walker precision".to_owned(),
                ));
            }
            // A zero-length interval at the phase is where the walk starts: a
            // dot drawn at the path's start under a pattern such as `[0, 10]`.
            if next > phase || (length == 0.0 && next == phase) {
                let leftover = length - (phase - consumed);
                if length == 0.0 || leftover > 0.0 {
                    return Ok(PatternState {
                        index,
                        remaining: leftover.max(0.0),
                    });
                }
                let index = (index + 1) % intervals.len();
                return Ok(PatternState {
                    index,
                    remaining: intervals[index],
                });
            }
            consumed = next;
        }
        Ok(PatternState {
            index: 0,
            remaining: intervals[0],
        })
    }
}

impl Walk<'_> {
    fn drawing(&self) -> bool {
        self.pattern.index.is_multiple_of(2)
    }

    /// Where the open dash's events go: the contour's first dash waits in
    /// its own buffer until the contour ends.
    fn sink(&mut self) -> &mut Vec<PathEvent> {
        if self.in_first_dash {
            &mut self.cut.first_dash
        } else {
            &mut self.cut.events
        }
    }

    fn begin_contour(&mut self, at: Point) {
        self.pattern = self.start;
        self.contour_start = at;
        self.contour_events = self.cut.events.len();
        self.contour_has_dash = false;
        self.begun = false;
        self.in_first_dash = false;
        self.first_done = false;
        self.cut.first_dash.clear();
        self.pen = at;
    }

    /// Emits the part of `segment` between `from` and `to` (its parameter)
    /// into the open dash, beginning the dash at its first point that is not
    /// its last.
    fn emit(&mut self, segment: Segment, from: f64, to: f64) {
        let piece = match segment {
            Segment::Line(_) => {
                let (start, end) = (segment.sample(from), segment.sample(to));
                if start == end {
                    return;
                }
                PathEvent::Line {
                    from: start,
                    to: end,
                }
            }
            Segment::Quadratic(curve) => {
                let part = curve.split_range(from as f32..to as f32);
                if part.from == part.to && part.ctrl == part.from {
                    return;
                }
                PathEvent::Quadratic {
                    from: part.from,
                    ctrl: part.ctrl,
                    to: part.to,
                }
            }
            Segment::Cubic(curve) => {
                let part = curve.split_range(from as f32..to as f32);
                if part.from == part.to && part.ctrl1 == part.from && part.ctrl2 == part.from {
                    return;
                }
                PathEvent::Cubic {
                    from: part.from,
                    ctrl1: part.ctrl1,
                    ctrl2: part.ctrl2,
                    to: part.to,
                }
            }
        };
        if !self.begun {
            let start = piece.from();
            self.begun = true;
            self.in_first_dash = !self.contour_has_dash && start == self.contour_start;
            self.contour_has_dash = true;
            self.dash_start = start;
            self.pen = start;
            self.sink().push(PathEvent::Begin { at: start });
        }
        self.push_piece(piece);
    }

    /// Appends `piece` to the open dash, drawn on from the pen.
    fn push_piece(&mut self, piece: PathEvent) {
        let from = self.pen;
        let piece = match piece {
            PathEvent::Line { to, .. } => PathEvent::Line { from, to },
            PathEvent::Quadratic { ctrl, to, .. } => PathEvent::Quadratic { from, ctrl, to },
            PathEvent::Cubic {
                ctrl1, ctrl2, to, ..
            } => PathEvent::Cubic {
                from,
                ctrl1,
                ctrl2,
                to,
            },
            PathEvent::Begin { .. } | PathEvent::End { .. } => return,
        };
        self.pen = piece.to();
        self.sink().push(piece);
    }

    /// A zero-length dash at `t` of `segment`: a disc under a round cap, a
    /// square turned to the path under a square one (a segment a tolerance
    /// long, which lyon caps as it caps a dash, where its cap of a point is a
    /// square on the axes), nothing under a butt one.
    fn dot(&mut self, segment: Segment, t: f64, chord: LineSegment<f32>) -> Option<SolidDash> {
        let at = segment.sample(t);
        match self.cap {
            StrokeCap::Butt => return None,
            StrokeCap::Round => {
                // lyon caps a subpath whose one edge has no length with a
                // disc; one with no edge it leaves empty.
                self.cut.events.push(PathEvent::Begin { at });
                self.cut.events.push(PathEvent::Line { from: at, to: at });
                self.cut.events.push(PathEvent::End {
                    last: at,
                    first: at,
                    close: false,
                });
            }
            StrokeCap::Square => {
                let direction = (chord.to - chord.from)
                    .try_normalize()
                    .unwrap_or_else(|| lyon::math::vector(1.0, 0.0));
                let half = direction * (self.tolerance * 0.5);
                let (from, to) = (at - half, at + half);
                self.cut.events.push(PathEvent::Begin { at: from });
                self.cut.events.push(PathEvent::Line { from, to });
                self.cut.events.push(PathEvent::End {
                    last: to,
                    first: from,
                    close: false,
                });
            }
        }
        self.count_dash()
    }

    fn count_dash(&mut self) -> Option<SolidDash> {
        self.dashes += 1;
        (self.dashes > MAX_DASH_SEGMENTS).then_some(SolidDash::TooManyDashes)
    }

    /// Ends the open dash: the contour's first is kept back for the seam.
    fn end_dash(&mut self) -> Option<SolidDash> {
        let begun = std::mem::take(&mut self.begun);
        if !begun {
            return None;
        }
        if std::mem::take(&mut self.in_first_dash) {
            self.first_done = true;
            return None;
        }
        let (last, first) = (self.pen, self.dash_start);
        self.cut.events.push(PathEvent::End {
            last,
            first,
            close: false,
        });
        self.count_dash()
    }

    /// Walks `segment`, cutting the dashes the pattern lays on it.
    fn segment(&mut self, segment: Segment) -> Result<Option<SolidDash>, TessellationError> {
        let mut chords = std::mem::take(&mut self.cut.chords);
        chords.clear();
        match segment {
            Segment::Line(line) => chords.push((line, 0.0..1.0)),
            Segment::Quadratic(curve) => {
                curve.for_each_flattened_with_t(self.tolerance, &mut |chord, range| {
                    chords.push((*chord, range));
                });
            }
            Segment::Cubic(curve) => {
                curve.for_each_flattened_with_t(self.tolerance, &mut |chord, range| {
                    chords.push((*chord, range));
                });
            }
        }
        let outcome = self.walk_chords(segment, &chords);
        self.cut.chords = chords;
        outcome
    }

    fn walk_chords(
        &mut self,
        segment: Segment,
        chords: &[(LineSegment<f32>, Range<f32>)],
    ) -> Result<Option<SolidDash>, TessellationError> {
        // The parameter where the dash being drawn entered this segment.
        let mut dash_from = (self.drawing() && self.pattern.remaining > 0.0).then_some(0.0_f64);
        for (chord, range) in chords {
            let (ax, ay) = (f64::from(chord.from.x), f64::from(chord.from.y));
            let length = (f64::from(chord.to.x) - ax).hypot(f64::from(chord.to.y) - ay);
            // lyon strokes in `f32`: a segment whose length overflows it there
            // cannot be stroked, though `f64` measures it.
            if !length.is_finite() || !(chord.to - chord.from).length().is_finite() {
                return Err(TessellationError::StrokeFailed(
                    "dashed contour has non-finite segment length".to_owned(),
                ));
            }
            if length < f64::from(f32::EPSILON) {
                continue;
            }
            let (t0, t1) = (f64::from(range.start), f64::from(range.end));
            let t_at = |offset: f64| t0 + (t1 - t0) * (offset / length);
            let mut offset = 0.0_f64;
            while offset < length {
                let remaining = self.pattern.remaining;
                let finished = remaining <= length - offset;
                let next = if finished { offset + remaining } else { length };
                if !next.is_finite() || (remaining > 0.0 && next <= offset) {
                    return Err(TessellationError::StrokeFailed(
                        "dashed interval does not advance at walker precision".to_owned(),
                    ));
                }
                if self.drawing() {
                    if remaining == 0.0 {
                        if let Some(reason) = self.dot(segment, t_at(offset), *chord) {
                            return Ok(Some(reason));
                        }
                    } else if dash_from.is_none() {
                        dash_from = Some(t_at(offset));
                    }
                }
                let walked = next - offset;
                offset = next;
                if finished {
                    if self.drawing()
                        && let Some(from) = dash_from.take()
                    {
                        self.emit(segment, from, t_at(next));
                        if let Some(reason) = self.end_dash() {
                            return Ok(Some(reason));
                        }
                    }
                    self.transitions += 1;
                    if self.transitions > MAX_DASH_INTERVAL_TRANSITIONS {
                        return Ok(Some(SolidDash::TooManyIntervals));
                    }
                    let index = (self.pattern.index + 1) % self.cut.intervals.len();
                    self.pattern = PatternState {
                        index,
                        remaining: self.cut.intervals[index],
                    };
                } else {
                    self.pattern.remaining = (remaining - walked).max(0.0);
                }
            }
        }
        if let Some(from) = dash_from {
            self.emit(segment, from, 1.0);
        }
        Ok(None)
    }

    /// Ends the contour: a closed one whose first and last dashes meet at its
    /// start joins them into one dash, and one a single dash covers whole is
    /// closed.
    fn end_contour(&mut self, closed: bool) -> Option<SolidDash> {
        let open_dash = self.drawing() && self.begun;
        // A dash that ended exactly at a closed contour's end meets the first
        // dash at the seam, as one running through it does.
        let ended_at_seam =
            closed && !open_dash && self.first_done && self.pen == self.contour_start;
        let outcome = if ended_at_seam && self.cut.events.len() == self.contour_events {
            // The first dash ended at the contour's end: it covers the contour.
            let first = std::mem::take(&mut self.cut.first_dash);
            self.cut.events.extend_from_slice(&first);
            self.cut.first_dash = first;
            self.cut.events.push(PathEvent::End {
                last: self.pen,
                first: self.contour_start,
                close: true,
            });
            self.count_dash()
        } else if ended_at_seam
            && let Some(&PathEvent::End { first: start, .. }) = self.cut.events.last()
        {
            // The last dash ended at the seam: the first runs on from it.
            self.cut.events.pop();
            let first = std::mem::take(&mut self.cut.first_dash);
            for &piece in &first {
                self.push_piece(piece);
            }
            self.cut.first_dash = first;
            self.cut.events.push(PathEvent::End {
                last: self.pen,
                first: start,
                close: false,
            });
            self.count_dash()
        } else if open_dash && self.in_first_dash {
            // One dash from the contour's start to its end.
            self.begun = false;
            self.in_first_dash = false;
            let first = std::mem::take(&mut self.cut.first_dash);
            self.cut.events.extend_from_slice(&first);
            self.cut.first_dash = first;
            self.cut.events.push(PathEvent::End {
                last: self.pen,
                first: self.dash_start,
                close: closed,
            });
            self.count_dash()
        } else if closed && open_dash && self.first_done {
            // The last dash runs through the seam into the first.
            self.begun = false;
            let first = std::mem::take(&mut self.cut.first_dash);
            for &piece in &first {
                self.push_piece(piece);
            }
            self.cut.first_dash = first;
            self.cut.events.push(PathEvent::End {
                last: self.pen,
                first: self.dash_start,
                close: false,
            });
            self.count_dash()
        } else {
            let ended = if open_dash { self.end_dash() } else { None };
            ended.or_else(|| self.flush_first_dash())
        };
        self.begun = false;
        self.in_first_dash = false;
        self.first_done = false;
        self.cut.first_dash.clear();
        outcome
    }

    /// Writes the contour's kept-back first dash as a dash of its own.
    fn flush_first_dash(&mut self) -> Option<SolidDash> {
        if !self.first_done {
            return None;
        }
        let (Some(begin), Some(end)) = (self.cut.first_dash.first(), self.cut.first_dash.last())
        else {
            return None;
        };
        let (first, last) = (begin.from(), end.to());
        let dash = std::mem::take(&mut self.cut.first_dash);
        self.cut.events.extend_from_slice(&dash);
        self.cut.first_dash = dash;
        self.cut.events.push(PathEvent::End {
            last,
            first,
            close: false,
        });
        self.count_dash()
    }
}
