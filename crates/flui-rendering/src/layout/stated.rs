//! A value in a field of a configuration, with the track the view states of its motion.

use flui_foundation::panic::FirstPanic;
use flui_layer::{ColorTrack, DecorationTrack, TrackTime};

use super::{Reading, Sampling, Watches};
use crate::RenderUpdateImpact;
use crate::pipeline::LocalRenderInvalidationHandle;

/// The motion of a value, which the raster side draws by itself (ADR-0439).
pub trait Settles: PartialEq + 'static {
    /// Whether it stands still from `at` on.
    fn is_settled(&self, at: TrackTime) -> bool;
}

impl Settles for ColorTrack {
    fn is_settled(&self, at: TrackTime) -> bool {
        self.settles_at() <= at
    }
}

impl Settles for DecorationTrack {
    fn is_settled(&self, at: TrackTime) -> bool {
        self.settles_at() <= at
    }
}

/// The value of a field of a configuration, and the track that draws its motion in its place,
/// where the view states one.
///
/// The view states both at once: the value is the one the track rests at, up to the rounding of
/// the track's components, and no animation is read. The track is drawn until the raster side reports
/// it settled, and from then on the value is. The same track stated again after that is not drawn
/// again. A value read off an animation is a [`Tracked`](super::Tracked).
///
/// A change is a new value or a new state of the track. `#[affects(layout)]`, `paint`, `layer` or
/// `semantics` marks each. `#[affects(by = path)]` asks a `fn(Reading<'_, V, T>, Reading<'_, V, T>)
/// -> RenderUpdateImpact` about each, for the reading before and the one after.
///
/// ```
/// use flui_foundation::inspect::Inspect;
/// use flui_layer::ColorTrack;
/// use flui_painting::styling::Color;
/// use flui_rendering::layout::RenderConfig;
/// use flui_rendering::layout::Stated;
///
/// #[derive(RenderConfig, Inspect)]
/// struct RenderGround {
///     #[affects(paint)]
///     #[inspect(skip)]
///     color: Stated<Color, ColorTrack>,
/// }
///
/// let ground = RenderGround { color: Stated::new(Color::BLACK) };
/// assert_eq!(*ground.color.value(), Color::BLACK);
/// assert!(ground.color.track().is_none());
/// ```
#[derive(Debug, Clone)]
pub struct Stated<V, T> {
    value: V,
    drawn: Drawn<T>,
}

impl<V, T> Stated<V, T> {
    /// `value`, with no track.
    #[must_use]
    pub const fn new(value: V) -> Self {
        Self {
            value,
            drawn: Drawn::new(None),
        }
    }

    /// The same value with `track`, which rests there, drawn on the way.
    #[must_use]
    pub fn with_track(self, track: Option<T>) -> Self {
        Self {
            value: self.value,
            drawn: Drawn::new(track),
        }
    }

    /// The value: where a drawn track rests.
    #[must_use]
    pub const fn value(&self) -> &V {
        &self.value
    }

    /// The track that is drawn in place of the value, until it settles.
    #[must_use]
    pub fn track(&self) -> Option<&T> {
        self.drawn.track()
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

impl<V: Default, T> Default for Stated<V, T> {
    fn default() -> Self {
        Self::new(V::default())
    }
}

/// The track of a field, drawn until it settles.
#[derive(Debug, Clone)]
pub(super) struct Drawn<T> {
    track: Option<T>,
    /// Whether `track` was drawn to its end.
    settled: bool,
}

impl<T> Drawn<T> {
    pub(super) const fn new(track: Option<T>) -> Self {
        Self {
            track,
            settled: false,
        }
    }

    /// The track, until it settled.
    pub(super) fn track(&self) -> Option<&T> {
        self.track.as_ref().filter(|_| !self.settled)
    }

    /// Leaves the track out from now on, stated again or not.
    pub(super) const fn settle(&mut self) {
        self.settled = true;
    }
}

impl<T: PartialEq> Drawn<T> {
    /// Whether `next` states the track this one does. One drawn to its end is not drawn again.
    pub(super) fn states_the_same(&self, next: &Self) -> bool {
        self.track == next.track
    }
}

/// A [`Stated`] field with what a change of its reading marks, as `#[derive(RenderConfig)]`
/// writes it.
#[doc(hidden)]
#[expect(
    missing_debug_implementations,
    reason = "lives for one expression of a derive"
)]
pub struct JudgedStated<'a, V, T, F> {
    field: &'a mut Stated<V, T>,
    change: F,
}

impl<'a, V, T, F> JudgedStated<'a, V, T, F>
where
    V: PartialEq,
    T: Settles,
    F: Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact,
{
    /// `field`, of whose changes `change` says what they mark.
    pub const fn new(field: &'a mut Stated<V, T>, change: F) -> Self {
        Self { field, change }
    }

    fn judge(&self, shown: Reading<'_, V, T>, next: Reading<'_, V, T>) -> RenderUpdateImpact {
        if shown == next {
            return RenderUpdateImpact::NONE;
        }
        (self.change)(shown, next)
    }

    /// Takes over the value and the track of `next`, and answers what they mark. What was replaced
    /// is left in `next`.
    pub fn update(&mut self, next: &mut Stated<V, T>) -> RenderUpdateImpact {
        let another_track = !self.field.drawn.states_the_same(&next.drawn);
        // Asked before anything is taken over: the function is the render object's own.
        let impact = self.judge(
            self.field.reading(),
            Reading {
                value: &next.value,
                track: if another_track {
                    next.track()
                } else {
                    self.field.track()
                },
            },
        );
        std::mem::swap(&mut self.field.value, &mut next.value);
        if another_track {
            std::mem::swap(&mut self.field.drawn, &mut next.drawn);
        }
        impact
    }
}

/// Nothing is listened to: the field hears of the raster side alone.
impl<V, T, F> Watches for JudgedStated<'_, V, T, F>
where
    V: PartialEq,
    T: Settles,
    F: Fn(Reading<'_, V, T>, Reading<'_, V, T>) -> RenderUpdateImpact,
{
    fn listen(&mut self, _: &LocalRenderInvalidationHandle) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn silence(&mut self, _: &mut FirstPanic) {}

    fn settle(&mut self, at: TrackTime, sampling: &mut Sampling) -> RenderUpdateImpact {
        let judged = sampling.failure.contain(|| {
            self.field.track()?.is_settled(at).then(|| {
                let shown = self.field.reading();
                let next = Reading {
                    track: None,
                    ..shown
                };
                self.judge(shown, next)
            })
        });
        let Some(Some(impact)) = judged else {
            return RenderUpdateImpact::NONE;
        };
        self.field.drawn.settle();
        impact
    }
}
