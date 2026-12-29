//! The motion of a gradient over a grid of points.

use std::array::from_fn;
use std::f64::consts::TAU;
use std::iter::zip;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point};
use flui_painting::styling::{Color, MeshGradient, MeshHandles, MeshPoint, PremultipliedOklab};

use super::{
    CubicBezier, CubicBezierTrack, MotionTrack, RepeatTrack, TrackError, TrackSample, TrackTime,
};

/// A [`MeshGradient`] whose points and colours move (ADR-0439 §2): the mesh it rests at and any
/// number of runs, each of which moves every point its own way, by one weight.
///
/// The runs add up, so two or three slow sways of periods that have no common one
/// ([`Self::try_swaying`]) make a background that never repeats itself. A mesh sent elsewhere midway
/// goes on with the speed each of its points had ([`Self::try_sent`]), whatever curve either run
/// follows, and holds a few runs however often it is sent.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Point;
/// use flui_layer::{MeshTrack, RepeatTrack, TrackTime};
/// use flui_painting::styling::{Color, MeshGradient};
///
/// let colors = [Color::RED, Color::GREEN, Color::BLUE].repeat(3);
/// let even = MeshGradient::try_even(3, colors).expect("three rows of three");
/// let aside = even.clone().with_point_at(1, 1, Point::new(0.7, 0.5));
///
/// let start = TrackTime::from_nanos(0);
/// let period = Duration::from_secs(8);
/// let rounds = RepeatTrack::try_new(start, period, 0.0, 1.0)?;
/// let drifts = MeshTrack::still(even).try_swaying(&aside, rounds)?;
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
            Self::Track(track) => sample(track, at).value,
            Self::Sway(rounds) => {
                let share = rounds.evaluate(at).value.rem_euclid(1.0);
                0.5 - 0.5 * (TAU * share).cos()
            }
        }
    }

    fn settles_at(&self) -> TrackTime {
        match self {
            Self::Track(track) => track.settles_at(),
            Self::Sway(rounds) => rounds.settles_at(),
        }
    }
}

/// `track` at `at`, within what the points of a mesh can be moved by: a curve may have controls so far
/// out that its value is past what a number holds.
fn sample(track: &MotionTrack, at: TrackTime) -> TrackSample {
    let held = |number: f64| {
        if number.is_nan() {
            0.0
        } else {
            number.clamp(-1e9, 1e9)
        }
    };
    let TrackSample { value, velocity } = track.evaluate(at);
    TrackSample {
        value: held(value),
        velocity: held(velocity),
    }
}

/// What a run adds to one point.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Way {
    at: Offset<f64>,
    /// `[l, a, b, alpha]` in premultiplied Oklab.
    color: [f64; 4],
    /// Of a point that has handles of its own at either end of the run.
    bend: Option<Bend>,
}

impl Way {
    const NONE: Self = Self {
        at: Offset::ZERO,
        color: [0.0; 4],
        bend: None,
    };

    /// With `share` of `other` added.
    fn plus(self, other: &Self, share: f64) -> Self {
        Self {
            at: self.at + other.at * share,
            color: from_fn(|n| self.color[n] + other.color[n] * share),
            bend: match (self.bend, other.bend) {
                (bend, None) => bend,
                (bend, Some(other)) => Some(bend.unwrap_or(Bend::NONE).plus(&other, share)),
            },
        }
    }
}

/// The handles of a point as `smooth` parts of those of a smooth curve through the points where they
/// stand, and `own` beside them: a sum of these goes on without a jump where one with handles of its
/// own takes the place of a smooth one.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Bend {
    smooth: f64,
    /// Left, top, right, bottom.
    own: [Offset<f64>; 4],
}

impl Bend {
    const NONE: Self = Self {
        smooth: 0.0,
        own: [Offset::ZERO; 4],
    };

    fn of(point: &MeshPoint) -> Self {
        point.handles.map_or(
            Self {
                smooth: 1.0,
                own: [Offset::ZERO; 4],
            },
            |handles| Self {
                smooth: 0.0,
                own: sides(handles),
            },
        )
    }

    fn plus(self, other: &Self, share: f64) -> Self {
        Self {
            smooth: self.smooth + other.smooth * share,
            own: from_fn(|n| self.own[n] + other.own[n] * share),
        }
    }
}

