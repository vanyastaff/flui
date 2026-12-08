//! [`RenderTreeSliver`] as a [`LazyMultiBoxRender`], and its view alias [`SliverTree`]: a lazily
//! built list of a tree's visible rows.

use std::collections::BTreeSet;
use std::fmt;
use std::rc::Rc;

use flui_objects::{RenderTreeSliver, TreeIndentation, TreeReveal, TreeRowDelegate};

use super::sliver_adaptor::{LazyMultiBoxRender, SliverMultiBoxAdaptor};
use crate::BoxedView;

/// What a [`SliverTree`] hands its render object on each build: the revision of the rows, the
/// indentation per level and the blocks that reveal or hide.
#[derive(Clone)]
pub struct SliverTreeConfig {
    rows: Rc<dyn TreeRowDelegate>,
    indentation: TreeIndentation,
    reveals: Rc<[TreeReveal]>,
}

impl SliverTreeConfig {
    /// The rows of `rows`, set in by `indentation`, with `reveals` animating.
    #[must_use]
    pub fn new(
        rows: Rc<dyn TreeRowDelegate>,
        indentation: TreeIndentation,
        reveals: Rc<[TreeReveal]>,
    ) -> Self {
        Self {
            rows,
            indentation,
            reveals,
        }
    }
}

impl fmt::Debug for SliverTreeConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverTreeConfig")
            .field("rows", &self.rows.len())
            .field("revision", &self.rows.revision())
            .field("indentation", &self.indentation)
            .field("reveals", &self.reveals)
            .finish()
    }
}

impl LazyMultiBoxRender for RenderTreeSliver {
    type Config = SliverTreeConfig;

    const KIND: &'static str = "SliverTree";

    /// The rows' revision is the count's one source, so `item_count` is not read.
    fn create(config: &Self::Config, _item_count: usize) -> Self {
        let mut tree = RenderTreeSliver::new(Rc::clone(&config.rows), config.indentation);
        let _impact = tree.set_reveals(&config.reveals);
        tree
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_rows(Rc::clone(&config.rows))
            | self.set_indentation(config.indentation)
            | self.set_reveals(&config.reveals)
    }

    fn item_count(&self) -> usize {
        self.row_count()
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderTreeSliver::set_item_count(self, item_count)
    }

    fn set_semantic_set_size(
        &mut self,
        count: Option<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderTreeSliver::set_semantic_set_size(self, count)
    }

    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderTreeSliver::set_collection_label(self, label)
    }

    fn set_pinned_indices(
        &mut self,
        pinned: &BTreeSet<usize>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderTreeSliver::set_pinned_indices(self, pinned)
    }
}

/// A lazily built list of a tree's visible rows; see [`RenderTreeSliver`] for where a row lies
/// and how a revision of the rows reaches the offset index.
pub type SliverTree = SliverMultiBoxAdaptor<RenderTreeSliver>;

impl SliverTree {
    /// The rows of `config`, each built on demand by `builder`.
    #[must_use]
    pub fn new(config: SliverTreeConfig, builder: Rc<dyn Fn(usize) -> Option<BoxedView>>) -> Self {
        let count = config.rows.len();
        SliverMultiBoxAdaptor::with_config(config, count, builder)
    }
}
