//! [`RenderSliverVariedExtentList`] as a [`LazyMultiBoxRender`], and its view alias
//! [`SliverVariedExtentList`]: a lazily built list whose items take the extent a delegate
//! gives each of them.

use std::collections::BTreeSet;
use std::rc::Rc;

use flui_objects::{ItemExtentDelegate, Placement, RenderSliverVariedExtentList};

use super::sliver_adaptor::{ItemCount, LazyMultiBoxRender, SliverMultiBoxAdaptor};
use crate::BoxedView;

impl LazyMultiBoxRender for RenderSliverVariedExtentList {
    /// The delegate the view shares across rebuilds, so an unchanged one keeps its identity.
    type Config = Rc<dyn ItemExtentDelegate>;

    const KIND: &'static str = "SliverVariedExtentList";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        RenderSliverVariedExtentList::with_shared_delegate(Rc::clone(config), item_count)
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_delegate(Rc::clone(config))
    }

    fn item_count(&self) -> usize {
        RenderSliverVariedExtentList::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderSliverVariedExtentList::set_item_count(self, item_count)
    }

    fn set_semantic_set_size(
        &mut self,
        count: Option<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverVariedExtentList::set_semantic_set_size(self, count)
    }

    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverVariedExtentList::set_collection_label(self, label)
    }

    fn set_pinned_indices(
        &mut self,
        pinned: &BTreeSet<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverVariedExtentList::set_pinned_indices(self, pinned)
    }

    fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverVariedExtentList::set_placement(self, placement)
    }
}

/// A lazily built list whose items take the extent a delegate gives each of them; see
/// [`RenderSliverVariedExtentList`] for how much one layout asks of the delegate and when the
/// scroll extent is exact.
pub type SliverVariedExtentList = SliverMultiBoxAdaptor<RenderSliverVariedExtentList>;

impl SliverVariedExtentList {
    /// A list of `item_count` items built on demand by `builder` (`None` past the end), each
    /// laid out at the extent `delegate` gives it.
    #[must_use]
    pub fn new(
        item_count: impl Into<ItemCount>,
        delegate: Rc<dyn ItemExtentDelegate>,
        builder: Rc<dyn Fn(usize) -> Option<BoxedView>>,
    ) -> Self {
        SliverMultiBoxAdaptor::with_config(delegate, item_count, builder)
    }
}
