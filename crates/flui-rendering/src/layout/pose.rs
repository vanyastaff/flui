//! How a whole box stands in its place.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset};
use flui_layer::{TrackTime, TransformTrack};

use crate::traits::{PaintEffects, PaintTransform};

/// How a whole box is shown, by [`Hooks::transform`](super::Hooks::transform): the matrix it rests
/// under, the track that draws its way there, and whether hits follow what is seen.
///
/// A [`PaintTransform`] alone is one, with no track and hit where it is seen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    transform: PaintTransform,
    track: Option<TransformTrack>,
    hits_follow: bool,
}

impl From<PaintTransform> for Pose {
    fn from(transform: PaintTransform) -> Self {
        Self {
            transform,
            track: None,
            hits_follow: true,
        }
    }
}

impl Pose {
    /// The same drawn by `track`, a motion in the coordinates of the box, in place of the matrix
    /// (ADR-0439 §2): the two are never multiplied together. The raster side samples it with no
    /// frame from this tree, and a hit test reads it at the time it asks about; the coordinates,
    /// which name no time, are those the track rests at.
    #[must_use]
    pub const fn drawn_by(mut self, track: Option<TransformTrack>) -> Self {
        self.track = track;
        self
    }

    /// Whether the box is hit where it is seen, or where the layout placed it. The picture and
    /// the coordinates follow the matrix either way.
    #[must_use]
    pub const fn hits_follow(mut self, follow: bool) -> Self {
        self.hits_follow = follow;
        self
    }

    /// Whether nothing of the box can be seen. A track that rests at nothing still shows it on
    /// its way there.
    pub(super) fn is_collapsed(&self) -> bool {
        self.track.is_none() && self.transform.is_collapsed()
    }

    /// The layer the box is drawn in, on `effects`; none for a plain move and a collapsed matrix.
    pub(super) fn drawn_on(&self, mut effects: PaintEffects) -> PaintEffects {
        if let Some(track) = self.track {
            effects.track = Some(Arc::new(track));
            effects
        } else if self.transform.needs_layer() {
            effects.with_transform(self.transform)
        } else {
            effects
        }
    }

    /// The move the box is drawn by without a layer.
    pub(super) fn own_move(&self) -> Option<Offset> {
        match self.track {
            Some(_) => None,
            None => self.transform.move_without_layer(),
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
