//! `RenderTransform`: shows a single child through a matrix.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderUpdateImpact;
use flui_rendering::layout::{Hooks, Pose, Render, RenderConfig, Through};
use flui_rendering::traits::{PaintTransform, TransformMotion};

/// A render object that shows its child through a matrix: the picture, the coordinates and, unless
/// [`with_transform_hit_tests`](Self::with_transform_hit_tests) says otherwise, the hits follow it,
/// and the layout does not.
///
/// The matrix is taken about a pivot, the sum of an [alignment](Self::with_alignment) in the size
/// of the child and an [origin](Self::with_origin) in logical pixels. [`new`](Self::new) has
/// neither, so its matrix is about the top left; [`scale`](Self::scale) and
/// [`rotation`](Self::rotation) are about the centre.
///
/// A translation at rest moves its child without a layer; any other matrix, and a translation in
/// motion, is a layer, so a new matrix replays the child instead of painting it again. A matrix
/// that follows an animation is [`RenderAnimatedTransform`](crate::RenderAnimatedTransform)'s.
///
/// ```
/// use flui_foundation::geometry::Matrix4;
/// use flui_objects::RenderTransform;
///
/// // Scale to 50%
/// let scaled = RenderTransform::scale(0.5, 0.5);
///
/// // Rotate 45 degrees around the centre
/// let rotated = RenderTransform::rotation(std::f64::consts::PI / 4.0);
///
/// let custom = RenderTransform::new(Matrix4::IDENTITY);
/// assert_eq!(*custom.transform(), Matrix4::IDENTITY);
/// assert_ne!(*scaled.transform(), *rotated.transform());
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderTransform {
    #[affects(by = view_change)]
    view: ShownThrough,
    // A hit test reads it as it asks.
    #[affects(none)]
    transform_hit_tests: bool,
}

/// The matrix, its pivot and whether it is under way, which decide together where the child is
/// shown and whether a layer carries it.
#[derive(Debug, Clone, Default)]
struct ShownThrough {
    /// Shared with the view that states it.
    matrix: Arc<Matrix4>,
    motion: TransformMotion,
    /// `None` is the absence of the term, as [`Alignment::TOP_LEFT`] is in effect.
    alignment: Option<Alignment>,
    origin: Option<Offset>,
}

impl ShownThrough {
    /// The matrix about the top left, which is carried by a layer where the one about the pivot is
    /// ([`PaintTransform::needs_layer`]): a configuration knows no size.
    fn about_corner(&self) -> PaintTransform {
        PaintTransform::new(*self.matrix, self.motion)
    }

    /// The matrix about the pivot in a box of `size`.
    fn over(&self, size: Size) -> PaintTransform {
        let aligned = self
            .alignment
            .map_or(Offset::ZERO, |alignment| alignment.along_size(size));
        let pivot = aligned + self.origin.unwrap_or(Offset::ZERO);
        PaintTransform::new(about_pivot(*self.matrix, pivot), self.motion)
    }
}

/// `matrix` taken about `pivot`.
pub(crate) fn about_pivot(matrix: Matrix4, pivot: Offset) -> Matrix4 {
    Matrix4::translation(pivot.dx, pivot.dy, 0.0)
        * matrix
        * Matrix4::translation(-pivot.dx, -pivot.dy, 0.0)
}

fn view_change(shown: &ShownThrough, next: &ShownThrough) -> RenderUpdateImpact {
    let is_moved = shown.matrix != next.matrix
        || shown.alignment != next.alignment
        || shown.origin != next.origin;
    transform_change(
        Some(&shown.about_corner().into()),
        Some(&next.about_corner().into()),
        is_moved,
    )
}

/// What a box marks when the transform it is shown through changes from `shown` to `next`, where
/// `is_moved` says whether it stands elsewhere: a layer that is there before and after is patched;
/// one that comes or goes, and a move without a layer, are a paint. Semantics and coordinates follow
/// the place alone.
pub(crate) fn transform_change(
    shown: Option<&Pose>,
    next: Option<&Pose>,
    is_moved: bool,
) -> RenderUpdateImpact {
    let has_layer = |through: Option<&Pose>| through.is_some_and(Pose::needs_layer);
    let motion = |through: Option<&Pose>| through.map(|it| it.transform().motion());
    let picture = match (has_layer(shown), has_layer(next)) {
        (true, true) if is_moved || motion(shown) != motion(next) => {
            RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        }
        (true, true) => RenderUpdateImpact::NONE,
        (false, false) if !is_moved => RenderUpdateImpact::NONE,
        _ => RenderUpdateImpact::PAINT,
    };
    if is_moved {
        picture | RenderUpdateImpact::SEMANTICS
    } else {
        picture
    }
}

