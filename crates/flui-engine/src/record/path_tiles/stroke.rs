//! A stroke as the fill of its outline, in tile space (ADR-0517).
//!
//! The outline is made in the space its tiles are cut in, from the start of the
//! path's first contour, so it is as exact for a path far from the origin as
//! for one at it, and its curves are kept within the error the tiles allow.
//! It winds the same way round every part of the stroke, joins and caps
//! included, so filled by the non-zero rule a stroke that crosses itself
//! covers a pixel once.

use flui_foundation::geometry::Point;
use flui_painting::paint::{DashPattern, Path, PathCommand, StrokeCap, StrokeJoin};
use glam::{DVec2, dvec2};
use kurbo::PathEl;
use lyon::path::PathEvent;

use super::{TileRefusal, TileScale};
use crate::record::tessellator::{
    LyonPathEvents, MITER_LIMIT_SLACK,
    dash::{Cut, DashCut},
};

/// The most elements an outline may have and its room be kept for the next.
const KEPT_ELEMENTS: usize = 1 << 14;

/// What a stroke's outline depends on beside its path, in the path's space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stroke<'a> {
    pub(crate) width: f64,
    pub(crate) cap: StrokeCap,
    pub(crate) join: StrokeJoin,
    pub(crate) miter_limit: f64,
    pub(crate) dash: Option<&'a DashPattern>,
}

/// Outlines strokes, in room it keeps from one stroke to the next.
#[derive(Default)]
pub(crate) struct StrokeOutliner {
    expander: kurbo::StrokeCtx,
    dash: DashCut,
    /// The stroked contours in tile space, the dashes of a dashed one.
    stroked: Vec<PathEl>,
    /// Where a contour that is drawn goes nowhere.
    dots: Vec<kurbo::Point>,
    outline: Vec<PathCommand>,
    /// Dashed strokes outlined without their dashes since
    /// [`Self::take_dashed_strokes_drawn_solid`].
    drawn_solid: u64,
}

impl std::fmt::Debug for StrokeOutliner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StrokeOutliner")
            .field("outline", &self.outline.len())
            .finish_non_exhaustive()
    }
}

impl StrokeOutliner {
    /// The outline of `path` stroked by `stroke`, from `anchor` in the tile
    /// space of `scale`: contours to be filled by the non-zero rule, good until
    /// the next call.
    pub(crate) fn outline(
        &mut self,
        path: &Path,
        stroke: Stroke<'_>,
        scale: TileScale,
        anchor: DVec2,
    ) -> Result<&[PathCommand], TileRefusal> {
        let units = scale.units();
        let width = stroke.width * units;
        if !(width.is_finite() && width > 0.0 && stroke.miter_limit.is_finite()) {
            return Err(TileRefusal::OutOfRange);
        }
        let to_tiles = |at: Point<f64>| {
            let at = (dvec2(at.x, at.y) - anchor) * units;
            Point::new(at.x, at.y)
        };
        self.stroked.clear();
        let dashed = match stroke.dash {
            Some(dash) => self.cut_dashes(
                path.commands().map(|c| placed(c, to_tiles)),
                stroke.cap,
                dash,
                scale,
            )?,
            None => false,
        };
        if !dashed {
            self.stroked.extend(
                path.commands()
                    .map(|command| element(placed(command, to_tiles))),
            );
        }
        self.find_dots();

        let style = kurbo::Stroke::new(width)
            .with_caps(match stroke.cap {
                StrokeCap::Butt => kurbo::Cap::Butt,
                StrokeCap::Round => kurbo::Cap::Round,
                StrokeCap::Square => kurbo::Cap::Square,
            })
            .with_join(match stroke.join {
                StrokeJoin::Miter => kurbo::Join::Miter,
                StrokeJoin::Round => kurbo::Join::Round,
                StrokeJoin::Bevel => kurbo::Join::Bevel,
            })
            .with_miter_limit(stroke.miter_limit.max(0.0) * (1.0 + MITER_LIMIT_SLACK));
        kurbo::stroke_with(
            self.stroked.iter().copied(),
            &style,
            &kurbo::StrokeOpts::default(),
            scale.flat(),
            &mut self.expander,
        );
        self.outline.clear();
        self.outline
            .extend(self.expander.output().iter().map(command));
        if self.expander.output().elements().len() > KEPT_ELEMENTS {
            self.expander = kurbo::StrokeCtx::default();
        }
        for &dot in &self.dots {
            let half = 0.5 * width;
            match stroke.cap {
                StrokeCap::Butt => {}
                StrokeCap::Round => self.outline.extend(
                    kurbo::Shape::path_elements(&kurbo::Circle::new(dot, half), scale.flat())
                        .map(command),
                ),
                StrokeCap::Square => self.outline.extend(
                    kurbo::Shape::path_elements(
                        &kurbo::Rect::from_center_size(dot, (width, width)),
                        scale.flat(),
                    )
                    .map(command),
                ),
            }
        }
        Ok(&self.outline)
    }

