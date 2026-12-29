//! How ink a painter draws once moves until it rests.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, RRect};
use flui_layer::{MotionTrack, TrackTime, TransformTrack};
use flui_painting::paint::Clip;
use smallvec::SmallVec;

use crate::context::FragmentScope;
use crate::traits::PaintClip;

/// How ink drawn by [`CustomPaintContext::draw_in_motion`] moves: a transform and any number of
/// fades, each on a motion track (ADR-0439 §2), inside a rounded box that stands still.
///
/// The fades multiply, so a run that sets in and one that lets go are stated apart, each with its own
/// start. All of it is in the space of the painter's box.
///
/// ```rust
/// use std::time::Duration;
///
/// use flui_foundation::geometry::Point;
/// use flui_layer::{CubicBezier, CubicBezierTrack, TrackTime, TransformTrack};
/// use flui_rendering::delegates::InkMotion;
///
/// let (start, long, short) = (
///     TrackTime::from_nanos(0),
///     Duration::from_millis(200),
///     Duration::from_millis(75),
/// );
/// let grow = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, long, 0.3, 1.0)?;
/// let set_in = CubicBezierTrack::try_new(CubicBezier::LINEAR, start, short, 0.0, 1.0)?;
/// let motion = InkMotion::new()
///     .transformed(TransformTrack::scale(grow.into(), Point::new(40.0, 20.0)))
///     .faded(set_in.into());
/// assert_eq!(motion.settles_at(), start.saturating_add(long));
/// # Ok::<(), flui_layer::TrackError>(())
/// ```
///
/// [`CustomPaintContext::draw_in_motion`]: super::CustomPaintContext::draw_in_motion
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InkMotion {
    pub(super) clip: Option<RRect>,
    pub(super) fades: SmallVec<[Arc<MotionTrack>; 2]>,
    pub(super) transform: Option<Arc<TransformTrack>>,
}

impl InkMotion {
    /// Ink that stands still, for the methods below to move.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The ink moves by `track`, in place of the transform stated before.
    #[must_use]
    pub fn transformed(mut self, track: TransformTrack) -> Self {
        self.transform = Some(Arc::new(track));
        self
    }

    /// The ink is drawn at the alpha of `track`, held to `0.0..=1.0`, times that of the fades stated
    /// before, as one group.
    #[must_use]
    pub fn faded(mut self, track: MotionTrack) -> Self {
        self.fades.push(Arc::new(track));
        self
    }

    /// The ink shows inside `shape` alone, which does not move with it, in place of the shape
    /// stated before.
    #[must_use]
    pub fn clipped(mut self, shape: RRect) -> Self {
        self.clip = Some(shape);
        self
    }

    /// The first time from which the ink stands still.
    #[must_use]
    pub fn settles_at(&self) -> TrackTime {
        let fades = self.fades.iter().map(|fade| fade.settles_at());
        (self.transform.iter().map(|track| track.settles_at()))
            .chain(fades)
            .fold(TrackTime::ZERO, TrackTime::max)
    }

    /// Whether a track moves the ink at all.
    pub(super) fn is_tracked(&self) -> bool {
        self.transform.is_some() || !self.fades.is_empty()
    }

    /// The scopes the ink is recorded in, the outermost first. The clip is inside the fades: the
    /// engine puts an alpha into ink that a clip cuts, and takes a target for a group whose clip
    /// cuts it.
    pub(crate) fn scopes(&self) -> impl Iterator<Item = FragmentScope> {
        let fades = self.fades.iter().cloned().map(FragmentScope::Fade);
        let clip = self.clip.map(|rrect| {
            FragmentScope::Clip(PaintClip::RRect {
                rrect: rrect.into(),
                behavior: Clip::AntiAlias,
            })
        });
        let moves = self.transform.clone().map(FragmentScope::Move);
        fades.chain(clip).chain(moves)
    }

    /// The matrix the ink rests under.
    pub(super) fn matrix_at_rest(&self) -> Option<Matrix4> {
        (self.transform.as_ref()).map(|track| track.matrix_at(TrackTime::REST))
    }

    /// The alpha the ink rests at.
    pub(super) fn alpha_at_rest(&self) -> f64 {
        (self.fades.iter())
            .map(|fade| fade.evaluate(TrackTime::REST).value.clamp(0.0, 1.0))
            .product()
    }
}
