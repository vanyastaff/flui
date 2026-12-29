//! The motion of a gradient over a grid of points.

use std::array::from_fn;
use std::f64::consts::TAU;
use std::iter::zip;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::styling::{Color, MeshGradient, MeshHandles, MeshPoint, PremultipliedOklab};

use super::{MotionTrack, RepeatTrack, TrackError, TrackTime};

/// A [`MeshGradient`] whose points and colours move (ADR-0439 §2): the mesh it rests at and any
/// number of runs, each of which moves every point its own way, by one weight.
///
/// The runs add up. So a mesh sent elsewhere midway goes on with the speed each of its points had
/// ([`Self::try_sent`]), whatever curve either run follows, and two or three slow sways of periods
/// that have no common one ([`Self::try_swaying`]) make a background that never repeats itself.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Point;
/// use flui_layer::{MeshTrack, TrackTime};
/// use flui_painting::styling::{Color, MeshGradient};
///
/// let colors = [Color::RED, Color::GREEN, Color::BLUE].repeat(3);
/// let even = MeshGradient::try_even(3, colors).expect("three rows of three");
/// let aside = even.clone().with_point_at(1, 1, Point::new(0.7, 0.5));
///
/// let start = TrackTime::from_nanos(0);
/// let period = Duration::from_secs(8);
/// let drifts = MeshTrack::still(even).try_swaying(&aside, start, period)?;
///
/// let half = drifts.mesh_at(start.saturating_add(period / 2));
/// assert!((half.points()[4].at.x - 0.7).abs() < 1e-9);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct MeshTrack(Arc<Motion>);

/// Shared, so a paint and the layers built from it copy a pointer.
#[derive(Debug, PartialEq)]
struct Motion {
    rest: MeshGradient,
    runs: Vec<Run>,
}

/// How far from the resting mesh a weight of one moves each point.
#[derive(Debug, Clone, PartialEq)]
struct Run {
    ways: Arc<[Way]>,
    weight: Weight,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Weight {
    Track(MotionTrack),
    /// There and back once a round, slowest at both ends.
    Sway(RepeatTrack),
}

impl Weight {
    fn at(&self, at: TrackTime) -> f64 {
        match self {
            Self::Track(track) => track.evaluate(at).value,
            Self::Sway(rounds) => 0.5 - 0.5 * (TAU * rounds.evaluate(at).value).cos(),
        }
    }

    fn settles_at(&self) -> TrackTime {
        match self {
            Self::Track(track) => track.settles_at(),
            Self::Sway(rounds) => rounds.settles_at(),
        }
    }

    fn extent(&self) -> (f64, f64) {
        match self {
            Self::Track(track) => track.extent(),
            Self::Sway(_) => (0.0, 1.0),
        }
    }
}

/// What a run adds to one point.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Way {
    at: Offset<f64>,
    /// `[l, a, b, alpha]` in premultiplied Oklab.
    color: [f64; 4],
    /// Of a point that has handles of its own at either end of the run.
    handles: Option<[Offset<f64>; 4]>,
}

impl MeshTrack {
    /// `mesh`, with no run.
    #[must_use]
    pub fn still(mesh: MeshGradient) -> Self {
        Self(Arc::new(Motion {
            rest: mesh,
            runs: Vec::new(),
        }))
    }

    /// The same motion under way to `mesh`: what it rests at now becomes a run that fades out by
    /// `fade`, a track from one to zero, beside the runs that have not settled at `at`.
    ///
    /// # Errors
    /// [`TrackError::Grid`] where `mesh` has another number of columns or rows, and
    /// [`TrackError::Fade`] for a `fade` that begins elsewhere than at one, rests elsewhere than at
    /// zero, or never rests.
    pub fn try_sent(
        &self,
        mesh: MeshGradient,
        at: TrackTime,
        fade: impl Into<MotionTrack>,
    ) -> Result<Self, TrackError> {
        let ways = ways(&mesh, &self.0.rest)?;
        let fade = fade.into();
        let first = fade.evaluate(TrackTime::ZERO).value;
        if first != 1.0 || fade.rest() != 0.0 || fade.settles_at() == TrackTime::REST {
            return Err(TrackError::Fade);
        }
        let mut runs: Vec<Run> = (self.0.runs.iter())
            .filter(|run| run.weight.settles_at() > at)
            .cloned()
            .collect();
        if mesh != self.0.rest {
            runs.push(Run {
                ways,
                weight: Weight::Track(fade),
            });
        }
        Ok(Self(Arc::new(Motion { rest: mesh, runs })))
    }