    /// The dashed strokes outlined solid since the last call, since their
    /// pattern is not valid or too fine to walk.
    pub(crate) fn take_dashed_strokes_drawn_solid(&mut self) -> u64 {
        std::mem::take(&mut self.drawn_solid)
    }

    /// Puts the dashes `pattern` cuts `contours`, in tile space, into
    /// `self.stroked`; `false` where the stroke is drawn solid.
    fn cut_dashes(
        &mut self,
        contours: impl Iterator<Item = PathCommand>,
        cap: StrokeCap,
        pattern: &DashPattern,
        scale: TileScale,
    ) -> Result<bool, TileRefusal> {
        let units = scale.units();
        let pattern = DashPattern::new(
            pattern
                .intervals
                .iter()
                .map(|length| length * units)
                .collect(),
            pattern.phase * units,
        );
        let cut = self
            .dash
            .cut(
                LyonPathEvents::new(contours),
                &pattern,
                cap,
                scale.flat() as f32,
            )
            .map_err(|_stalled| TileRefusal::OutOfRange)?;
        if let Cut::Solid(reason) = cut {
            self.drawn_solid = self.drawn_solid.saturating_add(1);
            tracing::debug!(
                ?reason,
                intervals = pattern.intervals.len(),
                "a dashed stroke draws solid"
            );
            return Ok(false);
        }
        let at = |at: lyon::math::Point| kurbo::Point::new(at.x.into(), at.y.into());
        self.stroked
            .extend(self.dash.events().iter().filter_map(|&event| {
                Some(match event {
                    PathEvent::Begin { at: from } => PathEl::MoveTo(at(from)),
                    PathEvent::Line { to, .. } => PathEl::LineTo(at(to)),
                    PathEvent::Quadratic { ctrl, to, .. } => PathEl::QuadTo(at(ctrl), at(to)),
                    PathEvent::Cubic {
                        ctrl1, ctrl2, to, ..
                    } => PathEl::CurveTo(at(ctrl1), at(ctrl2), at(to)),
                    PathEvent::End { close: true, .. } => PathEl::ClosePath,
                    PathEvent::End { close: false, .. } => return None,
                })
            }));
        Ok(true)
    }

    /// Finds the contours of `self.stroked` that are drawn and go nowhere,
    /// which the expander leaves out: a round or a square cap makes a dot of
    /// one (SVG 2 §13.5.4).
    fn find_dots(&mut self) {
        self.dots.clear();
        let mut start = kurbo::Point::ZERO;
        let (mut drawn, mut moved) = (false, false);
        for element in &self.stroked {
            match *element {
                PathEl::MoveTo(to) => {
                    if drawn && !moved {
                        self.dots.push(start);
                    }
                    (start, drawn, moved) = (to, false, false);
                }
                PathEl::LineTo(to) => (drawn, moved) = (true, moved || to != start),
                PathEl::QuadTo(control, to) => {
                    (drawn, moved) = (true, moved || control != start || to != start);
                }
                PathEl::CurveTo(from, into, to) => {
                    let still = [from, into, to].iter().all(|&point| point == start);
                    (drawn, moved) = (true, moved || !still);
                }
                PathEl::ClosePath => {
                    if !moved {
                        self.dots.push(start);
                    }
                    (drawn, moved) = (false, false);
                }
            }
        }
        if drawn && !moved {
            self.dots.push(start);
        }
    }
}

