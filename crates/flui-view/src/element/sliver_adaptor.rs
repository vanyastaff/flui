//! `SliverAdaptorElement<R>`: element-tree backend shared by every lazy
//! multi-box sliver.
//!
//! # What this is
//!
//! The adaptor element is responsible for lazily building and disposing the
//! children of a multi-box sliver render object (`RenderSliverList`,
//! `RenderSliverGrid`, …). The responsibility is split across two crates and
//! generalized over the render object family via one trait,
//! [`LazyMultiBoxRender`]:
//!
//! - **Render half** (`flui-objects`): a concrete `RenderSliver` implementor
//!   states what it needs in its [`LazyDemand`](flui_rendering::lazy::LazyDemand)
//!   as it lays out: the absent children it wants and the region it keeps.
//! - **Element half** (this module): [`SliverAdaptorElement<R>`], whose manager
//!   is registered as a `ChildManager` in `BuildOwner`, takes that demand
//!   between two layout passes and has [`LazyChildren`] build and evict.
//!
//! A render object joins this family by implementing [`LazyMultiBoxRender`]
//! (its `Config` associated type carries whatever configuration knob the view
//! exposes: a per-item extent estimate, a grid delegate, …) and pairing it
//! with a `pub type Alias = SliverMultiBoxAdaptor<TheRenderObject>;`. No new
//! manager, behavior, or element type is needed.
//!
//! # Lifecycle
//!
//! 1. **first build**: the inner `RenderBehavior` creates the render object,
//!    and then `SliverAdaptorBehavior::register_manager` registers
//!    `Rc::clone(&self.manager)` in `BuildOwner::child_manager_registry` keyed
//!    by the sliver's `RenderId`, and has the keep-alive table lay the sliver
//!    out when a hold ends. The generic `RenderBehavior` has no way to
//!    reach this element's child-manager.
//! 2. **service**: `BuildOwner::service_child_requests` goes through the
//!    render objects whose demand is owed and calls
//!    [`SliverAdaptorManager::service`].
//! 3. **unmount**: the tree's owned-child walk snapshots the residents and
//!    retires descendants before their host. [`SliverAdaptorBehavior::on_unmount`]
//!    then unregisters the manager and removes the render object. Dense
//!    reconciliation still sees an empty `child_ids` list.
//!
//! # Invariant: host `child_ids` stays empty
//!
//! `build_into_views` returns `ChildViews::none()` so the dense reconciler in
//! `build_scope` never touches the lazy children. They live only in
//! [`LazyChildren`]; they are managed by `service_child_requests`, and a
//! resident whose lifecycle hook panics as it rebuilds is replaced through
//! `failed_child::replace_failed_child`, which re-points that map.

use std::{cell::RefCell, fmt, marker::PhantomData, rc::Rc};

use flui_foundation::{ElementId, RenderId, ViewKey, panic::FirstPanic};
use flui_objects::{
    CarouselConfig, CarouselItemFrames, ItemEffect, Placement, RenderSliverCarousel,
    RenderSliverFixedExtentList, RenderSliverGrid, RenderSliverList, StickyRows,
};
use flui_rendering::{
    RenderUpdateImpact, lazy::LazyKey, lazy::LazySlot, pipeline::PipelineCell,
    protocol::SliverProtocol,
};
use flui_semantics::SetSize;

use super::{
    Variable,
    behavior::{ElementBehavior, RenderBehavior, finish_render_build, should_build_render},
    child_manager::{ChildManager, ServicePass, ServiceResult},
    generic::ElementCore,
    lazy_children::{ChildSource, LazyChildren, ServiceScope},
    lazy_render::{FindKey, ItemBuilder, LazyMultiBoxRender, ShowsItemEffect},
    typed_element::Element,
};
use crate::{
    BoxedView, ElementOwner,
    key::hash_index::KeyHashIndex,
    tree::ElementTree,
    view::{RenderView, View},
};

/// Whether an update must re-consult the delegate for the resident children.
///
/// A builder delegate always must: it is an opaque closure that may read
/// state the adaptor cannot see, so a reused `Rc` says nothing about its
/// output. A static delegate's output is a function of its identity, so two
/// adaptors over the same [`StaticChildren`] (same builder and key callback
/// `Rc`s, same count) are the same delegate. Config changes
/// reach the render object through `update_render_object` and need no
/// resident refresh.
fn delegate_changed<R: LazyMultiBoxRender>(
    old: &SliverMultiBoxAdaptor<R>,
    new: &SliverMultiBoxAdaptor<R>,
) -> bool {
    match (&old.static_children, &new.static_children) {
        (Some(a), Some(b)) => !Rc::ptr_eq(a, b) || old.item_count != new.item_count,
        _ => true,
    }
}

// ============================================================================
// STATIC CHILDREN — the delegate behind every `list` constructor
// ============================================================================

/// A per-item wrapper applied as a child is built, given its logical index.
type ChildMap = Rc<dyn Fn(usize, BoxedView) -> BoxedView>;

/// A fixed `Vec<BoxedView>` served by index, with the key → index map that
/// lets a keyed child whose data moved be found without a callback.
///
/// `build` answers `None` out of range, and two delegates compare by the
/// identity of their `children`. The key map is built on the first lookup, keyed by
/// `key_hash` and decided by `key_eq` inside the bucket; the adaptor's
/// reconcile hands the callback the item's own key (the per-item wrapper's
/// salt is stripped before the call).
pub struct StaticChildren {
    children: Vec<BoxedView>,
    key_to_index: std::cell::OnceCell<KeyHashIndex>,
    /// Applied to each child as it is built (a per-item repaint boundary,
    /// say). The key map reads the raw children, so a wrapper that salts
    /// the key stays matchable through the unsalted callback key.
    map: Option<ChildMap>,
    /// The builder and key callback handed to adaptors, created once: two
    /// adaptors built over one delegate carry the same `Rc`s, which is what
    /// the adaptor's update compares to decide whether the residents need
    /// a refresh (identity of the children decides).
    delegate_pair: std::cell::OnceCell<(ItemBuilder<usize>, FindKey<usize>)>,
}

impl Drop for StaticChildren {
    fn drop(&mut self) {
        // Empty physical ownership before the first opaque destructor runs,
        // then destroy every child in insertion order and the mapper, each
        // under containment: a failure does not skip its successors, and the
        // first one is the one raised (ADR-0281 §3).
        let children = std::mem::take(&mut self.children);
        let map = self.map.take();
        let delegate_pair = self.delegate_pair.take();
        let mut first = flui_foundation::panic::FirstPanic::new();
        for child in children {
            first.contain(|| drop(child));
        }
        first.contain(|| drop(map));
        first.contain(|| drop(delegate_pair));
        first.resume();
    }
}

impl StaticChildren {
    /// Wrap `children` as a shared delegate.
    #[must_use]
    pub fn new(children: Vec<BoxedView>) -> Rc<Self> {
        Rc::new(Self {
            children,
            key_to_index: std::cell::OnceCell::new(),
            map: None,
            delegate_pair: std::cell::OnceCell::new(),
        })
    }

    /// Wrap `children` as a shared delegate whose every built item passes
    /// through `map` first.
    #[must_use]
    pub fn mapped(
        children: Vec<BoxedView>,
        map: impl Fn(BoxedView) -> BoxedView + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            children,
            key_to_index: std::cell::OnceCell::new(),
            map: Some(Rc::new(move |_index, child| map(child))),
            delegate_pair: std::cell::OnceCell::new(),
        })
    }

    /// The raw children, as handed in (before any mapping).
    #[must_use]
    pub fn children(&self) -> &[BoxedView] {
        &self.children
    }

    /// The number of children.
    #[must_use]
    pub fn len(&self) -> usize {
        self.children.len()
    }

    /// Whether there are no children.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }

    /// The child at `index` (mapped, if a mapper was given), or `None` past
    /// the end.
    #[must_use]
    pub fn build(&self, index: usize) -> Option<BoxedView> {
        let child = self.children.get(index).cloned()?;
        Some(match &self.map {
            Some(map) => map(index, child),
            None => child,
        })
    }

    /// The index of the first child carrying `key`.
    #[must_use]
    pub fn find_index_by_key(&self, key: &dyn ViewKey) -> Option<usize> {
        let map = self.key_to_index.get_or_init(|| {
            let mut map = KeyHashIndex::over(self.children.len());
            for (index, child) in self.children.iter().enumerate() {
                if let Some(child_key) = child.key() {
                    map.insert(child_key.key_hash(), index);
                }
            }
            map
        });
        map.candidates(key.key_hash()).find(|&index| {
            self.children[index]
                .key()
                .is_some_and(|child_key| child_key.key_eq(key))
        })
    }

    /// The builder and key callback an adaptor takes — the same pair every
    /// time for one delegate, so adaptors built over it compare as unchanged.
    fn delegate_pair(self: &Rc<Self>) -> (ItemBuilder<usize>, FindKey<usize>) {
        let (builder, find) = self.delegate_pair.get_or_init(|| {
            // The closures hold a weak reference: a strong one would keep
            // the delegate alive through its own cache, a cycle nothing
            // could break.
            let weak = Rc::downgrade(self);
            let builder: ItemBuilder<usize> = {
                let weak = weak.clone();
                Rc::new(move |index: usize| weak.upgrade().and_then(|this| this.build(index)))
            };
            let find: FindKey<usize> = Rc::new(move |key: &dyn ViewKey| {
                weak.upgrade().and_then(|this| this.find_index_by_key(key))
            });
            (builder, find)
        });
        (Rc::clone(builder), Rc::clone(find))
    }
}

