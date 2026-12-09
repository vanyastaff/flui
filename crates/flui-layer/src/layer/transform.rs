//! `TransformLayer`: transforms its subtree by a 4×4 matrix, and states whether the matrix is
//! moving (ADR-0425 §2).

use flui_foundation::geometry::{Matrix4, Point};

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
/// Equality compares the motion with the matrix.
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
}

/// The motion adds one word to the matrix (ADR-0425, "Targets").
const _: () = assert!(size_of::<TransformLayer>() <= size_of::<Matrix4>() + 8);

impl TransformLayer {
    /// Transforms the subtree by `transform`, which holds its value.
    #[inline]
    #[must_use]
    pub const fn at_rest(transform: Matrix4) -> Self {
        Self {
            transform,
            motion: Motion::AtRest,
        }
    }

    /// Transforms the subtree by `transform`, which a run or a gesture is changing.
    #[inline]
    #[must_use]
    pub const fn moving(transform: Matrix4) -> Self {
        Self {
            transform,
            motion: Motion::Moving,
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

    /// Whether the matrix is the identity (the engine pushes no transform for it).
    #[inline]
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.transform.is_identity()
    }

    /// `point` mapped through the matrix.
    #[inline]
    #[must_use]
    pub fn transform_point(&self, point: Point<f64>) -> Point<f64> {
        let (x, y) = self.transform.transform_point(point.x, point.y);
        Point::new(x, y)
    }

    /// The inverse, with this layer's motion; `None` when the matrix is singular.
    #[inline]
    #[must_use]
    pub fn try_inverse(&self) -> Option<TransformLayer> {
        let inverse = self.transform.try_inverse()?;
        Some(Self {
            transform: inverse,
            motion: self.motion,
        })
    }
}

impl Default for TransformLayer {
    fn default() -> Self {
        Self::identity()
    }
}
