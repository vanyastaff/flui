//! Element system - mutable tree nodes that manage View lifecycle.
//!
//! Elements are the retained, mutable counterparts to immutable Views.
//! They manage:
//! - View lifecycle (mount, build, update, unmount)
//! - State persistence (for StatefulViews)
//! - Child element relationships
//! - RenderObject connections

pub(crate) mod async_slot;
mod async_snapshot;
pub(crate) mod child_manager;
pub(crate) mod failed_child;
pub(crate) mod future_builder;
mod inherited_access;
pub(crate) mod layout_builder;
pub(crate) mod lazy_children;
mod lazy_render;
mod lifecycle;
pub(crate) mod notification;
pub(crate) mod provided;
mod render_custody;
pub(crate) mod render_object_element;
pub(crate) mod root;
pub(crate) mod sliver_adaptor;
pub(crate) mod sliver_layout_builder;
pub(crate) mod sliver_persistent_header;
mod sliver_tree;
mod sliver_varied_extent_list;
mod sliver_wheel;

mod stateful_render;
pub(crate) mod stream_builder;

// New generic infrastructure
mod arity;
mod behavior;
pub(crate) mod behavior_commons;
mod component_build;
// `dispatch` is the only View-update routing path:
// `ElementCore::update_view` unconditionally routes through
// `dispatch_view_update`, which downcasts only after a concrete
// `TypeId` guard has matched.
pub(crate) mod dispatch;
mod generic;
mod kind;
mod unified;

use flui_foundation::ElementId;
// `IndexedSlot` lives in flui-foundation. flui-view re-exports it and aliases
// `ElementSlot` to its `ElementId` instantiation.
pub use flui_foundation::IndexedSlot;

// Re-export commonly used arity and generic types
pub use arity::{ElementArity, Leaf, Optional, Single, Variable};
pub use async_slot::{InitialDataFactory, SnapshotBuilder};
pub use async_snapshot::{AsyncSnapshot, ConnectionState};
pub use behavior::{
    AnimatedBehavior, ElementBehavior, InheritedBehavior, ParentDataBehavior, ProxyBehavior,
    RenderBehavior, StatefulBehavior, StatelessBehavior,
};
pub use future_builder::{BoxedResultFuture, FutureBuilder, FutureBuilderState, FutureFactory};
pub use generic::ElementCore;
pub use inherited_access::{InheritedElementAccess, ProvidedRef};
pub use kind::{
    ElementKind, InheritedElementBase, NotificationElementBase, ProxyElementBase,
    RenderElementBase, RootElementBase, StatefulElementBase, StatelessElementBase,
};
pub use layout_builder::LayoutBuilder;
pub use lazy_render::{FindKey, ItemBuilder, LazyMultiBoxRender, LazyRender, ShowsItemEffect};
pub use lifecycle::Lifecycle;
// The notifications are named at the crate root; the notifiable-element
// trait is the element side of their dispatch.
pub use notification::NotifiableElement;
pub(crate) use notification::Notification;
// The render-tree root marker and the root element are the composition
// roots' (`crate::__runtime`).
pub(crate) use render_object_element::RenderTreeRootElement;
// The lazy multi-box adaptor and its extension point: a render object that
// implements `LazyMultiBoxRender` gets the element-owned child lifecycle by
// constructing `SliverMultiBoxAdaptor::with_config` (ADR-0053). `SliverList`,
// `SliverGrid`, `SliverFixedExtentList`, `SliverCarousel`, `SliverVariedExtentList`,
// `SliverTree` and `SliverWheel` are the in-tree instantiations.
pub use sliver_adaptor::{
    CarouselSliverConfig, FixedExtentConfig, ItemCount, ListConfig, SemanticSetMapping,
    SliverCarousel, SliverFixedExtentList, SliverGrid, SliverList, SliverMultiBoxAdaptor,
    StaticChildren, probe_item_count,
};
pub use sliver_layout_builder::SliverLayoutBuilder;
pub use sliver_persistent_header::{
    FloatingPersistentHeaderView, FloatingPinnedPersistentHeaderView, PersistentHeaderView,
    PinnedPersistentHeaderView, ScrollingPersistentHeaderView, SharedHeaderDelegate,
    SliverPersistentHeaderDelegate,
};
pub use sliver_tree::{SliverTree, SliverTreeConfig};
pub use sliver_varied_extent_list::{SliverVariedExtentList, VariedExtentConfig};
pub use sliver_wheel::SliverWheel;
pub use stateful_render::StatefulRenderBehavior;
pub use stream_builder::{BoxedResultStream, StreamBuilder, StreamBuilderState, StreamFactory};
pub use unified::Element;

/// Slot describing a child element's position in its parent's children list.
///
/// Type alias for `flui_foundation::IndexedSlot<ElementId>`. The slot tracks the
/// child's 0-based index plus an optional previous-sibling `ElementId` (the
/// payload semantics view-local code used to spell `IndexedSlot<Option<ElementId>>`).
///
/// Used by multi-child render elements for O(1) child insertion. The
/// previous-sibling reference enables in-place reordering without re-mounting.
///
/// # Example
///
/// ```rust
/// use flui_foundation::ElementId;
/// use flui_view::element::ElementSlot;
///
/// let first = ElementSlot::first();
/// assert_eq!(first.index(), 0);
/// assert!(first.is_first());
/// assert!(first.previous().is_none());
///
/// let second = first.next(ElementId::new(1));
/// assert_eq!(second.index(), 1);
/// assert_eq!(second.previous(), Some(ElementId::new(1)));
/// ```
pub type ElementSlot = IndexedSlot<ElementId>;

// ============================================================================
// Type Aliases for Ergonomic Element Creation
// ============================================================================

/// Stateless element with single child.
///
/// This is the element type created for views implementing `StatelessView`.
pub type StatelessElement<V> = Element<V, Single, StatelessBehavior>;

/// Proxy element with single child.
///
/// This is the element type created for views implementing `ProxyView`.
pub type ProxyElement<V> = Element<V, Single, ProxyBehavior>;

/// Stateful element with single child and persistent state.
///
/// This is the element type created for views implementing `StatefulView`.
pub type StatefulElement<V> = Element<V, Single, StatefulBehavior<V>>;

/// Render element with variable children and a RenderObject.
///
/// This is the element type created for views implementing `RenderView`.
pub type RenderElement<V> = Element<V, Variable, RenderBehavior<V>>;

/// Render element with one built child, a RenderObject and persistent state.
///
/// This is the element type created for views implementing
/// `StatefulRenderView`.
pub type StatefulRenderElement<V> = Element<V, Variable, StatefulRenderBehavior<V>>;

/// Inherited element with single child and dependent tracking.
///
/// This is the element type created for views implementing `InheritedView`.
pub type InheritedElement<V> = Element<V, Single, InheritedBehavior<V>>;

/// Animated element with single child and automatic animation listener.
///
/// This is the element type created for views implementing `AnimatedView`.
/// Automatically subscribes to listenable changes and marks element dirty
/// when the animation value changes.
pub type AnimatedElement<V> = Element<V, Single, AnimatedBehavior<V>>;

/// Parent-data element with a single child.
///
/// This is the element type created for views implementing `ParentDataView`
/// (`Flexible`, `Expanded`, `Positioned`). It is a transparent proxy: it
/// reconciles its wrapped child unchanged, and additionally surfaces the
/// view's initial parent data through `parent_data_config()` and routes reused
/// data through `apply_parent_data_config()` so layout-owned metadata survives.
pub type ParentDataElement<V> = Element<V, Single, ParentDataBehavior>;