impl std::fmt::Debug for StaticChildren {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticChildren")
            .field("len", &self.children.len())
            .finish_non_exhaustive()
    }
}

impl<R: LazyMultiBoxRender> SliverMultiBoxAdaptor<R> {
    /// Serve `children` through this adaptor: built by index, keyed children
    /// found by the delegate's key map.
    fn over_static_children(mut self, children: &Rc<StaticChildren>) -> Self {
        let (builder, find) = children.delegate_pair();
        self.static_children = Some(Rc::clone(children));
        self.item_count = ItemCount::Exact(children.len());
        self.builder = builder;
        self.find_index_by_key = Some(find);
        self
    }
}

// ============================================================================
// VIEW CONFIG
// ============================================================================

/// View configuration for a lazy multi-box sliver adaptor element, generic
/// over the render object family `R`.
///
/// Holds the item count, the render-object-specific `config`, and the item
/// builder. The element this view creates wraps `R` (the render half) and
/// owns a crate-private `SliverAdaptorManager<R>` that services
/// `ChildManager::service` calls post-layout.
///
/// [`SliverList`] and [`SliverGrid`] are type aliases over this struct;
/// their inherent constructors (`SliverList::new`, `SliverGrid::new`, …)
/// live in their own `impl` blocks below.
///
/// # Invariant: no dense children
///
/// [`has_children`](RenderView::has_children) returns `false` so
/// `build_into_views` returns `ChildViews::none()`. The dense reconciler must
/// never touch the lazy children: they are managed by `LazyChildren`
/// via `BuildOwner::service_child_requests`.
pub struct SliverMultiBoxAdaptor<R: LazyMultiBoxRender> {
    /// Render-object-specific configuration (the per-item extent estimate
    /// for a list, the grid delegate for a grid, …).
    pub(crate) config: R::Config,
    /// The [`StaticChildren`] delegate `builder` serves, when it is one:
    /// the adaptor keeps it alive (its closures hold only weak references)
    /// and compares it by identity on update. `None` for an opaque builder
    /// closure, which may read state the adaptor cannot see and is
    /// re-consulted on every update.
    pub(crate) static_children: Option<Rc<StaticChildren>>,
    /// Total number of items in the data source.
    pub(crate) item_count: ItemCount,
    /// Given a logical index, produces the item's view. Returns `None` when
    /// the index is past the end of the data source.
    pub(crate) builder: ItemBuilder<usize>,
    /// Maps an item's key to its current index in the data source, so a
    /// keyed child whose data moved *out of the resident band* is still
    /// found and its state kept. Keyed
    /// moves *within* the band need no callback: the reconcile matches
    /// residents by key on its own.
    pub(crate) find_index_by_key: Option<FindKey<usize>>,
    /// How these children map onto the semantic set a screen reader announces,
    /// or `None` for the default — every child a member, at its own logical
    /// index, in a set as large as `item_count`.
    ///
    /// Deliberately unresolved rather than defaulted at construction. The
    /// default is derived from `item_count`, and the static-children
    /// constructors set that count *after* calling `new` — so a mapping
    /// materialised in `new` would be frozen at the count that was known
    /// then (zero), and announce "item 1 of 0" for the rest of the view's
    /// life. Resolving on read means there is one source for the count and
    /// the two cannot drift, in whatever order a caller builds.
    ///
    /// `SliverList::separated` sets it explicitly, since its `2n - 1`
    /// children are `n` members.
    pub(crate) semantics: Option<SemanticSetMapping>,
    /// The collection's accessible name (`semantics_label`).
    pub(crate) semantics_label: Option<std::sync::Arc<str>>,
    /// How children slide into new positions after a roster change, or
    /// `None` to place them at once.
    pub(crate) placement: Option<Placement>,
    /// How an item is shown by its place in the viewport, or `None` as it is laid out.
    pub(crate) item_effect: Option<Rc<dyn ItemEffect>>,
}

impl<R: LazyMultiBoxRender> Clone for SliverMultiBoxAdaptor<R> {
    fn clone(&self) -> Self {
        Self {
            config: self.config.clone(),
            static_children: self.static_children.clone(),
            item_count: self.item_count,
            builder: Rc::clone(&self.builder),
            find_index_by_key: self.find_index_by_key.clone(),
            semantics: self.semantics.clone(),
            semantics_label: self.semantics_label.clone(),
            placement: self.placement.clone(),
            item_effect: self.item_effect.clone(),
        }
    }
}

impl<R: LazyMultiBoxRender> std::fmt::Debug for SliverMultiBoxAdaptor<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(R::KIND)
            .field("item_count", &self.item_count)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<R: LazyMultiBoxRender> SliverMultiBoxAdaptor<R> {
    /// An adaptor over any [`LazyMultiBoxRender`]: `config` is the render
    /// object's own knob, `item_count` the data source's length, `builder`
    /// the item factory (`None` past the end).
    ///
    /// This is how a render object outside this crate joins the lazy child
    /// lifecycle — implement the trait, construct the adaptor, and the
    /// element tree builds, retains, evicts and reconciles its children
    /// exactly as it does for [`SliverList`] and [`SliverGrid`]. (The
    /// aliases keep their own `new`; an inherent `new` on the generic type
    /// would collide with them.)
    #[must_use]
    pub fn with_config(
        config: R::Config,
        item_count: impl Into<ItemCount>,
        builder: ItemBuilder<usize>,
    ) -> Self {
        let item_count = item_count.into();
        Self {
            config,
            static_children: None,
            item_count,
            builder,
            find_index_by_key: None,
            semantics: None,
            semantics_label: None,
            placement: None,
            item_effect: None,
        }
    }

    /// Animate children into new positions after a roster change — see
    /// [`Placement`]. Honoured by the list and grid render objects.
    #[must_use]
    pub fn placement(mut self, placement: Placement) -> Self {
        self.placement = Some(placement);
        self
    }

    /// Replace the semantic-set mapping — see [`SemanticSetMapping`].
    #[must_use]
    pub fn semantics(mut self, semantics: SemanticSetMapping) -> Self {
        self.semantics = Some(semantics);
        self
    }

    /// Name the collection for assistive technology: the label of the list or
    /// grid node, announced when focus enters it.
    #[must_use]
    pub fn semantics_label(mut self, label: impl Into<std::sync::Arc<str>>) -> Self {
        self.semantics_label = Some(label.into());
        self
    }

    /// The mapping this view actually announces with: the one it was given,
    /// or the count-derived default resolved against the *current*
    /// `item_count`.
    pub(crate) fn effective_semantics(&self) -> SemanticSetMapping {
        self.semantics
            .clone()
            .unwrap_or_else(|| SemanticSetMapping::one_to_one(self.item_count))
    }

    /// The number of items: the declared count, or, for
    /// [`ItemCount::Unknown`], the builder probed for it (`2·log₂(n)` calls).
    #[must_use]
    pub fn resolved_item_count(&self) -> usize {
        match self.item_count {
            ItemCount::Exact(count) => count,
            ItemCount::Unknown => probe_item_count(&*self.builder),
        }
    }

    /// Install the key → index callback (see the field doc).
    ///
    /// Shared by every lazy multi-box adaptor — the callback's shape does
    /// not depend on the render object family.
    #[must_use]
    pub fn find_index_by_key(
        mut self,
        find: impl Fn(&dyn ViewKey) -> Option<usize> + 'static,
    ) -> Self {
        self.find_index_by_key = Some(Rc::new(find));
        self
    }

    /// Wrap every child this sliver builds: `wrap` receives the child's
    /// logical index and the child, and returns the view the sliver mounts
    /// in its place.
    ///
    /// A low-level hook for widgets that decorate a sliver they do not own
    /// (a focus marker per row, say). The wrapper must keep the child's key
    /// (salted, as `RepaintBoundary` does) so the reconcile still matches
    /// keyed rows, and must answer for exactly the children the sliver
    /// builds: it cannot add or drop children. Over static children the
    /// wrapped delegate is a new one, so call this once per value, not on
    /// every rebuild, or the residents are refreshed each time.
    #[must_use]
    pub fn map_children(mut self, wrap: impl Fn(usize, BoxedView) -> BoxedView + 'static) -> Self {
        let wrap: ChildMap = Rc::new(wrap);
        if let Some(children) = self.static_children.take() {
            let map: ChildMap = match children.map.clone() {
                Some(inner) => Rc::new(move |index, child| wrap(index, inner(index, child))),
                None => wrap,
            };
            let mapped = Rc::new(StaticChildren {
                children: children.children.clone(),
                key_to_index: std::cell::OnceCell::new(),
                map: Some(map),
                delegate_pair: std::cell::OnceCell::new(),
            });
            return self.over_static_children(&mapped);
        }
        let inner = Rc::clone(&self.builder);
        self.builder = Rc::new(move |index| inner(index).map(|child| wrap(index, child)));
        self
    }
}

