//! The motion of a gradient over a grid of points.

use std::array::from_fn;
use std::iter::zip;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point};
use flui_painting::styling::{Color, MeshGradient, MeshHandles, MeshPoint, PremultipliedOklab};

use super::runs::{RunWay, Runs};
use super::{MotionTrack, RepeatTrack, TrackError, TrackTime};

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
    runs: Runs<Way>,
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

impl RunWay for Way {
    const NONE: Self = Self {
        at: Offset::ZERO,
        color: [0.0; 4],
        bend: None,
    };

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
    /// `mesh`, with no run.
    #[must_use]
    pub fn still(mesh: MeshGradient) -> Self {
        Self(Arc::new(Motion {
            rest: mesh,
            runs: Runs::NONE,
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
        let ways = (mesh != self.0.rest).then_some(ways);
        let runs = self.0.runs.sent(ways, at, fade.into())?;
        Ok(Self(Arc::new(Motion { rest: mesh, runs })))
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
        let runs = (self.0.runs).swaying(ways(&self.0.rest, mesh)?, rounds);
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
        self.0.runs.settles_at()
    }

    /// Whether it has no run: it shows [`Self::rest`] at any time.
    #[must_use]
    pub fn is_still(&self) -> bool {
        self.0.runs.is_still()
    }

    /// Whether it shows otherwise at `to` than at `from`: a comparison of the weights alone.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        self.0.runs.moves_between(from, to)
    }

    /// The mesh at `at`.
    #[must_use]
    pub fn mesh_at(&self, at: TrackTime) -> MeshGradient {
        let rest = &self.0.rest;
        let Some(moved) = self.0.runs.sum_at(at) else {
            return rest.clone();
        };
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
