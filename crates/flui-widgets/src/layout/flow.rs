//! [`Flow`] — positions children with paint-time transform matrices chosen
//! by a [`FlowDelegate`].

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::RenderFlow;
use flui_painting::paint::Clip;
use flui_rendering::delegates::FlowDelegate;
use flui_rendering::protocol::BoxProtocol;
use flui_view::BoxedView;
use flui_view::ViewSeq;

use crate::generic_render_view::generic_render_view_element;

/// Positions its children using transformation matrices chosen by a
/// [`FlowDelegate`], instead of the layout-time offsets every other
/// multi-child layout widget uses.
///
/// Backed by `RenderFlow`. `clip_behavior` defaults to `Clip::HardEdge`.
///
/// Generic over `C: ViewSeq`, like [`Stack`](crate::Stack) — a dynamic
/// `Vec<BoxedView>` or a tuple `(a, b)`.
#[derive(Clone)]
pub struct Flow<C = Vec<BoxedView>> {
    delegate: Rc<dyn FlowDelegate>,
    clip_behavior: Clip,
    children: C,
    site: CreationSite,
}

impl<C> Flow<C> {
    /// A flow of the given children, driven by `delegate`, with the
    /// default `Clip::HardEdge` clip behavior.
    #[track_caller]
    pub fn new(delegate: impl FlowDelegate + 'static, children: C) -> Self {
        Self {
            delegate: Rc::new(delegate),
            clip_behavior: Clip::HardEdge,
            children,
            site: CreationSite::here(),
        }
    }

    /// Overrides the default clip behavior.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }
}

impl<C: ViewSeq> fmt::Debug for Flow<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flow")
            .field("clip_behavior", &self.clip_behavior)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for Flow<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderFlow;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderFlow::new(self.delegate.clone()).with_clip_behavior(self.clip_behavior)
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_delegate(self.delegate.clone())
            | render_object.set_clip_behavior(self.clip_behavior)
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(Flow, site = site);
