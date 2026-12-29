//! [`RenderAnimatedTransform`]: moves, scales or turns its child by the value of an animation.

use std::cell::RefCell;
use std::f64::consts::TAU;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_animation::Animation;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Matrix4, Offset, Point, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_layer::{MotionTrack, TrackError, TrackTime, TransformTrack};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{
    Hooks, InMotion, Pose, Reading, Render, RenderConfig, Sampled, Through, Track, Tracked,
};
use flui_rendering::traits::PaintTransform;

use crate::TranslationFraction;
use crate::layout::transform_change;

/// A kind of movement a [`RenderAnimatedTransform`] draws: what a value of the animation means, and
/// the shape of the track that draws the way between two. One of [`Sliding`], [`Scaling`],
/// [`Turning`] and [`Shifting`].
pub trait Movement: sealed::Moves + fmt::Debug + Copy + Default + PartialEq + 'static {
    /// The value of the animation.
    type Value: Sampled + Copy + fmt::Debug;

    /// The whole motion of the value, in its units: one track, or one across and one down.
    type Track: Copy + PartialEq + fmt::Debug + 'static;
}

mod sealed {
    use flui_foundation::geometry::{Matrix4, Size};
    use flui_layer::{TrackError, TransformTrack};

    use super::Movement;

    /// What the render object asks of a [`Movement`].
    pub trait Moves {
        /// As an inspector reads it.
        const NAME: &'static str;

        /// The value that leaves the child where it lies.
        fn still() -> <Self as Movement>::Value
        where
            Self: Movement;

        /// What `value` does to a box of `size`.
        fn matrix(&self, value: <Self as Movement>::Value, size: Size) -> Matrix4
        where
            Self: Movement;

        /// `track` over a box of `size`, at rest once what it moves is within
        /// [`NEAR`](super::NEAR) of where it stops.
        fn over(
            &self,
            track: <Self as Movement>::Track,
            size: Size,
        ) -> Result<TransformTrack, TrackError>
        where
            Self: Movement;

        /// The value `track` rests at.
        fn rest(track: <Self as Movement>::Track) -> <Self as Movement>::Value
        where
            Self: Movement;

        /// The components of `value`, as an inspector reads them.
        fn parts(value: <Self as Movement>::Value) -> (f64, Option<f64>)
        where
            Self: Movement;
    }
}

use sealed::Moves;

/// How far, in logical pixels, a point of the box may be from its rest when the track that draws it
/// is taken for settled: half a device pixel at four of them to a logical one, the densest a display
/// has.
const NEAR: f64 = 0.125;

/// How far from its centre a small box is taken to draw: told by its own size, a spring over a box of
/// a pixel would be at rest half-way.
const OUTSIDE: f64 = 50.0;

fn centre(size: Size) -> Point {
    Point::new(size.width / 2.0, size.height / 2.0)
}

/// The distance from the centre of a box of `size` to the farthest point a track is told by.
fn reach(size: Size) -> f64 {
    let centre = centre(size);
    centre.x.hypot(centre.y).max(OUTSIDE)
}

/// `linear` about the centre of a box of `size`.
fn about_centre(linear: Matrix4, size: Size) -> Matrix4 {
    let centre = centre(size);
    Matrix4::translation(centre.x, centre.y, 0.0)
        * linear
        * Matrix4::translation(-centre.x, -centre.y, 0.0)
}

/// Moves the child by a fraction of its own size: `dx` of its width and `dy` of its height. A
/// positive `dx` moves it right, and left where the text is read from the right.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a fraction needs a direction and nothing else"
)]
pub struct Sliding {
    /// The reading direction `dx` is taken in.
    pub text_direction: TextDirection,
}

impl Movement for Sliding {
    type Value = TranslationFraction;
    type Track = (MotionTrack, MotionTrack);
}

impl Sliding {
    /// The way across that `dx = 1` stands for.
    fn across(self, size: Size) -> f64 {
        match self.text_direction {
            TextDirection::Rtl => -size.width,
            TextDirection::Ltr => size.width,
        }
    }
}

impl Moves for Sliding {
    const NAME: &'static str = "slide";

    fn still() -> TranslationFraction {
        TranslationFraction::ZERO
    }

    fn matrix(&self, value: TranslationFraction, size: Size) -> Matrix4 {
        Matrix4::translation(value.dx * self.across(size), value.dy * size.height, 0.0)
    }

    fn over(
        &self,
        (x, y): (MotionTrack, MotionTrack),
        size: Size,
    ) -> Result<TransformTrack, TrackError> {
        Ok(TransformTrack::translation(
            x.try_scaled(self.across(size), NEAR)?,
            y.try_scaled(size.height, NEAR)?,
        ))
    }

