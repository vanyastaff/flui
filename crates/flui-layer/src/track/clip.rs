//! The motion of the box and the corners a clip cuts to.

use std::sync::Arc;

use flui_foundation::geometry::{Corners, EdgeInsets, Edges, Offset, RRect, Radius, Rect};
use smallvec::SmallVec;

use super::{MotionTrack, TrackTime};

/// How far each side of a clip stands inside a box, and the radius of each of its corners, every one
/// on a motion track of its own (ADR-0439 §2).
///
/// Tracks of one run, stated with one start and one spring or curve, move as one shape does: a new
/// target taken midway keeps the speed of every side and corner, which one progress between two
/// shapes could not.
#[derive(Debug, Clone, PartialEq)]
pub struct ClipMotion(Arc<Tracks>);

#[derive(Debug, PartialEq)]
struct Tracks {
    insets: Edges<MotionTrack>,
    radii: Corners<MotionTrack>,
}

impl ClipMotion {
    /// Sides that stand `insets` inside the box and corners of `radii`.
    #[must_use]
    pub fn new(insets: Edges<MotionTrack>, radii: Corners<MotionTrack>) -> Self {
        Self(Arc::new(Tracks { insets, radii }))
    }

    /// The insets and the radii stated for `at`.
    #[must_use]
    pub fn at(&self, at: TrackTime) -> (EdgeInsets, Corners) {
        let value = |track: &MotionTrack| track.evaluate(at).value;
        let Edges {
            top,
            right,
            bottom,
            left,
        } = &self.0.insets;
        let insets = EdgeInsets::new(value(top), value(right), value(bottom), value(left));
        (insets, self.0.radii.map(value))
    }

    /// The first time from which every side and corner holds its resting value.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        (self.tracks())
            .map(MotionTrack::settles_at)
            .fold(TrackTime::ZERO, TrackTime::max)
    }

    /// The least inset of each side over the whole motion.
    fn least_insets(&self) -> EdgeInsets {
        let least = |track: &MotionTrack| track.extent().0;
        let insets = &self.0.insets;
        EdgeInsets::new(
            least(&insets.top),
            least(&insets.right),
            least(&insets.bottom),
            least(&insets.left),
        )
    }

    /// The track of each side from the top clockwise, then that of each corner from the top left
    /// clockwise.
    pub fn tracks(&self) -> impl Iterator<Item = &MotionTrack> {
        let Tracks { insets, radii } = &*self.0;
        let sides = [&insets.top, &insets.right, &insets.bottom, &insets.left];
        let corners = [
            &radii.top_left,
            &radii.top_right,
            &radii.bottom_right,
            &radii.bottom_left,
        ];
        sides.into_iter().chain(corners)
    }
}

/// A box, and the [`ClipMotion`] of the shape cut out of it.
///
/// No side leaves the box: an inset below zero is zero, and where two opposite ones meet nothing is
/// left. A radius below zero leaves its corner square, and radii that do not fit the sides between
/// them shrink by one factor, as [`RRect::normalized`] says.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::{Corners, Edges, Rect};
/// use flui_layer::{ClipMotion, ClipTrack, CubicBezier, CubicBezierTrack, TrackTime};
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let to = |from, to| {
///     CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, from, to).map(Into::into)
/// };
/// // A row 40 tall opens to the whole of a card.
/// let insets = Edges::new(to(0.0, 0.0)?, to(0.0, 0.0)?, to(160.0, 0.0)?, to(0.0, 0.0)?);
/// let opens = ClipMotion::new(insets, Corners::all(to(8.0, 16.0)?));
/// let card = ClipTrack::new(Rect::from_xywh(0.0, 0.0, 300.0, 200.0), opens);
///
/// let midway = card.shape_at(start.saturating_add(length / 2));
/// assert_eq!((midway.height(), midway.top_left.x), (120.0, 12.0));
/// assert_eq!(card.shape_at(TrackTime::REST).height(), 200.0);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ClipTrack {
    rect: Rect,
    motion: ClipMotion,
}

impl ClipTrack {
    /// `motion` inside `rect`.
    #[must_use]
    pub const fn new(rect: Rect, motion: ClipMotion) -> Self {
        Self { rect, motion }
    }

    /// The smallest box that no moment of the motion leaves.
    #[must_use]
    pub fn bounds(&self) -> Rect {
        inside(self.rect, self.motion.least_insets())
    }

