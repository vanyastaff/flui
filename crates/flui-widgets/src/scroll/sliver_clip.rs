//! [`SliverClipRect`] and [`SliverClipRRect`]: clip a sliver to a rectangle or a rounded
//! rectangle over the extent it can paint in, kept clear of a pinned sliver's overlap.

use flui_foundation::CreationSite;
use flui_objects::{ClipOverlapBehavior, RenderSliverClipRRect, RenderSliverClipRect};
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{BoxedView, ConfiguredView, IntoView, RenderObjectContext, ViewExt};

/// Clips a **sliver** child to a rectangle over everything it can paint, scrolled off or not.
///
/// Under the default [`ClipOverlapBehavior::FollowEdge`] the clip's leading edge stays at the
/// trailing edge of a pinned sliver before it, such as a pinned header, so content scrolled
/// under the header is cut there instead of showing through it. `clip_behavior` defaults to
/// [`Clip::HardEdge`]; at [`Clip::None`] the sliver paints and hits its child unclipped.
#[derive(Clone, Debug)]
pub struct SliverClipRect {
    clip_behavior: Clip,
    overlap_behavior: ClipOverlapBehavior,
    sliver: BoxedView,
    site: CreationSite,
}

impl SliverClipRect {
    /// Clips `sliver` to a rectangle, hard-edged, following a pinned sliver's edge.
    #[track_caller]
    pub fn new(sliver: impl IntoView) -> Self {
        Self {
            clip_behavior: Clip::HardEdge,
            overlap_behavior: ClipOverlapBehavior::FollowEdge,
            sliver: sliver.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Set the clip behavior (anti-aliasing and save-layer policy, or no clip).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Set how the clip reacts to the overlap of a pinned sliver before it.
    #[must_use]
    pub fn overlap_behavior(mut self, overlap_behavior: ClipOverlapBehavior) -> Self {
        self.overlap_behavior = overlap_behavior;
        self
    }
}

/// Clips a **sliver** child to a rounded rectangle whose corners follow `border_radius`, over
/// everything it can paint, scrolled off or not.
///
/// Under the default [`ClipOverlapBehavior::FollowEdge`] the clip's leading edge stays at the
/// trailing edge of a pinned sliver before it, its corners drawn there; under
/// [`ClipOverlapBehavior::PreserveShape`] the clip stops shrinking once only its corners are
/// left and slides under the pinned sliver whole. `clip_behavior` defaults to
/// [`Clip::AntiAlias`]; at [`Clip::None`] the sliver paints and hits its child unclipped.
#[derive(Clone, Debug)]
pub struct SliverClipRRect {
    border_radius: BorderRadius,
    clip_behavior: Clip,
    overlap_behavior: ClipOverlapBehavior,
    sliver: BoxedView,
    site: CreationSite,
}

impl SliverClipRRect {
    /// Clips `sliver` to a rectangle rounded by `border_radius`, anti-aliased, following a
    /// pinned sliver's edge.
    #[track_caller]
    pub fn new(border_radius: BorderRadius, sliver: impl IntoView) -> Self {
        Self {
            border_radius,
            clip_behavior: Clip::AntiAlias,
            overlap_behavior: ClipOverlapBehavior::FollowEdge,
            sliver: sliver.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Set the clip behavior (anti-aliasing and save-layer policy, or no clip).
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Set how the clip reacts to the overlap of a pinned sliver before it.
    #[must_use]
    pub fn overlap_behavior(mut self, overlap_behavior: ClipOverlapBehavior) -> Self {
        self.overlap_behavior = overlap_behavior;
        self
    }
}

impl ConfiguredView for SliverClipRect {
    type Protocol = SliverProtocol;
    type Render = RenderSliverClipRect;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderSliverClipRect>,
    ) -> RenderSliverClipRect {
        RenderSliverClipRect::new()
            .with_clip_behavior(self.clip_behavior)
            .with_overlap_behavior(self.overlap_behavior)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.sliver);
    }
}

impl ConfiguredView for SliverClipRRect {
    type Protocol = SliverProtocol;
    type Render = RenderSliverClipRRect;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderSliverClipRRect>,
    ) -> RenderSliverClipRRect {
        RenderSliverClipRRect::new()
            .with_border_radius(self.border_radius)
            .with_clip_behavior(self.clip_behavior)
            .with_overlap_behavior(self.overlap_behavior)
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.sliver);
    }
}

flui_view::impl_render_view!(SliverClipRect, site = site);
flui_view::impl_render_view!(SliverClipRRect, site = site);
