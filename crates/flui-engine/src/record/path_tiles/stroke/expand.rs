//! The region within half a width of a contour, as polygons that wind round every
//! part of it the same way.
//!
//! A contour is walked as [`Station`]s, points of it with their normal. Between two
//! of them the stroke is a cell: the contour on one side, a piece of the edge of
//! the stroke on the other. The outline is the edges of those cells, one side of
//! the contour forward and the other back.
//!
//! Where the contour turns tighter than half the width, the normals of a cell
//! cross before they reach the edge on the inner side. The edge past the
//! crossing runs backwards, and what it encloses would be taken off what the
//! rest of the stroke covers: a circle stroked wider than it is would have a hole
//! in its middle. There the outline goes by the crossing instead, a point of the
//! contour's evolute (Levien and Uguray, *GPU-friendly Stroke Expansion*, §4).
//! A point past the crossing has a nearer point on the contour, and where that is
//! held by a cell, a round join or a round cap nothing is lost. An end with another
//! cap, or a corner with another join, may be the nearest and hold nothing, so there
//! the stretch of each normal past the crossing is a polygon of its own
//! ([`Expander::add_fans`]).

use std::{
    f64::consts::{FRAC_PI_2, PI},
    ops::Range,
};

use flui_foundation::geometry::Point;
use flui_painting::paint::{PathCommand, StrokeCap, StrokeJoin};
use glam::DVec2;

/// The shortest step along a contour that has a direction, in tile units.
const STILL: f64 = 1.0 / (1 << 20) as f64;

/// How often a curve is halved at most: a curve past it has a cusp.
const MOST_HALVINGS: u32 = 12;

/// The most points the walk of one path or its outline may have.
pub(super) const MOST_POINTS: usize = 1 << 18;

/// How the edges of a stroke are made, lengths in tile units.
#[derive(Clone, Copy, Debug)]
pub(super) struct Style {
    pub(super) half: f64,
    pub(super) cap: StrokeCap,
    pub(super) join: StrokeJoin,
    pub(super) miter_limit: f64,
    /// How far the outline may lie from the edge it stands for.
    pub(super) flat: f64,
}

/// A point of a contour, and how the stroke's edge goes on to the next one.
#[derive(Clone, Copy, Debug)]
struct Station {
    at: DVec2,
    /// A quarter turn from the direction the contour runs in here.
    normal: DVec2,
    next: Next,
}

#[derive(Clone, Copy, Debug)]
enum Next {
    /// Along the contour.
    Along,
    /// Round a corner of it: the next station is at the same point.
    Turn(StrokeJoin),
}

/// A stretch of a curve between two values of its parameter.
#[derive(Clone, Copy, Debug)]
struct Part {
    span: [f64; 2],
    ends: [DVec2; 2],
    normals: [DVec2; 2],
}

impl Part {
    /// How far this part of `curve`, or the edge of its stroke, lies from the
    /// straight line between its ends, were it an arc as long that turns as much.
    fn rise(&self, curve: [DVec2; 4], style: Style) -> f64 {
        let (mut length, mut turned) = (0.0, 0.0);
        let (mut at, mut normal) = (self.ends[0], self.normals[0]);
        let mut step = |next: DVec2, facing: DVec2| {
            length += at.distance(next);
            turned += normal.angle_to(facing).abs();
            (at, normal) = (next, facing);
        };
        for quarter in [0.25, 0.5, 0.75] {
            let part = self.span[0] + (self.span[1] - self.span[0]) * quarter;
            step(point_at(curve, part), normal_at(curve, part));
        }
        step(self.ends[1], self.normals[1]);
        turned * (length + style.half * turned) / 8.0
    }
}

/// Outlines contours in room it keeps between them.
#[derive(Debug, Default)]
pub(super) struct Expander {
    stations: Vec<Station>,
    edge: Vec<DVec2>,
    outline: Vec<PathCommand>,
}

/// The outline would have more than [`MOST_POINTS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TooManyPoints;

impl Expander {
    /// The polygons outlined since [`Self::clear`].
    pub(super) fn outline(&self) -> &[PathCommand] {
        &self.outline
    }

