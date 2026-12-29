//! [`SliverVariedExtentList`]: a sliver that lays out box children one after another, each
//! at the main-axis extent a delegate gives it, building only the ones its window needs.

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_view::element::ItemCount;
use flui_view::prelude::StatelessView;
use flui_view::{BoxedView, BuildContext, IntoView};

pub use flui_objects::{
    EAGER_EXTENT_LIMIT, ItemAppearance, ItemEffect, ItemExtentDelegate, ItemExtentDimensions,
    ItemProgress, StickyRows, StickyRowsError,
};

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
    /// The headers of the list's sections, when their rows stick.
    sticky_rows: Option<Rc<StickyRows>>,
    /// How an item is shown by its place in the viewport.
    item_effect: Option<Rc<dyn ItemEffect>>,
    #[view(site)]
    site: CreationSite,
}

impl SliverVariedExtentList {
    /// A list of `item_count` children built on demand by `builder`, which answers `None` at
    /// the end of the data, each laid out at the extent `delegate` gives it. An
    /// [`ItemCount::Unknown`] (or `usize::MAX`) is a count only the builder knows, probed when
    /// the list mounts.
    #[track_caller]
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
            sticky_rows: None,
            item_effect: None,
            site: CreationSite::here(),
        }
    }

    /// Name the list for assistive technology: the label of its list node.
    #[must_use]
    pub fn semantics_label(mut self, label: impl Into<std::sync::Arc<str>>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// Stick the header of the section at the leading edge: `rows` names the indices that head
    /// a section ([`StickyRows`]), and the header of the first visible child is painted at the
    /// leading edge over the children until the next header pushes it off. The header stays
    /// built while the list's window has left it, is read before its section's children, and
    /// its extent is the list's scroll obstruction. One level pins.
    #[must_use]
    pub fn sticky_rows(mut self, rows: impl Into<Rc<StickyRows>>) -> Self {
        let rows: Rc<StickyRows> = rows.into();
        self.sticky_rows = Some(rows);
        self
    }

    /// Show each child by its place in the viewport: a transform and an opacity from `effect`
    /// ([`ItemEffect`]), which move nothing else. Scrolling builds nothing for it. A stuck
    /// header is shown without it.
    #[must_use]
    pub fn item_effect(mut self, effect: impl ItemEffect) -> Self {
        self.item_effect = Some(Rc::new(effect));
        self
    }

    /// The lazy adaptor this list mounts.
    pub(super) fn adaptor(&self) -> flui_view::element::SliverVariedExtentList {
        let adaptor = flui_view::element::SliverVariedExtentList::new(
            self.item_count,
            Rc::clone(&self.delegate),
            Rc::clone(&self.builder),
        );
        let adaptor = match &self.sticky_rows {
            Some(rows) => adaptor.sticky_rows(Rc::clone(rows)),
            None => adaptor,
        };
        let adaptor = match &self.item_effect {
            Some(effect) => adaptor.shared_item_effect(Rc::clone(effect)),
            None => adaptor,
        };
        match &self.semantics_label {
            Some(label) => adaptor.semantics_label(std::sync::Arc::clone(label)),
            None => adaptor,
        }
    }
}

impl fmt::Debug for SliverVariedExtentList {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverVariedExtentList")
            .field("item_count", &self.item_count)
            .field("delegate", &self.delegate)
            .field("semantics_label", &self.semantics_label)
            .field("sticky_rows", &self.sticky_rows)
            .field("item_effect", &self.item_effect)
            .finish_non_exhaustive()
    }
}

impl StatelessView for SliverVariedExtentList {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.adaptor()
    }
}