    /// The same motion with one more: from where the mesh would be towards `mesh` and back, once in
    /// each `period` from `start` on, without end.
    ///
    /// # Errors
    /// [`TrackError::Grid`] where `mesh` has another number of columns or rows, and
    /// [`TrackError::Duration`] for no period, or one longer than the timeline.
    pub fn try_swaying(
        &self,
        mesh: &MeshGradient,
        start: TrackTime,
        period: Duration,
    ) -> Result<Self, TrackError> {
        let mut runs = self.0.runs.clone();
        runs.push(Run {
            ways: ways(&self.0.rest, mesh)?,
            weight: Weight::Sway(RepeatTrack::try_new(start, period, 0.0, 1.0)?),
        });
        Ok(Self(Arc::new(Motion {
            rest: self.0.rest.clone(),
            runs,
        })))
    }

    /// The mesh it rests at once every run has settled, and the one all sways start from.
    #[must_use]
    pub fn rest(&self) -> &MeshGradient {
        &self.0.rest
    }

    /// The first time from which it holds [`Self::rest`].
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        (self.0.runs.iter())
            .map(|run| run.weight.settles_at())
            .fold(TrackTime::ZERO, TrackTime::max)
    }

    /// Whether it has no run: it shows [`Self::rest`] at any time.
    #[must_use]
    pub fn is_still(&self) -> bool {
        self.0.runs.is_empty()
    }

    /// Whether it shows otherwise at `to` than at `from`: a comparison of the weights alone.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        let shown = |run: &Run, at| {
            if at == TrackTime::REST {
                0.0
            } else {
                run.weight.at(at)
            }
        };
        (self.0.runs.iter()).any(|run| shown(run, from) != shown(run, to))
    }

    /// The mesh at `at`.
    #[must_use]
    pub fn mesh_at(&self, at: TrackTime) -> MeshGradient {
        let rest = &self.0.rest;
        let weights = (self.0.runs.iter())
            .map(|run| (run.weight.at(at), &run.ways))
            .filter(|(weight, _)| *weight != 0.0)
            .collect::<Vec<_>>();
        if at == TrackTime::REST || weights.is_empty() {
            return rest.clone();
        }
        let points = rest.points().iter().enumerate().map(|(index, point)| {
            let ways = || (weights.iter()).map(|(weight, ways)| (*weight, &ways[index]));
            let mut place = Offset::new(point.at.x, point.at.y);
            let mut color = components(point.color);
            for (weight, way) in ways() {
                place += way.at * weight;
                for (component, way) in zip(&mut color, way.color) {
                    *component += way * weight;
                }
            }
            let has_handles =
                point.handles.is_some() || ways().any(|(_, way)| way.handles.is_some());
            let handles = has_handles.then(|| {
                let mut handles = handles_of(rest, index);
                for (weight, way) in ways() {
                    for (handle, way) in zip(&mut handles, way.handles.unwrap_or_default()) {
                        *handle = held(*handle + way * weight);
                    }
                }
                let [left, top, right, bottom] = handles;
                MeshHandles {
                    left,
                    top,
                    right,
                    bottom,
                }
            });
            let place = held(place);
            MeshPoint {
                at: Point::new(place.dx, place.dy),
                color: color_of(color),
                handles,
            }
        });
        MeshGradient::try_new(rest.columns(), points)
            .expect("BUG: a mesh moved within its bounds has the grid of the one at rest")
            .in_color_space(rest.color_space())
    }

    /// A box that holds the mesh at any time, in the units of its points.
    #[must_use]
    pub fn reach(&self) -> Rect<f64> {
        let rest = &self.0.rest;
        if self.0.runs.is_empty() {
            return rest.bounds();
        }
        let mut hull: Option<[f64; 4]> = None;
        for (index, point) in rest.points().iter().enumerate() {
            let mut held = [point.at.x, point.at.y, point.at.x, point.at.y];
            let moved = self
                .0
                .runs
                .iter()
                .any(|run| run.ways[index].handles.is_some());
            // Those of a smooth point are held by the margin below.
            let own = if point.handles.is_some() || moved {
                handles_of(rest, index)
            } else {
                Default::default()
            };
            let mut handles = own.map(|handle| [handle.dx, handle.dy, handle.dx, handle.dy]);
            for run in &self.0.runs {
                let (least, most) = run.weight.extent();
                let way = &run.ways[index];
                widen(&mut held, way.at, least, most);
                for (handle, way) in zip(&mut handles, way.handles.unwrap_or_default()) {
                    widen(handle, way, least, most);
                }
            }
            // A patch lies in the hull of a corner, its handles, and the sum of two of them.
            let [left, top, right, bottom] = handles;
            let grown = |low: usize| {
                let across = (
                    left[low].min(right[low]).min(0.0),
                    left[low + 2].max(right[low + 2]).max(0.0),
                );
                let down = (
                    top[low].min(bottom[low]).min(0.0),
                    top[low + 2].max(bottom[low + 2]).max(0.0),
                );
                (across.0 + down.0, across.1 + down.1)
            };
            let (x, y) = (grown(0), grown(1));
            let held = [held[0] + x.0, held[1] + y.0, held[2] + x.1, held[3] + y.1];
            hull = Some(hull.map_or(held, |hull| {
                [
                    hull[0].min(held[0]),
                    hull[1].min(held[1]),
                    hull[2].max(held[2]),
                    hull[3].max(held[3]),
                ]
            }));
        }
        let [left, top, right, bottom] = hull.unwrap_or_default();
        // The handles of a smooth point follow its neighbours, each at most a third of the way
        // between them.
        let (across, down) = ((right - left) * 2.0 / 3.0, (bottom - top) * 2.0 / 3.0);
        Rect::from_ltrb(left - across, top - down, right + across, bottom + down)
    }
}