impl MeshTrack {
    /// The most runs a mesh is sent on at once, sways aside.
    const MOST_SENT: usize = 8;

    /// `mesh`, with no run.
    #[must_use]
    pub fn still(mesh: MeshGradient) -> Self {
        Self(Arc::new(Motion {
            rest: mesh,
            runs: Vec::new(),
        }))
    }

    /// The same motion under way to `mesh`, which it reaches as `fade`, a track from one to zero, ends.
    ///
    /// The runs it was sent on before go on beside this one, so each point keeps its speed, and are
    /// gone when they would have ended or when `fade` ends, whichever comes first. Sways go on beside
    /// it.
    ///
    /// # Errors
    /// [`TrackError::Grid`] where `mesh` has another number of columns or rows, and
    /// [`TrackError::Fade`] for a `fade` that is elsewhere than at one at `at`, rests elsewhere than at
    /// zero, or never rests.
    pub fn try_sent(
        &self,
        mesh: MeshGradient,
        at: TrackTime,
        fade: impl Into<MotionTrack>,
    ) -> Result<Self, TrackError> {
        let ways = ways(&mesh, &self.0.rest)?;
        let fade = fade.into();
        let first = fade.evaluate(at).value;
        if first != 1.0 || fade.rest() != 0.0 || fade.settles_at() == TrackTime::REST {
            return Err(TrackError::Fade);
        }
        let mut runs = self.left_at(at, fade.settles_at());
        if mesh != self.0.rest {
            runs.push(Run {
                ways,
                weight: Weight::Track(fade),
            });
        }
        Ok(Self(Arc::new(Motion { rest: mesh, runs })))
    }

    /// The runs under way at `at` beside one that ends at `by`: each as it is, but those that would
    /// end later, or all it was sent on where they are [`Self::MOST_SENT`], fold into two.
    ///
    /// The two go on from the place and at the speed the folded had, and end by `by`. They take no
    /// longer than keeps the way from swinging far past its end, which a cubic does where it is given
    /// more time than its speed asks for.
    fn left_at(&self, at: TrackTime, by: TrackTime) -> Vec<Run> {
        let (sways, sent): (Vec<_>, Vec<_>) = (self.0.runs.iter())
            .filter(|run| run.weight.settles_at() > at)
            .partition(|run| matches!(run.weight, Weight::Sway(_)));
        let folds_all = sent.len() >= Self::MOST_SENT;
        let (sent, kept): (Vec<_>, Vec<_>) =
            (sent.into_iter()).partition(|run| folds_all || run.weight.settles_at() > by);
        let mut runs: Vec<Run> = sways.into_iter().chain(kept).cloned().collect();
        let samples: Vec<TrackSample> = (sent.iter())
            .map(|run| match &run.weight {
                Weight::Track(track) => sample(track, at),
                Weight::Sway(_) => TrackSample::default(),
            })
            .collect();
        let ends = (sent.iter())
            .map(|run| run.weight.settles_at())
            .fold(TrackTime::ZERO, TrackTime::max)
            .min(by);
        let mut length = ends.saturating_duration_since(at);
        if length.is_zero() {
            return runs;
        }
        for TrackSample { value, velocity } in &samples {
            // A cubic that leaves `value` at `velocity` for zero does not pass it within three times
            // the quotient, and passes it by 4/27 of `velocity` times its length at most.
            let calm = (3.0 * value.abs()).max(0.5) / velocity.abs();
            if calm < length.as_secs_f64() {
                length = Duration::from_secs_f64(calm).max(Duration::from_nanos(1));
            }
        }
        // `slow` leaves at rest and `even` at the speed of its mean, so `slow` of a way less `even` of
        // it leaves at that speed from no place.
        let fade = |y1| {
            let curve = CubicBezier::try_new(1.0 / 3.0, y1, 2.0 / 3.0, 1.0)?;
            CubicBezierTrack::try_new(curve, at, length, 1.0, 0.0)
        };
        let [slow, even] = [0.0, 1.0 / 3.0]
            .map(|y1| fade(y1).expect("BUG: a curve from one to zero in some time"));
        let seconds = length.as_secs_f64();
        let sum = |share: fn(&TrackSample, f64) -> f64| -> Arc<[Way]> {
            let shares: Vec<f64> = samples
                .iter()
                .map(|sample| share(sample, seconds))
                .collect();
            (0..self.0.rest.points().len())
                .map(|index| {
                    zip(&sent, &shares).fold(Way::NONE, |sum, (run, share)| {
                        sum.plus(&run.ways[index], *share)
                    })
                })
                .collect()
        };
        runs.push(Run {
            ways: sum(|sample, seconds| sample.velocity.mul_add(seconds, sample.value)),
            weight: Weight::Track(slow.into()),
        });
        runs.push(Run {
            ways: sum(|sample, seconds| -sample.velocity * seconds),
            weight: Weight::Track(even.into()),
        });
        runs
    }

