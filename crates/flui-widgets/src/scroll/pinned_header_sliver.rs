//! [`PinnedHeaderSliver`]: a sliver header that pins at the viewport's
//! leading edge and takes its extent from its child.

use flui_foundation::CreationSite;
use flui_objects::{HeaderFrameRecord, RenderPinnedHeaderSliver};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::SliverProtocol;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{RenderObjectContext, impl_render_view};

use super::header_frame::HeaderFrameState;

/// A header that stays at the viewport's leading edge once reached, as long
/// as its child is along the main axis.
///
/// The child is laid out with an unbounded main axis. Its extent is the
/// header's scroll extent and the scroll obstruction it reports, so a reveal
/// stops at its trailing edge. Inside a `SliverMainAxisGroup` the header
/// leaves with the end of its group.
///
/// The child reads [`HeaderFrame::of`](crate::HeaderFrame::of): the header's
/// extent and whether content is scrolled under it, one frame after the
/// layout that changed them.
#[derive(Clone)]
pub struct PinnedHeaderSliver {
    child: BoxedView,
    site: CreationSite,
}

impl PinnedHeaderSliver {
    /// A pinned header over the box `child`.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for PinnedHeaderSliver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinnedHeaderSliver").finish_non_exhaustive()
    }
}

impl View for PinnedHeaderSliver {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for PinnedHeaderSliver {
    type State = HeaderFrameState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HeaderFrameState::new(ctx)
    }
}

impl ViewState<PinnedHeaderSliver> for HeaderFrameState {
    fn build(&self, view: &PinnedHeaderSliver, _ctx: &dyn BuildContext) -> impl IntoView {
        PinnedHeaderRenderView {
            record: self.record().clone(),
            child: self.scope(&view.child),
        }
    }
}

/// The render view of a [`PinnedHeaderSliver`]: its record and its child
/// inside the [`HeaderFrame`](crate::HeaderFrame).
#[derive(Clone)]
struct PinnedHeaderRenderView {
    record: HeaderFrameRecord,
    child: BoxedView,
}

impl RenderView for PinnedHeaderRenderView {
    type Protocol = SliverProtocol;
    type RenderObject = RenderPinnedHeaderSliver;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderPinnedHeaderSliver::new(self.record.clone())
    }

    /// The record is the state's for its whole life, so a rebuild carries
    /// nothing new to the render object.
    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        RenderUpdateImpact::NONE
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
    }
}

impl_render_view!(PinnedHeaderRenderView);