/// What a weight of one adds to each point of `from` to make it that of `to`.
fn ways(from: &MeshGradient, to: &MeshGradient) -> Result<Arc<[Way]>, TrackError> {
    if (from.columns(), from.rows()) != (to.columns(), to.rows()) {
        return Err(TrackError::Grid);
    }
    let points = zip(from.points(), to.points()).enumerate();
    Ok(points
        .map(|(index, (a, b))| {
            let (own, target) = (components(a.color), components(b.color));
            Way {
                at: Offset::new(b.at.x - a.at.x, b.at.y - a.at.y),
                color: from_fn(|n| target[n] - own[n]),
                handles: (a.handles.is_some() || b.handles.is_some()).then(|| {
                    let (own, target) = (handles_of(from, index), handles_of(to, index));
                    from_fn(|n| target[n] - own[n])
                }),
            }
        })
        .collect())
}

/// The handles of the point at `index`, its own or those of a smooth curve: left, top, right, bottom.
fn handles_of(mesh: &MeshGradient, index: usize) -> [Offset<f64>; 4] {
    let handles = mesh.handles(index % mesh.columns(), index / mesh.columns());
    [handles.left, handles.top, handles.right, handles.bottom]
}

fn components(color: Color) -> [f64; 4] {
    let PremultipliedOklab { l, a, b, alpha } = color.to_premultiplied_oklab();
    [l, a, b, alpha].map(f64::from)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "f32 is the precision of colour math (ADR-0098 §2)"
)]
fn color_of(components: [f64; 4]) -> Color {
    let [l, a, b, alpha] = components.map(|component| component as f32);
    Color::from_premultiplied_oklab(PremultipliedOklab { l, a, b, alpha })
}

/// `offset` within what a mesh may hold: an overshoot of a point far away stops there.
fn held(offset: Offset<f64>) -> Offset<f64> {
    let within = |along: f64| along.clamp(-MeshGradient::FARTHEST, MeshGradient::FARTHEST);
    Offset::new(within(offset.dx), within(offset.dy))
}

/// Grows `held` (least x and y, greatest x and y) by a move along `way` of any weight from `least` to
/// `most`.
fn widen(held: &mut [f64; 4], way: Offset<f64>, least: f64, most: f64) {
    for (axis, along) in [way.dx, way.dy].into_iter().enumerate() {
        held[axis] += (along * least).min(along * most);
        held[axis + 2] += (along * least).max(along * most);
    }
}