    /// Forgets the outline, and the room past `kept` points.
    pub(super) fn clear(&mut self, kept: usize) {
        self.stations.clear();
        self.edge.clear();
        self.outline.clear();
        self.stations.shrink_to(kept);
        self.edge.shrink_to(kept);
        self.outline.shrink_to(kept);
    }

    /// Outlines `contours` as `style` says, each point of them finite.
    pub(super) fn stroke(
        &mut self,
        contours: &[PathCommand],
        style: Style,
    ) -> Result<(), TooManyPoints> {
        let vector = |at: Point<f64>| DVec2::new(at.x, at.y);
        let (mut start, mut pen, mut drawn) = (DVec2::ZERO, DVec2::ZERO, false);
        for &command in contours {
            match command {
                PathCommand::MoveTo(to) => {
                    self.end(start, drawn, style)?;
                    start = vector(to);
                    (pen, drawn) = (start, false);
                }
                PathCommand::LineTo(to) => {
                    drawn = true;
                    pen = self.line(pen, vector(to), style);
                }
                PathCommand::QuadraticTo(control, to) => {
                    drawn = true;
                    let (control, to) = (vector(control), vector(to));
                    let toward = |end: DVec2| end + (control - end) * (2.0 / 3.0);
                    pen = self.curve([pen, toward(pen), toward(to), to], style);
                }
                PathCommand::CubicTo(first, second, to) => {
                    drawn = true;
                    pen = self.curve([pen, vector(first), vector(second), vector(to)], style);
                }
                PathCommand::Close => {
                    self.line(pen, start, style);
                    if self.stations.is_empty() {
                        self.dot(start, style);
                    } else {
                        self.close(style)?;
                    }
                    (pen, drawn) = (start, false);
                }
            }
            if self.stations.len() + self.outline.len() > MOST_POINTS {
                return Err(TooManyPoints);
            }
        }
        self.end(start, drawn, style)
    }

    /// Refuses an outline of more than [`MOST_POINTS`], the edge it is made of
    /// counted, before the next corner adds to it.
    fn check_room(&self) -> Result<(), TooManyPoints> {
        if self.edge.len() + self.outline.len() > MOST_POINTS {
            return Err(TooManyPoints);
        }
        Ok(())
    }

    /// Goes straight to `to`; answers where the walk then is.
    fn line(&mut self, from: DVec2, to: DVec2, style: Style) -> DVec2 {
        let along = to - from;
        if along.length() <= STILL {
            return from;
        }
        let normal = along.normalize().perp();
        self.set_out(from, normal, style);
        self.arrive(to, normal);
        to
    }

    fn curve(&mut self, curve: [DVec2; 4], style: Style) -> DVec2 {
        let [from, .., to] = curve;
        if curve[1..].iter().all(|point| point.distance(from) <= STILL) {
            return from;
        }
        let normals = [0.0, 1.0].map(|part| normal_at(curve, part));
        self.set_out(from, normals[0], style);
        // The rise falls with the square of the parts. A curve does not turn evenly
        // along its parameter, so the parts get a little less than they may have, and
        // the one that still turns too much is halved.
        let whole = Part {
            span: [0.0, 1.0],
            ends: [from, to],
            normals,
        };
        let parts = (1.1 * (whole.rise(curve, style) / style.flat).sqrt())
            .ceil()
            .clamp(1.0, 64.0);
        let mut last = (0.0, from, normals[0]);
        for index in 1..=parts as u32 {
            let next = if f64::from(index) < parts {
                let at = f64::from(index) / parts;
                (at, point_at(curve, at), normal_at(curve, at))
            } else {
                (1.0, to, normals[1])
            };
            let part = Part {
                span: [last.0, next.0],
                ends: [last.1, next.1],
                normals: [last.2, next.2],
            };
            self.divide(curve, part, MOST_HALVINGS, style);
            last = next;
        }
        to
    }

