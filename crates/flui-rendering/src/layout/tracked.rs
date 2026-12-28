//! The value of an animation in a field of a configuration.

use std::convert::Infallible;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_animation::Animation;
use flui_foundation::Subscription;
use flui_foundation::panic::FirstPanic;
use flui_layer::{BlurTrack, MotionTrack, TrackTime};

use super::Watches;
use crate::RenderUpdateImpact;
use crate::pipeline::LocalRenderInvalidationHandle;

/// A value a render object may read off an animation.
///
/// Its [`Default`] stands in while an animation has given no usable value yet.
pub trait Sampled: Clone + PartialEq + Default + 'static {
    /// Whether the render object can show this value. One that is not usable is passed over, and
    /// the last usable one stays.
    fn is_usable(&self) -> bool;
}

impl Sampled for f64 {
    fn is_usable(&self) -> bool {
        self.is_finite()
    }
}

/// The whole motion of a value, which the raster side draws by itself (ADR-0439).
pub trait Track<V>: PartialEq + 'static {
    /// The value it rests at, once it has settled by `at`.
    fn settled(&self, at: TrackTime) -> Option<V>;
}

impl Track<f64> for Arc<MotionTrack> {
    fn settled(&self, at: TrackTime) -> Option<f64> {
        self.is_settled(at).then(|| self.rest())
    }
}

impl Track<f64> for BlurTrack {
    fn settled(&self, at: TrackTime) -> Option<f64> {
        self.sigma().is_settled(at).then(|| self.sigma().rest())
    }
}

/// No track: the value is the animation's alone.
impl<V> Track<V> for Infallible {
    fn settled(&self, _at: TrackTime) -> Option<V> {
        match *self {}
    }
}

/// The value of an animation in a field of a configuration, and the track that draws its motion
/// in its place, where there is one.
///
/// While the node is mounted the field listens to the animation. A tick only asks for a frame: the
/// value is read once, before that frame lays out, and one that differs marks what the field's
/// `#[affects(..)]` names. So all that reads it in a frame reads the same value. An update that
/// brings the same animation keeps the subscription and the value; another animation is listened to
/// in its place. An animation whose value is not [usable](Sampled::is_usable), or that panics,
/// leaves the last value.
///
/// A track of type `T` stands in place of the value until the raster side reports it settled at the
/// value the animation holds. The same track stated again after that is not drawn again.
///
/// A change is a new value or a new state of the track. `#[affects(paint)]`, `layer` or `semantics`
/// marks each. `#[affects(by = path)]` asks a `fn(Reading<'_, V, T>, Reading<'_, V, T>) ->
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
/// let dimmed = RenderDimmed { light: Tracked::new(Rc::new(ConstantAnimation::new(0.5))) };
/// assert_eq!(*dimmed.light.value(), 0.5);
/// ```
pub struct Tracked<V: Sampled, T = Infallible> {
    source: Rc<dyn Animation<V>>,
    value: V,
    track: Option<T>,
    /// Whether `track` has been drawn to its end, and `value` is shown again.
    settled: bool,
    subscription: Option<Subscription>,
}

impl<V: Sampled, T: Track<V>> Tracked<V, T> {
    /// The value of `source`, to be listened to from the mount of its configuration on.
    #[must_use]
    pub fn new(source: Rc<dyn Animation<V>>) -> Self {
        let value = Some(source.value())
            .filter(Sampled::is_usable)
            .unwrap_or_default();
        Self {
            source,
            value,
            track: None,
            settled: false,
            subscription: None,
        }
    }

    /// Lets `track` draw the motion. Its owner holds the animation at the value `track` rests at.
    #[must_use]
    pub fn with_track(mut self, track: Option<T>) -> Self {
        self.track = track;
        self.settled = false;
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
        self.track.as_ref().filter(|_| !self.settled)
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

impl<V: Sampled + fmt::Debug, T: Track<V> + fmt::Debug> fmt::Debug for Tracked<V, T> {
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
pub struct Judged<'a, V: Sampled, T, F> {
    field: &'a mut Tracked<V, T>,
    change: F,
}

impl<'a, V, T, F> Judged<'a, V, T, F>
where
    V: Sampled,
    T: Track<V>,
    F: Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact,
{
    /// `field`, of whose changes `change` says what they mark.
    pub const fn new(field: &'a mut Tracked<V, T>, change: F) -> Self {
        Self { field, change }
    }

    fn judge(&self, shown: Reading<'_, V, T>, next: Reading<'_, V, T>) -> RenderUpdateImpact {
        if shown == next {
            RenderUpdateImpact::NONE
        } else {
            (self.change)(shown, next)
        }
    }

    /// Takes over the animation and the track of `next`, and answers what that marks. What was
    /// replaced is left in `next`.
    pub fn update(&mut self, next: &mut Tracked<V, T>) -> RenderUpdateImpact {
        let same_track = self.field.track == next.track;
        // A track drawn to its end is not drawn again under another animation either.
        next.settled = same_track && self.field.settled;
        if !Rc::ptr_eq(&self.field.source, &next.source) {
            let impact = self.judge(self.field.reading(), next.reading());
            std::mem::swap(self.field, next);
            return impact;
        }
        if same_track {
            return RenderUpdateImpact::NONE;
        }
        // The value stays the one last read: a tick since then has asked for the next read.
        let impact = self.judge(
            self.field.reading(),
            Reading {
                value: &self.field.value,
                track: next.track(),
            },
        );
        std::mem::swap(&mut self.field.track, &mut next.track);
        std::mem::swap(&mut self.field.settled, &mut next.settled);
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
    V: Sampled,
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
        // What the animation did while nobody listened.
        let mut failure = FirstPanic::new();
        let impact = self.sample(&mut failure);
        failure.resume();
        impact
    }

    fn silence(&mut self, failure: &mut FirstPanic) {
        if let Some(subscription) = self.field.subscription.take() {
            failure.contain(|| subscription.detach());
        }
    }

    fn sample(&mut self, failure: &mut FirstPanic) -> RenderUpdateImpact {
        let read = failure.contain(|| {
            let value = self.field.source.value();
            if !value.is_usable() || value == self.field.value {
                return None;
            }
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
        failure.retire(std::mem::replace(&mut self.field.value, value));
        impact
    }

    fn settle(&mut self, at: TrackTime, failure: &mut FirstPanic) -> RenderUpdateImpact {
        // A tick may have moved the animation to where the track rests with no read since.
        let read = self.sample(failure);
        let judged = failure.contain(|| {
            // A track that rests elsewhere stays drawn: leaving it out would change the picture.
            let rest = self.field.track()?.settled(at)?;
            (rest == self.field.value).then(|| {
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
        self.field.settled = true;
        read | impact
    }
}
