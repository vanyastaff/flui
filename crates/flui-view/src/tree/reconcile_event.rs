//! `ReconcileEvent` — structured trace stream for the keyed
//! child reconciler.
//!
//! Emitted on the PRODUCTION path: the slab
//! reconciler `reconcile_children_by_id` emits `Reuse` / `Reorder` /
//! `Unmount` per child, while the single child-minting site
//! [`ElementTree::insert`](super::ElementTree::insert) emits `Mount` for
//! a fresh element or [`Reparent`](ReconcileEventKind::Reparent) when it
//! retakes an inactive GlobalKey element — never both for one new-side
//! view. The raw stream carries no reconcile-invocation or frame identifier
//! and no batch delimiter. The `ReconcileEventCollector` test fixture (named as
//! `flui_view::testing::ReconcileEventCollector`, gated behind `testing`) and other
//! callers that externally scope capture around one reconcile call can
//! aggregate that call's disposition multiset without a tree diff. Other
//! trace-tooling subscribers receive non-causal diagnostic records, not a
//! complete per-frame reconstruction or mutation log. Consumers that need
//! mount/unmount causality use [`TreeObserver`](flui_foundation::observe::TreeObserver).
//!
//! Relative event order follows the reconciler's traversal and is not a
//! stable contract or a promise of tree-mutation order. Externally scoped
//! consumers aggregate by parent and disposition identity rather than
//! interpreting adjacency or sequence as causality.
//!
//! # Stability boundary
//!
//! The `target: "flui.tree.reconcile"` string is a **stability boundary**
//! because trace tooling filters on it. Renaming or relocating it requires a `#[deprecated]`
//! alias period for one release — trace-tooling and test subscribers filter
//! by exactly this target string.
//!
//! Field names on the emitted `tracing::Event` are equally stable.
//! Each field is recorded as a typed primitive (per FEAS-008) so the
//! collector reads `u64` / `bool` directly via
//! [`tracing::field::Visit`] without ever round-tripping through
//! Debug-format strings:
//!
//! | Field                  | Type   | Notes                                                             |
//! |------------------------|--------|-------------------------------------------------------------------|
//! | `kind`                 | `u8`   | [`ReconcileEventKind`] discriminant — cast through `as u8`        |
//! | `parent`               | `u64`  | Owning parent's [`ElementId`] as `usize → u64`                    |
//! | `child_key`            | `u64`  | `0` when absent (paired with `child_key_present`)                 |
//! | `child_key_present`    | `bool` | `true` iff the child carries a key                                |
//! | `slot`                 | `u64`  | Old vacated slot for `Unmount`; new/final slot for every other kind |
//! | `view_type_id`         | `str`  | `format!("{:?}", TypeId)` — Debug is the only stable identifier   |
//! | `from_parent`          | `u64`  | `0` when absent (paired with `from_parent_present`)               |
//! | `from_parent_present`  | `bool` | `true` only on cross-parent reparent                              |

use std::any::TypeId;
use std::cell::LazyCell;

use flui_foundation::ElementId;

/// One child-reconciliation disposition. When emitted during one keyed
/// reconcile invocation, these records form that invocation's disposition
/// multiset. `#[non_exhaustive]` so adding a new disposition (e.g.
/// an `Async` suspend variant) is not a breaking change.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ReconcileEventKind {
    /// A fresh element was created for a new-side view that found no
    /// match on the old side.
    Mount = 0,
    /// An old element was dropped because no new-side view claimed it.
    Unmount = 1,
    /// An old element was matched in place — same slot, no movement.
    Reuse = 2,
    /// An old element was matched to a different slot (keyed reorder
    /// or middle-walk reclaim).
    Reorder = 3,
    /// A global-key element was reparented across two distinct parents
    /// in the same frame. Only this variant populates
    /// [`ReconcileEvent::from_parent`].
    Reparent = 4,
}

impl ReconcileEventKind {
    /// Discriminant as `u8` for typed-primitive emission. Stable —
    /// downstream selection-persistence consumers depend on the
    /// numeric value.
    #[must_use]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    /// Reverse mapping from emitted `u8` to the typed enum, for the
    /// test-fixture collector. Returns `None` for unknown values so a
    /// future variant landing without consumer-side updates surfaces
    /// as `None`, not a silent miscategorisation.
    #[must_use]
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Mount),
            1 => Some(Self::Unmount),
            2 => Some(Self::Reuse),
            3 => Some(Self::Reorder),
            4 => Some(Self::Reparent),
            _ => None,
        }
    }
}

