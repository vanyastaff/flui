//! What an element that builds its children on demand needs of its render object:
//! [`LazyRender`], for a child position of any type, and [`LazyMultiBoxRender`], for the slivers
//! that lay out boxes by index.

use std::rc::Rc;

use flui_foundation::{Variable, ViewKey};
use flui_objects::{
    ItemEffect, Placement, RenderSliverCarousel, RenderSliverFixedExtentList, RenderSliverGrid,
    RenderSliverList, RenderSliverVariedExtentList, RenderSliverWheel, RenderTreeSliver,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::lazy::LazyKey;
use flui_rendering::parent_data::SliverMultiBoxAdaptorParentData;
use flui_rendering::traits::RenderSliver;
use flui_semantics::SetSize;

use crate::BoxedView;

/// The view of the child at a position, or `None` where the data source has no child.
///
/// A child without a view key stays at its position: after an insertion above it, its element shows
/// the item that now sits there. A child whose view carries a key keeps its state wherever its
/// item moves.
pub type ItemBuilder<K> = Rc<dyn Fn(K) -> Option<BoxedView>>;

/// The position the item with a view key has now, or `None` when the data source no longer holds
/// it.
pub type FindKey<K> = Rc<dyn Fn(&dyn ViewKey) -> Option<K>>;

/// What a host needs of a render object whose children it builds on demand.
///
/// The object states a [`LazyDemand`](flui_rendering::lazy::LazyDemand) as it lays out, and its
/// host reads it between two layout passes through this trait.
pub trait LazyRender: 'static {
    /// The position of a child.
    type Key: LazyKey;

    /// Whether the keys after a declined one have no child either. A list's source ends at its
    /// first `None`; an empty cell of a table says nothing of the next.
    const ENDS_AT_DECLINE: bool;

    /// The region of the last committed pass, which a service that only evicts reads.
    fn region(&self) -> Option<<Self::Key as LazyKey>::Region>;

    /// [`LazyDemand::take`](flui_rendering::lazy::LazyDemand::take) of the object's demand.
    fn take_demand(
        &mut self,
        wanted: &mut Vec<Self::Key>,
    ) -> Option<<Self::Key as LazyKey>::Region>;

    /// [`LazyDemand::restore`](flui_rendering::lazy::LazyDemand::restore), with the keys a service
    /// took and did not build.
    fn restore_demand(&mut self, unbuilt: &mut Vec<Self::Key>);

    /// The builder answered `None` for `keys`, which are ascending and hold at least one. The
    /// object records them where its layout reads them; the impact is none when it held them all.
    fn decline(&mut self, keys: &[Self::Key]) -> RenderUpdateImpact;

    /// The builder, the key lookup or a count was replaced:
    /// [`LazyDemand::forget_declined`](flui_rendering::lazy::LazyDemand::forget_declined).
    fn forget_declined(&mut self) -> RenderUpdateImpact;

    /// The keys of the attached children that a pin holds outside the region
    /// ([`KeepAliveHandle::pin`](crate::owner::KeepAliveHandle::pin)), ascending. The object lays
    /// each of them out at its estimated offset, keeps it out of its geometry, anchor and measured
    /// extents, and skips it in paint and hit testing. A key with no attached child is ignored.
    fn set_pinned(&mut self, keys: &[Self::Key]) -> RenderUpdateImpact;
}

