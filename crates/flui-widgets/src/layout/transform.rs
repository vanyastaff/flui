//! [`Transform`] — applies a 2D/3D matrix transform to its child when painting.

use flui_foundation::CreationSite;
use flui_foundation::geometry::Matrix4;
use flui_foundation::geometry::Offset;
use flui_objects::RenderTransform;
use flui_painting::{Alignment, AlignmentGeometry};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::Motion;
use flui_view::{Child, IntoView, RenderView, impl_render_view};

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
    transform: Matrix4,
    alignment: Option<AlignmentGeometry>,
    origin: Option<Offset>,
    transform_hit_tests: bool,
    motion: Motion,
    child: Child,
    site: CreationSite,
}

impl Transform {
    /// Apply an arbitrary [`Matrix4`].
    #[track_caller]
    pub fn new(transform: Matrix4) -> Self {
        Self {
            transform,
            alignment: None,
            origin: None,
            transform_hit_tests: true,
            motion: Motion::AtRest,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Translate the child by `(x, y)` device pixels.
    #[track_caller]
    pub fn translate(x: f64, y: f64) -> Self {
        Self::new(*RenderTransform::translate(x, y).transform())
    }

    /// Scale the child by `(sx, sy)`, about its centre.
    #[track_caller]
    pub fn scale(sx: f64, sy: f64) -> Self {
        Self::new(*RenderTransform::scale(sx, sy).transform()).alignment(Alignment::CENTER)
    }

    /// Rotate the child by `radians` about the Z axis, about its centre.
    #[track_caller]
    pub fn rotation(radians: f64) -> Self {
        Self::new(*RenderTransform::rotation(radians).transform()).alignment(Alignment::CENTER)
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

    /// States whether a run or a gesture is changing the matrix; [`Motion::AtRest`] by default
    /// (ADR-0425 §2).
    ///
    /// A widget rebuilt per tick of an animation states
    /// `Motion::when(animation.is_animating())` from the animation its builder listens to, so the
    /// frame after the run ends reads at rest. A moving translation is carried as a layer, which
    /// each later frame patches instead of repainting the subtree.
    #[must_use]
    pub const fn motion(mut self, motion: Motion) -> Self {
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

    /// The pivot alignment resolved against the ambient [`Directionality`].
    fn resolved_alignment(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Option<Alignment> {
        self.alignment
            .map(|alignment| Directionality::resolve_alignment(ctx, alignment))
    }

    fn build_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> RenderTransform {
        // Order is load-bearing: `RenderTransform::with_alignment` clears
        // `origin` back to `None` (it's a "set the pivot mode to alignment"
        // call, not a field-merge), so it must run BEFORE `with_origin`.
        // Reversing this — `.with_origin(..)` then `.with_alignment(..)` —
        // would silently drop any explicit `origin` this widget was given.
        let mut render_object = match self.resolved_alignment(ctx) {
            Some(alignment) => RenderTransform::new(self.transform).with_alignment(alignment),
            None => RenderTransform::new(self.transform),
        }
        .with_transform_hit_tests(self.transform_hit_tests);
        let _ = render_object.set_motion(self.motion);
        match self.origin {
            Some(origin) => render_object.with_origin(origin),
            None => render_object,
        }
    }
}

impl RenderView for Transform {
    type Protocol = BoxProtocol;
    type RenderObject = RenderTransform;

    fn create_render_object(&self, ctx: &flui_view::RenderObjectContext<'_>) -> Self::RenderObject {
        self.build_render_object(ctx)
    }

    fn update_render_object(
        &self,
        ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_transform(self.transform)
            | render_object.set_alignment(self.resolved_alignment(ctx))
            | render_object.set_origin(self.origin)
            | render_object.set_transform_hit_tests(self.transform_hit_tests)
            | render_object.set_motion(self.motion)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(Transform, site = site);