impl<R: ShowsItemEffect> SliverMultiBoxAdaptor<R> {
    /// Show each item by its place in the viewport: a transform and an opacity from `effect`
    /// ([`ItemEffect`]). Scrolling builds nothing for it.
    #[must_use]
    pub fn item_effect(self, effect: impl ItemEffect) -> Self {
        self.shared_item_effect(Rc::new(effect))
    }

    /// The same with an effect shared across views, which compares by identity first.
    #[must_use]
    pub fn shared_item_effect(mut self, effect: Rc<dyn ItemEffect>) -> Self {
        self.item_effect = Some(effect);
        self
    }
}

// ============================================================================
// RenderView impl — generic over the render object family
// ============================================================================

impl<R: LazyMultiBoxRender> RenderView for SliverMultiBoxAdaptor<R> {
    type Protocol = SliverProtocol;
    type RenderObject = R;

    fn create_render_object(&self, _ctx: &crate::RenderObjectContext<'_>) -> Self::RenderObject {
        // `Unknown` is resolved HERE, in the first build, not when the view value
        // is built. A view is reconstructed on every rebuild, so probing in its
        // constructor would repeat `2·log₂(n)` builder calls every frame —
        // and a builder with side effects would see them.
        let mut render_object = R::create(&self.config, self.resolved_item_count());
        // A fresh object reports layout for any placement; it lays out anyway.
        let _ = render_object.set_placement(self.placement.as_ref());
        let _ = render_object.set_item_effect(self.item_effect.as_ref());
        let _ = render_object.set_semantic_set(self.effective_semantics().declared_set());
        let _ = render_object.set_collection_label(self.semantics_label.as_ref());
        render_object
    }

    fn update_render_object(
        &self,
        _ctx: &crate::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_rendering::RenderUpdateImpact {
        // A changed delegate (builder or key callback) is detected by the
        // behavior's `on_view_updated`, which sees both views: it flags the
        // resident refresh and marks this render object for layout. Here only
        // the render-side knobs speak.
        let count_impact = match self.item_count {
            // The declaration still names an exact length: push it, so a data
            // source that shrank or grew is honoured.
            ItemCount::Exact(count) => render_object.set_item_count(count),
            // Unknown: resolved at creation, and re-probed by `on_view_updated`
            // when the delegate actually changes. Re-probing here instead
            // would run the search on every rebuild, which is the cost this
            // whole arrangement exists to avoid.
            ItemCount::Unknown => flui_rendering::RenderUpdateImpact::NONE,
        };
        count_impact
            | render_object.set_semantic_set(self.effective_semantics().declared_set())
            | render_object.set_collection_label(self.semantics_label.as_ref())
            | render_object.update(&self.config)
            | render_object.set_placement(self.placement.as_ref())
            | render_object.set_item_effect(self.item_effect.as_ref())
    }

    /// Invariant: no dense children — the dense reconciler must not touch
    /// lazy children.
    fn has_children(&self) -> bool {
        false
    }

    fn visit_child_views(&self, _visitor: &mut dyn FnMut(&BoxedView)) {
        // No dense children to visit: this element only hosts lazy children.
    }
}

// ============================================================================
// View impl — creates a SliverAdaptorElement<R> with the shared behavior
// ============================================================================

impl<R: LazyMultiBoxRender> View for SliverMultiBoxAdaptor<R> {
    fn create_element(self: std::rc::Rc<Self>) -> crate::element::ElementKind {
        // Creates the adaptor element with the custom behavior instead of the
        // generic `RenderBehavior::new()` produced by `impl_render_view!`.
        // This is required so its first build registers the ChildManager, which
        // the generic RenderBehavior does not do. Routes through the
        // `RenderVariable` variant via the blanket impl below.
        crate::element::ElementKind::RenderVariable(Box::new(SliverAdaptorElement::<R>::new(
            std::rc::Rc::clone(&self),
            SliverAdaptorBehavior::<R>::new(&self),
        )))
    }
}

// `SliverMultiBoxAdaptor<R>` uses a custom adaptor behavior (not the generic
// `RenderBehavior`), so it needs its own `RenderElementBase` tag to route into
// `ElementKind::RenderVariable`; the `RenderBehavior` blanket impl in
// `element/kind.rs` does not cover this behavior.
impl<R: LazyMultiBoxRender> crate::element::RenderElementBase for SliverAdaptorElement<R> where
    flui_rendering::storage::RenderNode:
        From<Box<dyn flui_rendering::traits::RenderObject<SliverProtocol>>>
{
}

// ============================================================================

/// The host element of a lazy sliver and the render object it serves.
#[derive(Clone, Copy, Debug)]
struct HostAt {
    element: ElementId,
    render_id: RenderId,
}

/// The `ChildManager` implementation shared by every live lazy multi-box
/// adaptor element, generic over the render object family `R`.
///
/// It reads and writes the render object for [`LazyChildren`], which holds the
/// children and does the work of a service. Called by
/// `BuildOwner::service_child_requests` between two layout passes; not
/// reachable from any other path (single-threaded call site).
pub(crate) struct SliverAdaptorManager<R: LazyMultiBoxRender> {
    /// The children, by logical index.
    children: LazyChildren<usize>,
    /// The host and its render object. `None` until the host's first build
    /// registers the manager, which comes before a service runs, and after
    /// the host unmounted.
    at: Option<HostAt>,
    /// Item factory. `Rc` so it's shared with [`SliverMultiBoxAdaptor<R>`]
    /// without cloning the closure.
    builder: ItemBuilder<usize>,
    /// The view's key → index callback, if any (see
    /// [`SliverMultiBoxAdaptor::find_index_by_key`]).
    find_key: Option<FindKey<usize>>,
    /// The view's semantic-set mapping: with an index of `children`, the
    /// position of that child.
    semantics: SemanticSetMapping,
    /// Ties this manager to its render object family without storing an `R`
    /// value: the manager never owns a render object, only reads and writes
    /// one through `pipeline` by its id.
    _render: PhantomData<R>,
}

impl<R: LazyMultiBoxRender> fmt::Debug for SliverAdaptorManager<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverAdaptorManager")
            .field("at", &self.at)
            .field("children", &self.children.len())
            .field("semantics", &self.semantics)
            .finish_non_exhaustive()
    }
}

/// Lends the render object of the lazy host at `at` to `visit`.
///
/// # Panics
///
/// Panics when the object is another type or is lent already. The build owner
/// serves a host whose node is in the render tree, and lends an object to one
/// reader at a time.
fn with_render_object<R: LazyMultiBoxRender>(
    pipeline: &PipelineCell,
    at: HostAt,
    visit: impl FnOnce(&mut R) -> RenderUpdateImpact,
) -> RenderUpdateImpact {
    let HostAt { element, render_id } = at;
    pipeline
        .update_render_object::<R>(render_id, visit)
        .unwrap_or_else(|| {
            panic!(
                "BUG: the lazy host {element:?} cannot be lent its render object {render_id:?}, \
                 a {}",
                R::KIND
            )
        })
}

