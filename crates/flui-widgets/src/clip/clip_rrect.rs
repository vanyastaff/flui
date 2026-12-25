//! [`ClipRRect`] — clips its child to a rounded rectangle.

use flui_foundation::CreationSite;
use flui_foundation::geometry::Radius;
use flui_objects::{RRectClip, RenderClipRRect};
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Clips its child to a rounded rectangle whose corners follow `border_radius`.
///
/// Layout is a pass-through; only painting is clipped. `clip_behavior` defaults
/// to [`Clip::AntiAlias`] (smooth rounded
/// edges); `border_radius` defaults to zero (a sharp rectangle, i.e. a plain
/// `ClipRect`) until set.
#[derive(Clone, Debug)]
pub struct ClipRRect {
    border_radius: BorderRadius,
    clip_behavior: Clip,
    child: Child,
    site: CreationSite,
}

impl Default for ClipRRect {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl ClipRRect {
    /// A rounded-rect clip with zero radius (a sharp rect) and the default
    /// `AntiAlias` behavior: chain [`border_radius`](Self::border_radius) to
    /// round the corners.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            border_radius: BorderRadius {
                top_left: Radius::ZERO,
                top_right: Radius::ZERO,
                bottom_right: Radius::ZERO,
                bottom_left: Radius::ZERO,
            },
            clip_behavior: Clip::AntiAlias,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// A rounded-rect clip with the same circular `radius` on all four corners.
    #[track_caller]
    pub fn circular(radius: f64) -> Self {
        Self::new().border_radius(BorderRadius {
            top_left: Radius::circular(radius),
            top_right: Radius::circular(radius),
            bottom_right: Radius::circular(radius),
            bottom_left: Radius::circular(radius),
        })
    }

    /// Set the per-corner radii.
    #[must_use]
    pub fn border_radius(mut self, border_radius: BorderRadius) -> Self {
        self.border_radius = border_radius;
        self
    }

    /// Set the clip behavior (anti-aliasing / save-layer policy).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Set the clipped child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The data-only border radius this widget installs on its render object.
    fn clip_source(&self) -> BorderRadius {
        self.border_radius
    }
}

impl ConfiguredView for ClipRRect {
    type Protocol = BoxProtocol;
    type Render = RenderClipRRect;

    fn configure(
        &self,
        _: &RenderObjectContext<'_>,
        _: Option<&RenderClipRRect>,
    ) -> RenderClipRRect {
        RenderClipRRect::of(RRectClip(self.clip_source()), self.clip_behavior)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ClipRRect, site = site);
