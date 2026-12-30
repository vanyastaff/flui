//! How a whole box stands in its place.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{TrackTime, TransformTrack};

use crate::traits::{PaintEffects, PaintTransform};

/// How a whole box is shown, by [`Hooks::transform`](super::Hooks::transform): the matrix it rests
/// under, the track that draws its way there, and whether hits follow what is seen.
///
/// A [`PaintTransform`] alone is one, with no track and hit where it is seen.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    transform: PaintTransform,
    track: Option<Arc<TransformTrack>>,
    hits_follow: bool,
    keeps_layer: bool,
}

impl From<PaintTransform> for Pose {
    fn from(transform: PaintTransform) -> Self {
        Self {
            transform,
            track: None,
            hits_follow: true,
            keeps_layer: false,
        }
    }
}

impl Pose {
    /// The same drawn by `track`, a motion in the coordinates of the box, in place of the matrix
    /// (ADR-0439 §2): the two are never multiplied together. The raster side samples it with no
    /// frame from this tree, and a hit test reads it at the time it asks about; the coordinates,
    /// which name no time, are those the track rests at. It is shared with each layer it is stated in,
    /// so a hook that works one out keeps it: the pose of a box is asked several times a frame.
    #[must_use]
    pub fn drawn_by(mut self, track: Option<Arc<TransformTrack>>) -> Self {
        self.track = track;
        self
    }

    /// Whether the box is hit where it is seen, or where the layout placed it. The picture and
    /// the coordinates follow the matrix either way.
    #[must_use]
    pub fn hits_follow(mut self, follow: bool) -> Self {
        self.hits_follow = follow;
        self
    }

    /// The same with a layer for a plain move at rest too, for a box that is moved again and again by
    /// one that states no run, as a gesture that sets the value of an animation does: each move then
    /// patches the layer, where one without it is a paint. The identity has none still.
    #[must_use]
    pub fn keeps_layer(mut self) -> Self {
        self.keeps_layer = true;
        self
    }

    /// Whether the box is drawn in a layer of its own. A change of the pose between two that have one
    /// is a change of that layer; one that brings the layer or takes it away is a change of paint.
    #[must_use]
    pub fn needs_layer(&self) -> bool {
        self.track.is_some()
            || self.transform.needs_layer()
            || self.keeps_layer && PaintTransform::moving(*self.transform.matrix()).needs_layer()
    }

    /// The matrix the box rests under, and whether it is under way.
    #[must_use]
    pub const fn transform(&self) -> &PaintTransform {
        &self.transform
    }

    /// Whether nothing of the box can be seen. A track that rests at nothing still shows it on
    /// its way there.
    pub(super) fn is_collapsed(&self) -> bool {
        self.track.is_none() && self.transform.is_collapsed()
    }

    /// The layer the box is drawn in, on `effects`; none for a plain move and a collapsed matrix.
    pub(super) fn draw_on(&self, effects: &mut Option<PaintEffects>) {
        if let Some(track) = &self.track {
            effects.get_or_insert_with(|| PaintEffects::NONE).track = Some(Arc::clone(track));
        } else if self.needs_layer() {
            effects.get_or_insert_with(|| PaintEffects::NONE).transform = Some(self.transform);
        }
    }

    /// The move the box is drawn by without a layer.
    pub(super) fn own_move(&self) -> Option<Offset> {
        if self.needs_layer() {
            None
        } else {
            self.transform.move_without_layer()
        }
    }

    /// The matrix a query that names no time reads; `None` for one that is not finite, which would
    /// leave no coordinate below the box.
    pub(super) fn at_rest(&self) -> Option<Matrix4> {
        let matrix = self.matrix_at(TrackTime::REST);
        matrix
            .m
            .iter()
            .all(|entry| entry.is_finite())
            .then_some(matrix)
    }

    /// The matrix hits go through at `at`, a collapsed one included, which the walk refuses;
    /// `None` where they do not follow the picture.
    pub(super) fn hit_through(&self, at: TrackTime) -> Option<Matrix4> {
        self.hits_follow.then(|| self.matrix_at(at))
    }

    fn matrix_at(&self, at: TrackTime) -> Matrix4 {
        match &self.track {
            Some(track) => track.matrix_at(at),
            None => *self.transform.matrix(),
        }
    }
}