/// `command` with each point of it taken by `place`.
fn placed(command: PathCommand, place: impl Fn(Point<f64>) -> Point<f64>) -> PathCommand {
    match command {
        PathCommand::MoveTo(to) => PathCommand::MoveTo(place(to)),
        PathCommand::LineTo(to) => PathCommand::LineTo(place(to)),
        PathCommand::QuadraticTo(control, to) => {
            PathCommand::QuadraticTo(place(control), place(to))
        }
        PathCommand::CubicTo(from, into, to) => {
            PathCommand::CubicTo(place(from), place(into), place(to))
        }
        PathCommand::Close => PathCommand::Close,
    }
}

fn element(command: PathCommand) -> PathEl {
    let at = |at: Point<f64>| kurbo::Point::new(at.x, at.y);
    match command {
        PathCommand::MoveTo(to) => PathEl::MoveTo(at(to)),
        PathCommand::LineTo(to) => PathEl::LineTo(at(to)),
        PathCommand::QuadraticTo(control, to) => PathEl::QuadTo(at(control), at(to)),
        PathCommand::CubicTo(from, into, to) => PathEl::CurveTo(at(from), at(into), at(to)),
        PathCommand::Close => PathEl::ClosePath,
    }
}

fn command(element: PathEl) -> PathCommand {
    let at = |at: kurbo::Point| Point::new(at.x, at.y);
    match element {
        PathEl::MoveTo(to) => PathCommand::MoveTo(at(to)),
        PathEl::LineTo(to) => PathCommand::LineTo(at(to)),
        PathEl::QuadTo(control, to) => PathCommand::QuadraticTo(at(control), at(to)),
        PathEl::CurveTo(from, into, to) => PathCommand::CubicTo(at(from), at(into), at(to)),
        PathEl::ClosePath => PathCommand::Close,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{TileEdge, TileSegment, contours, segment_area};
    use super::*;
    use flui_foundation::geometry::Rect;

    fn round(width: f64) -> Stroke<'static> {
        Stroke {
            width,
            cap: StrokeCap::Round,
            join: StrokeJoin::Round,
            miter_limit: 4.0,
            dash: None,
        }
    }

    fn path_through(points: impl IntoIterator<Item = (f64, f64)>) -> Path {
        let mut path = Path::new();
        for (index, (x, y)) in points.into_iter().enumerate() {
            if index == 0 {
                path.move_to(Point::new(x, y));
            } else {
                path.line_to(Point::new(x, y));
            }
        }
        path
    }

    fn curve(points: [(f64, f64); 4]) -> Path {
        let [from, first, second, to] = points.map(|(x, y)| Point::new(x, y));
        let mut path = Path::new();
        path.move_to(from);
        path.cubic_to(first, second, to);
        path
    }

    /// The edges of `path`'s outline from `anchor`, a tile unit a pixel.
    fn edges(path: &Path, stroke: Stroke<'_>, anchor: DVec2) -> Vec<TileEdge> {
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        let mut outliner = StrokeOutliner::default();
        let outline = outliner.outline(path, stroke, scale, anchor).unwrap();
        let mut edges = Vec::new();
        contours::lay_out_commands(
            outline.iter().copied(),
            |at| dvec2(at.x, at.y),
            scale,
            &mut edges,
        )
        .unwrap();
        edges
    }

    /// The share of the pixel around `at` the shader gives a fill of `edges`.
    fn covered(edges: &[TileEdge], at: DVec2) -> f64 {
        let area: f32 = edges
            .iter()
            .map(|edge| {
                let (from, to) = (edge.from - at, edge.to - at);
                let piece = TileSegment {
                    from: from.as_vec2().to_array(),
                    to: to.as_vec2().to_array(),
                };
                segment_area(piece, [0.0; 2], [0.5; 2])
            })
            .sum();
        f64::from(area.abs().min(1.0))
    }

    /// The share of the pixel around `at` that lies within half `width` of
    /// `path`, from `SAMPLES` rows of points in it.
    fn within(path: &Path, width: f64, at: DVec2) -> f64 {
        const SAMPLES: u32 = 32;
        let mut lines = Vec::new();
        let (mut start, mut pen) = (DVec2::ZERO, DVec2::ZERO);
        let contours = path.commands().map(element);
        kurbo::flatten(contours, 1e-3, |piece| {
            let to = match piece {
                PathEl::MoveTo(to) => {
                    start = dvec2(to.x, to.y);
                    pen = start;
                    return;
                }
                PathEl::LineTo(to) => dvec2(to.x, to.y),
                _ => start,
            };
            lines.push((pen, to));
            pen = to;
        });
        let distance = |&(from, to): &(DVec2, DVec2), at: DVec2| {
            let along = to - from;
            let part = (at - from).dot(along) / along.length_squared().max(1e-12);
            (from + along * part.clamp(0.0, 1.0)).distance(at)
        };
        lines.retain(|line| distance(line, at) <= 0.5 * width + std::f64::consts::FRAC_1_SQRT_2);
        if lines.is_empty() {
            return 0.0;
        }
        let hits = (0..SAMPLES * SAMPLES)
            .filter(|&point| {
                let sample = dvec2(f64::from(point % SAMPLES), f64::from(point / SAMPLES)) + 0.5;
                let sample = at + sample / f64::from(SAMPLES) - 0.5;
                lines
                    .iter()
                    .any(|line| distance(line, sample) <= 0.5 * width)
            })
            .count();
        hits as f64 / f64::from(SAMPLES * SAMPLES)
    }

    /// A pixel of a stroke is never given less than its share, however tight
    /// the path turns against the width, and more only where the stroke lies
    /// over itself inside that one pixel: its two parts add up there.
    #[test]
    fn an_outline_covers_what_its_stroke_does() {
        let shapes = [
            (
                "a corner",
                path_through([(5.3, 5.1), (20.2, 9.7), (8.4, 20.6)]),
                0.09,
            ),
            (
                "an oval",
                Path::oval(Rect::from_ltrb(5.0, 5.0, 25.0, 25.0)),
                0.09,
            ),
            (
                "a turn tighter than the width",
                curve([(10.0, 10.0), (10.7, 12.7), (11.3, 12.7), (12.0, 10.0)]),
                0.09,
            ),
            (
                "a hairpin",
                path_through([(5.3, 5.1), (25.2, 6.7), (5.4, 7.6)]),
                0.4,
            ),
            (
                "a loop",
                curve([(5.3, 5.1), (40.0, 40.0), (-10.0, 40.0), (25.0, 5.0)]),
                0.4,
            ),
            (
                "a cusp",
                curve([(5.3, 5.1), (30.0, 30.0), (-0.5, 30.0), (25.0, 5.0)]),
                0.4,
            ),
        ];
        for (name, path, over) in &shapes {
            for width in [0.4, 1.0, 2.0, 6.0] {
                let edges = edges(path, round(width), DVec2::ZERO);
                let (mut off, mut pixels) = (0.0, 0.0);
                for pixel in 0..32 * 32 {
                    let at = dvec2(f64::from(pixel % 32), f64::from(pixel / 32)) + 0.5;
                    let (drawn, share) = (covered(&edges, at), within(path, width, at));
                    assert!(
                        drawn > share - 0.09 && drawn < share + over,
                        "{name} {width} wide covers {drawn} of the pixel at {at}, not {share}"
                    );
                    if drawn + share > 0.0 {
                        off += (drawn - share).abs();
                        pixels += 1.0;
                    }
                }
                assert!(
                    off / pixels < 0.035,
                    "{name} {width} wide: {}",
                    off / pixels
                );
            }
        }
    }

    /// A contour that goes nowhere is a dot of its cap: a disc, a square on
    /// the axes, nothing under a butt cap. A lone move is no contour.
    #[test]
    fn a_contour_that_goes_nowhere_is_a_dot_of_its_cap() {
        let mut closed = Path::new();
        closed.move_to(Point::new(8.0, 8.0));
        closed.close();
        let mut moved = Path::new();
        moved.move_to(Point::new(8.0, 8.0));
        for (path, drawn) in [
            (path_through([(8.0, 8.0), (8.0, 8.0)]), true),
            (closed, true),
            (moved, false),
        ] {
            let area = |cap| {
                let edges = edges(&path, Stroke { cap, ..round(4.0) }, DVec2::ZERO);
                (0..256)
                    .map(|pixel| {
                        let at = dvec2(f64::from(pixel % 16), f64::from(pixel / 16)) + 0.5;
                        covered(&edges, at)
                    })
                    .sum::<f64>()
            };
            let of = |area: f64| if drawn { area } else { 0.0 };
            assert!(
                (area(StrokeCap::Round) - of(4.0 * std::f64::consts::PI)).abs() < 0.3,
                "{}",
                area(StrokeCap::Round)
            );
            assert!((area(StrokeCap::Square) - of(16.0)).abs() < 1e-3);
            assert_eq!(area(StrokeCap::Butt), 0.0);
        }
    }

    /// The dashes lie where the pattern puts them, in the path's own lengths,
    /// and a pattern that dashes nothing leaves the stroke solid and counted.
    #[test]
    fn a_dashed_stroke_covers_its_dashes() {
        let path = path_through([(4.0, 8.5), (44.0, 8.5)]);
        let butt = |dash| Stroke {
            cap: StrokeCap::Butt,
            dash,
            ..round(1.0)
        };
        let dash = DashPattern::new(vec![6.0, 4.0], 2.0);
        let edges = edges(&path, butt(Some(&dash)), DVec2::ZERO);
        for pixel in 0..48 {
            let at = f64::from(pixel) + 0.5;
            let on = (4.0..44.0).contains(&at) && (at - 4.0 + 2.0).rem_euclid(10.0) < 6.0;
            let drawn = covered(&edges, dvec2(at, 8.5));
            assert!(
                (drawn - f64::from(u8::from(on))).abs() < 1e-3,
                "{at}: {drawn}"
            );
        }

        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        let mut outliner = StrokeOutliner::default();
        let solid = outliner
            .outline(&path, butt(None), scale, DVec2::ZERO)
            .unwrap()
            .to_vec();
        let nothing = DashPattern::new(vec![0.0, 0.0], 0.0);
        let outline = outliner.outline(&path, butt(Some(&nothing)), scale, DVec2::ZERO);
        assert_eq!(outline.unwrap(), solid);
        assert_eq!(outliner.take_dashed_strokes_drawn_solid(), 1);
        assert_eq!(outliner.take_dashed_strokes_drawn_solid(), 0);
    }

    /// A right angle's miter is √2 widths long: that limit keeps it.
    #[test]
    fn a_miter_as_long_as_its_limit_is_kept() {
        let path = path_through([(4.0, 12.0), (12.0, 12.0), (12.0, 4.0)]);
        let corner = |miter_limit| {
            let stroke = Stroke {
                join: StrokeJoin::Miter,
                miter_limit,
                ..round(4.0)
            };
            covered(&edges(&path, stroke, DVec2::ZERO), dvec2(13.5, 13.5))
        };
        assert!(corner(std::f64::consts::SQRT_2) > 0.99);
        assert!(corner(1.41) < 0.01);
        assert!(corner(0.0) < 0.01);
    }

    /// The outline is made from the path's start, dashes too: a stroke far from
    /// the origin, where `f32` steps by eight, is the one beside it.
    #[test]
    fn a_far_stroke_has_the_outline_of_a_near_one() {
        let at = |x: f64| path_through([(x, 4.0), (x + 20.0, 9.0), (x + 3.0, 17.0)]);
        let dash = DashPattern::new(vec![3.0, 2.0], 0.0);
        for dash in [None, Some(&dash)] {
            let stroke = Stroke { dash, ..round(2.0) };
            let far = 100_000_000.0;
            assert_eq!(
                edges(&at(far), stroke, dvec2(far, 4.0)),
                edges(&at(0.0), stroke, dvec2(0.0, 4.0)),
            );
        }
    }

    #[test]
    fn a_stroke_no_outline_can_hold_is_refused() {
        let scale = TileScale::of([1.0, 0.0, 0.0, 1.0]).unwrap();
        let path = path_through([(0.0, 0.0), (10.0, 0.0)]);
        for (width, miter_limit) in [
            (f64::NAN, 4.0),
            (f64::INFINITY, 4.0),
            (0.0, 4.0),
            (2.0, f64::NAN),
        ] {
            let stroke = Stroke {
                miter_limit,
                ..round(width)
            };
            let outlined = StrokeOutliner::default()
                .outline(&path, stroke, scale, DVec2::ZERO)
                .map(<[PathCommand]>::len);
            assert_eq!(
                outlined,
                Err(TileRefusal::OutOfRange),
                "{width}, {miter_limit}"
            );
        }
    }
}
