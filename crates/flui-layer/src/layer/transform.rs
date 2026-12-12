//! `TransformLayer`: transforms its subtree by a 4×4 matrix, and states whether the matrix is
//! moving (ADR-0425 §2).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point};

use crate::track::{TrackTime, TransformTrack};

/// Whether a transform is part of the frame its content snaps in (ADR-0425 §2).
///
/// The driver of a transform states it: a run or a gesture that changes the matrix makes it
/// [`Moving`](Self::Moving), and a matrix that holds its value is [`AtRest`](Self::AtRest).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[expect(
    clippy::exhaustive_enums,
    reason = "ADR-0425 §2: the engine handles both and a third state would be a third snapping rule"
)]
pub enum Motion {
    /// The transform holds its value: content snaps to the device grid through it.
    #[default]
    AtRest,
    /// A run or a gesture holds the transform: content snaps as if it were the identity.
    Moving,
}

impl Motion {
    /// [`Moving`](Self::Moving) when `moving`, [`AtRest`](Self::AtRest) otherwise.
    #[inline]
    #[must_use]
    pub const fn when(moving: bool) -> Self {
        if moving { Self::Moving } else { Self::AtRest }
    }
}

/// Layer that applies a full matrix transformation to its children, with the
/// [`Motion`] its driver states.
///
/// Unlike `OffsetLayer` which only supports translation, `TransformLayer`
/// supports the full range of affine and perspective transformations:
/// - Translation
/// - Rotation
/// - Scaling
/// - Skewing
/// - Perspective
///
/// No constructor takes a bare matrix: [`at_rest`](Self::at_rest) and
/// [`moving`](Self::moving) each state the motion, and the named shapes
/// ([`identity`](Self::identity), [`translation`](Self::translation),
/// [`rotation`](Self::rotation), [`scale`](Self::scale)) are at rest.
/// Equality compares the motion and the track with the matrix.
///
/// A layer stated with [`tracked`](Self::tracked) carries the whole motion of its translation
/// (ADR-0439 §2): its matrix is the one it comes to rest at, and [`sample`](Self::sample)
/// answers the matrix it shows at a time.
///
/// # Performance
///
/// `TransformLayer` is more expensive than `OffsetLayer`. Use `OffsetLayer`
/// when only translation is needed.
///
/// # Example
///
/// ```rust
/// use std::f64::consts::PI;
///
/// use flui_layer::{Motion, TransformLayer};
/// use flui_foundation::geometry::Matrix4;
///
/// // A rotation that holds its value (45 degrees).
/// let layer = TransformLayer::rotation(PI / 4.0);
/// assert_eq!(layer.motion(), Motion::AtRest);
///
/// // A translation a running animation drives.
/// let matrix = Matrix4::translation(100.0, 50.0, 0.0);
/// let layer = TransformLayer::moving(matrix);
/// assert_eq!(layer.motion(), Motion::Moving);
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct TransformLayer {
    /// The transformation matrix.
    transform: Matrix4,
    /// Whether a run or a gesture is changing `transform`.
    motion: Motion,
    /// The translation's motion, for a layer whose matrix is where that motion rests. Shared:
    /// a clone of the layer points at the same track.
    track: Option<Arc<TransformTrack>>,
}

/// The motion and the track each add one word to the matrix (ADR-0425 and ADR-0439,
/// "Targets").
const _: () = assert!(size_of::<TransformLayer>() <= size_of::<Matrix4>() + 16);

impl TransformLayer {
    /// Transforms the subtree by `transform`, which holds its value.
    #[inline]
    #[must_use]
    pub const fn at_rest(transform: Matrix4) -> Self {
        Self {
            transform,
            motion: Motion::AtRest,
            track: None,
        }
    }

    /// Transforms the subtree by `transform`, which a run or a gesture is changing.
    #[inline]
    #[must_use]
    pub const fn moving(transform: Matrix4) -> Self {
        Self {
            transform,
            motion: Motion::Moving,
            track: None,
        }
    }

