//! An animation-driven fade over a sliver subtree.

use flui_foundation::CreationSite;
use std::rc::Rc;

use flui_animation::Animation;
use flui_objects::RenderAnimatedOpacity;
use flui_rendering::protocol::SliverProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Fades a sliver without rebuilding its child on animation ticks.
///
/// The child remains laid out at zero opacity. Its paint and semantics return
/// when opacity becomes positive. The caller owns the animation's run; another one is listened to
/// in its place.
#[derive(Clone)]
pub struct SliverFadeTransition {
    opacity: Rc<dyn Animation<f64>>,
    child: Child,
    site: CreationSite,
}

impl SliverFadeTransition {
    /// Fades a sliver by the caller-owned opacity animation, with no sliver yet.
    #[track_caller]
    pub fn new(opacity: Rc<dyn Animation<f64>>) -> Self {
        Self {
            opacity,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the sliver the transition animates.
    #[must_use]
    pub fn sliver(mut self, sliver: impl IntoView) -> Self {
        self.child = Child::some(sliver.into_view());
        self
    }
}

impl std::fmt::Debug for SliverFadeTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverFadeTransition")
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for SliverFadeTransition {
    type Protocol = SliverProtocol;
    type Render = RenderAnimatedOpacity;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderAnimatedOpacity>,
    ) -> RenderAnimatedOpacity {
        RenderAnimatedOpacity::new(Rc::clone(&self.opacity))
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverFadeTransition, site = site);
