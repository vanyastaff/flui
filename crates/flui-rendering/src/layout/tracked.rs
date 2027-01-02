//! The value of an animation in a field of a configuration.

use std::convert::Infallible;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_animation::Animation;
use flui_foundation::Subscription;
use flui_foundation::geometry::{Matrix4, Offset, RelativeRect, Size};
use flui_foundation::panic::FirstPanic;
use flui_layer::{
    BlurTrack, DecorationTrack, LensMix, LensTrack, MeshTrack, MotionTrack, TrackTime,
};
use flui_painting::Alignment;
use flui_painting::styling::{BoxDecoration, MeshGradient};

use super::{Sampling, Watches};
use crate::RenderUpdateImpact;
use crate::pipeline::LocalRenderInvalidationHandle;
use crate::traits::TransformMotion;

/// A value a render object may read off an animation.
pub trait Sampled: Clone + PartialEq + 'static {
    /// Whether the render object can show this value. One that is not usable is passed over, and
    /// the last usable one stays.
    fn is_usable(&self) -> bool;
}

impl Sampled for f64 {
    fn is_usable(&self) -> bool {
        self.is_finite()
    }
}

impl Sampled for Size {
    fn is_usable(&self) -> bool {
        self.width.is_finite() && self.height.is_finite()
    }
}

impl Sampled for Alignment {
    fn is_usable(&self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }
}

/// Usable where the sum of two opposite insets is finite too.
impl Sampled for RelativeRect {
    fn is_usable(&self) -> bool {
        (self.left + self.right).is_finite() && (self.top + self.bottom).is_finite()
    }
}

impl Sampled for MeshGradient {
    fn is_usable(&self) -> bool {
        true
    }
}

impl Sampled for LensMix {
    fn is_usable(&self) -> bool {
        true
    }
}

impl Sampled for BoxDecoration {
    fn is_usable(&self) -> bool {
        true
    }
}

/// `None` is a value to show: that there is nothing.
impl<V: Sampled> Sampled for Option<V> {
    fn is_usable(&self) -> bool {
        self.as_ref().is_none_or(V::is_usable)
    }
}

impl Sampled for Offset {
    fn is_usable(&self) -> bool {
        self.is_finite()
    }
}

impl Sampled for Matrix4 {
    fn is_usable(&self) -> bool {
        self.to_col_major_array()
            .iter()
            .all(|value| value.is_finite())
    }
}

/// What a [`Tracked`] field keeps of one reading of an animation: a [`Sampled`] value alone, or one
/// [`InMotion`].
pub trait ReadOff: Clone + PartialEq + 'static {
    /// The value of the animation it is read off.
    type Of: Clone + 'static;

    /// What `source` says now, where the node shows `shown`; `None` where nothing of it can be
    /// shown.
    fn read_off(source: &dyn Animation<Self::Of>, shown: &Self) -> Option<Self>;
}

impl<V: Sampled> ReadOff for V {
    type Of = V;

    fn read_off(source: &dyn Animation<V>, _: &V) -> Option<V> {
        Some(source.value()).filter(V::is_usable)
    }
}

/// A value with what is changing it, for a field whose node draws a value under way otherwise than
/// the same value at rest (ADR-0425 §2).
///
/// Both are one reading: [`Animation::is_animating`] is asked right after [`Animation::value`]. A
/// value that is not [usable](Sampled::is_usable) leaves the last one, with the motion read beside
/// it, so a run that ends on such a value comes to rest, as one that ends with no new value does.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[expect(clippy::exhaustive_structs, reason = "one reading is these two")]
pub struct InMotion<V> {
    /// The last usable value.
    pub value: V,
    /// Whether a run or a gesture holds the animation.
    pub motion: TransformMotion,
}

impl<V> InMotion<V> {
    /// `value`, with nothing changing it.
    #[must_use]
    pub const fn at_rest(value: V) -> Self {
        Self {
            value,
            motion: TransformMotion::AtRest,
        }
    }
}

impl<V: Sampled> ReadOff for InMotion<V> {
    type Of = V;

    fn read_off(source: &dyn Animation<V>, shown: &Self) -> Option<Self> {
        let value = source.value();
        let motion = TransformMotion::when(source.is_animating());
        let value = if value.is_usable() {
            value
        } else {
            shown.value.clone()
        };
        Some(Self { value, motion })
    }
}