    /// Transforms the subtree by `base` moved along `track`, a translation in the layer's
    /// parent's space (ADR-0439 §2). The layer's [`transform`](Self::transform) is the matrix
    /// it comes to rest at, `base` translated by the track's resting offset, and its
    /// [`motion`](Self::motion) is moving; [`sample`](Self::sample) answers both at a time. A
    /// track given as an `Arc` is shared, so a render object states the one it holds again
    /// without allocating.
    #[must_use]
    pub fn tracked(base: Matrix4, track: impl Into<Arc<TransformTrack>>) -> Self {
        let track = Into::<Arc<TransformTrack>>::into(track);
        let rest = track.rest();
        Self {
            transform: Matrix4::translation(rest.dx, rest.dy, 0.0) * base,
            motion: Motion::Moving,
            track: Some(track),
        }
    }

    /// The track the layer's translation follows, `None` for a layer that states its matrix
    /// alone.
    #[inline]
    #[must_use]
    pub fn track(&self) -> Option<&TransformTrack> {
        self.track.as_deref()
    }

    /// The matrix the layer shows at `at` and whether it is moving then: the one read both
    /// the raster side, at a tick, and the hit test, at an event's time, take (ADR-0439 §2).
    /// A tracked layer is moving until its track settles and at rest on its resting matrix
    /// from then on; any other layer answers what it states, at every time. No allocation.
    #[must_use]
    pub fn sample(&self, at: TrackTime) -> (Matrix4, Motion) {
        match &self.track {
            None => (self.transform, self.motion),
            Some(track) if track.is_settled(at) => (self.transform, Motion::AtRest),
            Some(track) => {
                let (offset, rest) = (track.offset_at(at), track.rest());
                let ahead = Matrix4::translation(offset.dx - rest.dx, offset.dy - rest.dy, 0.0);
                (ahead * self.transform, Motion::Moving)
            }
        }
    }

    /// The identity transform, at rest.
    #[inline]
    #[must_use]
    pub fn identity() -> Self {
        Self::at_rest(Matrix4::identity())
    }

    /// A pure translation by `(dx, dy)` device pixels, at rest.
    #[inline]
    #[must_use]
    pub fn translation(dx: f64, dy: f64) -> Self {
        Self::at_rest(Matrix4::translation(dx, dy, 0.0))
    }

    /// A rotation about the Z axis by `angle` radians, at rest.
    #[inline]
    #[must_use]
    pub fn rotation(angle: f64) -> Self {
        Self::at_rest(Matrix4::rotation_z(angle))
    }

    /// A uniform scale by `s` about the origin, at rest.
    #[inline]
    #[must_use]
    pub fn scale(s: f64) -> Self {
        Self::at_rest(Matrix4::scaling(s, s, 1.0))
    }

    /// The matrix applied to the subtree.
    #[inline]
    #[must_use]
    pub const fn transform(&self) -> &Matrix4 {
        &self.transform
    }

    /// Whether a run or a gesture is changing the matrix.
    #[inline]
    #[must_use]
    pub const fn motion(&self) -> Motion {
        self.motion
    }

    /// Whether the layer is the identity at every time: its matrix is, and no track moves it
    /// (the engine pushes no transform for it).
    #[inline]
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.track.is_none() && self.transform.is_identity()
    }

    /// `point` mapped through the matrix.
    #[inline]
    #[must_use]
    pub fn transform_point(&self, point: Point<f64>) -> Point<f64> {
        let (x, y) = self.transform.transform_point(point.x, point.y);
        Point::new(x, y)
    }

    /// The inverse of the matrix, with this layer's motion and no track; `None` when the
    /// matrix is singular.
    #[inline]
    #[must_use]
    pub fn try_inverse(&self) -> Option<TransformLayer> {
        let inverse = self.transform.try_inverse()?;
        Some(Self {
            transform: inverse,
            motion: self.motion,
            track: None,
        })
    }
}

impl Default for TransformLayer {
    fn default() -> Self {
        Self::identity()
    }
}