    /// The first time from which the shape stands still.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        self.motion.settles_at()
    }

    /// The shape at `at`, with the radii it is drawn with; a superellipse has the same box and radii.
    #[must_use]
    pub fn shape_at(&self, at: TrackTime) -> RRect {
        let (insets, radii) = self.motion.at(at);
        inset_shape(self.rect, insets, radii)
    }

    /// The same motion in the space where its own space's origin stands at `origin`.
    #[must_use]
    pub fn translate_offset(&self, origin: Offset) -> Self {
        Self::new(self.rect.translate_offset(origin), self.motion.clone())
    }
}

/// What a clip cuts out of `rect` whose sides stand `insets` inside it and whose corners have
/// `radii`, as a [`ClipTrack`] reads them.
#[must_use]
pub fn inset_shape(rect: Rect, insets: EdgeInsets, radii: Corners) -> RRect {
    let radius = |radius: f64| Radius::circular(radius.max(0.0));
    RRect::new(
        inside(rect, insets),
        radius(radii.top_left),
        radius(radii.top_right),
        radius(radii.bottom_right),
        radius(radii.bottom_left),
    )
    .normalized()
}

/// `rect` with its sides moved in by `insets`, none of them out of it nor past the one opposite.
fn inside(rect: Rect, insets: EdgeInsets) -> Rect {
    let Rect { min, max } = rect;
    let between = |min: f64, max: f64, near: f64, far: f64| {
        let first = (min + near.max(0.0)).min(max);
        (first, (max - far.max(0.0)).max(first))
    };
    let (left, right) = between(min.x, max.x, insets.left, insets.right);
    let (top, bottom) = between(min.y, max.y, insets.top, insets.bottom);
    Rect::from_ltrb(left, top, right, bottom)
}

/// The boxes that hold every point `one` and `other`, two shapes with the radii they are drawn with,
/// do not share: a strip along each side that moved, as deep as its way and its corners, and
/// a box for each corner between two sides that did not. The strips along the top and the bottom
/// span the whole width, and those between them end where they do.
pub(crate) fn difference(one: &RRect, other: &RRect) -> SmallVec<[Rect; 4]> {
    let mut out = SmallVec::new();
    if one.rect.is_empty() || other.rect.is_empty() {
        // Nothing of an empty one is shown, wherever it stands.
        for shown in [one, other] {
            if !shown.rect.is_empty() {
                out.push(shown.rect);
            }
        }
        return out;
    }
    let Rect { min, max } = one.rect.union(&other.rect);
    let radii = |shape: &RRect| {
        [
            shape.top_left.x,
            shape.top_right.x,
            shape.bottom_right.x,
            shape.bottom_left.x,
        ]
    };
    let (ones, others) = (radii(one), radii(other));
    let widest = |corner: usize| ones[corner].max(others[corner]);
    // How deep a strip along a side between two corners reaches; 0 for a side that stands.
    let depth = |from: f64, to: f64, corners: [usize; 2]| {
        if from == to {
            0.0
        } else {
            (from - to).abs() + widest(corners[0]).max(widest(corners[1]))
        }
    };
    let top = depth(one.top(), other.top(), [0, 1]);
    let right = depth(one.right(), other.right(), [1, 2]);
    let bottom = depth(one.bottom(), other.bottom(), [2, 3]);
    let left = depth(one.left(), other.left(), [3, 0]);
    let (first, last) = (min.y + top, max.y - bottom);
    if first >= last || min.x + left >= max.x - right {
        out.push(Rect { min, max });
        return out;
    }
    let mut strip = |l: f64, t: f64, r: f64, b: f64| {
        if l < r && t < b {
            out.push(Rect::from_ltrb(l, t, r, b));
        }
    };
    strip(min.x, min.y, max.x, first);
    strip(min.x, last, max.x, max.y);
    strip(min.x, first, min.x + left, last);
    strip(max.x - right, first, max.x, last);
    for (corner, sides) in [[top, left], [top, right], [bottom, right], [bottom, left]]
        .into_iter()
        .enumerate()
    {
        if sides != [0.0, 0.0] || ones[corner] == others[corner] {
            continue;
        }
        let side = widest(corner);
        let x = [min.x, max.x - side, max.x - side, min.x][corner];
        let y = [min.y, min.y, max.y - side, max.y - side][corner];
        strip(x, y, x + side, y + side);
    }
    out
}