impl<R: LazyMultiBoxRender> ChildManager for SliverAdaptorManager<R> {
    fn service(
        &mut self,
        pass: ServicePass,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
        pipeline: &PipelineCell,
    ) -> ServiceResult {
        let at = self
            .at
            .expect("BUG: a registered child manager knows its host");
        let wanted = self.children.begin();
        let mut region = None;
        let mut item_count = 0;
        let _unchanged = with_render_object::<R>(pipeline, at, |render_object| {
            region = match pass {
                ServicePass::Build => render_object.take_demand(wanted),
                ServicePass::EvictOnly => render_object.region(),
            };
            item_count = render_object.item_count();
            RenderUpdateImpact::NONE
        });
        let Some(region) = region else {
            return ServiceResult::Settled;
        };
        // A host moved by a `GlobalKey` has attached its render object again since the last
        // service, and the earlier handle refuses every mark.
        watch_for_releases(at, owner, pipeline);

        let host_view_type = tree
            .get(at.element)
            .map(|node| node.element().view_type_id())
            .expect("BUG: a lazy host is live while its children are served");
        let worked = self.children.serve(
            pass,
            region,
            &ChildSource {
                builder: &*self.builder,
                find_key: self.find_key.as_deref(),
                holds: &|index| index < item_count,
                slot_of: &|index| LazySlot::Index(self.semantics.slot_for(index)),
                ends_at_decline: R::ENDS_AT_DECLINE,
            },
            &mut ServiceScope {
                host: at.element,
                host_view_type,
                tree,
                owner,
            },
        );

        let outcome = self.children.outcome();
        let unbuilt = !outcome.unbuilt.is_empty();
        let impact = with_render_object::<R>(pipeline, at, |render_object| {
            let declined = if outcome.declined.is_empty() {
                RenderUpdateImpact::NONE
            } else {
                render_object.decline(outcome.declined)
            };
            if unbuilt && pass == ServicePass::Build {
                render_object.restore_demand(outcome.unbuilt);
            }
            declined | render_object.set_pinned(outcome.pinned)
        });
        if worked || !impact.is_none() {
            ServiceResult::Worked { unbuilt }
        } else {
            ServiceResult::Settled
        }
    }

    fn restore_unserved(&mut self, pipeline: &PipelineCell) {
        let Some(at) = self.at else {
            return;
        };
        let outcome = self.children.outcome();
        // An object that cannot be lent is what the service panicked for, and its demand was
        // not taken.
        let _lent = pipeline.update_render_object::<R>(at.render_id, |render_object| {
            let declined = if outcome.declined.is_empty() {
                RenderUpdateImpact::NONE
            } else {
                render_object.decline(outcome.declined)
            };
            render_object.restore_demand(outcome.unbuilt);
            declined
        });
    }

    fn host(&self) -> Option<ElementId> {
        self.at.map(|at| at.element)
    }

    fn forget_child(&mut self, child: ElementId) {
        self.children.forget(child);
    }

    fn resident_slot(&self, child: ElementId) -> Option<LazySlot> {
        let index = self.children.key_of(child)?;
        Some(LazySlot::Index(self.semantics.slot_for(index)))
    }

    fn seat_resident(&mut self, slot: LazySlot, child: ElementId) {
        let index = usize::of_slot(slot)
            .expect("BUG: a sliver's host is handed back the index it answered");
        self.children.seat(index, child);
    }

    fn extend_children(&self, out: &mut Vec<ElementId>) {
        out.extend(self.children.iter());
    }

    fn retire_children(&mut self) {
        self.children.clear();
    }
}

/// Has the keep-alive table lay the sliver at `at` out when a hold ends.
fn watch_for_releases(at: HostAt, owner: &ElementOwner<'_>, pipeline: &PipelineCell) {
    let handle = pipeline
        .with(|pipeline_owner| pipeline_owner.local_render_invalidation_handle(at.render_id));
    if let Some(handle) = handle {
        owner.keep_alive.watch(at.element, handle);
    }
}

// ============================================================================
// BEHAVIOR
// ============================================================================

/// `ElementBehavior` for the lazy multi-box adaptor element, generic over the
/// render object family `R`.
///
/// Wraps [`RenderBehavior<SliverMultiBoxAdaptor<R>>`] (which handles
/// render-object creation and removal) and additionally:
/// - **first build**: stamps the host and its render object on the manager and
///   registers it in `BuildOwner::child_manager_registry` keyed by the
///   sliver's `RenderId`, which the generic `RenderBehavior` cannot do: it
///   does not reach the manager.
/// - **unmount**: retires the host after the owned-child walk visits residents (needed
///   because the host's own `child_ids` stays empty, so the normal
///   dense-unmount walk can't reach them) and unregisters from the registry.
pub(crate) struct SliverAdaptorBehavior<R: LazyMultiBoxRender> {
    /// Handles the render object's creation / update / removal.
    inner: RenderBehavior<SliverMultiBoxAdaptor<R>>,
    /// Shared manager; `Rc` lets `create` insert a clone into the registry
    /// without moving out of `self`.
    manager: Rc<RefCell<SliverAdaptorManager<R>>>,
}

impl<R: LazyMultiBoxRender> fmt::Debug for SliverAdaptorBehavior<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SliverAdaptorBehavior")
            .field("render_id", &self.inner.render_id)
            .field("manager", &self.manager)
            .finish()
    }
}

impl<R: LazyMultiBoxRender> SliverAdaptorBehavior<R> {
    fn new(view: &SliverMultiBoxAdaptor<R>) -> Self {
        Self {
            inner: RenderBehavior::new(),
            manager: Rc::new(RefCell::new(SliverAdaptorManager {
                children: LazyChildren::new(),
                at: None,
                builder: Rc::clone(&view.builder),
                find_key: view.find_index_by_key.clone(),
                semantics: view.effective_semantics(),
                _render: PhantomData,
            })),
        }
    }

    /// Schedules the layout that carries a reconcile.
    ///
    /// Marking the children stale on its own is inert: the reconcile runs
    /// *inside* the service that follows a layout, so a sliver left clean
    /// keeps handing out the slots it was stamped with until something
    /// unrelated lays it out.
    fn schedule_resident_refresh(&self, core: &ElementCore<SliverMultiBoxAdaptor<R>, Variable>) {
        if let (Some(render_id), Some(pipeline)) = (self.inner.render_id, core.pipeline_owner()) {
            pipeline.with_mut(|pipeline_owner| pipeline_owner.mark_needs_layout(render_id));
        }
    }
}

impl<R: LazyMultiBoxRender> SliverAdaptorBehavior<R>
where
    flui_rendering::storage::RenderNode:
        From<Box<dyn flui_rendering::traits::RenderObject<SliverProtocol>>>,
{
    /// Registers the manager under the render object the first build created,
    /// and has the keep-alive table lay that object out when a hold ends.
    fn register_manager(
        &mut self,
        core: &ElementCore<SliverMultiBoxAdaptor<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        // The registration belongs here and not in the generic
        // `RenderBehavior`, since only this behavior knows about the
        // child-manager registry. A registered manager always knows both its
        // element and its render object.
        let (Some(element), Some(render_id), Some(pipeline)) =
            (core.self_id(), self.inner.render_id, core.pipeline_owner())
        else {
            // No PipelineOwner in scope (a pure-element test), so no render
            // object states a demand.
            tracing::warn!(
                "a lazy sliver has no render object; its child manager is not registered"
            );
            return;
        };
        let at = HostAt { element, render_id };
        self.manager.borrow_mut().at = Some(at);
        owner.register_child_manager(
            render_id,
            Rc::clone(&self.manager) as Rc<RefCell<dyn ChildManager>>,
        );
        watch_for_releases(at, owner, pipeline);
        tracing::debug!(?render_id, "registered the child manager of a lazy sliver");
    }
}

impl<R: LazyMultiBoxRender> ElementBehavior<SliverMultiBoxAdaptor<R>, Variable>
    for SliverAdaptorBehavior<R>
