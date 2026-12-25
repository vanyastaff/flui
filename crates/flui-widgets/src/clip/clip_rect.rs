//! [`ClipRect`] — clips its child to its own rectangular bounds.

use flui_foundation::CreationSite;
use flui_foundation::geometry::Rect;
use flui_objects::{RectClip, RenderClipRect};
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Clips its child to this widget's rectangular bounds.
///
/// Layout is a pass-through; only painting is clipped. `clip_behavior` defaults
/// to [`Clip::HardEdge`].
#[derive(Clone, Debug)]
pub struct ClipRect {
    clip_behavior: Clip,
    clip_shape: Option<Rect<f64>>,
    child: Child,
    site: CreationSite,
}

impl Default for ClipRect {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ClipRect {
    /// Create a rectangular clip with the default `HardEdge` behavior.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            clip_behavior: Clip::HardEdge,
            clip_shape: None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Set the clip behavior (anti-aliasing / save-layer policy).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// The fixed rectangle to clip to, in the widget's own coordinates.
    ///
    /// Without it the clip is the widget's whole box. This is a value compared
    /// with `==`, not a callback with a hand-written re-clip predicate. A shape
    /// that depends on the size is a [`ClipShape`](flui_objects::ClipShape) of
    /// your own, or a [`ClipPath`](crate::ClipPath).
    #[must_use]
    pub fn clipper(mut self, shape: Rect<f64>) -> Self {
        self.clip_shape = Some(shape);
        self
    }

    /// Set the clipped child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for ClipRect {
    type Protocol = BoxProtocol;
    type Render = RenderClipRect;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderClipRect>) -> RenderClipRect {
        RenderClipRect::of(RectClip(self.clip_shape), self.clip_behavior)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ClipRect, site = site);