    /// Adds the stations of `part` of `curve` after its first, near enough to each
    /// other for the straight edges between them.
    fn divide(&mut self, curve: [DVec2; 4], part: Part, halvings: u32, style: Style) {
        let Part {
            span,
            ends,
            normals,
        } = part;
        if part.rise(curve, style) <= style.flat {
            self.arrive(ends[1], normals[1]);
        } else if halvings == 0 {
            // A cusp: the contour turns on the spot, as round as a curve does.
            self.arrive(ends[1], normals[0]);
            self.turn(ends[1], normals[1], StrokeJoin::Round);
        } else {
            let half = f64::midpoint(span[0], span[1]);
            let (middle, facing) = (point_at(curve, half), normal_at(curve, half));
            let first = Part {
                span: [span[0], half],
                ends: [ends[0], middle],
                normals: [normals[0], facing],
            };
            let second = Part {
                span: [half, span[1]],
                ends: [middle, ends[1]],
                normals: [facing, normals[1]],
            };
            self.divide(curve, first, halvings - 1, style);
            self.divide(curve, second, halvings - 1, style);
        }
    }

    /// Leaves `at`, where the last piece arrived, at a right angle to `normal`.
    fn set_out(&mut self, at: DVec2, normal: DVec2, style: Style) {
        let smooth = self
            .stations
            .last()
            .is_some_and(|last| is_smooth(last.normal, normal, style));
        if !smooth {
            self.turn(at, normal, style.join);
        }
    }

    fn turn(&mut self, at: DVec2, normal: DVec2, join: StrokeJoin) {
        if let Some(last) = self.stations.last_mut() {
            last.next = Next::Turn(join);
        }
        self.arrive(at, normal);
    }

    fn arrive(&mut self, at: DVec2, normal: DVec2) {
        self.stations.push(Station {
            at,
            normal,
            next: Next::Along,
        });
    }

    /// Ends an open contour that began at `start`.
    fn end(&mut self, start: DVec2, drawn: bool, style: Style) -> Result<(), TooManyPoints> {
        let [first, .., last] = self.stations[..] else {
            if drawn {
                self.dot(start, style);
            }
            self.stations.clear();
            return Ok(());
        };
        self.trace(-1.0, false, style)?;
        self.cap(last.at, -last.normal, style);
        let forward = self.edge.len();
        self.trace(1.0, false, style)?;
        self.edge[forward..].reverse();
        self.cap(first.at, first.normal, style);
        self.finish_polygon();
        self.add_fans(false, style)?;
        self.stations.clear();
        Ok(())
    }

    /// Closes the contour at its first station, where the last one is.
    fn close(&mut self, style: Style) -> Result<(), TooManyPoints> {
        if let [first, .., last] = &mut self.stations[..] {
            if is_smooth(last.normal, first.normal, style) {
                self.stations.pop();
            } else {
                last.next = Next::Turn(style.join);
            }
        }
        self.trace(-1.0, true, style)?;
        self.finish_polygon();
        self.trace(1.0, true, style)?;
        self.edge.reverse();
        self.finish_polygon();
        self.add_fans(true, style)?;
        self.stations.clear();
        Ok(())
    }

    /// Adds what the normals of the contour pass over beyond their crossings, a
    /// polygon for each run of cells that have one, where the contour has an end or a
    /// corner that does not hold it.
    fn add_fans(&mut self, closed: bool, style: Style) -> Result<(), TooManyPoints> {
        let sharp = |station: &Station| {
            matches!(
                station.next,
                Next::Turn(StrokeJoin::Miter | StrokeJoin::Bevel)
            )
        };
        let round = closed || style.cap == StrokeCap::Round;
        if round && !self.stations.iter().any(sharp) {
            return Ok(());
        }
        let count = self.stations.len();
        let cells = if closed { count } else { count - 1 };
        for side in [-1.0, 1.0] {
            let mut run = 0..0;
            for cell in 0..=cells {
                if cell < cells && self.crossing(cell, side, style).is_some() {
                    run.end = cell + 1;
                    continue;
                }
                if !run.is_empty() {
                    self.fan(run, side, style);
                    self.check_room()?;
                }
                run = cell + 1..cell + 1;
            }
        }
        Ok(())
    }

    /// Adds what lies between the crossings of the cells of `run` and the edge on
    /// `side`: along the crossings and back along the edge.
    fn fan(&mut self, run: Range<usize>, side: f64, style: Style) {
        let mut fan = std::mem::take(&mut self.edge);
        fan.clear();
        let edge = |index: usize| self.edge_at(index, side, style);
        let there = run
            .clone()
            .filter_map(|cell| self.crossing(cell, side, style));
        fan.push(edge(run.start));
        fan.extend(there);
        fan.extend((run.start + 1..=run.end).rev().map(edge));
        if side > 0.0 {
            fan.reverse();
        }
        self.edge = fan;
        self.finish_polygon();
    }