where
    flui_rendering::storage::RenderNode:
        From<Box<dyn flui_rendering::traits::RenderObject<SliverProtocol>>>,
{
    fn debug_kind(&self) -> &'static str {
        R::KIND
    }

    /// Creates or configures the render object, as `RenderBehavior` does, and
    /// returns no child: the dense reconciler must not touch lazy children.
    ///
    /// The manager is registered as soon as the render object stands, before
    /// anything else that can panic: a list that has the one without the other
    /// would lay out and never be served.
    fn build_into_views(
        &mut self,
        core: &mut ElementCore<SliverMultiBoxAdaptor<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) -> crate::view::ChildViews {
        let children = crate::view::ChildViews::none();
        if !should_build_render(core.state(), self.inner.render_id) {
            return children;
        }
        if self.inner.render_id.is_none() {
            self.inner.create(core, owner);
            self.register_manager(core, owner);
        } else {
            self.inner.push_config(core, owner);
        }
        finish_render_build(core.state(), self.inner.render_id, children.len());
        children
    }

    /// Unregisters the manager and removes the render object after the owned
    /// child walk has retired its residents.
    fn on_unmount(
        &mut self,
        core: &mut ElementCore<SliverMultiBoxAdaptor<R>, Variable>,
        owner: &mut ElementOwner<'_>,
    ) {
        // The ownership walk retires the residents before this host.
        // Dense reconcile slots stay empty; there is no deferred second teardown.

        // Unregister from the child-manager registry so no future
        // `service_child_requests` call hits a stale entry.
        if let Some(render_id) = self.inner.render_id {
            owner.unregister_child_manager(render_id);
            tracing::debug!(
                ?render_id,
                "SliverAdaptorBehavior: unregistered child manager"
            );
        }
        self.manager.borrow_mut().at = None;

        // Remove the render object via the inner behavior.
        self.inner.on_unmount(core, owner);
    }

    fn on_update(
        &mut self,
        core: &ElementCore<SliverMultiBoxAdaptor<R>, Variable>,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        self.inner.on_update(core, owner);
    }

    /// Hands the manager the delegate of the new view, and has the residents
    /// updated from it in the service that follows the layout scheduled here.
    fn on_view_updated(
        &mut self,
        core: &ElementCore<SliverMultiBoxAdaptor<R>, Variable>,
        old_view: &SliverMultiBoxAdaptor<R>,
        owner: &mut ElementOwner<'_>,
    ) {
        // The count and the config reach the render object in the build this
        // update schedules (`RenderView::update_render_object`).
        self.inner.on_view_updated(core, old_view, owner);

        let view = core.view();
        // A builder delegate is a fresh closure per build and never compares
        // equal, so it always refreshes the residents. The same static
        // children read the same.
        let delegate_changed = delegate_changed(old_view, view);
        // What the manager held is the application's to drop, so it goes when
        // this returns, after the manager's borrow has ended.
        let _replaced = {
            let mut manager = self.manager.borrow_mut();
            // The mapping can change while the delegate does not: same static
            // children, same count, a different numbering. The residents then
            // read the same content and announce different positions, and the
            // reconcile is what stamps them.
            let semantics = view.effective_semantics();
            let semantics_changed = manager.semantics.differs_from(&semantics);
            if !delegate_changed && !semantics_changed {
                return;
            }
            manager.children.mark_stale();
            let semantics = std::mem::replace(&mut manager.semantics, semantics);
            let delegate = delegate_changed.then(|| {
                (
                    std::mem::replace(&mut manager.builder, Rc::clone(&view.builder)),
                    std::mem::replace(&mut manager.find_key, view.find_index_by_key.clone()),
                )
            });
            (semantics, delegate)
        };
        if delegate_changed {
            self.renew_source(core);
        }
        // The reconcile runs in the service after a layout: a delegate
        // swap with an unchanged count and config would otherwise leave the
        // sliver clean and the residents stale until something else laid it
        // out.
        self.schedule_resident_refresh(core);
    }

    fn render_id(&self) -> Option<RenderId> {
        self.inner.render_id()
    }

    fn hosts_lazy_children(&self) -> bool {
        true
    }

    /// # Panics
    ///
    /// Panics with a `BUG:` inside a service of this host, which writes the
    /// map this reads: a service hands the positions it writes down by value.
    fn lazy_slot_of(&self, child: ElementId) -> Option<LazySlot> {
        let manager = self.manager.try_borrow().unwrap_or_else(|_| {
            panic!(
                "BUG: the lazy host of {:?} was asked for the position of {child:?} while it \
                 serves its children",
                self.inner.render_id
            )
        });
        manager.resident_slot(child)
    }
}

impl<R: LazyMultiBoxRender> SliverAdaptorBehavior<R> {
    /// Tells the render object that its builder was replaced: the keys the
    /// earlier one declined are asked for again, and a source of unknown
    /// length that grew has its new length.
    fn renew_source(&self, core: &ElementCore<SliverMultiBoxAdaptor<R>, Variable>) {
        let (Some(render_id), Some(pipeline)) = (self.inner.render_id, core.pipeline_owner())
        else {
            return;
        };
        // A changed delegate under `ItemCount::Unknown` may mean a changed
        // length, and nothing else can discover a GROWN one: a declined index
        // only ever shrinks the count, so a paged feed that gained a page
        // (the case this variant's own doc names) would never have its new
        // indices requested.
        //
        // The check is ONE builder call, not a re-search. `delegate_changed`
        // is true on every rebuild for a builder delegate, so re-probing here
        // unconditionally would restore the per-rebuild search this design
        // exists to avoid. Asking the builder for the index one past the end
        // is O(1) and answers the only question that matters: `None` means
        // the length is unchanged or shrank, and a declined index already
        // handles shrinking; `Some` means it grew, and only then is a full
        // search worth running.
        let grown = if core.view().item_count == ItemCount::Unknown {
            let current = pipeline.with(|pipeline_owner| {
                pipeline_owner
                    .render_object::<R>(render_id)
                    .map(R::item_count)
            });
            current.and_then(|current| regrown_item_count(current, &*core.view().builder))
        } else {
            None
        };
        let _lent = pipeline.update_render_object::<R>(render_id, |render_object| {
            let forgotten = render_object.forget_declined();
            grown.map_or(forgotten, |count| {
                forgotten | render_object.set_item_count(count)
            })
        });
    }
}

// ============================================================================
// TYPE ALIAS
// ============================================================================

/// Element type for the lazy multi-box adaptor, generic over the render
/// object family `R`.
///
/// Wraps `R` (via [`SliverAdaptorBehavior<R>`]) and owns a
/// [`SliverAdaptorManager<R>`] registered in `BuildOwner`'s
/// `child_manager_registry`. Post-layout, `BuildOwner::service_child_requests`
/// drives the manager to build or evict lazy children.
///
/// External consumers create adaptor elements through
/// [`SliverMultiBoxAdaptor::create_element`](View::create_element) (or
/// [`ListView::builder`](crate::BuildContext)) — not through this alias
/// directly — so `pub(crate)` is sufficient.
pub(crate) type SliverAdaptorElement<R> =
    Element<SliverMultiBoxAdaptor<R>, Variable, SliverAdaptorBehavior<R>>;

// ============================================================================
// SLIVER LIST — RenderSliverList as a LazyMultiBoxRender
// ============================================================================

/// Render-object-specific configuration for [`RenderSliverList`] under the
/// generic [`SliverMultiBoxAdaptor`] adaptor.
///
/// A named, `#[non_exhaustive]` struct rather than a bare `f64`: downstream
/// code constructs it through [`ListConfig::new`] and reads its fields, so a
/// future knob can be added without breaking a caller — a struct literal
/// would break on any new field, `Default` or not, which is why literals are
/// not part of the contract.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ListConfig {
    /// Default per-item extent (logical pixels), used to seed the virtualizer
    /// until real measurements arrive from laid-out children.
    pub item_extent_estimate: f64,
    /// The headers of the list's sections, when the header of the section at
    /// the leading edge sticks there ([`StickyRows`]).
    pub sticky_rows: Option<Rc<StickyRows>>,
}

impl ListConfig {
    /// A list config with the given per-item extent estimate and no sticky rows.
    #[must_use]
    pub const fn new(item_extent_estimate: f64) -> Self {
        Self {
            item_extent_estimate,
            sticky_rows: None,
        }
    }

    /// The same config, sticking the header of the section at the leading edge.
    #[must_use]
    pub fn sticky_rows(mut self, rows: impl Into<Rc<StickyRows>>) -> Self {
        let rows: Rc<StickyRows> = rows.into();
        self.sticky_rows = Some(rows);
        self
    }
}

impl LazyMultiBoxRender for RenderSliverList {
    fn set_semantic_set(&mut self, set: Option<SetSize>) -> flui_rendering::RenderUpdateImpact {
        RenderSliverList::set_semantic_set(self, set)
    }

    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverList::set_collection_label(self, label)
    }
    type Config = ListConfig;

    const KIND: &'static str = "SliverList";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        let mut list = RenderSliverList::new(item_count, config.item_extent_estimate);
        let _ = list.set_sticky_rows(config.sticky_rows.as_ref());
        list
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_default_extent_estimate(config.item_extent_estimate)
            | self.set_sticky_rows(config.sticky_rows.as_ref())
    }

    fn item_count(&self) -> usize {
        RenderSliverList::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderSliverList::set_item_count(self, item_count)
    }

    fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverList::set_placement(self, placement)
    }

    fn set_item_effect(
        &mut self,
        effect: Option<&Rc<dyn ItemEffect>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverList::set_item_effect(self, effect)
    }
}

