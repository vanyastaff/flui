//! The motion of a transform layer: which part of its matrix its tracks drive.

use std::f64::consts::TAU;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};

use super::{MotionTrack, ScrollTrack, StaysWithin, TrackTime};

/// The motion of a transform layer, in its parent's space: a translation, or a scale or a turn
/// about a point that stands still (ADR-0439 §2), or a scroll along the path of a run (ADR-0639).
///
/// ```rust
/// use flui_foundation::geometry::Point;
/// use flui_layer::{CubicBezier, CubicBezierTrack, TrackTime, TransformTrack};
/// use std::time::Duration;
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let grow = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, 0.0, 1.0)?;
/// let track = TransformTrack::scale(grow.into(), Point::new(20.0, 20.0));
///
/// let half = track.matrix_at(start.saturating_add(length / 2));
/// assert_eq!(half.transform_point(20.0, 20.0), (20.0, 20.0));
/// assert_eq!(half.transform_point(40.0, 20.0), (30.0, 20.0));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TransformTrack(Moves);

/// What the tracks of a [`TransformTrack`] drive.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Moves {
    /// The offset along each axis.
    Offset { x: MotionTrack, y: MotionTrack },
    /// The factor of both axes about a point.
    Scale { factor: MotionTrack, about: Point },
    /// The angle about a point, in turns.
    Turn { turns: MotionTrack, about: Point },
    /// What scrolls in a viewport, or stands in what does.
    Scroll(Scrolls),
}

/// A part of a window that the scroll of a viewport moves.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Scrolls {
    track: Arc<ScrollTrack>,
    /// Where a scroll by one logical pixel moves it.
    along: Offset,
    part: Part,
}

/// Which part a scroll moves.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    /// The content: as far as the scroll goes.
    Content,
    /// What keeps its place in the window: as far back in the content.
    Stays(StaysWithin),
    /// What moves by a share of the scroll, to whole device pixels.
    Share,
}

impl Scrolls {
    fn moved(&self, scrolled: f64) -> Offset {
        match self.part {
            Part::Content => self.along * scrolled,
            Part::Stays(within) => self.along * within.kept_back(scrolled),
            Part::Share => {
                let by = self.along * scrolled;
                Offset::new(self.track.snapped(by.dx), self.track.snapped(by.dy))
            }
        }
    }

    fn moved_at(&self, at: TrackTime) -> Offset {
        self.moved(self.track.moved_at(at))
    }

    /// Every offset it is moved by, and no offset too.
    pub(crate) fn extent(&self) -> Rect {
        let (least, most) = self.track.extent();
        let [a, b] = [least, most].map(|scrolled| self.moved(scrolled));
        Rect::from_ltrb(
            a.dx.min(b.dx).min(0.0),
            a.dy.min(b.dy).min(0.0),
            a.dx.max(b.dx).max(0.0),
            a.dy.max(b.dy).max(0.0),
        )
    }
}

impl TransformTrack {
    /// A translation by `x` and `y`.
    #[must_use]
    pub const fn translation(x: MotionTrack, y: MotionTrack) -> Self {
        Self(Moves::Offset { x, y })
    }

    /// A scale of both axes by `factor`, about a finite point that stands still.
    #[must_use]
    pub const fn scale(factor: MotionTrack, about: Point) -> Self {
        Self(Moves::Scale { factor, about })
    }

    /// A rotation by `turns`, about a finite point that stands still: `1.0` is one revolution,
    /// clockwise in the y-down plane.
    #[must_use]
    pub const fn rotation(turns: MotionTrack, about: Point) -> Self {
        Self(Moves::Turn { turns, about })
    }

    /// The content of a viewport that scrolls by `track`; `along` is where a scroll by one logical
    /// pixel moves it.
    #[must_use]
    pub const fn scrolled(track: Arc<ScrollTrack>, along: Offset) -> Self {
        Self(Moves::Scroll(Scrolls {
            track,
            along,
            part: Part::Content,
        }))
    }

    /// What moves by a share of the scroll `track` states, to whole device pixels, as the thumb of a
    /// scrollbar does; `along` is where a scroll by one logical pixel moves it.
    #[must_use]
    pub const fn shared(track: Arc<ScrollTrack>, along: Offset) -> Self {
        Self(Moves::Scroll(Scrolls {
            track,
            along,
            part: Part::Share,
        }))
    }

    /// What keeps its place in the window while the content this track moves scrolls `within` a
    /// stretch, for a layer inside that content; `None` for a track that is no scroll of one.
    #[must_use]
    pub fn staying(&self, within: StaysWithin) -> Option<Self> {
        match &self.0 {
            Moves::Scroll(Scrolls {
                track,
                along,
                part: Part::Content,
            }) => Some(Self(Moves::Scroll(Scrolls {
                track: Arc::clone(track),
                along: *along * -1.0,
                part: Part::Stays(within),
            }))),
            _ => None,
        }
    }