    /// The same motion with one more: from where the mesh would be towards `mesh` and back, slowest at
    /// both ends, once in each round of `rounds`, whose value is the share of the round that passed.
    ///
    /// # Errors
    /// [`TrackError::Grid`] where `mesh` has another number of columns or rows.
    pub fn try_swaying(
        &self,
        mesh: &MeshGradient,
        rounds: RepeatTrack,
    ) -> Result<Self, TrackError> {
        let mut runs = self.0.runs.clone();
        runs.push(Run {
            ways: ways(&self.0.rest, mesh)?,
            weight: Weight::Sway(rounds),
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
        if at == TrackTime::REST {
            return rest.clone();
        }
        let weights = (self.0.runs.iter())
            .map(|run| (run.weight.at(at), &run.ways))
            .filter(|(weight, _)| *weight != 0.0)
            .collect::<Vec<_>>();
        if weights.is_empty() {
            return rest.clone();
        }
        let moved: Vec<Way> = (0..rest.points().len())
            .map(|index| {
                (weights.iter()).fold(Way::NONE, |sum, (weight, ways)| {
                    sum.plus(&ways[index], *weight)
                })
            })
            .collect();
        let build = |handles: &dyn Fn(usize) -> Option<MeshHandles>| {
            let points = zip(rest.points(), &moved).enumerate();
            let points = points.map(|(index, (point, way))| {
                let place = held(Offset::new(point.at.x, point.at.y) + way.at);
                let own = components(point.color);
                MeshPoint {
                    at: Point::new(place.dx, place.dy),
                    color: color_of(from_fn(|n| own[n] + way.color[n])),
                    handles: handles(index),
                }
            });
            MeshGradient::try_new(rest.columns(), points)
                .expect("BUG: a mesh moved within its bounds has the grid of the one at rest")
                .in_color_space(rest.color_space())
        };
        let smooth = build(&|_| None);
        let is_bent =
            |index: usize| rest.points()[index].handles.is_some() || moved[index].bend.is_some();
        if !(0..moved.len()).any(is_bent) {
            return smooth;
        }
        build(&|index| {
            let bend = Bend::of(&rest.points()[index]);
            let bend = match &moved[index].bend {
                None => bend,
                Some(way) => bend.plus(way, 1.0),
            };
            let (column, row) = (index % rest.columns(), index / rest.columns());
            let curve = sides(smooth.handles(column, row));
            let [left, top, right, bottom] =
                from_fn(|n| held(curve[n] * bend.smooth + bend.own[n]));
            is_bent(index).then_some(MeshHandles {
                left,
                top,
                right,
                bottom,
            })
        })
    }
}

/// What a weight of one adds to each point of `from` to make it that of `to`.
fn ways(from: &MeshGradient, to: &MeshGradient) -> Result<Arc<[Way]>, TrackError> {
    if (from.columns(), from.rows()) != (to.columns(), to.rows()) {
        return Err(TrackError::Grid);
    }
    let points = zip(from.points(), to.points());
    Ok(points
        .map(|(a, b)| {
            let (own, target) = (components(a.color), components(b.color));
            Way {
                at: Offset::new(b.at.x - a.at.x, b.at.y - a.at.y),
                color: from_fn(|n| target[n] - own[n]),
                bend: (a.handles.is_some() || b.handles.is_some())
                    .then(|| Bend::of(b).plus(&Bend::of(a), -1.0)),
            }
        })
        .collect())
}

fn sides(handles: MeshHandles) -> [Offset<f64>; 4] {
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