/// The new length of an [`ItemCount::Unknown`] source that has grown past
/// `current`, or `None` when it has not.
///
/// Costs **one** builder call in the common case: the index just past the
/// known end either exists (the source grew, and only then is a full
/// [`probe_item_count`] search worth running) or does not (unchanged, or
/// shrank — which the adaptor's own clamp already handles). That bound is the
/// point. `on_view_updated` runs this on every rebuild, because a builder
/// delegate is a fresh closure each build and so always compares as changed,
/// so anything heavier here restores the per-rebuild search that resolving at
/// mount exists to avoid.
///
/// An already-unbounded `current` short-circuits to `None` without calling the
/// builder at all. The sentinel cannot grow; an endless builder would answer
/// `Some` at that index and send every rebuild through the full search; and
/// asking user code for index `usize::MAX` is a plausible way to overflow
/// arithmetic inside it.
fn regrown_item_count(
    current: usize,
    builder: &dyn Fn(usize) -> Option<BoxedView>,
) -> Option<usize> {
    if current == usize::MAX {
        return None;
    }
    item_exists(builder, current).then(|| probe_item_count(builder))
}

/// How many items a lazy sliver has, when the caller knows.
///
/// [`Unknown`](ItemCount::Unknown) is for a source whose length only its
/// builder can answer — a paged feed, a generator. It is resolved once, by
/// probing the builder, rather than discovered a band at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the caller knows the length or only the builder does"
)]
pub enum ItemCount {
    /// The caller knows the length. Always prefer this: it costs nothing,
    /// where [`Unknown`](Self::Unknown) costs `2·log₂(n)` builder calls once.
    Exact(usize),
    /// Only the builder knows. It must answer `None` for every index past the
    /// end and `Some` for every index before it — a builder that is `None` in
    /// the middle of its range truncates there.
    ///
    /// The length is searched for once, in the first build. After that each rebuild costs
    /// **one** builder call — asking whether the index just past the known end
    /// exists — and only a `Some` there, meaning the source actually grew,
    /// escalates to another search. A builder with side effects therefore sees
    /// `2·log₂(n)` calls in the first build, one per rebuild, and another `2·log₂(n)`
    /// on each growth.
    ///
    /// One exception, and it is observable to a side-effectful builder: a
    /// source the initial search classified as *endless* — every index answers
    /// `Some`, so the length is `usize::MAX` — costs **zero** calls per
    /// rebuild. It cannot grow, so there is nothing to ask about, and asking
    /// would mean handing user code the index `usize::MAX`.
    Unknown,
}

impl From<usize> for ItemCount {
    /// `usize::MAX` becomes [`Unknown`](ItemCount::Unknown), not
    /// `Exact(usize::MAX)`.
    ///
    /// That value was the sentinel ADR-0053 recorded for "only the builder
    /// knows the length", so translating it is what it always meant. Mapping
    /// it to an exact count instead would keep every existing caller
    /// compiling *and* keep them on the old behaviour — advertising a sentinel
    /// extent and converging through later clamps — which is precisely the
    /// defect being fixed. A list that genuinely holds `usize::MAX` items
    /// cannot be materialised anyway; the window bounds it either way.
    fn from(count: usize) -> Self {
        if count == usize::MAX {
            Self::Unknown
        } else {
            Self::Exact(count)
        }
    }
}

/// Resolve an [`ItemCount::Unknown`] by probing `builder` for its end.
///
/// Doubling search for an upper bound, then bisection. Two properties, both
/// deliberate:
///
/// * **It probes, it does not build.** The builder returns a view *value* and
///   nothing is mounted, so the search costs `2·log₂(n)` closure calls and the
///   allocations they make. Supplying the count is still the cheaper option.
/// * **The overflow case cannot throw.** A builder that answers `Some` for
///   every index is infinite, which is a legitimate thing to write, so the
///   search reports `usize::MAX` and lets the caller's window bound it — the
///   same answer the unbounded-window path already gives.
///
/// Every probe goes through `item_exists`, the same panic boundary the
/// adaptor's own builder calls use, so a panicking builder does not unwind out
/// of the mount and abort the whole sliver. A panic counts the index as
/// **present**, because that is what the boundary does with it: the item
/// exists and renders the registered error view. Truncating the list at a
/// panicking index instead would silently shorten it because one row threw,
/// which is the worse failure — and the search's own upper bound still caps a
/// builder that panics everywhere.
///
/// The view a probe builds is discarded. A builder with side effects per index
/// therefore sees calls for indices that are never mounted, which is why
/// supplying the count is the cheaper option.
#[must_use]
pub fn probe_item_count(builder: &dyn Fn(usize) -> Option<BoxedView>) -> usize {
    // `lo` is a count known to be reachable (every index below it exists);
    // `hi` is a count known to be past the end, once the loop settles.
    let exists = |index: usize| item_exists(builder, index);
    if !exists(0) {
        return 0;
    }
    let mut lo: usize = 1;
    let mut hi: usize = 2;
    while exists(hi - 1) {
        lo = hi;
        // On overflow, clamp the upper bound to `usize::MAX` and let the
        // bisection below decide. Returning `usize::MAX` here instead would
        // misreport every finite source whose length happens to sit in the
        // top half of the range: at this point only index `hi - 1` has been
        // shown to exist, and nothing above it has been tested at all.
        hi = hi.saturating_mul(2);
        if hi == usize::MAX && exists(usize::MAX - 1) {
            // Even the last representable index yields a child, so the source
            // is unbounded in any sense that matters. An always-`Some`
            // builder is a legitimate infinite source, so this reports the sentinel the
            // unbounded-window path already handles.
            return usize::MAX;
        }
    }
    // Invariant: index `lo - 1` exists, index `hi - 1` does not.
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if exists(mid - 1) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
}

/// The canonical lazy-sliver adaptor over [`RenderSliverList`].
///
/// See [`SliverMultiBoxAdaptor`]'s type-level doc for the shared lifecycle;
/// this alias's own constructors below (`new`, `separated`, `list`) are the
/// public surface `flui-widgets`' `ListView` builds on.
pub type SliverList = SliverMultiBoxAdaptor<RenderSliverList>;

impl SliverList {
    /// Construct a new lazy-sliver adaptor view configuration.
    ///
    /// # Panics
    ///
    /// Panics if `item_extent_estimate` is not finite and positive — a zero or
    /// negative estimate seeds the virtualizer with an invalid band width.
    pub fn new(
        item_count: impl Into<ItemCount>,
        item_extent_estimate: f64,
        builder: ItemBuilder<usize>,
    ) -> Self {
        assert!(
            item_extent_estimate.is_finite() && item_extent_estimate > 0.0,
            "item_extent_estimate must be finite and positive, got {item_extent_estimate}",
        );
        SliverMultiBoxAdaptor::with_config(
            ListConfig::new(item_extent_estimate),
            item_count,
            builder,
        )
    }

    /// Construct a lazy-sliver adaptor that interleaves `item_count` items
    /// with separators placed between them.
    ///
    /// Even logical indices delegate to `item_builder(index / 2)`, odd logical
    /// indices to `separator_builder((index - 1) / 2)`. The effective child
    /// count is `2 * item_count - 1` for `item_count > 0`, and `0` when
    /// `item_count` is `0`.
    ///
    /// This is an inherent `SliverList` constructor, not a `flui-widgets`
    /// wrapper type, because `.separated` produces the exact same
    /// `SliverList` view FLUI already has — just a different interleaving
    /// builder; `new`, `separated` and `list` all construct one `SliverList`
    /// view.
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`SliverList::new`]
    /// (`item_extent_estimate` must be finite and positive), and when
    /// `item_count` is large enough that `2 * item_count` overflows `usize`.
    pub fn separated(
        item_count: usize,
        item_extent_estimate: f64,
        item_builder: ItemBuilder<usize>,
        separator_builder: ItemBuilder<usize>,
    ) -> Self {
        let child_count = item_count
            .checked_mul(2)
            .expect("SliverList::separated: item_count so large that twice it overflows usize")
            .saturating_sub(1);
        let builder: ItemBuilder<usize> = Rc::new(move |index: usize| {
            // Out-of-range consultation answers `None` before either
            // user builder runs.
            if index >= child_count {
                return None;
            }
            if index.is_multiple_of(2) {
                (item_builder)(index / 2)
            } else {
                // The separator builder must return a view; a `None` here
                // would silently truncate the list at the first separator.
                let separator = (separator_builder)((index - 1) / 2);
                debug_assert!(
                    separator.is_some(),
                    "separator_builder must return a view for every in-range index"
                );
                separator
            }
        });
        // The children are `2n - 1`; the SET is the `n` items. Without this the
        // separators are announced as members and the real items get positions
        // 1, 3, 5 — which is what a derivation from the logical index alone
        // does, and why `crates/flui-rendering/ARCHITECTURE.md` named this
        // constructor as the reason a naive derivation is wrong.
        Self::new(child_count, item_extent_estimate, builder).semantics(
            SemanticSetMapping::interleaved(
                Rc::new(|logical: usize| {
                    // Even logical index -> item `logical / 2`; odd -> a
                    // separator, which is not a member and gets no position.
                    logical.is_multiple_of(2).then_some(logical / 2)
                }),
                item_count,
            ),
        )
    }

    /// Construct a lazy-sliver adaptor over a fixed list of pre-built child
    /// views.
    ///
    /// Logical index `i` serves `children[i]`.
    ///
    /// The lazy-adaptor protocol may re-consult the builder for an
    /// already-resident index (a reconcile, after a delegate change), so
    /// an owned `Vec<BoxedView>` cannot be handed out by value more than
    /// once. Each call instead clones the stored [`BoxedView`], which shares
    /// its allocation: every call hands back the same view, the one a
    /// refreshed resident's element already holds.
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`SliverList::new`].
    pub fn list(item_extent_estimate: f64, children: Vec<BoxedView>) -> Self {
        Self::over(item_extent_estimate, &StaticChildren::new(children))
    }

    /// The same as [`Self::list`] over an already shared delegate: two views
    /// built over one `Rc` compare as the same delegate on update, so the
    /// residents are not refreshed (identity decides).
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`SliverList::new`].
    #[must_use]
    pub fn over(item_extent_estimate: f64, children: &Rc<StaticChildren>) -> Self {
        Self::new(0, item_extent_estimate, Rc::new(|_| None)).over_static_children(children)
    }

    /// Stick the header of the section at the leading edge: `rows` names the
    /// indices that head a section, and the header of the first visible row
    /// is painted at the leading edge over the rows until the next header
    /// pushes it off. The header stays built while the band has left it, and
    /// its extent is the list's scroll obstruction. One level pins.
    #[must_use]
    pub fn sticky_rows(self, rows: impl Into<Rc<StickyRows>>) -> Self {
        Self {
            config: self.config.sticky_rows(rows),
            ..self
        }
    }
}