/// One structured trace record from the keyed child reconciler.
///
/// `#[non_exhaustive]`: future fields (e.g. a build-
/// timing measurement) can land without breaking match consumers.
#[non_exhaustive]
#[derive(Debug, Clone)]
pub struct ReconcileEvent {
    /// The child's reconcile disposition.
    pub kind: ReconcileEventKind,
    /// Owning parent element. The reconciler caller threads its own
    /// `ElementId` in so subscribers can correlate events back to the
    /// build path that produced them.
    pub parent: ElementId,
    /// Hash of the child's `ViewKey`, if any.
    pub child_key: Option<u64>,
    /// Slot associated with the disposition. For `Unmount`, this is the old
    /// slot the child vacated. For `Mount`, `Reuse`, `Reorder`, and `Reparent`,
    /// this is the new/final slot (0-based, into the new-views list).
    pub slot: usize,
    /// `TypeId` of the view named by this disposition — survives the
    /// type-erased reconciler boundary so the collector can group
    /// events by widget type.
    pub view_type_id: TypeId,
    /// For [`ReconcileEventKind::Reparent`] only: the previous
    /// parent the global-key element used to live under. `None` for
    /// every other variant.
    pub from_parent: Option<ElementId>,
}

impl ReconcileEvent {
    /// Build a `Mount` event for a freshly created element at its final slot.
    pub fn mount(
        parent: ElementId,
        slot: usize,
        view_type_id: TypeId,
        child_key: Option<u64>,
    ) -> Self {
        Self {
            kind: ReconcileEventKind::Mount,
            parent,
            child_key,
            slot,
            view_type_id,
            from_parent: None,
        }
    }

    /// Build an `Unmount` event for a dropped old element at its vacated slot.
    pub fn unmount(
        parent: ElementId,
        slot: usize,
        view_type_id: TypeId,
        child_key: Option<u64>,
    ) -> Self {
        Self {
            kind: ReconcileEventKind::Unmount,
            parent,
            child_key,
            slot,
            view_type_id,
            from_parent: None,
        }
    }

    /// Build a `Reuse` event for an old element matched in its final slot.
    pub fn reuse(
        parent: ElementId,
        slot: usize,
        view_type_id: TypeId,
        child_key: Option<u64>,
    ) -> Self {
        Self {
            kind: ReconcileEventKind::Reuse,
            parent,
            child_key,
            slot,
            view_type_id,
            from_parent: None,
        }
    }

    /// Build a `Reorder` event for an old element matched to a different
    /// final slot.
    pub fn reorder(
        parent: ElementId,
        slot: usize,
        view_type_id: TypeId,
        child_key: Option<u64>,
    ) -> Self {
        Self {
            kind: ReconcileEventKind::Reorder,
            parent,
            child_key,
            slot,
            view_type_id,
            from_parent: None,
        }
    }

    /// Build a `Reparent` event for a global-key element moving
    /// across parents in the same frame into its final slot. `from_parent` is
    /// required; `child_key` is the GlobalKey's hash.
    pub fn reparent(
        from_parent: ElementId,
        parent: ElementId,
        slot: usize,
        view_type_id: TypeId,
        child_key: u64,
    ) -> Self {
        Self {
            kind: ReconcileEventKind::Reparent,
            parent,
            child_key: Some(child_key),
            slot,
            view_type_id,
            from_parent: Some(from_parent),
        }
    }
}

/// Tracing target — **stability boundary**. Subscribers
/// filter by this exact string.
pub const RECONCILE_TARGET: &str = "flui.tree.reconcile";

/// Whether a subscriber takes the events [`emit`] sends.
///
/// Asked only where an event names what the tree is about to let go of, so
/// that it is read first; everywhere else [`emit`] itself decides.
pub(crate) fn enabled() -> bool {
    // The fields `emit` records, which a subscriber's filter may name.
    tracing::event_enabled!(
        target: RECONCILE_TARGET,
        tracing::Level::TRACE,
        kind,
        parent,
        child_key,
        child_key_present,
        slot,
        view_type_id,
        from_parent,
        from_parent_present
    )
}

/// Emit the event `describe` builds to the `flui.tree.reconcile` target as
/// typed primitives.
///
/// Field names match the table in the module docs. Each primitive is
/// recorded via the typed `Visit` methods (`record_u64`,
/// `record_bool`, `record_debug` for the type-id) so the
/// `ReconcileEventCollector` (in the in-crate `tree::test_utils`
/// module, behind the `testing` feature) reads structured values
/// without parsing Debug-format strings.
///
/// `describe` runs only when a subscriber takes the event: it hashes the
/// child's key, which costs more than matching the child does.
pub(crate) fn emit(describe: impl FnOnce() -> ReconcileEvent) {
    // `event!` evaluates its fields only when the callsite is enabled, so the
    // first of them builds the event. `view_type_id` is formatted there too;
    // the collector reads the same `TypeId(0x…)` string via
    // `Visit::record_debug`.
    let event = LazyCell::new(describe);
    tracing::event!(
        target: RECONCILE_TARGET,
        tracing::Level::TRACE,
        kind = u64::from(event.kind.as_u8()),
        parent = event.parent.name().as_u64(),
        child_key = event.child_key.unwrap_or(0),
        child_key_present = event.child_key.is_some(),
        slot = event.slot as u64,
        view_type_id = ?event.view_type_id,
        from_parent = event.from_parent.map_or(0_u64, |id| id.name().as_u64()),
        from_parent_present = event.from_parent.is_some(),
    );
}