    fn rest((x, y): (MotionTrack, MotionTrack)) -> TranslationFraction {
        TranslationFraction::new(x.rest(), y.rest())
    }

    fn parts(value: TranslationFraction) -> (f64, Option<f64>) {
        (value.dx, Some(value.dy))
    }
}

/// Scales the child about its centre: `1.0` is its own size, and at `0.0` nothing of it is painted or
/// hit.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(clippy::exhaustive_structs, reason = "a kind of movement, no value")]
pub struct Scaling;

impl Movement for Scaling {
    type Value = f64;
    type Track = MotionTrack;
}

impl Moves for Scaling {
    const NAME: &'static str = "scale";

    fn still() -> f64 {
        1.0
    }

    fn matrix(&self, factor: f64, size: Size) -> Matrix4 {
        about_centre(Matrix4::scaling(factor, factor, 1.0), size)
    }

    fn over(&self, factor: MotionTrack, size: Size) -> Result<TransformTrack, TrackError> {
        let factor = factor.try_scaled(1.0, NEAR / reach(size))?;
        Ok(TransformTrack::scale(factor, centre(size)))
    }

    fn rest(factor: MotionTrack) -> f64 {
        factor.rest()
    }

    fn parts(factor: f64) -> (f64, Option<f64>) {
        (factor, None)
    }
}

/// Turns the child about its centre: `1.0` is one revolution, clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(clippy::exhaustive_structs, reason = "a kind of movement, no value")]
pub struct Turning;

impl Movement for Turning {
    type Value = f64;
    type Track = MotionTrack;
}

impl Moves for Turning {
    const NAME: &'static str = "rotation";

    fn still() -> f64 {
        0.0
    }

    /// One turn at most: a large count would overflow the multiplication, and the child would be
    /// shown nowhere.
    fn matrix(&self, turns: f64, size: Size) -> Matrix4 {
        about_centre(Matrix4::rotation_z(turns.rem_euclid(1.0) * TAU), size)
    }

    fn over(&self, turns: MotionTrack, size: Size) -> Result<TransformTrack, TrackError> {
        let turns = turns.try_scaled(1.0, NEAR / (TAU * reach(size)))?;
        Ok(TransformTrack::rotation(turns, centre(size)))
    }

    fn rest(turns: MotionTrack) -> f64 {
        turns.rest()
    }

    fn parts(turns: f64) -> (f64, Option<f64>) {
        (turns, None)
    }
}

/// Moves the child by an offset in logical pixels, whatever its size: content that follows a finger.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(clippy::exhaustive_structs, reason = "a kind of movement, no value")]
pub struct Shifting;

impl Movement for Shifting {
    type Value = Offset;
    type Track = (MotionTrack, MotionTrack);
}

impl Moves for Shifting {
    const NAME: &'static str = "translate";

    fn still() -> Offset {
        Offset::ZERO
    }

    fn matrix(&self, value: Offset, _: Size) -> Matrix4 {
        Matrix4::translation(value.dx, value.dy, 0.0)
    }

    fn over(
        &self,
        (x, y): (MotionTrack, MotionTrack),
        _: Size,
    ) -> Result<TransformTrack, TrackError> {
        Ok(TransformTrack::translation(
            x.try_scaled(1.0, NEAR)?,
            y.try_scaled(1.0, NEAR)?,
        ))
    }

    fn rest((x, y): (MotionTrack, MotionTrack)) -> Offset {
        Offset::new(x.rest(), y.rest())
    }

    fn parts(value: Offset) -> (f64, Option<f64>) {
        (value.dx, Some(value.dy))
    }
}

fn is_finite(matrix: &Matrix4) -> bool {
    matrix.m.iter().all(|entry| entry.is_finite())
}

/// The track of an animated value with what it draws over the box it was last asked for: working that
/// out looks for the time a spring settles, too long to do at each question of a paint and a hit test.
struct Fitted<M: Movement> {
    stated: M::Track,
    fit: RefCell<Option<Fit<M>>>,
}

struct Fit<M> {
    movement: M,
    size: Size,
    /// `None` for one that is not finite over `size`.
    drawn: Option<Arc<TransformTrack>>,
}

impl<M: Movement> Fitted<M> {
    const fn new(stated: M::Track) -> Self {
        Self {
            stated,
            fit: RefCell::new(None),
        }
    }

