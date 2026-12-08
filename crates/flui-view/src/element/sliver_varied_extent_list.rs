//! [`RenderSliverVariedExtentList`] as a [`LazyMultiBoxRender`], and its view alias
//! [`SliverVariedExtentList`]: a lazily built list whose items take the extent a delegate
//! gives each of them.

use std::collections::BTreeSet;
use std::rc::Rc;

use flui_objects::{ItemExtentDelegate, Placement, RenderSliverVariedExtentList, StickyRows};

use super::sliver_adaptor::{ItemCount, LazyMultiBoxRender, SliverMultiBoxAdaptor};
use crate::BoxedView;

/// The configuration of a [`SliverVariedExtentList`]: the delegate that gives each item its
/// extent, shared across rebuilds so an unchanged one keeps its identity, and the headers of
/// the list's sections when their rows stick.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct VariedExtentConfig {
    /// What gives each item its extent.
    pub delegate: Rc<dyn ItemExtentDelegate>,
    /// The headers of the list's sections, when the header of the section at the leading edge
    /// sticks there ([`StickyRows`]).
    pub sticky_rows: Option<Rc<StickyRows>>,
}

impl VariedExtentConfig {
    /// A configuration over `delegate`, with no sticky rows.
    #[must_use]
    pub fn new(delegate: Rc<dyn ItemExtentDelegate>) -> Self {
        Self {
            delegate,
            sticky_rows: None,
        }
    }
}

impl LazyMultiBoxRender for RenderSliverVariedExtentList {
    type Config = VariedExtentConfig;

    const KIND: &'static str = "SliverVariedExtentList";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        let mut list = RenderSliverVariedExtentList::new(Rc::clone(&config.delegate), item_count);
        let _ = list.set_sticky_rows(config.sticky_rows.as_ref());
        list
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_delegate(Rc::clone(&config.delegate))
            | self.set_sticky_rows(config.sticky_rows.as_ref())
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

    fn kept_outside_band(&self) -> Option<usize> {
        RenderSliverVariedExtentList::kept_outside_band(self)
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
        SliverMultiBoxAdaptor::with_config(VariedExtentConfig::new(delegate), item_count, builder)
    }

    /// Stick the header of the section at the leading edge: `rows` names the indices that head
    /// a section, and the header of the first visible item is painted at the leading edge over
    /// the items until the next header pushes it off. The header stays built while the band has
    /// left it, and its extent is the list's scroll obstruction. One level pins.
    #[must_use]
    pub fn sticky_rows(mut self, rows: impl Into<Rc<StickyRows>>) -> Self {
        let rows: Rc<StickyRows> = rows.into();
        self.config.sticky_rows = Some(rows);
        self
    }
}