impl RenderTransform {
    /// Shows the child through `matrix`, about the top left corner.
    #[must_use]
    pub fn new(matrix: impl Into<Arc<Matrix4>>) -> Self {
        Self {
            view: ShownThrough {
                matrix: matrix.into(),
                ..ShownThrough::default()
            },
            transform_hit_tests: true,
        }
    }

    /// Shows the child where it lies.
    #[must_use]
    pub fn identity() -> Self {
        Self::new(Matrix4::IDENTITY)
    }

    /// Moves the child by `x` and `y`.
    #[must_use]
    pub fn translate(x: f64, y: f64) -> Self {
        Self::new(Matrix4::translation(x, y, 0.0))
    }

    /// Scales the child about its centre.
    #[must_use]
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self::new(Matrix4::scaling(sx, sy, 1.0)).with_alignment(Alignment::CENTER)
    }

    /// Scales both axes of the child about its centre.
    #[must_use]
    pub fn uniform_scale(scale: f64) -> Self {
        Self::scale(scale, scale)
    }

    /// Turns the child by `radians` in its plane, about its centre.
    #[must_use]
    pub fn rotation(radians: f64) -> Self {
        Self::new(Matrix4::rotation_z(radians)).with_alignment(Alignment::CENTER)
    }

    /// As [`rotation`](Self::rotation), in degrees.
    #[must_use]
    pub fn rotation_degrees(degrees: f64) -> Self {
        Self::rotation(degrees.to_radians())
    }

    /// The same about the point `alignment` says in the size of the child, to which an
    /// [origin](Self::with_origin) is added.
    #[must_use]
    pub fn with_alignment(mut self, alignment: impl Into<Option<Alignment>>) -> Self {
        self.view.alignment = alignment.into();
        self
    }

    /// The same about a point `origin` away from what the [alignment](Self::with_alignment) says,
    /// or from the top left without one.
    #[must_use]
    pub fn with_origin(mut self, origin: impl Into<Option<Offset>>) -> Self {
        self.view.origin = origin.into();
        self
    }

    /// The same with what is changing the matrix: a run or a gesture, or nothing
    /// ([`TransformMotion::AtRest`], the default; ADR-0425 §2).
    #[must_use]
    pub const fn with_motion(mut self, motion: TransformMotion) -> Self {
        self.view.motion = motion;
        self
    }

    /// Whether the child is hit where it is shown, as it is by default, or where it was laid out:
    /// what a decorative transform wants, so that the moved pixels do not move the touch target.
    /// The picture and the coordinates follow the matrix either way.
    #[must_use]
    pub const fn with_transform_hit_tests(mut self, follow: bool) -> Self {
        self.transform_hit_tests = follow;
        self
    }

    /// The matrix, without its pivot.
    #[must_use]
    pub fn transform(&self) -> &Matrix4 {
        &self.view.matrix
    }

    /// The alignment of the pivot, or `None` where it has no such term.
    #[must_use]
    pub const fn alignment(&self) -> Option<Alignment> {
        self.view.alignment
    }

    /// The explicit part of the pivot, if set.
    #[must_use]
    pub const fn origin(&self) -> Option<Offset> {
        self.view.origin
    }

    /// Whether the child is hit where it is shown.
    #[must_use]
    pub const fn transform_hit_tests(&self) -> bool {
        self.transform_hit_tests
    }
}

impl Default for RenderTransform {
    fn default() -> Self {
        Self::identity()
    }
}

impl Inspect for RenderTransform {
    fn kind(&self) -> &'static str {
        "RenderTransform"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("transform", self.transform());
        if let Some(alignment) = &self.view.alignment {
            out.field("alignment", alignment).unit(Unit::Fraction);
        }
        out.field("origin", &self.view.origin).unit(Unit::LogicalPx);
    }
}

impl Render for RenderTransform {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|shown| {
            let pose = Pose::from(shown.node.view.over(shown.size));
            Some(pose.hits_follow(shown.node.transform_hit_tests))
        })
        // The child alone is hit, and it may be shown outside the box: a child scaled to twice its
        // size is hit across all of it.
        .bounds_no_hits();
}
