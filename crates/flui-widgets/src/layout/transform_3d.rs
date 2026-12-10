//! [`Transform3d`]: turns its live child about the X, Y and Z axes under a perspective camera
//! (ADR-0436 §1).

use flui_foundation::CreationSite;
use flui_foundation::geometry::Matrix4;
use flui_objects::RenderTransform;
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::Motion;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

use crate::Directionality;

/// Turns its child in 3D about its centre and draws it in perspective, the child still live: its
/// text, caret, input method, semantics and composited layers stay what they are flat
/// (ADR-0436 §1).
///
/// The matrix is `perspective(d) · Rx · Ry · Rz` about the [`alignment`](Self::alignment) pivot,
/// the centre by default: a point turns about Z first, then Y, then X, then the camera divides it
/// by `w = 1 - z / d`, as CSS's `perspective(d) rotateX() rotateY() rotateZ()` and Compose's
/// `graphicsLayer { cameraDistance }` do. Screen `y` points down and `z` toward the viewer, so a
/// positive [`rotation_y`](Self::rotation_y) turns the right edge away and a positive
/// [`rotation_x`](Self::rotation_x) turns the bottom edge toward the viewer. Backed by
/// `RenderTransform`, so layout ignores the turn and a pointer is mapped onto the child's plane by
/// the inverse matrix (`Matrix4::unproject_to_plane`).
///
/// A child turned past 90 degrees shows its back: it still paints and hit-tests, mirrored, as
/// Flutter's `Transform` and CSS's default `backface-visibility: visible` do.
///
/// A point of the child at or behind the camera (`z >= d`, a child wider than twice the distance
/// turned far enough) is hit by no pointer: the inverse refuses `w <= 0`. The GPU engine does not
/// yet draw a transform with a perspective row or a turn about X or Y: such a frame is refused
/// (`docs/gaps.md`, "A projective transform refuses the GPU frame"), so until that entry closes
/// the widget draws on the headless and test hosts only.
#[derive(Clone, Debug)]
pub struct Transform3d {
    rotation_x: f64,
    rotation_y: f64,
    rotation_z: f64,
    perspective: Option<f64>,
    alignment: AlignmentGeometry,
    motion: Motion,
    child: Child,
    site: CreationSite,
}

impl Transform3d {
    /// No turn and no perspective, pivoting about the centre.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            rotation_x: 0.0,
            rotation_y: 0.0,
            rotation_z: 0.0,
            perspective: None,
            alignment: AlignmentGeometry::from(Alignment::CENTER),
            motion: Motion::AtRest,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Turns the child by `radians` about the horizontal axis through the pivot; positive turns
    /// the bottom edge toward the viewer.
    #[must_use]
    pub const fn rotation_x(mut self, radians: f64) -> Self {
        self.rotation_x = radians;
        self
    }

    /// Turns the child by `radians` about the vertical axis through the pivot; positive turns
    /// the right edge away from the viewer.
    #[must_use]
    pub const fn rotation_y(mut self, radians: f64) -> Self {
        self.rotation_y = radians;
        self
    }

    /// Turns the child by `radians` in its own plane, about the pivot.
    #[must_use]
    pub const fn rotation_z(mut self, radians: f64) -> Self {
        self.rotation_z = radians;
        self
    }

    /// Places the camera `distance` logical pixels in front of the child's plane, so the parts
    /// turned toward it grow and the parts turned away shrink. A distance that is not finite and
    /// positive sets no camera: the turn is then drawn without foreshortening.
    #[must_use]
    pub const fn perspective(mut self, distance: f64) -> Self {
        self.perspective = if distance.is_finite() && distance > 0.0 {
            Some(distance)
        } else {
            None
        };
        self
    }

    /// Sets the pivot the turn is about, relative to the child's size; the centre by default. An
    /// [`AlignmentDirectional`](flui_painting::AlignmentDirectional) resolves against the ambient
    /// [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = alignment.into();
        self
    }

    /// States whether a run or a gesture is changing the turn; [`Motion::AtRest`] by default
    /// (ADR-0425 §2). A card turned by an animation states `Motion::when(animation.is_animating())`.
    #[must_use]
    pub const fn motion(mut self, motion: Motion) -> Self {
        self.motion = motion;
        self
    }

    /// Sets the turned child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The matrix about the pivot, `perspective(d) · Rx · Ry · Rz`: the camera's row is the
    /// identity's with `-1 / d` where `w` reads `z` (column 2, row 3), the identity when no
    /// camera is set.
    #[must_use]
    pub fn matrix(&self) -> Matrix4 {
        let turn = Matrix4::rotation_x(self.rotation_x)
            * Matrix4::rotation_y(self.rotation_y)
            * Matrix4::rotation_z(self.rotation_z);
        match self.perspective {
            Some(distance) => camera(distance) * turn,
            None => turn,
        }
    }

    fn resolved_alignment(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Alignment {
        Directionality::resolve_alignment(ctx, self.alignment)
    }
}

impl Default for Transform3d {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

/// The camera `distance` logical pixels in front of the plane: `w = 1 - z / distance`.
fn camera(distance: f64) -> Matrix4 {
    Matrix4::new(
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
        -1.0 / distance,
        0.0,
        0.0,
        0.0,
        1.0,
    )
}

impl RenderView for Transform3d {
    type Protocol = BoxProtocol;
    type RenderObject = RenderTransform;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        let mut render_object =
            RenderTransform::new(self.matrix()).with_alignment(self.resolved_alignment(ctx));
        let _ = render_object.set_motion(self.motion);
        render_object
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_transform(self.matrix())
            | render_object.set_alignment(Some(self.resolved_alignment(ctx)))
            | render_object.set_motion(self.motion)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Transform3d, site = site);