    /// Whether each place it takes is a whole device pixel from the others, so that what it moves is
    /// drawn as what stands still (ADR-0425 §2, §3).
    pub(crate) const fn is_on_grid(&self) -> bool {
        matches!(self.0, Moves::Scroll(_))
    }

    /// Whether the matrix at `at` is the one at [`TrackTime::REST`]. A track that came to rest stands
    /// there; a scroll stays where its path led, and stands there at no other time.
    pub(crate) fn is_at_rest(&self, at: TrackTime) -> bool {
        match self.0 {
            Moves::Scroll(_) => at == TrackTime::REST,
            _ => self.is_settled(at),
        }
    }

    /// Every offset a scroll moves its content by, and no offset too; `None` for a track that is no
    /// scroll of a viewport's content.
    #[must_use]
    pub fn scrolls_over(&self) -> Option<Rect> {
        match &self.0 {
            Moves::Scroll(scrolls) if scrolls.part == Part::Content => Some(scrolls.extent()),
            _ => None,
        }
    }

    /// The matrix at `at`.
    #[must_use]
    pub fn matrix_at(&self, at: TrackTime) -> Matrix4 {
        match &self.0 {
            Moves::Offset { x, y } => {
                Matrix4::translation(x.evaluate(at).value, y.evaluate(at).value, 0.0)
            }
            Moves::Scale { factor, about } => scaled_about(factor.evaluate(at).value, *about),
            // One turn at most: a large count would lose the angle in the multiplication.
            Moves::Turn { turns, about } => conjugated(
                Matrix4::rotation_z(turns.evaluate(at).value.rem_euclid(1.0) * TAU),
                *about,
            ),
            Moves::Scroll(scrolls) => {
                let by = scrolls.moved_at(at);
                Matrix4::translation(by.dx, by.dy, 0.0)
            }
        }
    }

    /// The matrix at `at` of a layer whose own is `base`. A scroll moves several layers of a frame, so
    /// its place is added and not multiplied in.
    pub(crate) fn over(&self, base: Matrix4, at: TrackTime) -> Matrix4 {
        match &self.0 {
            Moves::Scroll(_) if at == TrackTime::REST => base,
            Moves::Scroll(scrolls) => {
                let by = scrolls.moved_at(at);
                let mut there = base;
                for [x, y, _, w] in there.m.as_chunks_mut::<4>().0 {
                    *x += by.dx * *w;
                    *y += by.dy * *w;
                }
                there
            }
            _ => self.matrix_at(at) * base,
        }
    }

    /// The first time from which its matrix stays as it is: the resting one, or where a scroll leads.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        match &self.0 {
            Moves::Offset { x, y } => x.settles_at().max(y.settles_at()),
            Moves::Scale { factor: track, .. } | Moves::Turn { turns: track, .. } => {
                track.settles_at()
            }
            Moves::Scroll(scrolls) => scrolls.track.path().settles_at(),
        }
    }

    /// Whether its matrix stays as it is from `at` on.
    #[must_use]
    pub fn is_settled(&self, at: TrackTime) -> bool {
        at >= self.settles_at()
    }

    /// The same motion in the space where its own space's origin stands at `origin`. A
    /// translation is the same in both, and stays shared.
    #[must_use]
    pub fn placed_at(self: Arc<Self>, origin: Offset) -> Arc<Self> {
        if origin == Offset::ZERO {
            return self;
        }
        let moved = |about: Point| Point::new(about.x + origin.dx, about.y + origin.dy);
        match self.0 {
            Moves::Offset { .. } | Moves::Scroll(_) => self,
            Moves::Scale { factor, about } => Arc::new(Self::scale(factor, moved(about))),
            Moves::Turn { turns, about } => Arc::new(Self::rotation(turns, moved(about))),
        }
    }

    /// What the tracks drive.
    pub(crate) const fn moves(&self) -> &Moves {
        &self.0
    }
}

/// A scale of both axes by `factor` about `about`.
pub(crate) fn scaled_about(factor: f64, about: Point) -> Matrix4 {
    conjugated(Matrix4::scaling(factor, factor, 1.0), about)
}

/// `linear` about `about` in place of the origin.
fn conjugated(linear: Matrix4, about: Point) -> Matrix4 {
    Matrix4::translation(about.x, about.y, 0.0)
        * linear
        * Matrix4::translation(-about.x, -about.y, 0.0)
}