/// The whole motion of a value, which the raster side draws by itself (ADR-0439).
pub trait Track<V>: PartialEq + 'static {
    /// Whether it has settled by `at`, and at `value`.
    fn has_settled_at(&self, value: &V, at: TrackTime) -> bool;
}

impl Track<f64> for MotionTrack {
    fn has_settled_at(&self, value: &f64, at: TrackTime) -> bool {
        self.is_settled(at) && self.rest() == *value
    }
}

impl Track<f64> for Arc<MotionTrack> {
    fn has_settled_at(&self, value: &f64, at: TrackTime) -> bool {
        MotionTrack::has_settled_at(self, value, at)
    }
}

impl Track<f64> for BlurTrack {
    fn has_settled_at(&self, value: &f64, at: TrackTime) -> bool {
        self.sigma().has_settled_at(value, at)
    }
}

impl Track<BoxDecoration> for DecorationTrack {
    fn has_settled_at(&self, value: &BoxDecoration, at: TrackTime) -> bool {
        self.settles_at() <= at && self.settles_at() != TrackTime::REST && self.rest() == value
    }
}

impl Track<MeshGradient> for MeshTrack {
    fn has_settled_at(&self, value: &MeshGradient, at: TrackTime) -> bool {
        self.settles_at() <= at && self.settles_at() != TrackTime::REST && self.rest() == value
    }
}

/// `None` is no lens, which no track leads to.
impl Track<Option<LensMix>> for LensTrack {
    fn has_settled_at(&self, value: &Option<LensMix>, at: TrackTime) -> bool {
        self.settles_at() <= at
            && self.settles_at() != TrackTime::REST
            && value.as_ref() == Some(self.rest())
    }
}

/// No track: the value is the animation's alone.
impl<V> Track<V> for Infallible {
    fn has_settled_at(&self, _: &V, _: TrackTime) -> bool {
        match *self {}
    }
}

/// The value of an animation in a field of a configuration, and the track that draws its motion
/// in its place, where there is one.
///
/// While the node is mounted the field listens to the animation, and reads its value as it begins
/// to. A tick only asks for a frame: the value is read once for all of them, before that frame lays
/// out, and one that differs marks what the field's `#[affects(..)]` names. A tick inside the frame
/// is read before the paint or the semantics that follow it, unless the change marks a layout: such a
/// value waits for the next one, so a frame shows the value it was laid out with. An update that
/// brings the same animation keeps the subscription and the value; another animation is listened to in
/// its place, and an animation whose value is not [usable](Sampled::is_usable) leaves the last one
/// shown. A read that panics leaves it too, and the panic goes on.
///
/// A field of type [`InMotion`] reads with the value whether a run holds the animation, for a node
/// that draws the two states differently, and takes a run that ends with no new value.
///
/// The animation is read inside the frame, as a layout or a paint runs: [`Animation::value`] may
/// not ask the pipeline that reads it, for a size or a place.
///
/// A track of type `T` stands in place of the value until the raster side reports it settled at the
/// value the animation holds. The same track stated again after that is not drawn again.
///
/// A change is a new value or a new state of the track. `#[affects(layout)]`, `paint`, `layer` or
/// `semantics` marks each. `#[affects(by = path)]` asks a `fn(Reading<'_, V, T>, Reading<'_, V, T>) ->
/// RenderUpdateImpact` about each, for the reading before and the one after.
///
/// ```
/// use std::rc::Rc;
/// use flui_animation::ConstantAnimation;
/// use flui_foundation::inspect::Inspect;
/// use flui_rendering::layout::{Hooks, Render, RenderConfig, Through, Tracked};
/// use flui_rendering::traits::{PaintEffects, PaintOpacity};
///
/// /// Shows its child at half of what an animation says.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderDimmed {
///     #[affects(paint)]
///     #[inspect(skip)]
///     light: Tracked<f64>,
/// }
///
/// impl Render for RenderDimmed {
///     type Children = Through;
///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|shown| {
///         PaintEffects::NONE.with_opacity(PaintOpacity::new(shown.node.light.value() / 2.0))
///     });
/// }
///
/// let _ = RenderDimmed { light: Tracked::new(Rc::new(ConstantAnimation::new(0.5))) };
/// ```
pub struct Tracked<V: ReadOff, T = Infallible> {
    source: Rc<dyn Animation<V::Of>>,
    value: V,
    drawn_track: DrawnTrack<T>,
    subscription: Option<Subscription>,
}

