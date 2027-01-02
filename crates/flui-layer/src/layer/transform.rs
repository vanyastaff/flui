//! `TransformLayer`: transforms its subtree by a 4×4 matrix, and states whether the matrix is
//! moving (ADR-0425 §2).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};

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
pub enum TransformMotion {
    /// The transform holds its value: content snaps to the device grid through it.
    #[default]
    AtRest,
    /// A run or a gesture holds the transform: content snaps as if it were the identity.
    Moving,
}

impl TransformMotion {
    /// [`Moving`](Self::Moving) when `moving`, [`AtRest`](Self::AtRest) otherwise.
    #[inline]
    #[must_use]
    pub const fn when(moving: bool) -> Self {
        if moving { Self::Moving } else { Self::AtRest }
    }
}

#[derive(Clone)]
enum StoredTransform {
    /// 2D affine matrix `[m0, m1, m4, m5, m12, m13]` with Z and W identity.
    /// Covers 2D translations, scales, rotations and shears inline with zero heap allocation.
    Affine2d {
        coeffs: [f64; 6],
        motion: TransformMotion,
    },
    /// General 4x4 3D or perspective matrix.
    Full {
        full_transform: Arc<FullTransform>,
        motion: TransformMotion,
    },
}

/// A matrix that is not one of the plane, and what the layer holds.
#[derive(Clone, Copy, PartialEq)]
struct FullTransform {
    matrix: Matrix4,
    extent: Option<Rect>,
}

impl StoredTransform {
    #[inline]
    fn new(transform: Matrix4, motion: TransformMotion) -> Self {
        let m = &transform.m;
        if m[2] == 0.0
            && m[3] == 0.0
            && m[6] == 0.0
            && m[7] == 0.0
            && m[8] == 0.0
            && m[9] == 0.0
            && m[10] == 1.0
            && m[11] == 0.0
            && m[14] == 0.0
            && m[15] == 1.0
        {
            Self::Affine2d {
                coeffs: [m[0], m[1], m[4], m[5], m[12], m[13]],
                motion,
            }
        } else {
            Self::Full {
                full_transform: Arc::new(FullTransform {
                    matrix: transform,
                    extent: None,
                }),
                motion,
            }
        }
    }

    #[inline]
    fn matrix(&self) -> Matrix4 {
        match self {
            Self::Affine2d {
                coeffs: [m0, m1, m4, m5, m12, m13],
                ..
            } => Matrix4 {
                m: [
                    *m0, *m1, 0.0, 0.0, *m4, *m5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, *m12, *m13, 0.0,
                    1.0,
                ],
            },
            Self::Full { full_transform, .. } => full_transform.matrix,
        }
    }

    #[inline]
    const fn motion(&self) -> TransformMotion {
        match self {
            Self::Affine2d { motion, .. } | Self::Full { motion, .. } => *motion,
        }
    }
}

/// Layer that applies a full matrix transformation to its children, with the
/// [`TransformMotion`] its driver states.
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
/// Equality compares the motion, the track, the matrix under it and the box it [holds](Self::holding).
///
/// A layer stated with [`tracked`](Self::tracked) carries the whole motion of its matrix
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
/// use flui_layer::{TransformMotion, TransformLayer};
/// use flui_foundation::geometry::Matrix4;
///
/// // A rotation that holds its value (45 degrees).
/// let layer = TransformLayer::rotation(PI / 4.0);
/// assert_eq!(layer.motion(), TransformMotion::AtRest);
///
/// // A translation a running animation drives.
/// let matrix = Matrix4::translation(100.0, 50.0, 0.0);
/// let layer = TransformLayer::moving(matrix);
/// assert_eq!(layer.motion(), TransformMotion::Moving);
/// ```
#[derive(Clone)]
pub struct TransformLayer {
    /// The matrix, inside the track's where there is one.
    stored: StoredTransform,
    /// The motion over the matrix. Shared: a clone of the layer points at the same track.
    track: Option<Arc<TransformTrack>>,
}

#[expect(
    clippy::missing_fields_in_debug,
    reason = "Debug shows the matrix, motion and extent that StoredTransform encodes"
)]
impl std::fmt::Debug for TransformLayer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransformLayer")
            .field("transform", &self.transform())
            .field("motion", &self.motion())
            .field("extent", &self.extent())
            .field("track", &self.track)
            .finish()
    }
}

impl PartialEq for TransformLayer {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.motion() == other.motion()
            && self.track == other.track
            // Not the matrices at rest: a scale that rests at nothing makes every base one.
            && self.base() == other.base()
            && self.extent() == other.extent()
    }
}

/// Inline 2D affine representation plus motion and optional track fits in one 64-byte cache line.
const _: () = assert!(size_of::<TransformLayer>() <= 64);