/// A render object that [`SliverMultiBoxAdaptor<R>`](super::SliverMultiBoxAdaptor) can drive as a
/// lazy, element-built multi-child sliver.
///
/// Implementing this trait and [`LazyRender`] is the entire cost of joining the lazy-adaptor
/// family: no new `ChildManager`, `ElementBehavior`, or element type alias is needed, since the
/// crate-private `SliverAdaptorManager<R>` and `SliverAdaptorBehavior<R>` are generic over any
/// `R: LazyMultiBoxRender`.
pub trait LazyMultiBoxRender:
    LazyRender<Key = usize>
    + RenderSliver<Arity = Variable, ParentData = SliverMultiBoxAdaptorParentData>
{
    /// The render-object-specific configuration the view carries: a
    /// per-item extent estimate for a list, a grid delegate for a grid, …
    type Config: Clone + std::fmt::Debug + 'static;

    /// Label naming this render family, used only for `Debug`/log output
    /// (the view's `Debug` impl and
    /// [`ElementBehavior::debug_kind`](super::ElementBehavior::debug_kind)).
    const KIND: &'static str;

    /// Construct a new render object over `item_count` items configured by
    /// `config`. Mirrors the render object's own `new` constructor.
    fn create(config: &Self::Config, item_count: usize) -> Self;

    /// Apply a changed `config` to an existing render object.
    ///
    /// The adaptor's [`RenderView::update_render_object`](crate::RenderView::update_render_object)
    /// ORs the result with `set_item_count`'s impact.
    fn update(&mut self, config: &Self::Config) -> RenderUpdateImpact;

    /// The render object's current item count (the data-source length as
    /// last told).
    fn item_count(&self) -> usize;

    /// Update the known item count. Call when the data-source length changes.
    fn set_item_count(&mut self, item_count: usize) -> RenderUpdateImpact;

    /// Installs the size of the set the effective semantic mapping declares, or, with `None`, that
    /// the children are of no set of this sliver's
    /// ([`SemanticSetMapping::none`](super::SemanticSetMapping::none)).
    /// Unknown totals remain unknown even when layout probes a finite length.
    fn set_semantic_set(&mut self, set: Option<SetSize>) -> RenderUpdateImpact;

    /// Names the collection for assistive technology: the label of the list
    /// or grid node the render object publishes. `None` publishes no name.
    fn set_collection_label(&mut self, label: Option<&std::sync::Arc<str>>) -> RenderUpdateImpact;

    /// Animate children into new positions when the owner's roster changes
    /// (see [`Placement`]); `None` places them at once. A render object that
    /// cannot animate placement ignores it, which is the default.
    fn set_placement(&mut self, placement: Option<&Placement>) -> RenderUpdateImpact {
        let _ = placement;
        RenderUpdateImpact::NONE
    }

    /// Show each item through `effect`, or as it is laid out with `None`. Only a
    /// [`ShowsItemEffect`] object is given one.
    fn set_item_effect(&mut self, effect: Option<&Rc<dyn ItemEffect>>) -> RenderUpdateImpact {
        let _ = effect;
        RenderUpdateImpact::NONE
    }
}

/// A [`LazyMultiBoxRender`] that shows its items through an [`ItemEffect`]: the lists and the grid,
/// which show them one after another as they are laid out.
pub trait ShowsItemEffect: LazyMultiBoxRender {}

impl ShowsItemEffect for RenderSliverList {}
impl ShowsItemEffect for RenderSliverVariedExtentList {}
impl ShowsItemEffect for RenderSliverFixedExtentList {}
impl ShowsItemEffect for RenderSliverGrid {}

/// Implements [`LazyRender`] for the objects of flui-objects, whose source ends at the first index
/// the builder declines: a declined index clamps the count, so every index past it lies past the
/// end of the source.
macro_rules! index_lists {
    ($($object:ty),+ $(,)?) => {$(
        impl LazyRender for $object {
            type Key = usize;

            const ENDS_AT_DECLINE: bool = true;

            fn region(&self) -> Option<<usize as LazyKey>::Region> {
                self.demand().region()
            }

            fn take_demand(
                &mut self,
                wanted: &mut Vec<usize>,
            ) -> Option<<usize as LazyKey>::Region> {
                self.demand_mut().take(wanted)
            }

            fn restore_demand(&mut self, unbuilt: &mut Vec<usize>) {
                self.demand_mut().restore(unbuilt);
            }

            fn decline(&mut self, keys: &[usize]) -> RenderUpdateImpact {
                match keys.first() {
                    Some(&end) if end < LazyMultiBoxRender::item_count(self) => {
                        LazyMultiBoxRender::set_item_count(self, end)
                    }
                    _ => RenderUpdateImpact::NONE,
                }
            }

            fn forget_declined(&mut self) -> RenderUpdateImpact {
                if self.demand_mut().forget_declined() {
                    RenderUpdateImpact::LAYOUT
                } else {
                    RenderUpdateImpact::NONE
                }
            }

            fn set_pinned(&mut self, keys: &[usize]) -> RenderUpdateImpact {
                <$object>::set_pinned(self, keys)
            }
        }
    )+};
}

index_lists! {
    RenderSliverList,
    RenderSliverVariedExtentList,
    RenderSliverFixedExtentList,
    RenderSliverGrid,
    RenderTreeSliver,
    RenderSliverCarousel,
    RenderSliverWheel,
}