/// The track of a field, drawn until it settles.
#[derive(Debug, Clone)]
struct DrawnTrack<T> {
    track: Option<T>,
    /// Whether `track` was drawn to its end.
    settled: bool,
}

impl<T> DrawnTrack<T> {
    const fn new(track: Option<T>) -> Self {
        Self {
            track,
            settled: false,
        }
    }

    /// The track, until it settled.
    fn track(&self) -> Option<&T> {
        self.track.as_ref().filter(|_| !self.settled)
    }

    /// Leaves the track out from now on, stated again or not.
    const fn settle(&mut self) {
        self.settled = true;
    }
}

impl<T: PartialEq> DrawnTrack<T> {
    /// Whether `next` states the track this one does. One drawn to its end is not drawn again.
    fn states_the_same(&self, next: &Self) -> bool {
        self.track == next.track
    }
}

impl<V: ReadOff, T: Track<V>> Tracked<V, T> {
    /// `source`, to be read and listened to from the mount of its configuration on. Until then its
    /// value is the [`Default`], or a [fallback](Self::with_fallback), and it stays that where the
    /// animation gives no usable one.
    #[must_use]
    pub fn new(source: Rc<dyn Animation<V::Of>>) -> Self
    where
        V: Default,
    {
        Self::showing(source, V::default())
    }

    /// As [`Self::new`], for a value with no default: `value` is shown until the mount of the
    /// configuration, and where the animation gives no usable one.
    #[must_use]
    pub fn showing(source: Rc<dyn Animation<V::Of>>, value: V) -> Self {
        Self {
            source,
            value,
            drawn_track: DrawnTrack::new(None),
            subscription: None,
        }
    }

    /// Lets `track` draw the motion. Its owner holds the animation at the value `track` rests at.
    #[must_use]
    pub fn with_track(mut self, track: Option<T>) -> Self {
        self.drawn_track = DrawnTrack::new(track);
        self
    }

    /// The last usable value read off the animation: where a drawn track rests.
    #[must_use]
    pub const fn value(&self) -> &V {
        &self.value
    }

    /// The track that is drawn in place of the value, until it settles.
    #[must_use]
    pub fn track(&self) -> Option<&T> {
        self.drawn_track.track()
    }

    /// The value and the track drawn in its place.
    #[must_use]
    pub fn reading(&self) -> Reading<'_, V, T> {
        Reading {
            value: &self.value,
            track: self.track(),
        }
    }
}

impl<V: Sampled, T: Track<V>> Tracked<V, T> {
    /// Shows `value` until the animation gives a usable one, in place of the [`Default`].
    /// A `value` that is not usable itself leaves the default.
    #[must_use]
    pub fn with_fallback(mut self, value: V) -> Self {
        if value.is_usable() {
            self.value = value;
        }
        self
    }
}

impl<V: ReadOff + fmt::Debug, T: Track<V> + fmt::Debug> fmt::Debug for Tracked<V, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tracked")
            .field("value", &self.value)
            .field("track", &self.track())
            .field("listening", &self.subscription.is_some())
            .finish_non_exhaustive()
    }
}

/// What a [`Tracked`] field shows at one time.
#[derive(Debug)]
#[non_exhaustive]
pub struct Reading<'a, V, T> {
    /// The value of the animation, where a drawn track rests.
    pub value: &'a V,
    /// The track drawn in place of the value.
    pub track: Option<&'a T>,
}

impl<V, T> Clone for Reading<'_, V, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V, T> Copy for Reading<'_, V, T> {}

impl<V: PartialEq, T: PartialEq> PartialEq for Reading<'_, V, T> {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value && self.track == other.track
    }
}

/// A [`Tracked`] field with what a change of its reading marks, as `#[derive(RenderConfig)]`
/// writes it.
#[doc(hidden)]
#[expect(
    missing_debug_implementations,
    reason = "lives for one expression of a derive"
)]
pub struct Judged<'a, V: ReadOff, T, F> {
    field: &'a mut Tracked<V, T>,
    change: F,
}

