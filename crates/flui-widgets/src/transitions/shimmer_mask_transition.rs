//! [`ShimmerMaskTransition`] — sweeps the shimmer band an [`Animation`] holds
//! over its child, for the shimmer effect.

use std::rc::Rc;

use flui_animation::Animation;
use flui_objects::{RenderShimmerMask, ShimmerSweep};
use flui_rendering::protocol::BoxProtocol;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Masks its child with the band `sweep` currently holds; `None` leaves the
/// child as painted. Backed by `RenderShimmerMask`, which listens to the
/// animation itself, so a tick repaints without rebuilding the child.
#[derive(Clone)]
pub(crate) struct ShimmerMaskTransition {
    sweep: Rc<dyn Animation<Option<ShimmerSweep>>>,
    child: Child,
}

impl ShimmerMaskTransition {
    pub(crate) fn new(
        sweep: Rc<dyn Animation<Option<ShimmerSweep>>>,
        child: impl IntoView,
    ) -> Self {
        Self {
            sweep,
            child: Child::some(child.into_view()),
        }
    }
}

impl std::fmt::Debug for ShimmerMaskTransition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShimmerMaskTransition")
            .field("sweep", &self.sweep.value())
            .finish_non_exhaustive()
    }
}

impl ConfiguredView for ShimmerMaskTransition {
    type Protocol = BoxProtocol;
    type Render = RenderShimmerMask;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderShimmerMask>,
    ) -> RenderShimmerMask {
        RenderShimmerMask::new(Rc::clone(&self.sweep))
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(ShimmerMaskTransition);
