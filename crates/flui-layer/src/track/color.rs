//! The motion of a colour.

use std::sync::Arc;

use flui_painting::styling::{Color, PremultipliedOklab};

use super::{MotionTrack, TrackTime};

/// A colour whose four components in premultiplied Oklab each follow a motion track of their own
/// (ADR-0439 §2): the space colours are mixed in elsewhere, so a fade to transparent keeps the hue
/// of the end that is seen.
///
/// Tracks of one run, stated with one start and one spring or curve, are one motion of the colour;
/// a new target taken midway keeps the speed of every component.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_layer::{ColorTrack, CubicBezier, CubicBezierTrack, TrackTime};
/// use flui_painting::styling::Color;
///
/// let start = TrackTime::from_nanos(0);
/// let length = Duration::from_millis(100);
/// let (from, to) = (Color::BLACK, Color::WHITE);
/// let ends = [from, to].map(Color::to_premultiplied_oklab);
/// let run = |from: f32, to: f32| {
///     let (from, to) = (f64::from(from), f64::from(to));
///     CubicBezierTrack::try_new(CubicBezier::LINEAR, start, length, from, to).map(Into::into)
/// };
/// let lightens = ColorTrack::new([
///     run(ends[0].l, ends[1].l)?,
///     run(ends[0].a, ends[1].a)?,
///     run(ends[0].b, ends[1].b)?,
///     run(ends[0].alpha, ends[1].alpha)?,
/// ]);
///
/// let half = lightens.color_at(start.saturating_add(length / 2));
/// assert!((half.to_premultiplied_oklab().l - 0.5).abs() < 1e-3);
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ColorTrack(Arc<[MotionTrack; 4]>);

impl ColorTrack {
    /// A colour of the components `[l, a, b, alpha]` of a [`PremultipliedOklab`].
    #[must_use]
    pub fn new(components: [MotionTrack; 4]) -> Self {
        Self(Arc::new(components))
    }

    /// The track of each component, in the order [`Self::new`] takes them.
    #[must_use]
    pub fn components(&self) -> &[MotionTrack; 4] {
        &self.0
    }

    /// The colour at `at`.
    #[must_use]
    pub fn color_at(&self, at: TrackTime) -> Color {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "f32 is the precision of colour math (ADR-0098 §2)"
        )]
        let [l, a, b, alpha] = self
            .0
            .each_ref()
            .map(|component| component.evaluate(at).value as f32);
        Color::from_premultiplied_oklab(PremultipliedOklab { l, a, b, alpha })
    }

    /// The first time from which the colour stands still.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        (self.0.iter())
            .map(MotionTrack::settles_at)
            .fold(TrackTime::ZERO, TrackTime::max)
    }
}
