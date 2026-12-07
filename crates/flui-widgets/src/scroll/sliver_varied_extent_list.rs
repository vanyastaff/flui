//! [`SliverVariedExtentList`]: a sliver that lays out box children one after another, each
//! at the main-axis extent a delegate gives it, building only the ones its window needs.

use std::fmt;
use std::rc::Rc;

use flui_view::element::ItemCount;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView};

pub use flui_objects::{EAGER_EXTENT_LIMIT, ItemExtentDelegate, ItemExtentDimensions};

/// A sliver that places its box children along the scroll axis, each laid out at exactly the
/// extent its [`ItemExtentDelegate`] answers for its index, whatever size the child would take.
///
/// Every extent is known without building a child, so a list of up to
/// [`EAGER_EXTENT_LIMIT`] items knows its scroll extent exactly from its first layout: a
/// scrollbar's thumb does not move under the user and a jump to an offset lands where it was
/// asked. A count only the builder knows ([`ItemCount::Unknown`]) is probed to a finite count
/// when the list mounts, and that count follows the same rule. Above the limit, or for an
/// endless builder, the list asks the items its window reaches and estimates the rest, and its
/// scroll extent is provisional until every item has been asked. The delegate is asked at most
/// once per item between two invalidations (see [`ItemExtentDelegate`]). Extents known only by
/// laying a child out are [`SliverList`](crate::SliverList)'s.
///
/// Backed by `RenderSliverVariedExtentList`. Lives inside a [`Viewport`](crate::Viewport).
#[derive(Clone, StatelessView)]
pub struct SliverVariedExtentList {
    item_count: ItemCount,
    delegate: Rc<dyn ItemExtentDelegate>,
    builder: Rc<dyn Fn(usize) -> Option<BoxedView>>,
    /// The list's accessible name.
    semantics_label: Option<std::sync::Arc<str>>,
}

impl SliverVariedExtentList {
    /// A list of `item_count` children built on demand by `builder`, which answers `None` at
    /// the end of the data, each laid out at the extent `delegate` gives it. An
    /// [`ItemCount::Unknown`] (or `usize::MAX`) is a count only the builder knows, probed when
    /// the list mounts.
    pub fn builder<F>(
        item_count: impl Into<ItemCount>,
        delegate: impl ItemExtentDelegate,
        builder: F,
    ) -> Self
    where
        F: Fn(usize) -> Option<BoxedView> + 'static,
    {
        Self {
            item_count: item_count.into(),
            delegate: Rc::new(delegate),
            builder: Rc::new(builder),
            semantics_label: None,
        }
    }

    /// Name the list for assistive technology: the label of its list node.
    #[must_use]
    pub fn semantics_label(mut self, label: impl Into<std::sync::Arc<str>>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// The lazy adapter this list mounts.
    fn adapter(&self) -> flui_view::element::SliverVariedExtentList {
        let adapter = flui_view::element::SliverVariedExtentList::new(
            self.item_count,
            Rc::clone(&self.delegate),
            Rc::clone(&self.builder),
        );
        match &self.semantics_label {
            Some(label) => adapter.semantics_label(std::sync::Arc::clone(label)),
            None => adapter,
        }
    }
}

impl fmt::Debug for SliverVariedExtentList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverVariedExtentList")
            .field("item_count", &self.item_count)
            .field("delegate", &self.delegate)
            .field("semantics_label", &self.semantics_label)
            .finish_non_exhaustive()
    }
}

impl StatelessView for SliverVariedExtentList {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.adapter()
    }
}