// ============================================================================
// SLIVER GRID — RenderSliverGrid as a LazyMultiBoxRender
// ============================================================================

impl LazyMultiBoxRender for RenderSliverGrid {
    fn set_semantic_set(&mut self, set: Option<SetSize>) -> flui_rendering::RenderUpdateImpact {
        RenderSliverGrid::set_semantic_set(self, set)
    }

    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverGrid::set_collection_label(self, label)
    }
    type Config = Rc<dyn flui_rendering::delegates::SliverGridDelegate>;

    const KIND: &'static str = "SliverGrid";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        RenderSliverGrid::with_shared_delegate(Rc::clone(config), item_count)
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_grid_delegate(Rc::clone(config))
    }

    fn item_count(&self) -> usize {
        RenderSliverGrid::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderSliverGrid::set_item_count(self, item_count)
    }

    fn set_placement(
        &mut self,
        placement: Option<&Placement>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverGrid::set_placement(self, placement)
    }

    fn set_item_effect(
        &mut self,
        effect: Option<&Rc<dyn ItemEffect>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverGrid::set_item_effect(self, effect)
    }
}

/// The canonical lazy-grid adaptor over [`RenderSliverGrid`].
///
/// See [`SliverMultiBoxAdaptor`]'s type-level doc for the shared lifecycle;
/// this alias's own constructor below is the public surface `flui-widgets`'
/// `GridView` builds on.
pub type SliverGrid = SliverMultiBoxAdaptor<RenderSliverGrid>;

impl SliverGrid {
    /// Constructs a new lazy-grid view configuration.
    pub fn new(
        grid_delegate: impl flui_rendering::delegates::SliverGridDelegate + 'static,
        item_count: usize,
        builder: ItemBuilder<usize>,
    ) -> Self {
        let grid_delegate: Rc<dyn flui_rendering::delegates::SliverGridDelegate> =
            Rc::new(grid_delegate);
        SliverMultiBoxAdaptor::with_config(grid_delegate, item_count, builder)
    }

    /// A grid over a fixed list of children, served lazily by index with the
    /// delegate's key map.
    #[must_use]
    pub fn list(
        grid_delegate: impl flui_rendering::delegates::SliverGridDelegate + 'static,
        children: Vec<BoxedView>,
    ) -> Self {
        Self::over(Rc::new(grid_delegate), &StaticChildren::new(children))
    }

    /// [`Self::list`] over already shared children, with a delegate its view
    /// shares across rebuilds so an unchanged delegate keeps its identity.
    #[must_use]
    pub fn over(
        grid_delegate: Rc<dyn flui_rendering::delegates::SliverGridDelegate>,
        children: &Rc<StaticChildren>,
    ) -> Self {
        SliverMultiBoxAdaptor::with_config(grid_delegate, 0, Rc::new(|_| None))
            .over_static_children(children)
    }
}

// ============================================================================
// SLIVER FIXED EXTENT LIST — RenderSliverFixedExtentList as a LazyMultiBoxRender
// ============================================================================

/// The one knob of a fixed-extent list: every child's main-axis extent.
///
/// `#[non_exhaustive]` with a constructor, like [`ListConfig`]: a future knob
/// is additive through [`FixedExtentConfig::new`], never through a literal.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct FixedExtentConfig {
    /// Main-axis extent every child is laid out to (logical pixels).
    pub item_extent: f64,
}

impl FixedExtentConfig {
    /// A config with the given per-child extent.
    #[must_use]
    pub const fn new(item_extent: f64) -> Self {
        Self { item_extent }
    }
}

impl LazyMultiBoxRender for RenderSliverFixedExtentList {
    fn set_semantic_set(&mut self, set: Option<SetSize>) -> flui_rendering::RenderUpdateImpact {
        RenderSliverFixedExtentList::set_semantic_set(self, set)
    }

    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverFixedExtentList::set_collection_label(self, label)
    }
    type Config = FixedExtentConfig;

    const KIND: &'static str = "SliverFixedExtentList";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        RenderSliverFixedExtentList::new(config.item_extent, item_count)
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_item_extent(config.item_extent)
    }

    fn item_count(&self) -> usize {
        RenderSliverFixedExtentList::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderSliverFixedExtentList::set_item_count(self, item_count)
    }

    fn set_item_effect(
        &mut self,
        effect: Option<&Rc<dyn ItemEffect>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverFixedExtentList::set_item_effect(self, effect)
    }
}

/// A lazily built list whose children all share one main-axis extent: the
/// index math needs no measurement, so any offset is a multiplication.
pub type SliverFixedExtentList = SliverMultiBoxAdaptor<RenderSliverFixedExtentList>;

impl SliverFixedExtentList {
    /// A fixed-extent list of `item_count` children built on demand.
    ///
    /// # Panics
    ///
    /// Panics if `item_extent` is not finite or not greater than zero.
    #[must_use]
    pub fn new(item_extent: f64, item_count: usize, builder: ItemBuilder<usize>) -> Self {
        assert!(
            item_extent.is_finite() && item_extent > 0.0,
            "item_extent must be finite and positive, got {item_extent}",
        );
        SliverMultiBoxAdaptor::with_config(FixedExtentConfig::new(item_extent), item_count, builder)
    }

    /// A fixed-extent list over a fixed list of children, served lazily by
    /// index with the delegate's key map.
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`SliverFixedExtentList::new`].
    #[must_use]
    pub fn list(item_extent: f64, children: Vec<BoxedView>) -> Self {
        Self::over(item_extent, &StaticChildren::new(children))
    }

    /// [`Self::list`] over an already shared delegate.
    ///
    /// # Panics
    ///
    /// Panics under the same condition as [`SliverFixedExtentList::new`].
    #[must_use]
    pub fn over(item_extent: f64, children: &Rc<StaticChildren>) -> Self {
        Self::new(item_extent, 0, Rc::new(|_| None)).over_static_children(children)
    }
}

// ============================================================================
// SLIVER CAROUSEL — RenderSliverCarousel as a LazyMultiBoxRender
// ============================================================================

/// A carousel sliver's configuration and the record it writes each item's mask into.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct CarouselSliverConfig {
    /// The layout and item spacing.
    pub config: CarouselConfig,
    /// Where each laid-out item's mask is recorded.
    pub frames: CarouselItemFrames,
}

impl CarouselSliverConfig {
    /// `config`, recording the items' masks in `frames`.
    #[must_use]
    pub fn new(config: CarouselConfig, frames: CarouselItemFrames) -> Self {
        Self { config, frames }
    }
}

impl LazyMultiBoxRender for RenderSliverCarousel {
    fn set_semantic_set(&mut self, set: Option<SetSize>) -> flui_rendering::RenderUpdateImpact {
        RenderSliverCarousel::set_semantic_set(self, set)
    }
    fn set_collection_label(
        &mut self,
        label: Option<&std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        RenderSliverCarousel::set_collection_label(self, label)
    }
    type Config = CarouselSliverConfig;