impl<'a, V, T, F> Judged<'a, V, T, F>
where
    V: ReadOff,
    T: Track<V>,
    F: Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact,
{
    /// `field`, of whose changes `change` says what they mark.
    pub const fn new(field: &'a mut Tracked<V, T>, change: F) -> Self {
        Self { field, change }
    }

    fn judge(&self, shown: Reading<'_, V, T>, next: Reading<'_, V, T>) -> RenderUpdateImpact {
        if shown == next {
            return RenderUpdateImpact::NONE;
        }
        (self.change)(shown, next)
    }

    /// Takes over the animation and the track of `next`, and answers what the track marks. The
    /// value stays the one shown, until another animation is listened to and read. What was
    /// replaced is left in `next`.
    pub fn update(&mut self, next: &mut Tracked<V, T>) -> RenderUpdateImpact {
        // A track drawn to its end is not drawn again, under another animation either.
        let another_track = !self.field.drawn_track.states_the_same(&next.drawn_track);
        // Asked before anything is taken over: the function is the render object's own.
        let impact = if another_track {
            self.judge(
                self.field.reading(),
                Reading {
                    value: &self.field.value,
                    track: next.track(),
                },
            )
        } else {
            RenderUpdateImpact::NONE
        };
        if !Rc::ptr_eq(&self.field.source, &next.source) {
            std::mem::swap(&mut self.field.source, &mut next.source);
            std::mem::swap(&mut self.field.subscription, &mut next.subscription);
        }
        if another_track {
            std::mem::swap(&mut self.field.drawn_track, &mut next.drawn_track);
        }
        impact
    }
}

/// Marks `impact` at each change of a [`Tracked`] field.
#[doc(hidden)]
pub fn at_each_change<V, T>(
    impact: RenderUpdateImpact,
) -> impl Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact {
    move |_, _| impact
}

impl<V, T, F> Watches for Judged<'_, V, T, F>
where
    V: ReadOff,
    T: Track<V>,
    F: Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact,
{
    fn listen(&mut self, node: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        if self.field.subscription.is_some() {
            return RenderUpdateImpact::NONE;
        }
        let node = node.clone();
        self.field.subscription = Some(self.field.source.listen(Rc::new(move || {
            // A node that left the tree refuses the mark, and shows nothing. One that listens to
            // another animation by now reads that one and finds no change.
            let _ = node.request_sample();
        })));
        // What the animation did while nobody listened. The node was mounted or updated just now,
        // which a layout follows.
        let mut sampling = Sampling::before_layout();
        let impact = self.sample(&mut sampling);
        sampling.finish();
        impact
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        if let Some(subscription) = self.field.subscription.take() {
            failure.contain(|| subscription.detach());
        }
    }

    fn sample(&mut self, sampling: &mut Sampling) -> RenderUpdateImpact {
        let read = sampling.failure.contain(|| {
            let value = V::read_off(&*self.field.source, &self.field.value)
                .filter(|value| *value != self.field.value)?;
            let shown = self.field.reading();
            let next = Reading {
                value: &value,
                ..shown
            };
            let impact = self.judge(shown, next);
            Some((value, impact))
        });
        let Some(Some((value, impact))) = read else {
            return RenderUpdateImpact::NONE;
        };
        if sampling.postpones(impact) {
            sampling.failure.retire(value);
            return RenderUpdateImpact::NONE;
        }
        sampling
            .failure
            .retire(std::mem::replace(&mut self.field.value, value));
        impact
    }

    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        // A tick may have moved the animation to where the track rests with no read since.
        let read = self.sample(sampling);
        let judged = sampling.failure.contain(|| {
            // A track that rests elsewhere stays drawn: leaving it out would change the picture.
            let drawn = self.field.track()?;
            drawn.has_settled_at(&self.field.value, at).then(|| {
                let shown = self.field.reading();
                self.judge(
                    shown,
                    Reading {
                        track: None,
                        ..shown
                    },
                )
            })
        });
        let Some(Some(impact)) = judged else {
            return read;
        };
        self.field.drawn_track.settle();
        read | impact
    }
}