    fn station(&self, index: usize) -> Station {
        self.stations[index % self.stations.len()]
    }

    /// The point of the edge on `side` straight across from a station.
    fn edge_at(&self, index: usize, side: f64, style: Style) -> DVec2 {
        let Station { at, normal, .. } = self.station(index);
        at + side * style.half * normal
    }

    /// Where the normals of the cell from station `index` to the next cross before
    /// the edge on `side`. A corner is no cell.
    fn crossing(&self, index: usize, side: f64, style: Style) -> Option<DVec2> {
        let from = self.station(index);
        match from.next {
            Next::Along => normals_cross(from, self.station(index + 1), side, style.half),
            Next::Turn(_) => None,
        }
    }

    /// Appends the edge of the stroke on `side` of the contour, 1 where the normals
    /// point and -1 across from them, in the contour's direction.
    fn trace(&mut self, side: f64, closed: bool, style: Style) -> Result<(), TooManyPoints> {
        let count = self.stations.len();
        let cells = if closed { count } else { count - 1 };
        // Whether the last point is a station's own, not the crossing of a cell.
        let mut crossed = false;
        if !closed {
            self.edge.push(self.edge_at(0, side, style));
        }
        for index in 0..cells {
            self.check_room()?;
            let (from, to) = (self.station(index), self.station(index + 1));
            match from.next {
                Next::Along => {
                    let through = self.crossing(index, side, style);
                    if let Some(through) = through {
                        // Two crossings in a row lie on the normal between them:
                        // the edge does not go out along it and back.
                        if crossed {
                            self.edge.pop();
                        }
                        self.edge.push(through);
                    }
                    crossed = through.is_some();
                    self.edge.push(self.edge_at(index + 1, side, style));
                }
                Next::Turn(join) => {
                    // A turn straight back has either sign, by the sign of a zero.
                    let turn = from.normal.angle_to(to.normal);
                    let turn = if turn.abs() >= PI { PI } else { turn };
                    if side * turn < 0.0 {
                        turn_corner(&mut self.edge, from, to, turn, join, side, style);
                    } else {
                        // The edges of the two pieces cross where the corner is;
                        // where they are too short to, the edge goes in to the
                        // contour and out again.
                        let follows = (closed || index + 1 < cells) && index > 0;
                        let corner = (follows
                            && !crossed
                            && self.crossing(index + 1, side, style).is_none())
                        .then(|| {
                            edges_cross(
                                [
                                    self.edge_at(index - 1, side, style),
                                    self.edge_at(index, side, style),
                                ],
                                [
                                    self.edge_at(index + 1, side, style),
                                    self.edge_at(index + 2, side, style),
                                ],
                            )
                        })
                        .flatten();
                        if let Some(corner) = corner {
                            self.edge.pop();
                            self.edge.push(corner);
                            continue;
                        }
                        self.edge.push(from.at);
                    }
                    crossed = false;
                    self.edge.push(self.edge_at(index + 1, side, style));
                }
            }
        }
        self.check_room()
    }

    /// Appends the edge of the cap at `at` between the two sides, from the one
    /// `from` points to, a half turn on.
    fn cap(&mut self, at: DVec2, from: DVec2, style: Style) {
        match style.cap {
            StrokeCap::Butt => {}
            StrokeCap::Square => {
                let out = from.perp();
                self.edge.push(at + style.half * (from + out));
                self.edge.push(at + style.half * (out - from));
            }
            StrokeCap::Round => arc(&mut self.edge, at, style.half * from, PI, style),
        }
    }

    /// A contour that goes nowhere is a dot of its cap: a disc, or a square on the
    /// axes (SVG 2 §13.5.4).
    fn dot(&mut self, at: DVec2, style: Style) {
        let right = DVec2::new(style.half, 0.0);
        match style.cap {
            StrokeCap::Butt => return,
            StrokeCap::Square => {
                let corner = DVec2::splat(style.half);
                self.edge
                    .extend([corner, corner.perp(), -corner, -corner.perp()].map(|by| at + by));
            }
            StrokeCap::Round => {
                self.edge.push(at + right);
                arc(&mut self.edge, at, right, 2.0 * PI, style);
            }
        }
        self.finish_polygon();
    }