    /// The motion over a box of `size`.
    fn over(&self, movement: M, size: Size) -> Option<Arc<TransformTrack>> {
        let mut fit = self.fit.borrow_mut();
        if let Some(fit) = &*fit
            && fit.movement == movement
            && fit.size == size
        {
            return fit.drawn.clone();
        }
        let drawn = (movement.over(self.stated, size).ok())
            .filter(|track| is_finite(&track.matrix_at(TrackTime::REST)))
            .map(Arc::new);
        *fit = Some(Fit {
            movement,
            size,
            drawn: drawn.clone(),
        });
        drawn
    }

    /// Whether it is drawn in place of the value, as far as a box is known.
    fn can_be_drawn(&self) -> bool {
        (self.fit.borrow().as_ref()).is_none_or(|fit| fit.drawn.is_some())
    }
}

/// The same motion stated again is the same, over whatever box.
impl<M: Movement> PartialEq for Fitted<M> {
    fn eq(&self, other: &Self) -> bool {
        self.stated == other.stated
    }
}

impl<M: Movement> fmt::Debug for Fitted<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.stated.fmt(f)
    }
}

impl<M: Movement> Track<InMotion<M::Value>> for Fitted<M> {
    /// The track in the units of the value has a rest distance of its own, and it is the
    /// drawn one whose rest is reported.
    fn has_settled_at(&self, shown: &InMotion<M::Value>, at: TrackTime) -> bool {
        let is_settled = (self.fit.borrow().as_ref())
            .and_then(|fit| fit.drawn.as_ref())
            .is_some_and(|drawn| drawn.is_settled(at));
        is_settled && M::rest(self.stated) == shown.value
    }
}

/// A render object that shows its child moved as an animation says: the picture, the hits and the
/// coordinates follow the value, and the layout does not.
///
/// The value and whether a run holds the animation are one reading ([`InMotion`]). A new value
/// reaches the frame as an update of the layer the node pushes, and the child is not painted again.
/// A child that stands where it lies has no layer. One shown by a plain move has one at rest too, since
/// a drag sets the value anew each frame with no run (ADR-0425 §2). One scaled to nothing is not
/// painted. A change between these takes a paint. A value that is not finite is not taken, and one
/// whose matrix is not finite over the size of the child shows nothing of it.
///
/// The whole motion can be stated at once with [`with_track`](Self::with_track) (ADR-0439 §2): the
/// raster side then draws it with no frame from this tree, and a hit test finds the child where it is
/// drawn. Once the track has settled at the value the animation holds, the node shows that value
/// again.
///
/// A matrix that does not follow an animation is [`RenderTransform`](crate::RenderTransform)'s.
///
/// ```rust
/// use std::{rc::Rc, time::Duration};
/// use flui_animation::AnimationController;
/// use flui_objects::{RenderAnimatedTransform, Scaling};
///
/// let controller = AnimationController::builder(Duration::from_millis(300)).build();
/// let _node = RenderAnimatedTransform::<Scaling>::new(Rc::new(controller));
/// ```
///
/// A scale is one number, so a track across and down is not its motion:
///
/// ```compile_fail,E0308
/// use std::rc::Rc;
/// use flui_animation::ConstantAnimation;
/// use flui_layer::MotionTrack;
/// use flui_objects::{RenderAnimatedTransform, Scaling};
///
/// fn wrong(track: MotionTrack) -> RenderAnimatedTransform<Scaling> {
///     let scale = Rc::new(ConstantAnimation::new(1.0));
///     RenderAnimatedTransform::new(scale).with_track(Some((track, track)))
/// }
/// ```
#[derive(Debug, RenderConfig)]
pub struct RenderAnimatedTransform<M: Movement> {
    #[affects(by = turned_over)]
    movement: M,
    #[affects(by = change::<M>)]
    value: Tracked<InMotion<M::Value>, Fitted<M>>,
    // A hit test reads it as it asks.
    #[affects(none)]
    transform_hit_tests: bool,
}

/// Another reading direction moves the child under the layer or without one, and a track drawn over
/// it too.
fn turned_over<M: Movement>(shown: &M, next: &M) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

/// The track of `reading` that is drawn: one that is not finite over the box leaves the value to draw.
fn drawn<M: Movement>(reading: Reading<'_, InMotion<M::Value>, Fitted<M>>) -> Option<&Fitted<M>> {
    reading.track.filter(|track| track.can_be_drawn())
}

