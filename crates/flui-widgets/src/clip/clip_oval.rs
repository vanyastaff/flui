//! [`ClipOval`] — clips its child to the oval inscribed in its bounds.

use flui_foundation::CreationSite;
use flui_foundation::geometry::Rect;
use flui_objects::{OvalClip, RenderClipOval};
use flui_painting::paint::Clip;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Clips its child to the axis-aligned oval inscribed in this widget's bounds
/// (a circle when the bounds are square — the common avatar case).
///
/// Layout is a pass-through; only painting is clipped. `clip_behavior` defaults
/// to [`Clip::AntiAlias`] (smooth edges).
#[derive(Clone, Debug)]
pub struct ClipOval {
    clip_behavior: Clip,
    clip_shape: Option<Rect>,
    child: Child,
    site: CreationSite,
}

impl Default for ClipOval {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ClipOval {
    /// Create an oval clip with the default `AntiAlias` behavior.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            clip_behavior: Clip::AntiAlias,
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

    /// The fixed ellipse to clip to: the one inscribed in `bounds`.
    ///
    /// Without it the clip is the ellipse inscribed in the widget's whole box.
    /// See [`ClipRect::clipper`](crate::ClipRect::clipper) for why this is a
    /// value rather than a callback.
    #[must_use]
    pub fn clipper(mut self, bounds: Rect) -> Self {
        self.clip_shape = Some(bounds);
        self
    }

    /// Set the clipped child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for ClipOval {
    type Protocol = BoxProtocol;
    type Render = RenderClipOval;

    fn configure(&self, _: &RenderObjectContext<'_>, _: Option<&RenderClipOval>) -> RenderClipOval {
        RenderClipOval::of(OvalClip(self.clip_shape), self.clip_behavior)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ClipOval, site = site);