    /// Appends the points of the edge as a polygon, but for those that lie where the
    /// one before them does, as the crossings of a circle's normals do.
    fn finish_polygon(&mut self) {
        self.edge
            .dedup_by(|next, kept| next.distance(*kept) <= STILL);
        while let [first, .., last] = self.edge[..]
            && first.distance(last) <= STILL
        {
            self.edge.pop();
        }
        if self.edge.len() < 3 {
            self.edge.clear();
        }
        let point = |at: DVec2| Point::new(at.x, at.y);
        let mut edge = self.edge.drain(..);
        if let Some(first) = edge.next() {
            self.outline.push(PathCommand::MoveTo(point(first)));
            self.outline
                .extend(edge.map(|at| PathCommand::LineTo(point(at))));
            self.outline.push(PathCommand::Close);
        }
    }
}

/// Whether a contour that turns from one normal to the other goes on as a curve
/// would: its edge moves by less than can be told.
fn is_smooth(from: DVec2, to: DVec2, style: Style) -> bool {
    from.dot(to) > 0.0 && from.perp_dot(to).abs() * style.half <= style.flat / 8.0
}

/// Appends the points between the ends of the outer edge of a corner.
fn turn_corner(
    edge: &mut Vec<DVec2>,
    from: Station,
    to: Station,
    turn: f64,
    join: StrokeJoin,
    side: f64,
    style: Style,
) {
    let reach = side * style.half;
    match join {
        StrokeJoin::Bevel => {}
        StrokeJoin::Miter => {
            // The miter is as long against the width as one over the cosine of
            // half the turn.
            let twice_cosine = 1.0 + from.normal.dot(to.normal);
            if twice_cosine * style.miter_limit * style.miter_limit >= 2.0 {
                edge.push(from.at + reach * (from.normal + to.normal) / twice_cosine);
            }
        }
        StrokeJoin::Round => arc(edge, from.at, reach * from.normal, turn, style),
    }
}

/// Appends the points between the ends of the arc round `at` that starts `from` it
/// and goes on by `turn`.
fn arc(edge: &mut Vec<DVec2>, at: DVec2, from: DVec2, turn: f64, style: Style) {
    // The rise of a step over its chord is what the edge may be off.
    let step = 2.0 * (1.0 - style.flat / style.half).clamp(0.0, 1.0).acos();
    let steps = (turn.abs() / step.clamp(PI / 1024.0, FRAC_PI_2)).ceil();
    for index in 1..steps as u32 {
        let by = DVec2::from_angle(turn * f64::from(index) / steps);
        edge.push(at + by.rotate(from));
    }
}

/// Where the normals of two stations cross before the edge of the stroke on `side`.
fn normals_cross(from: Station, to: Station, side: f64, half: f64) -> Option<DVec2> {
    let across = to.at - from.at;
    let turn = from.normal.perp_dot(to.normal) * side;
    let reach = across.perp_dot(to.normal) / turn;
    let back = across.perp_dot(from.normal) / turn;
    let within = |reach: f64| (0.0..half).contains(&reach);
    (within(reach) && within(back)).then(|| from.at + side * reach * from.normal)
}

/// Where the last half of one edge crosses the first half of the next: the edges
/// both still run forward when they are cut there.
fn edges_cross([a, b]: [DVec2; 2], [c, d]: [DVec2; 2]) -> Option<DVec2> {
    let (first, second) = (b - a, d - c);
    let turn = first.perp_dot(second);
    let along_first = (c - a).perp_dot(second) / turn;
    let along_second = (c - a).perp_dot(first) / turn;
    ((0.5..=1.0).contains(&along_first) && (0.0..=0.5).contains(&along_second))
        .then(|| a + first * along_first)
}

pub(super) fn point_at([a, b, c, d]: [DVec2; 4], part: f64) -> DVec2 {
    let rest = 1.0 - part;
    a * (rest * rest * rest)
        + b * (3.0 * rest * rest * part)
        + c * (3.0 * rest * part * part)
        + d * (part * part * part)
}

