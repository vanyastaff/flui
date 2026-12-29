//! The motion of the numbers of a pane of glass.

use std::array::from_fn;
use std::f64::consts::TAU;
use std::sync::Arc;

use flui_foundation::geometry::Lerp;
use flui_foundation::geometry::{Corners, Radius, Rect};
use flui_painting::paint::{CornerCurve, FilterLength, GlassLens, RimLight, UnitAmount};

use super::runs::{RunWay, Runs};
use super::{MotionTrack, RepeatTrack, TrackError, TrackTime};

/// The numbers of a [`GlassLens`], or of a mix of some: where a lens leaves a number to its pane, the
/// mix holds a share of what the pane gives, so a stated bevel and one that is not blend without a
/// jump on a pane of any size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LensMix {
    numbers: Numbers,
    curve: CornerCurve,
}

/// The longest a length of a mix is: longer than any pane, and finite times any share a run has.
const LONGEST: f64 = 1e18;

/// The numbers a run moves.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Numbers {
    /// From the top left clockwise, along x and y: a share is of half of the shorter side.
    radii: [[Length; 2]; 4],
    /// A share is of the bevel a pane has where none is stated.
    bevel: Length,
    /// A share is of the depth a lens of this bevel has where none is stated.
    depth: Length,
    dispersion: f64,
    angle: f64,
    strength: f64,
    width: f64,
}

/// `share` of the length the pane gives, and `own` beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Length {
    share: f64,
    own: f64,
}

impl Length {
    const NONE: Self = Self {
        share: 0.0,
        own: 0.0,
    };

    const PANE: Self = Self {
        share: 1.0,
        own: 0.0,
    };

    const fn own(own: f64) -> Self {
        Self { share: 0.0, own }
    }

    fn plus(self, other: &Self, share: f64) -> Self {
        Self {
            share: self.share + other.share * share,
            own: self.own + other.own * share,
        }
    }

    fn of(self, pane: f64) -> f64 {
        self.share.mul_add(pane, self.own)
    }
}

impl RunWay for Numbers {
    const NONE: Self = Self {
        radii: [[Length::NONE; 2]; 4],
        bevel: Length::NONE,
        depth: Length::NONE,
        dispersion: 0.0,
        angle: 0.0,
        strength: 0.0,
        width: 0.0,
    };

    fn plus(self, other: &Self, share: f64) -> Self {
        Self {
            radii: from_fn(|corner| {
                from_fn(|axis| self.radii[corner][axis].plus(&other.radii[corner][axis], share))
            }),
            bevel: self.bevel.plus(&other.bevel, share),
            depth: self.depth.plus(&other.depth, share),
            dispersion: self.dispersion + other.dispersion * share,
            angle: self.angle + other.angle * share,
            strength: self.strength + other.strength * share,
            width: self.width + other.width * share,
        }
    }
}

impl Numbers {
    /// What makes `to` of these: the light turns the short way.
    fn way_to(&self, to: &Self) -> Self {
        let way = to.plus(self, -1.0);
        Self {
            angle: way.angle - TAU * (way.angle / TAU).round(),
            ..way
        }
    }
}

impl From<GlassLens> for LensMix {
    fn from(lens: GlassLens) -> Self {
        /// Longer than any side: a corner of such radii is a half circle at any size of the pane.
        const WHOLE: f64 = 1e9;
        let parts = lens.parts();
        let Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        } = parts.corners;
        let radii = |corner: Radius<f64>| {
            if corner.x >= WHOLE && corner.y >= WHOLE {
                [Length::PANE; 2]
            } else {
                [corner.x, corner.y].map(Length::own)
            }
        };
        let stated = |length: Option<FilterLength>| {
            length.map_or(Length::PANE, |own| Length::own(own.get().min(LONGEST)))
        };
        let (angle, strength, width) = parts.light.parts();
        Self {
            numbers: Numbers {
                radii: [top_left, top_right, bottom_right, bottom_left].map(radii),
                bevel: stated(parts.bevel),
                depth: stated(parts.depth),
                dispersion: f64::from(parts.dispersion.get()),
                angle: angle % TAU,
                strength: f64::from(strength.get()),
                width: width.get().min(LONGEST),
            },
            curve: parts.curve,
        }
    }
}

/// Each number goes its own way, the light the short way round, and the curve of the corners is
/// that of the end.
impl Lerp for LensMix {
    fn lerp_to(&self, end: &Self, t: f64) -> Self {
        Self {
            numbers: self.numbers.plus(&self.numbers.way_to(&end.numbers), t),
            curve: end.curve,
        }
    }
}