/// What a change of the reading marks, told from the value alone over a box of one by one: a value
/// has a layer in every size but those that leave none of its way, zero and one the product
/// overflows, where the layer update finds no layer and paints.
fn change<M: Movement>(
    shown: Reading<'_, InMotion<M::Value>, Fitted<M>>,
    next: Reading<'_, InMotion<M::Value>, Fitted<M>>,
) -> RenderUpdateImpact {
    // The coordinates are those of the rest of a track.
    let place = |reading: Reading<'_, InMotion<M::Value>, Fitted<M>>| {
        drawn(reading).map_or(reading.value.value, |track| M::rest(track.stated))
    };
    let is_moved = place(shown) != place(next);
    let stands = |reading: Reading<'_, InMotion<M::Value>, Fitted<M>>| {
        let InMotion { value, motion } = *reading.value;
        let matrix = M::default().matrix(value, Size::new(1.0, 1.0));
        Pose::from(PaintTransform::new(matrix, motion)).keeps_layer()
    };
    if drawn(shown).is_none() && drawn(next).is_none() {
        return transform_change(Some(&stands(shown)), Some(&stands(next)), is_moved);
    }
    let has_layer = |reading: Reading<'_, InMotion<M::Value>, Fitted<M>>| {
        drawn(reading).is_some() || stands(reading).needs_layer()
    };
    let picture = if drawn(shown) == drawn(next) {
        // The track is drawn whatever the value is.
        RenderUpdateImpact::NONE
    } else if has_layer(shown) && has_layer(next) {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
    } else {
        RenderUpdateImpact::PAINT
    };
    if is_moved {
        picture | RenderUpdateImpact::SEMANTICS
    } else {
        picture
    }
}

impl<M: Movement> RenderAnimatedTransform<M> {
    /// Shows its child as the value of `animation` says; where it lies until the node is mounted,
    /// and while no finite value was read.
    #[must_use]
    pub fn new(animation: Rc<dyn Animation<M::Value>>) -> Self {
        Self {
            movement: M::default(),
            value: Tracked::showing(animation, InMotion::at_rest(M::still())),
            transform_hit_tests: true,
        }
    }

    /// The whole motion of the value, drawn in place of it until it settles: a widget that lowers a
    /// run to a track holds its animation at the run's target. A track that is not finite over the
    /// size of the child leaves the value to draw.
    #[must_use]
    pub fn with_track(mut self, track: Option<M::Track>) -> Self {
        self.value = self.value.with_track(track.map(Fitted::new));
        self
    }

    /// Whether the child is hit where it is shown, as it is by default, or where it was laid out.
    #[must_use]
    pub const fn with_transform_hit_tests(mut self, follow: bool) -> Self {
        self.transform_hit_tests = follow;
        self
    }

    /// The last value read off the animation: where a drawn track rests.
    #[must_use]
    pub const fn value(&self) -> &M::Value {
        &self.value.value().value
    }

    /// The track drawn in place of the value: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&M::Track> {
        self.value.track().map(|track| &track.stated)
    }

    /// Whether the child is hit where it is shown.
    #[must_use]
    pub const fn transform_hit_tests(&self) -> bool {
        self.transform_hit_tests
    }

    /// How the child is shown in a box of `size`.
    fn pose(&self, size: Size) -> Pose {
        let InMotion { value, motion } = *self.value.value();
        let track = (self.value.track()).and_then(|track| track.over(self.movement, size));
        Pose::from(PaintTransform::new(
            self.movement.matrix(value, size),
            motion,
        ))
        .keeps_layer()
        .drawn_by(track)
        .hits_follow(self.transform_hit_tests)
    }
}

impl RenderAnimatedTransform<Sliding> {
    /// The same with the reading direction `dx` is taken in; from the left by default.
    #[must_use]
    pub const fn with_text_direction(mut self, direction: TextDirection) -> Self {
        self.movement.text_direction = direction;
        self
    }
}

impl<M: Movement> Inspect for RenderAnimatedTransform<M> {
    fn kind(&self) -> &'static str {
        "RenderAnimatedTransform"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("motion", &M::NAME);
        // The x offset, the scale or the turns, and the y offset of what has one.
        let (first, second) = M::parts(*self.value());
        out.field("first", &first);
        if let Some(second) = second {
            out.field("second", &second);
        }
        // In the units of the value: a matrix would need the size of the box.
        if let Some(track) = self.drawn_track() {
            match M::parts(M::rest(*track)) {
                (rest, None) => {
                    out.field("track_rest", &rest);
                }
                (x, Some(y)) => {
                    out.field("track_rest", &Offset::new(x, y));
                }
            }
        }
        out.field("transform_hit_tests", &self.transform_hit_tests)
            .default(&true);
    }
}

impl<M: Movement> Render for RenderAnimatedTransform<M> {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|shown| Some(shown.node.pose(shown.size)))
        // The child alone is hit, and it may be shown outside the box.
        .bounds_no_hits();
}