    const KIND: &'static str = "SliverCarousel";

    fn create(config: &Self::Config, item_count: usize) -> Self {
        RenderSliverCarousel::new(config.config.clone(), item_count, config.frames.clone())
    }

    fn update(&mut self, config: &Self::Config) -> flui_rendering::RenderUpdateImpact {
        self.set_config(config.config.clone()) | self.set_frames(config.frames.clone())
    }

    fn item_count(&self) -> usize {
        RenderSliverCarousel::item_count(self)
    }

    fn set_item_count(&mut self, item_count: usize) -> flui_rendering::RenderUpdateImpact {
        RenderSliverCarousel::set_item_count(self, item_count)
    }
}

/// A lazily built carousel: items at one large extent, each masked to the keyline it passes.
pub type SliverCarousel = SliverMultiBoxAdaptor<RenderSliverCarousel>;
/// Whether `builder` yields an item at `index`, for the two callers that build a view only to
/// learn whether an index exists ([`regrown_item_count`] and [`probe_item_count`]).
///
/// A builder that panics counts the index as **present**: the item exists and
/// renders an error view, and truncating the list at a panicking index would
/// silently shorten it because one row threw. The substitute view itself is
/// never made, so a probe calls no error-view factory for a view it throws
/// away.
///
/// A probe's panic is unreported by design: an index a probe hits either goes
/// on to be built again by a service, which does report it, or it is never
/// mounted at all, and then no content was affected. Reporting it here too
/// would count one failing builder as two failures. Its payload is destroyed
/// under containment.
fn item_exists(builder: &dyn Fn(usize) -> Option<BoxedView>, index: usize) -> bool {
    FirstPanic::new()
        .contain(|| builder(index))
        .is_none_or(|view| view.is_some())
}

/// How a delegate's logical indices map onto the semantic set a screen reader
/// announces — the "12" and the "100" of "item 12 of 100".
///
/// The default is 1:1 with a size from the declared item count: every child is
/// a member at its own index. A delegate that interleaves non-members supplies
/// its own — [`SliverList::separated`] puts items at even logical indices and
/// separators at odd ones, so its `2n - 1` children are `n` members, and a
/// derivation from the logical index alone would announce the separators and
/// give the real items positions 1, 3, 5.
///
/// The membership rule, the offset and the set size form one value: **the size
/// travels with the mapping**. A
/// rule saying which children are members and a count that disagrees with it is
/// the drift this whole design exists to prevent, so neither is settable alone.
#[derive(Clone)]
pub struct SemanticSetMapping {
    /// Logical index -> position in the set, or `None` for a non-member.
    index_of: Option<Rc<dyn Fn(usize) -> Option<usize>>>,
    /// How many members the set has; `None` when there is no set.
    set_size: Option<SetSize>,
    /// Added to every position this mapping produces.
    ///
    /// Two slivers in one viewport each number their own children from zero
    /// by default, so a caller composing them offsets the second by the
    /// first's member count to make the whole scroll view read monotonically.
    offset: usize,
}

impl fmt::Debug for SemanticSetMapping {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SemanticSetMapping")
            .field("interleaved", &self.index_of.is_some())
            .field("set_size", &self.set_size)
            .field("offset", &self.offset)
            .finish()
    }
}

impl SemanticSetMapping {
    /// The size of the declared set after separator/composed mapping, independent of the
    /// resident band and of layout-only unknown-count probing.
    /// `None` when there is no set.
    #[must_use]
    pub fn declared_set(&self) -> Option<SetSize> {
        self.set_size
    }
    /// Whether this mapping would announce differently from `other`.
    ///
    /// Compared by identity for the rule (a closure has no other equality) and
    /// by value for the size. A false positive costs one restamp pass; a false
    /// negative leaves a row announcing a set that no longer exists, so the
    /// comparison errs toward "changed".
    #[must_use]
    pub fn differs_from(&self, other: &Self) -> bool {
        if self.set_size != other.set_size || self.offset != other.offset {
            return true;
        }
        match (&self.index_of, &other.index_of) {
            (Some(a), Some(b)) => !Rc::ptr_eq(a, b),
            (None, None) => false,
            _ => true,
        }
    }

    /// The children are of no set of the sliver's: it has no node in the semantics tree, and a node
    /// above it says what they are, as the table of a sliver of rows does.
    #[must_use]
    pub fn none() -> Self {
        Self {
            index_of: None,
            set_size: None,
            offset: 0,
        }
    }

    /// Every child is a member, at its own logical index.
    #[must_use]
    pub fn one_to_one(item_count: ItemCount) -> Self {
        Self {
            index_of: None,
            set_size: Some(set_size_of(item_count)),
            offset: 0,
        }
    }

    /// Shift every position this mapping produces by `offset`, and declare the
    /// size of the set the shifted positions belong to.
    ///
    /// Both together on purpose. An offset without a matching size announces
    /// "item 12 of 5" for the second delegate in a pair — the position is now
    /// the composed set's, while the size is still this delegate's own. A
    /// caller composing delegates knows both; nothing else does.
    #[must_use]
    pub fn composed_at(mut self, offset: usize, set_size: SetSize) -> Self {
        self.offset = offset;
        self.set_size = Some(set_size);
        self
    }

    /// Members interleaved with non-members: `index_of` decides which is which,
    /// `members` counts the former.
    #[must_use]
    pub fn interleaved(index_of: Rc<dyn Fn(usize) -> Option<usize>>, members: usize) -> Self {
        Self {
            index_of: Some(index_of),
            set_size: Some(SetSize::Known(members)),
            offset: 0,
        }
    }

    /// The child's logical and semantic position. Collection totals are
    /// installed on the host independently of resident slots.
    #[must_use]
    pub fn slot_for(&self, logical: usize) -> flui_rendering::parent_data::SliverSlot {
        use flui_rendering::parent_data::SliverSlot;
        if self.set_size.is_none() {
            return SliverSlot::unindexed(logical);
        }
        let position = match &self.index_of {
            Some(map) => map(logical),
            None => Some(logical),
        };
        // Checked, and unknown on overflow: an offset that pushes a position
        // past `usize::MAX` has no honest answer, and a clamp announces a
        // wrong-but-plausible one. Clamping is worse than it looks — every
        // overflowing child collapses onto the same position, so a reader
        // hears several rows claim one, and that position can exceed the
        // set's declared size.
        SliverSlot::unindexed(logical)
            .with_semantic(position.and_then(|position| position.checked_add(self.offset)))
    }
}

/// A declared item count as a set size.
///
/// [`SetSize::Unknown`] under an unresolved [`ItemCount::Unknown`]: the count is only known
/// after a probe walk, and running one here would charge every mount for a
/// number the reader can do without. "item 12" with no total is the honest degradation;
/// a caller who wants the total declares [`ItemCount::Exact`], which that
/// variant's own doc already recommends for unrelated reasons.
fn set_size_of(item_count: ItemCount) -> SetSize {
    match item_count {
        ItemCount::Exact(count) => SetSize::Known(count),
        ItemCount::Unknown => SetSize::Unknown,
    }
}

#[cfg(test)]
mod probe_tests {
    use super::{ItemBuilder, item_exists, probe_item_count};
    use crate::view::ErrorView;
    use crate::{BoxedView, FrameworkError};
    use std::cell::RefCell;
    use std::rc::Rc;

    fn item() -> BoxedView {
        BoxedView::new(ErrorView::from_error(&FrameworkError::new("an item")))
    }

    /// A builder over `0..len` that records every index it was asked for.
    fn counting(len: usize, calls: &RefCell<Vec<usize>>) -> impl Fn(usize) -> Option<BoxedView> {
        move |index| {
            calls.borrow_mut().push(index);
            (index < len).then(item)
        }
    }

    #[test]
    fn the_probe_finds_the_exact_end_for_every_small_length() {
        // Exhaustive over the range where the doubling and bisection phases
        // interleave differently: off-by-one here is the whole risk.
        for len in 0..=64 {
            let calls = RefCell::new(Vec::new());
            assert_eq!(
                probe_item_count(&counting(len, &calls)),
                len,
                "probe disagreed for len {len}",
            );
        }
    }

    #[test]
    fn a_panicking_builder_counts_as_present_for_that_index_only() {
        let builder: ItemBuilder<usize> = Rc::new(|index| {
            assert!(index != 1, "boom");
            (index < 3).then(item)
        });
        assert!(item_exists(&*builder, 0));
        assert!(
            item_exists(&*builder, 1),
            "a panicking index is present: it renders an error view, and the list is not truncated there"
        );
        assert!(!item_exists(&*builder, 3), "past the end is absent");
    }
}