impl LensMix {
    /// The lens on a pane that fills `bounds`, with every number stated.
    #[must_use]
    pub fn over(&self, bounds: Rect<f64>) -> GlassLens {
        // A motion may swing past what a length can be.
        let length =
            |own: f64| FilterLength::try_new(own.min(LONGEST)).unwrap_or(FilterLength::ZERO);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "f32 is the precision of an amount"
        )]
        let amount = |own: f64| UnitAmount::try_new(own as f32).unwrap_or(UnitAmount::ZERO);
        let numbers = &self.numbers;
        let side = bounds.width().min(bounds.height());
        let [top_left, top_right, bottom_right, bottom_left] =
            (numbers.radii).map(|[x, y]| Radius::elliptical(x.of(side * 0.5), y.of(side * 0.5)));
        let lens = GlassLens::with_corners(Corners {
            top_left,
            top_right,
            bottom_right,
            bottom_left,
        });
        let lens = lens.bevel(length(numbers.bevel.of(lens.parts().rim_over(side).0)));
        let lens = lens.depth(length(numbers.depth.of(lens.parts().rim_over(side).1)));
        let light = RimLight::DEFAULT
            .from_angle(numbers.angle)
            .strength(amount(numbers.strength))
            .width(length(numbers.width));
        lens.curve(self.curve)
            .dispersion(amount(numbers.dispersion))
            .light(light)
    }
}

/// A [`GlassLens`] whose corners, bevel, depth, colours and light move (ADR-0439 §2): the lens it
/// rests at and runs that add up, as those of a [`MeshTrack`](super::MeshTrack) do.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Rect;
/// use flui_layer::{CubicBezier, CubicBezierTrack, LensTrack, TrackTime};
/// use flui_painting::paint::{FilterLength, GlassLens};
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(300);
/// let fade = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, 1.0, 0.0)?;
/// let pressed = LensTrack::still(GlassLens::new(24.0).bevel(FilterLength::new(8.0)))
///     .try_sent(GlassLens::new(12.0).bevel(FilterLength::new(16.0)), start, fade)?;
///
/// let pane = Rect::from_xywh(0.0, 0.0, 200.0, 80.0);
/// let half = pressed.mix_at(start.saturating_add(length / 2)).over(pane).parts();
/// assert_eq!(half.bevel, Some(FilterLength::new(12.0)));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct LensTrack(Arc<Motion>);

/// Shared, so a paint and the layers built from it copy a pointer.
#[derive(Debug, PartialEq)]
struct Motion {
    rest: LensMix,
    runs: Runs<Numbers>,
}

impl LensTrack {
    /// `lens`, with no run.
    #[must_use]
    pub fn still(lens: impl Into<LensMix>) -> Self {
        Self(Arc::new(Motion {
            rest: lens.into(),
            runs: Runs::NONE,
        }))
    }

    /// The same motion under way to `lens`, which it reaches as `fade`, a track from one to zero, ends:
    /// what [`MeshTrack::try_sent`](super::MeshTrack::try_sent) says of the runs before holds here. The
    /// corners follow the curve of `lens` at once.
    ///
    /// # Errors
    /// [`TrackError::Fade`] for a `fade` that is elsewhere than at one at `at`, rests elsewhere than at
    /// zero, or never rests.
    pub fn try_sent(
        &self,
        lens: impl Into<LensMix>,
        at: TrackTime,
        fade: impl Into<MotionTrack>,
    ) -> Result<Self, TrackError> {
        let rest = lens.into();
        let way = rest.numbers.way_to(&self.0.rest.numbers);
        let ways = (way != Numbers::NONE).then(|| Arc::from([way]));
        let runs = self.0.runs.sent(ways, at, fade.into())?;
        Ok(Self(Arc::new(Motion { rest, runs })))
    }

    /// The same motion with one more: from where the lens would be towards `lens` and back, slowest at
    /// both ends, once in each round of `rounds`, whose value is the share of the round that passed.
    #[must_use]
    pub fn swaying(&self, lens: impl Into<LensMix>, rounds: RepeatTrack) -> Self {
        let rest = self.0.rest;
        let way = rest.numbers.way_to(&lens.into().numbers);
        let runs = self.0.runs.swaying(Arc::from([way]), rounds);
        Self(Arc::new(Motion { rest, runs }))
    }

    /// The lens it rests at once every run has settled, and the one all sways start from.
    #[must_use]
    pub fn rest(&self) -> &LensMix {
        &self.0.rest
    }

    /// The first time from which it holds [`Self::rest`].
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.0.runs.settles_at()
    }

    /// Whether it has no run: it is [`Self::rest`] at any time.
    #[must_use]
    pub fn is_still(&self) -> bool {
        self.0.runs.is_still()
    }

    /// Whether it is otherwise at `to` than at `from`: a comparison of the weights alone.
    #[must_use]
    pub fn moves_between(&self, from: TrackTime, to: TrackTime) -> bool {
        self.0.runs.moves_between(from, to)
    }

    /// The lens at `at`.
    #[must_use]
    pub fn mix_at(&self, at: TrackTime) -> LensMix {
        let rest = self.0.rest;
        let numbers = match self.0.runs.sum_at(at).as_deref() {
            Some([moved]) => rest.numbers.plus(moved, 1.0),
            _ => rest.numbers,
        };
        LensMix { numbers, ..rest }
    }
}

impl From<GlassLens> for LensTrack {
    fn from(lens: GlassLens) -> Self {
        Self::still(lens)
    }
}

impl From<LensMix> for LensTrack {
    fn from(lens: LensMix) -> Self {
        Self::still(lens)
    }
}