/// The normal of `curve` at `part` of it. Where its points fall together and it has
/// no speed, that of the way it goes on or came by.
fn normal_at(curve: [DVec2; 4], part: f64) -> DVec2 {
    let [a, b, c, d] = curve;
    let rest = 1.0 - part;
    let speed = (b - a) * (rest * rest) + (c - b) * (2.0 * rest * part) + (d - c) * (part * part);
    let bend = (c - b - (b - a)) * rest + (d - c - (c - b)) * part;
    let ahead = if part < 1.0 { bend } else { -bend };
    [speed, ahead, d - a, d - b, b - a]
        .into_iter()
        .find(|way| way.length() > STILL)
        .map_or(DVec2::Y, |way| way.normalize().perp())
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::Path;

    use super::*;
    use crate::tests::support::Numbers;

    const FLAT: f64 = 1.0 / 32.0;

    fn round(half: f64) -> Style {
        Style {
            half,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            flat: FLAT,
        }
    }

    fn outline(contours: &[PathCommand], style: Style) -> Vec<PathCommand> {
        let mut expander = Expander::default();
        expander.stroke(contours, style).expect("few points");
        expander.outline().to_vec()
    }

    fn vector(at: Point<f64>) -> DVec2 {
        DVec2::new(at.x, at.y)
    }

    /// The straight pieces of `contours`, a curve cut in 200.
    fn pieces(contours: &[PathCommand]) -> Vec<[DVec2; 2]> {
        let mut pieces = Vec::new();
        let (mut start, mut pen) = (DVec2::ZERO, DVec2::ZERO);
        for &command in contours {
            let to = match command {
                PathCommand::MoveTo(to) => {
                    (start, pen) = (vector(to), vector(to));
                    continue;
                }
                PathCommand::LineTo(to) => vector(to),
                PathCommand::Close => start,
                PathCommand::QuadraticTo(control, to) => {
                    let (from, control, to) = (pen, vector(control), vector(to));
                    for step in 1..=200 {
                        let part = f64::from(step) / 200.0;
                        let to = from.lerp(control, part).lerp(control.lerp(to, part), part);
                        pieces.push([pen, to]);
                        pen = to;
                    }
                    continue;
                }
                PathCommand::CubicTo(first, second, to) => {
                    let curve = [pen, vector(first), vector(second), vector(to)];
                    for step in 1..=200 {
                        let to = point_at(curve, f64::from(step) / 200.0);
                        pieces.push([pen, to]);
                        pen = to;
                    }
                    continue;
                }
            };
            pieces.push([pen, to]);
            pen = to;
        }
        pieces
    }

    fn distance(pieces: &[[DVec2; 2]], at: DVec2) -> f64 {
        pieces
            .iter()
            .map(|&[from, to]| {
                let along = to - from;
                let part = (at - from).dot(along) / along.length_squared().max(1e-300);
                (from + along * part.clamp(0.0, 1.0)).distance(at)
            })
            .fold(f64::INFINITY, f64::min)
    }

    fn winding(pieces: &[[DVec2; 2]], at: DVec2) -> i32 {
        pieces
            .iter()
            .map(|&[from, to]| {
                let right = (to - from).perp_dot(at - from);
                match (from.y <= at.y, to.y <= at.y) {
                    (true, false) if right > 0.0 => 1,
                    (false, true) if right < 0.0 => -1,
                    _ => 0,
                }
            })
            .sum()
    }

    /// Asserts that the outline of a round stroke winds round each of `points` that lies
    /// within half the width of the contour, and round none that lies outside.
    fn assert_covers(
        name: &str,
        contours: &[PathCommand],
        half: f64,
        points: impl Iterator<Item = DVec2>,
    ) {
        let edge = pieces(&outline(contours, round(half)));
        let contour = pieces(contours);
        for at in points {
            let (away, wound) = (distance(&contour, at), winding(&edge, at));
            assert!(
                if away < half - 2.0 * FLAT {
                    wound > 0
                } else {
                    wound >= 0
                },
                "{name} {half} to a side winds {wound} round {at}, {away} away"
            );
            assert!(
                away < half + 2.0 * FLAT || wound == 0,
                "{name} {half} to a side reaches {at}, {away} away"
            );
        }
    }

    /// However wide a stroke is against what it goes round, it has no hole and
    /// reaches no further than half its width.
    #[test]
    fn a_stroke_wider_than_its_shape_has_no_hole() {
        let box_at = |side: f64| Rect::from_ltrb(20.0, 20.0, 20.0 + side, 20.0 + 0.7 * side);
        let mut triangle = Path::new();
        triangle.move_to(Point::new(18.0, 20.0));
        triangle.line_to(Point::new(27.0, 23.0));
        triangle.line_to(Point::new(19.0, 27.0));
        triangle.close();
        let shapes = [
            ("a circle", Path::circle(Point::new(25.0, 25.0), 5.0)),
            ("an oval", Path::oval(box_at(14.0))),
            ("a rectangle", Path::rectangle(box_at(10.0))),
            ("a triangle", triangle),
            ("an arc", Path::arc(box_at(10.0), 0.3, 6.2)),
        ];
        for (name, path) in &shapes {
            let contours: Vec<_> = path.commands().collect();
            for half in [0.3, 3.0, 4.9, 5.0, 5.5, 7.0, 15.0] {
                let points = (0..64 * 64)
                    .map(|point| DVec2::new(f64::from(point % 64), f64::from(point / 64)) * 0.8);
                assert_covers(name, &contours, half, points);
            }
        }
    }

    #[test]
    fn a_stroke_of_any_contour_covers_what_lies_within_half_its_width() {
        let mut numbers = Numbers::new(0x5851_F42D_4C95_7F2D);
        let mut coordinate = || f64::from(numbers.below(4096)) / 128.0;
        for round in 0..600 {
            let mut contours = Vec::new();
            let mut point = || Point::new(coordinate(), coordinate());
            contours.push(PathCommand::MoveTo(point()));
            for piece in 0..=(round % 5) {
                contours.push(match (round + piece) % 4 {
                    0 => PathCommand::LineTo(point()),
                    1 => PathCommand::QuadraticTo(point(), point()),
                    _ => PathCommand::CubicTo(point(), point(), point()),
                });
            }
            if round % 2 == 0 {
                contours.push(PathCommand::Close);
            }
            let half = coordinate() / 2.0 + 0.2;
            let points: Vec<_> = (0..200)
                .map(|_| DVec2::new(coordinate() * 2.0 - 16.0, coordinate() * 2.0 - 16.0))
                .collect();
            assert_covers(
                &format!("contour {round}"),
                &contours,
                half,
                points.into_iter(),
            );
        }
    }

    /// Where points of a curve fall together at an end, its normal there is the one
    /// it has beside that end.
    #[test]
    fn an_end_without_speed_has_the_normal_beside_it() {
        let mut numbers = Numbers::new(0x5851_F42D_4C95_7F2D);
        let mut point = || DVec2::from([0; 2].map(|_| f64::from(numbers.below(4096)) / 128.0));
        for _ in 0..50 {
            let [from, middle, to] = [0; 3].map(|_| point());
            for curve in [
                [from, middle, middle, to],
                [from, from, middle, to],
                [from, middle, to, to],
                [from, from, from, to],
                [from, to, to, to],
                [from, from, to, to],
            ] {
                for (end, beside) in [(0.0, 1e-3), (1.0, 1.0 - 1e-3)] {
                    let (at, near) = (normal_at(curve, end), normal_at(curve, beside));
                    assert!(
                        at.distance(near) < 0.05,
                        "{curve:?} at {end}: {at}, not {near}"
                    );
                }
            }
        }
        assert_eq!(normal_at([DVec2::ONE; 4], 0.0), DVec2::Y);
    }

    /// A smooth curve takes one point a side for each step of it, a corner one on its
    /// inner side.
    #[test]
    fn an_outline_lists_no_more_than_it_needs() {
        let circle: Vec<_> = Path::circle(Point::new(0.0, 0.0), 20.0)
            .commands()
            .collect();
        let corner = [
            PathCommand::MoveTo(Point::new(0.0, 0.0)),
            PathCommand::LineTo(Point::new(20.0, 0.0)),
            PathCommand::LineTo(Point::new(20.0, 20.0)),
        ];
        let butt = Style {
            cap: StrokeCap::Butt,
            join: StrokeJoin::Bevel,
            ..round(2.0)
        };
        // Two ends and two points a side of the corner but the inner, and the close.
        assert_eq!(outline(&corner, butt).len(), 8);
        // 59 steps of a circle rise by the error allowed, on each of its two sides.
        let points = outline(&circle, butt).len();
        assert!((2 * 59..2 * 72).contains(&points), "{points}");
    }

    /// A contour that turns straight back is rounded at its far end, whichever way it
    /// ran, and so is a curve whose points lie on one line.
    #[test]
    fn a_stroke_that_turns_straight_back_is_round_there() {
        for step in 0..24 {
            let way = 15.0 * DVec2::from_angle(f64::from(step) * PI / 12.0).round();
            let on = |part: f64| Point::new(25.0 + part * way.x, 25.0 + part * way.y);
            let line = [
                PathCommand::MoveTo(on(0.0)),
                PathCommand::LineTo(on(1.0)),
                PathCommand::LineTo(on(1.0 / 3.0)),
            ];
            let closed = [line[0], line[1], PathCommand::Close];
            let curve = [line[0], PathCommand::CubicTo(on(1.3), on(1.1), on(0.2))];
            let points =
                || (0..64 * 64).map(|at| DVec2::new(f64::from(at % 64), f64::from(at / 64)) * 0.8);
            for (name, contour) in [
                ("a line", &line[..]),
                ("a closed line", &closed),
                ("a curve", &curve),
            ] {
                assert_covers(&format!("{name} {way}"), contour, 3.0, points());
            }
        }
    }

    /// A curve wider than twice its radius, with an end or a corner that is not round,
    /// covers all its normals pass over, as its straight pieces do.
    #[test]
    fn a_wide_butt_ended_curve_covers_what_its_normals_pass_over() {
        let near = 10.0 * 0.552_284_75;
        let quarter = [
            PathCommand::MoveTo(Point::new(10.0, 0.0)),
            PathCommand::CubicTo(
                Point::new(10.0, near),
                Point::new(near, 10.0),
                Point::new(0.0, 10.0),
            ),
        ];
        let closed = [quarter[0], quarter[1], PathCommand::Close];
        let bevel = StrokeJoin::Bevel;
        for (contour, cap, join) in [
            (&quarter[..], StrokeCap::Butt, StrokeJoin::Round),
            (&quarter[..], StrokeCap::Square, StrokeJoin::Round),
            (&closed[..], StrokeCap::Round, bevel),
        ] {
            for half in [15.0, 30.0] {
                let style = Style {
                    cap,
                    join,
                    ..round(half)
                };
                let edge = pieces(&outline(contour, style));
                // Along the normal in the middle of the curve, past its centre.
                for away in 0..40 {
                    let reach = (half - 10.0) * f64::from(away) / 41.0;
                    let at = DVec2::splat(-reach * std::f64::consts::FRAC_1_SQRT_2);
                    let wound = winding(&edge, at + DVec2::new(1e-3, 0.0));
                    assert!(wound > 0, "{cap:?} {join:?} {half}: {wound} round {at}");
                }
                for x in -40..40 {
                    for y in -40..40 {
                        let at = DVec2::new(f64::from(x) + 0.3, f64::from(y) + 0.4);
                        assert!(winding(&edge, at) >= 0, "{cap:?} {join:?} {half}: {at}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_walk_of_too_many_points_is_refused() {
        let zigzag: Vec<_> = (0..MOST_POINTS)
            .map(|step| Point::new(step as f64, (step % 2) as f64))
            .map(PathCommand::LineTo)
            .collect();
        assert_eq!(
            Expander::default().stroke(&zigzag, round(1.0)),
            Err(TooManyPoints)
        );
        // A walk within the bound, whose round corners are past it.
        let mut expander = Expander::default();
        let refused = expander.stroke(&zigzag[..100_000], round(500.0));
        assert_eq!(refused, Err(TooManyPoints));
        assert!(expander.edge.len() + expander.outline.len() < 2 * MOST_POINTS);
    }
}
