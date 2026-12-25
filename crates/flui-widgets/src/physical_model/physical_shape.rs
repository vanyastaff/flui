//! [`PhysicalShape`] — a shadow-casting, filled, arbitrary-path-clipped
//! surface around a single child.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::Size;
use flui_objects::{ClipSourceToken, RenderPhysicalShape};
use flui_painting::paint::{Clip, Path};
use flui_painting::styling::Color;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, IntoView, RenderObjectContext, RenderView, impl_render_view};

use crate::clip::{PathClipper, install_path_clipper, release_path_clipper};

/// A physical layer that clips its child to an arbitrary [`Path`] computed
/// from the child's laid-out size, casts a drop shadow at `elevation`, and
/// fills the shape with `color`.
///
/// Backed by [`RenderPhysicalShape`]
/// (`crates/flui-objects/src/proxy/physical_model.rs`) — the render object
/// already implements clip + `Canvas::draw_shadow` + fill; this widget is a
/// thin configuration wrapper over it. `create_render_object` /
/// `update_render_object` push every field on every call.
///
/// `clip_behavior` defaults to [`Clip::None`] — physical-model surfaces
/// don't clip by default, matching [`RenderPhysicalShape`]'s own default.
#[derive(Clone)]
pub struct PhysicalShape {
    clipper: PathClipper,
    clip_source_token: ClipSourceToken,
    clip_behavior: Clip,
    elevation: f64,
    color: Color,
    shadow_color: Color,
    child: Child,
    site: CreationSite,
}

impl PhysicalShape {
    /// Clips to the path returned by `clipper` for the laid-out size, filled
    /// with `color`, at the defaults `elevation: 0`,
    /// `clip_behavior: Clip::None`, opaque-black `shadow_color`.
    #[must_use]
    #[track_caller]
    pub fn new(clipper: impl Fn(Size) -> Path + 'static, color: Color) -> Self {
        Self {
            clipper: Rc::new(clipper),
            clip_source_token: ClipSourceToken::fresh(),
            clip_behavior: Clip::None,
            elevation: 0.0,
            color,
            shadow_color: Color::BLACK,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the clip behavior (anti-aliasing / save-layer policy).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Sets the elevation. Must be non-negative — the underlying render
    /// object debug-asserts this.
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = elevation;
        self
    }

    /// Sets the fill color.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }

    /// Sets the drop-shadow color, used only when `elevation != 0.0`.
    #[must_use]
    pub fn shadow_color(mut self, shadow_color: Color) -> Self {
        self.shadow_color = shadow_color;
        self
    }

    /// Sets the child painted on top of the surface. Without one the surface
    /// still casts its shadow and paints its fill over the smallest size its
    /// constraints allow.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl std::fmt::Debug for PhysicalShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PhysicalShape")
            .field("clip_behavior", &self.clip_behavior)
            .field("elevation", &self.elevation)
            .field("color", &self.color)
            .field("shadow_color", &self.shadow_color)
            .finish_non_exhaustive()
    }
}

impl RenderView for PhysicalShape {
    type Protocol = BoxProtocol;
    type RenderObject = RenderPhysicalShape;

    fn create_render_object(&self, ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderPhysicalShape::new(self.color)
            .with_path_clip(install_path_clipper(
                ctx,
                None,
                &self.clipper,
                &self.clip_source_token,
            ))
            .with_clip_behavior(self.clip_behavior)
            .with_elevation(self.elevation)
            .with_shadow_color(self.shadow_color)
    }

    fn update_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        let path = install_path_clipper(
            ctx,
            Some(render_object.path_clip()),
            &self.clipper,
            &self.clip_source_token,
        );
        render_object.set_path_clip(path)
            | render_object.set_clip_behavior(self.clip_behavior)
            | render_object.set_elevation(self.elevation)
            | render_object.set_color(self.color)
            | render_object.set_shadow_color(self.shadow_color)
    }

    fn did_unmount_render_object(
        &self,
        ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        release_path_clipper(ctx, render_object.path_clip());
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(PhysicalShape, site = site);
