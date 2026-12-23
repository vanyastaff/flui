//! Where a render object stands in the render tree: under the nearest element above its own that
//! owns one.
//!
//! The answer is walked for when it is needed and kept nowhere, so an element that moves has
//! nothing to refresh. The walk is as long as the run of composite elements between the two render
//! elements, a hop or two in a built page.

use flui_foundation::{ElementId, RenderId};
use flui_rendering::parent_data::SliverSlot;

use super::ElementTree;

/// The place of the render object an element owns, or creates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RenderPlace {
    /// The render object it attaches under, or `None` below an element tree
    /// root that owns none.
    pub(crate) parent: Option<RenderId>,
    /// The slot it takes under a lazy sliver, which knows a child by its index
    /// in the data source: the slot of the sliver's direct element child, of
    /// which this render object is a first render descendant.
    pub(crate) sliver_slot: Option<SliverSlot>,
    /// The nearest `ParentDataView` (`Expanded`, `Positioned`) between the
    /// two, whose parent data the render object takes.
    pub(crate) parent_data: Option<ElementId>,
}

impl ElementTree {
    /// The place of a render object owned by the element `id`.
    ///
    /// It reads the elements above `id` and not `id` itself, whose element may
    /// be out of its slot for a build.
    pub(crate) fn render_place(&self, id: ElementId) -> RenderPlace {
        let mut place = RenderPlace::default();
        let mut child = self.get(id);
        while let Some(node) = child {
            let Some((parent_id, parent)) = node
                .parent()
                .and_then(|parent| Some((parent, self.get(parent)?)))
            else {
                break;
            };
            if let Some(element) = parent.element_opt() {
                if let Some(render_id) = element.render_id() {
                    place.parent = Some(render_id);
                    place.sliver_slot = element
                        .hosts_sparse_children()
                        .then(|| element.sliver_slot_for_child(node.slot()));
                    break;
                }
                if place.parent_data.is_none() && element.parent_data_type_id().is_some() {
                    place.parent_data = Some(parent_id);
                }
            }
            child = Some(parent);
        }
        place
    }

    /// The render object a render child mounted under the element `id`
    /// attaches to: its own, or the nearest one above it.
    pub(crate) fn render_parent_below(&self, id: ElementId) -> Option<RenderId> {
        self.get(id)
            .and_then(|node| node.element_opt()?.render_id())
            .or_else(|| self.render_place(id).parent)
    }
}
