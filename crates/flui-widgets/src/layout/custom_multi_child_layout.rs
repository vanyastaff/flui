//! [`CustomMultiChildLayout`] and [`LayoutId`] — delegate multi-child layout
//! to a [`MultiChildLayoutDelegate`].

use std::borrow::Cow;
use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_objects::RenderCustomMultiChildLayoutBox;
use flui_rendering::delegates::MultiChildLayoutDelegate;
use flui_rendering::parent_data::MultiChildLayoutParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_view::ViewSeq;
use flui_view::{BoxedView, IntoView, ParentDataView, ViewExt, impl_parent_data_view};

use crate::generic_render_view::generic_render_view_element;

/// Metadata for identifying one child inside a [`CustomMultiChildLayout`].
#[derive(Clone, Debug)]
pub struct LayoutId {
    id: Cow<'static, str>,
    child: BoxedView,
    site: CreationSite,
}

impl LayoutId {
    /// Marks `child` with a layout identifier. A constant one is not copied.
    #[track_caller]
    pub fn new(id: impl Into<Cow<'static, str>>, child: impl IntoView) -> Self {
        Self {
            id: id.into(),
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Returns this child's layout identifier.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl ParentDataView for LayoutId {
    type ParentData = MultiChildLayoutParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> Self::ParentData {
        MultiChildLayoutParentData::zero().with_id(self.id.clone())
    }

    fn apply_parent_data(
        &self,
        parent_data: &mut Self::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        if parent_data.id.as_ref() == Some(&self.id) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        parent_data.id = Some(self.id.clone());
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn debug_type_name(&self) -> &'static str {
        "LayoutId"
    }

    fn typical_ancestor_description(&self) -> &'static str {
        "CustomMultiChildLayout"
    }
}

impl_parent_data_view!(LayoutId, site = site);

/// A widget that sizes and positions multiple children using a layout delegate.
///
/// Each child must be wrapped in [`LayoutId`] so the delegate can address it by
/// id. Backed by `RenderCustomMultiChildLayoutBox`.
#[derive(Clone)]
pub struct CustomMultiChildLayout<C = Vec<BoxedView>> {
    delegate: Rc<dyn MultiChildLayoutDelegate>,
    children: C,
    site: CreationSite,
}

impl<C> CustomMultiChildLayout<C> {
    /// Creates a custom multi-child layout.
    #[track_caller]
    pub fn new(delegate: impl MultiChildLayoutDelegate + 'static, children: C) -> Self {
        Self {
            delegate: Rc::new(delegate),
            children,
            site: CreationSite::here(),
        }
    }
}

impl<C: ViewSeq> fmt::Debug for CustomMultiChildLayout<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomMultiChildLayout")
            .field("delegate", &self.delegate)
            .field("children", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<C> flui_view::RenderView for CustomMultiChildLayout<C>
where
    C: ViewSeq + Clone + 'static,
{
    type Protocol = BoxProtocol;
    type RenderObject = RenderCustomMultiChildLayoutBox;

    fn create_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        RenderCustomMultiChildLayoutBox::new(self.delegate.clone())
    }

    fn update_render_object(
        &self,
        _ctx: &flui_view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        render_object.set_delegate(self.delegate.clone())
    }

    fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    fn visit_child_views(&self, visitor: &mut dyn FnMut(&flui_view::BoxedView)) {
        self.children.for_each(|_index, child| visitor(child));
    }
}

generic_render_view_element!(CustomMultiChildLayout, site = site);
