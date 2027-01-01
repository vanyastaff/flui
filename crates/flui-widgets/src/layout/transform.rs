//! [`Transform`] — applies a 2D/3D matrix transform to its child when painting.

use std::sync::Arc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::Matrix4;
use flui_foundation::geometry::Offset;
use flui_objects::RenderTransform;
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TransformMotion;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

use crate::Directionality;

/// Applies a [`Matrix4`] transform to its child before painting.
///
/// Backed by `RenderTransform`. The transform affects painting and hit-testing but not layout — the child
/// is laid out as if untransformed.
///
/// `alignment` depends on the constructor: [`new`](Self::new) has
/// none, so an [`origin`](Self::origin) set alone acts alone, while
/// [`scale`](Self::scale) and [`rotation`](Self::rotation) pivot about the
/// centre.
#[expect(
    clippy::struct_field_names,
    reason = "`transform` names the concept the struct wraps, like the field of the same name on `RenderTransform`"
)]
#[derive(Clone, Debug)]
pub struct Transform {
    /// Shared with the render object, which holds the same one.
    transform: Arc<Matrix4>,
    alignment: Option<AlignmentGeometry>,
    origin: Option<Offset>,
    transform_hit_tests: bool,
    motion: TransformMotion,
    child: Child,
    site: CreationSite,
}

impl Transform {
    /// Apply an arbitrary [`Matrix4`].
    #[track_caller]
    pub fn new(transform: Matrix4) -> Self {
        Self {
            transform: Arc::new(transform),
            alignment: None,
            origin: None,
            transform_hit_tests: true,
            motion: TransformMotion::AtRest,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Translate the child by `(x, y)` device pixels.
    #[track_caller]
    pub fn translate(x: f64, y: f64) -> Self {
        Self::new(Matrix4::translation(x, y, 0.0))
    }

    /// Scale the child by `(sx, sy)`, about its centre.
    #[track_caller]
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self::new(Matrix4::scaling(sx, sy, 1.0)).alignment(Alignment::CENTER)
    }

    /// Rotate the child by `radians` about the Z axis, about its centre.
    #[track_caller]
    pub fn rotation(radians: f64) -> Self {
        Self::new(Matrix4::rotation_z(radians)).alignment(Alignment::CENTER)
    }

    /// Sets the alignment of the transform's pivot, relative to the child's
    /// size. Combines additively with
    /// [`origin`](Self::origin) when both are set. An [`Alignment`] is absolute,
    /// an [`AlignmentDirectional`](flui_painting::AlignmentDirectional)
    /// resolves against the ambient [`Directionality`].
    #[must_use]
    pub fn alignment(mut self, alignment: impl Into<AlignmentGeometry>) -> Self {
        self.alignment = Some(alignment.into());
        self
    }

    /// Whether hit-testing goes through the transform. `true` by default.
    ///
    /// With `false` the child is hit where it was LAID OUT rather than where
    /// it paints — what a decorative transform wants, so the moved pixels do
    /// not move the touch target. Painting and the global coordinates a hit
    /// entry carries are unaffected either way.
    #[must_use]
    pub const fn transform_hit_tests(mut self, value: bool) -> Self {
        self.transform_hit_tests = value;
        self
    }

    /// States whether a run or a gesture is changing the matrix; [`TransformMotion::AtRest`] by
    /// default (ADR-0425 §2).
    ///
    /// A widget rebuilt per tick of an animation states
    /// `TransformMotion::when(animation.is_animating())` from the animation its builder listens to,
    /// so the frame after the run ends reads at rest. A moving translation is carried as a layer,
    /// which each later frame patches instead of repainting the subtree.
    #[must_use]
    pub const fn motion(mut self, motion: TransformMotion) -> Self {
        self.motion = motion;
        self
    }

    /// Sets an explicit pivot offset, on top of [`alignment`](Self::alignment)'s
    /// contribution.
    #[must_use]
    pub fn origin(mut self, origin: Offset) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Set the transformed child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for Transform {
    type Protocol = BoxProtocol;
    type Render = RenderTransform;

    fn configure(
        &self,
        ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderTransform>,
    ) -> RenderTransform {
        let alignment = self
            .alignment
            .map(|alignment| Directionality::resolve_alignment(ctx, alignment));
        RenderTransform::new(Arc::clone(&self.transform))
            .with_alignment(alignment)
            .with_origin(self.origin)
            .with_motion(self.motion)
            .with_transform_hit_tests(self.transform_hit_tests)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Transform, site = site);