impl TransformLayer {
    /// Transforms the subtree by `transform`, which holds its value.
    #[inline]
    #[must_use]
    pub fn at_rest(transform: Matrix4) -> Self {
        Self {
            stored: StoredTransform::new(transform, TransformMotion::AtRest),
            track: None,
        }
    }

    /// Transforms the subtree by `transform`, which a run or a gesture is changing.
    #[inline]
    #[must_use]
    pub fn moving(transform: Matrix4) -> Self {
        Self {
            stored: StoredTransform::new(transform, TransformMotion::Moving),
            track: None,
        }
    }

    /// Transforms the subtree by `base` and then by `track`, a motion in the layer's parent's
    /// space (ADR-0439 §2). The layer's [`transform`](Self::transform) is the matrix it comes to
    /// rest at, `base` under the track's resting matrix, and its [`motion`](Self::motion) is moving.
    /// A scroll ([`TransformTrack::scrolled`]) comes to rest nowhere: its `transform` is `base`, where
    /// the content was laid out, and it is at rest at every time, since it goes by whole device pixels.
    /// [`sample`](Self::sample) answers both at a time. A track given as an `Arc` is shared, so a render
    /// object states the one it holds again without allocating.
    #[must_use]
    pub fn tracked(base: Matrix4, track: impl Into<Arc<TransformTrack>>) -> Self {
        let track = track.into();
        Self {
            stored: StoredTransform::new(base, TransformMotion::when(!track.is_on_grid())),
            track: Some(track),
        }
    }

    /// The same, stating the box of what the layer holds, in the space inside its matrix.
    ///
    /// The raster side draws what stands under a camera into a texture of its own, as large as the
    /// camera shows it. With the box that is judged where the box shows, and without it over all the
    /// window shows of the plane, up to where the plane comes nearest (ADR-0437 §2). What reaches
    /// past the box is drawn too, at the scale the box asks for: past a near edge it is less sharp than
    /// it would be alone. A box that is empty, not finite or out of sight is as none.
    ///
    /// A change of the box is a change of the layer, so the texture has one scale. A layer whose own
    /// matrix has no perspective row keeps no box.
    #[must_use]
    pub fn holding(mut self, extent: Rect) -> Self {
        if let StoredTransform::Full { full_transform, .. } = &mut self.stored
            && full_transform.matrix.has_perspective_row()
        {
            Arc::make_mut(full_transform).extent = extent.is_finite().then_some(extent);
        }
        self
    }

    /// The box stated with [`holding`](Self::holding).
    #[inline]
    #[must_use]
    pub fn extent(&self) -> Option<Rect> {
        match &self.stored {
            StoredTransform::Affine2d { .. } => None,
            StoredTransform::Full { full_transform, .. } => full_transform.extent,
        }
    }

    /// The track the layer's matrix follows, `None` for a layer that states its matrix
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
    pub fn sample(&self, at: TrackTime) -> (Matrix4, TransformMotion) {
        let base = self.stored.matrix();
        match &self.track {
            None => (base, self.motion()),
            Some(track) => (
                track.over(base, at),
                TransformMotion::when(!track.is_on_grid() && !track.is_settled(at)),
            ),
        }
    }

    /// The matrix inside the track's; the layer's own without one.
    pub(crate) fn base(&self) -> Matrix4 {
        self.stored.matrix()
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

    /// The matrix applied to the subtree; for a tracked layer the one it comes to rest at.
    #[inline]
    #[must_use]
    pub fn transform(&self) -> Matrix4 {
        self.sample(TrackTime::REST).0
    }

    /// Whether a run or a gesture is changing the matrix.
    #[inline]
    #[must_use]
    pub const fn motion(&self) -> TransformMotion {
        self.stored.motion()
    }

    /// Whether the layer is the identity at every time: its matrix is, and no track moves it
    /// (the engine pushes no transform for it).
    #[inline]
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.track.is_none() && self.transform().is_identity()
    }

    /// `point` mapped through the matrix.
    #[inline]
    #[must_use]
    pub fn transform_point(&self, point: Point<f64>) -> Point<f64> {
        let (x, y) = self.transform().transform_point(point.x, point.y);
        Point::new(x, y)
    }

    /// The inverse of the matrix, with this layer's motion and no track; `None` when the
    /// matrix is singular.
    #[inline]
    #[must_use]
    pub fn try_inverse(&self) -> Option<TransformLayer> {
        let inverse = self.transform().try_inverse()?;
        Some(Self {
            stored: StoredTransform::new(inverse, self.motion()),
            track: None,
        })
    }
}

impl Default for TransformLayer {
    fn default() -> Self {
        Self::identity()
    }
}
