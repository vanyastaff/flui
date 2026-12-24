//! [`SliverResizingHeader`]: a pinned sliver header that shrinks from a
//! maximum to a minimum extent measured from children.

use flui_foundation::CreationSite;
use flui_objects::{HeaderFrameRecord, HeaderPrototypes, RenderSliverResizingHeader};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::protocol::SliverProtocol;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{RenderObjectContext, impl_render_view};

use super::header_frame::HeaderFrameState;
use crate::animated::TickerMode;
use crate::interaction::ExcludeFocus;

/// A pinned header that shrinks from its maximum extent to its minimum as
/// content scrolls under it.
///
/// The minimum is the extent of the minimum prototype, a child laid out and
/// never painted, hit, published or focused, whose tickers do not run, and
/// which reads [`HeaderFrame::of`](crate::HeaderFrame::of) as the child does;
/// without one it is zero. The maximum is
/// the extent of the maximum prototype, or without one the child's maximum
/// intrinsic extent along the main axis, raised to the minimum. A child whose
/// intrinsic extent is not known before its layout (one that builds during
/// layout, such as a `LayoutBuilder`) answers zero, so it needs a maximum
/// prototype. The child is laid out between the minimum and the extent left
/// after the scroll, and the header reports its minimum as the scroll
/// obstruction.
///
/// The child reads [`HeaderFrame::of`](crate::HeaderFrame::of): the two
/// extents and whether content is scrolled under the header, one frame after
/// the layout that changed them. Its current extent is its own constraint.
#[derive(Clone)]
pub struct SliverResizingHeader {
    child: BoxedView,
    min_extent_prototype: Option<BoxedView>,
    max_extent_prototype: Option<BoxedView>,
    site: CreationSite,
}

impl SliverResizingHeader {
    /// A resizing header over the box `child`, with no prototypes: its
    /// minimum is zero and its maximum the child's intrinsic extent.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: child.into_view().boxed(),
            min_extent_prototype: None,
            max_extent_prototype: None,
            site: CreationSite::here(),
        }
    }

    /// The box whose main-axis extent is the header's minimum.
    #[must_use]
    pub fn min_extent_prototype(mut self, prototype: impl IntoView) -> Self {
        self.min_extent_prototype = Some(prototype.into_view().boxed());
        self
    }

    /// The box whose main-axis extent is the header's maximum.
    #[must_use]
    pub fn max_extent_prototype(mut self, prototype: impl IntoView) -> Self {
        self.max_extent_prototype = Some(prototype.into_view().boxed());
        self
    }
}

impl std::fmt::Debug for SliverResizingHeader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverResizingHeader")
            .field("min_extent_prototype", &self.min_extent_prototype.is_some())
            .field("max_extent_prototype", &self.max_extent_prototype.is_some())
            .finish_non_exhaustive()
    }
}

impl View for SliverResizingHeader {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for SliverResizingHeader {
    type State = HeaderFrameState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        HeaderFrameState::new(ctx)
    }
}

impl ViewState<SliverResizingHeader> for HeaderFrameState {
    fn build(&self, view: &SliverResizingHeader, _ctx: &dyn BuildContext) -> impl IntoView {
        let prototype = |prototype: &Option<BoxedView>| {
            prototype
                .as_ref()
                .map(|prototype| self.scope(&measured_only(prototype)))
        };
        ResizingHeaderRenderView {
            record: self.record().clone(),
            child: self.scope(&view.child),
            min_extent_prototype: prototype(&view.min_extent_prototype),
            max_extent_prototype: prototype(&view.max_extent_prototype),
        }
    }
}

/// A prototype as the header mounts it: laid out to be measured and never shown, so it takes no
/// focus and its tickers do not run, as `Offstage` content under `Visibility`. It sits inside
/// the header's [`HeaderFrame`](crate::HeaderFrame) like the child it stands for, so it is
/// measured in the state the child reads.
fn measured_only(prototype: &BoxedView) -> BoxedView {
    ExcludeFocus::new(TickerMode::new(prototype.clone()).enabled(false))
        .into_view()
        .boxed()
}

/// The render view of a [`SliverResizingHeader`]: the child first, then the
/// prototypes present. The children reconcile densely, so the render object
/// learns which prototypes are present from the flags this view sets, and
/// its layout checks them against the children.
#[derive(Clone)]
struct ResizingHeaderRenderView {
    record: HeaderFrameRecord,
    child: BoxedView,
    min_extent_prototype: Option<BoxedView>,
    max_extent_prototype: Option<BoxedView>,
}

impl ResizingHeaderRenderView {
    fn prototypes(&self) -> HeaderPrototypes {
        HeaderPrototypes {
            min_extent: self.min_extent_prototype.is_some(),
            max_extent: self.max_extent_prototype.is_some(),
        }
    }
}

impl RenderView for ResizingHeaderRenderView {
    type Protocol = SliverProtocol;
    type RenderObject = RenderSliverResizingHeader;

    fn create_render_object(&self, _ctx: &RenderObjectContext<'_>) -> Self::RenderObject {
        RenderSliverResizingHeader::new(self.record.clone(), self.prototypes())
    }

    fn update_render_object(
        &self,
        _ctx: &RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> RenderUpdateImpact {
        render_object.set_prototypes(self.prototypes())
    }

    fn has_children(&self) -> bool {
        true
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&BoxedView)) {
        visitor(&self.child);
        for prototype in [&self.min_extent_prototype, &self.max_extent_prototype]
            .into_iter()
            .flatten()
        {
            visitor(prototype);
        }
    }
}

impl_render_view!(ResizingHeaderRenderView);
