//! `ElementOwner` — split-borrow handle into `BuildOwner` for the
//! `Element` lifecycle.
//!
//! # Why this type exists
//!
//! Element lifecycle methods (`mount`, `unmount`, `update`) need to reach the
//! `BuildOwner` to:
//! - register / unregister `GlobalKey`s,
//! - schedule rebuilds when a descendant marks itself dirty,
//! - queue inactive elements for finalization at end-of-frame.
//!
//! Rust's borrow checker forbids a mutable backreference from element to
//! owner (mutable aliasing). The answer is a **split-borrow
//! handle**: a small struct that carries `&mut` references to the
//! specific `BuildOwner` fields each lifecycle path needs, with no
//! aliasing because each field is borrowed once. The handle is built
//! via `BuildOwner::element_owner_mut(&mut self) -> ElementOwner<'_>`
//! and is threaded through `ElementBase::mount` / `unmount` / `update`
//! by the framework. See *Rust for Rustaceans* §"Lifetimes and split
//! borrows" (Gjengset) for the pattern.
//!
//! # Lifetime variance
//!
//! `ElementOwner<'a>` carries plain `&'a mut` references — no HRTB, no
//! invariance trickery. Recursive `mount` calls reborrow the handle
//! (`&mut *element_owner`) and the compiler accepts the chain because
//! every reborrow is sequential. This simplest possible
//! shape was tried first and held; we did not need the
//! `for<'a> Fn(&'a mut ElementOwner<'a>)` HRTB fallback.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

use std::any::TypeId;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{CreationSite, ElementId, RenderId, Retired, ViewKey};
use flui_interaction::focus::FocusManager;

use flui_objects::BuildDuringLayoutCell;

use super::RebuildReason;
use super::build_owner::{ExternalBuildInbox, ExternalBuildScheduler, InactiveElement};
use super::dirty_queue::DirtyQueue;
use super::global_key_registry::GlobalKeyRegistry;
use super::global_key_reservations::GlobalKeyReservations;
use super::global_key_scope::{self, GlobalKeyScope, OwnerTag};
use super::inherited_dependencies::InheritedDependencies;
use super::layout_builder::{LayoutBuilderEntry, LayoutBuilderRegistry};
use super::recovered_panic::{
    LifecycleHook, LifecyclePanicHandoff, RecoveredAt, RecoveredPanic, StagedRecoveredPanic,
};
use crate::element::child_manager::{ChildManager, ChildManagerRegistry};
use crate::tree::ElementNode;
use crate::view::FrameworkError;
use flui_foundation::RebuildReasons;
use rustc_hash::FxHashMap;

/// Borrowed live-tree access carried by [`ElementOwner`] while a
/// `build_scope` drain runs an element's `build()`.
///
/// Lets a behavior construct a live
/// [`LiveBuildContext`](crate::context::LiveBuildContext) — reading the real tree and
/// buffering inherited dependents — WITHOUT changing the object-safe
/// `build_into_views` signature: the handle rides on the `ElementOwner`
/// that is already threaded into every build. `dep_sink` collects the
/// dependents recorded during the read-only build; `build_scope` drains it
/// onto the provider nodes once it holds `&mut tree` again.
///
/// Both references are `Copy`, so reading [`ElementOwner::build_view`] lifts
/// them out by value without keeping the owner borrowed.
#[derive(Clone, Copy)]
pub(crate) struct BuildHandle<'a> {
    pub(crate) tree: &'a crate::tree::ElementTree,
    pub(crate) dep_sink: &'a std::cell::RefCell<Vec<crate::context::DependentRecord>>,
}

/// When [`ElementOwner::schedule_build_for`] requests the frame its fresh
/// entry needs.
pub(crate) enum FrameWake<'a> {
    /// Outside a build pass: the owner's frame-request hook, if one is
    /// installed, runs at once.
    Now(Option<&'a (dyn Fn() + Send + Sync)>),
    /// Inside a build pass: the wake is owed and the pass requests it once
    /// every element is back in the tree. The hook is the binding's code, so
    /// a failing wake must not unwind through the update of the element
    /// whose change scheduled the entry and replace its healthy subtree.
    AfterPass(&'a mut bool),
}

/// Split-borrow handle into `BuildOwner` for `Element` lifecycle paths.
///
/// Carries `&mut` references to the subset of `BuildOwner` fields a
/// recursive `mount` / `unmount` / `update` traversal needs. The
/// `BuildOwner` is split into its independently-mutable parts so the
/// borrow checker can prove non-aliasing — no `RefCell` / `RwLock`
/// needed.
///
/// # Constructed by
///
/// [`BuildOwner::element_owner_mut`](super::BuildOwner::element_owner_mut).
///
/// # Use sites
///
/// - `ElementBase::mount`
/// - `ElementBase::unmount`
/// - `ElementBase::update`
/// - `ElementTree::mount_root` / `::mount_root_with_pipeline_owner`
/// - `ElementTree::insert`
/// - `ElementTree::remove`
/// - `ElementTree::update`
/// - `BuildOwner::build_scope` (carrying the live `BuildHandle`)
///
/// Downstream units layer on top by calling the registration methods below
/// from `Element` lifecycle code paths.
#[non_exhaustive]
pub struct ElementOwner<'a> {
    /// `GlobalKey` registry: key → element holding the key, indexed by
    /// `ViewKey::key_hash` and decided by `ViewKey::key_eq` so a hash
    /// collision between two distinct keys never conflates them.
    ///
    /// Populated by `register_global_key`; read by the retake machinery in
    /// `crate::tree::element_tree`.
    pub(crate) global_keys: &'a mut GlobalKeyRegistry,

    /// Keep-alive holds, consulted by a lazy host's eviction to decide
    /// which out-of-band children survive, and cleared as holders unmount.
    /// A clone of the owner's table (one `Rc`), not a borrow, so it does not
    /// contend with the other split-borrow fields.
    pub(crate) keep_alive: super::KeepAliveHolds,

    /// Unmount hooks, run by the tree right after an element's `dispose`.
    pub(crate) unmount_hooks: super::UnmountHooks,

    /// This frame's `GlobalKey` declarations (`parent -> child -> key`),
    /// verified at the frame boundary by `BuildOwner::finalize_tree`.
    ///
    /// Recorded by `reserve_global_key`, which every path that attaches or
    /// re-declares a keyed child funnels through.
    pub(crate) global_key_reservations: &'a mut GlobalKeyReservations,

    /// Dirty heap, shallowest first, then in queue order. Pushed by
    /// `schedule_build_for`, drained by `BuildOwner::build_scope` at
    /// frame start.
    pub(crate) dirty_elements: &'a mut DirtyQueue,

    /// Dirty elements held in root/isolated build-scope buckets when this
    /// split-borrow was created. Lifecycle operations can add to the main heap
    /// but do not mutate those private buckets, so this snapshot keeps
    /// diagnostics authoritative without exposing queue internals.
    pub(crate) partitioned_dirty_count: usize,

    /// Accumulated causes for ids already in `dirty_elements`.
    pub(crate) dirty_reasons: &'a mut FxHashMap<ElementId, RebuildReasons>,

    /// Inactive elements queue (deactivated but not yet unmounted).
    /// Drained by `BuildOwner::finalize_tree` at end-of-frame.
    ///
    /// Carries `(id, depth)` so finalization can unmount deepest first
    /// — parents must wait for children to detach.
    pub(crate) inactive_elements: &'a mut Vec<InactiveElement>,

    /// Where an element goes once it has left the tree, to be freed after the frame.
    pub(crate) retired: &'a mut Retired<ElementNode>,

    /// Pending `did_change_dependencies` dispatch set. Populated by
    /// [`InheritedBehavior::on_view_updated`](crate::element::InheritedBehavior)
    /// when `update_should_notify == true`; drained by
    /// `BuildOwner::build_scope` immediately before each dependent's
    /// `perform_build` so the typed
    /// [`ViewState::did_change_dependencies`](crate::view::ViewState::did_change_dependencies)
    /// hook fires exactly once per dependency-change-then-rebuild
    /// cycle.
    pub(crate) pending_dependency_changes: &'a mut flui_foundation::SlotSet<ElementId>,

    /// Which element reads which inherited value, in both directions.
    pub(crate) inherited_dependencies: &'a mut InheritedDependencies,
    /// The UI runtime's reactive graph (ADR-0074), for build-time reader
    /// registration and unmount-time release.
    pub(crate) reactive: &'a crate::reactive::Reactive,

    /// How `schedule_build_for` requests a frame without re-borrowing the
    /// owner: through a snapshot of `BuildOwner::on_build_scheduled`, or,
    /// inside a build pass, after it.
    pub(crate) frame_wake: FrameWake<'a>,

    /// Reference to `BuildOwner::external_inbox`, so an element can capture a
    /// clone at mount (via [`Self::external_scheduler`]) for its mark-dirty
    /// callback to push onto from outside a frame.
    pub(crate) external_inbox: &'a Arc<ExternalBuildInbox>,

    /// The UI runtime's tree-observer slot (ADR-0040), threaded to the tree
    /// primitives so mount/move/unmount facts are emitted at their funnels.
    /// `&mut` is load-bearing: the panic-detach policy clears the slot from
    /// inside the emission helper.
    pub(crate) tree_observer: &'a mut Option<Rc<dyn flui_foundation::observe::TreeObserver>>,

    /// Lifecycle-hook panics caught by a per-child containment seam this
    /// frame. Committed records use [`Self::push_recovered_panic`]; armed
    /// behavior-level attribution is staged privately with one
    /// transaction-neutral trace. The immediate outer catch owns that token
    /// and publishes it only after recovery commits; an unwind before commit
    /// drops it without disturbing earlier records. Destructive recovery has
    /// no tree rollback promise. Drained by
    /// [`BuildOwner::take_recovered_panics`](super::BuildOwner::take_recovered_panics).
    pub(crate) recovered_panics: &'a mut Vec<RecoveredPanic>,

    /// The owner's mount and unmount totals, which the tree bumps where a
    /// node enters and leaves its slab.
    pub(crate) element_counts: &'a super::build_owner::ElementCounts,

    /// Who counts what each view builds, while somebody measures it.
    pub(crate) build_profiles: &'a super::build_owner::BuildProfiles,

    /// The image the tree adopts into between reassembles, and what it did with elements found
    /// behind since (ADR-0394 §2).
    #[cfg(any(flui_dev_reload, feature = "testing"))]
    pub(crate) kept_image: &'a mut super::KeptImage,

    /// Set by `build_or_recover` when the element building through this owner
    /// had its `build` panic and an `ErrorView` substituted. Only the
    /// `drain_build_scope` owner carries a flag; the drain reads it to keep the
    /// element's inherited dependencies (ADR-0074 §5.5: a failed build is not
    /// evidence of what the element reads). Control flow reads this flag, never
    /// the diagnostic `recovered_panics` queue.
    pub(crate) build_recovered: Option<&'a std::cell::Cell<bool>>,

    /// Owned handoff for behavior attribution in the one bounded lifecycle
    /// window currently running.
    ///
    /// A behavior that catches an armed user lifecycle panic stages it with
    /// its exact identity through [`Self::record_armed_lifecycle_panic`] and
    /// transitions this state before resuming the unwind. The immediate tree
    /// seam takes ownership before doing recovery work and commits it to the
    /// public queue only after recovery succeeds. Unbounded calls never arm
    /// the handoff and therefore neither record nor leave state behind.
    pub(crate) lifecycle_panic_handoff: &'a Cell<LifecyclePanicHandoff>,

    /// Reference to `BuildOwner::on_build_scheduled` as the shareable `Arc`
    /// (the [`Self::frame_wake`] field above carries the `&dyn Fn` view used
    /// for the in-frame fire). An [`ExternalBuildScheduler`] clones this so a
    /// listener tick can request a frame from outside the build.
    pub(crate) external_request_frame: Option<&'a Arc<dyn Fn() + Send + Sync>>,

    /// Live-tree access during a `build_scope` drain. `Some` only
    /// while an element's `build()` runs; `None` on every other lifecycle
    /// path (mount / unmount / update / reconcile). The behavior reads it
    /// to build a live [`LiveBuildContext`](crate::context::LiveBuildContext).
    pub(crate) build_view: Option<BuildHandle<'a>>,

    /// Registry of live lazy-sliver `ChildManager`s, keyed by sliver `RenderId`.
    ///
    /// Carried as a reference to the `Arc` (same pattern as `external_inbox`)
    /// so `SliverAdaptorBehavior`'s first build and unmount can mutate the
    /// registry without re-borrowing `BuildOwner`. `service_child_requests` on
    /// `BuildOwner` reads it after all `ElementOwner` borrows drop.
    pub(crate) child_manager_registry: &'a ChildManagerRegistry,

    /// Split-borrow view of `BuildOwner::layout_builder_registry`,
    /// so a build-during-layout element can register its
    /// `(RenderId -> ElementId + LayoutConstraintsCell)` entry at its first
    /// build and drop it at unmount, in the shape of `child_manager_registry`.
    pub(crate) layout_builder_registry: &'a LayoutBuilderRegistry,

    /// The exact focus manager owned by the surrounding `BuildOwner`.
    ///
    /// Cloned into each live `LiveBuildContext`; it is never looked up through
    /// process-global or thread-local state.
    pub(crate) focus_manager: &'a Rc<FocusManager>,
    /// The tap regions of the presentation's gesture binding.
    pub(crate) tap_regions: &'a Rc<flui_interaction::pointer::TapRegionRegistry>,
    pub(crate) lifecycle_handle: &'a Option<crate::LifecycleHandle>,
    pub(crate) window_handle: &'a Option<crate::WindowHandle>,

    /// The binding's async task driver, or `None` when no
    /// binding installed one. Cloned into the live `LiveBuildContext` so a
    /// `ViewState::init_state` can spawn a subscription.
    pub(crate) async_driver: &'a Option<flui_scheduler::AsyncDriver>,
    /// The binding's post-frame capability, threaded into every
    /// `LiveBuildContext` so a `ViewState` can acquire it from a lifecycle hook.
    pub(crate) post_frame_handle: &'a Option<flui_scheduler::PostFrameHandle>,

    /// The binding's owner-local post-frame capability, threaded into every
    /// `LiveBuildContext` the same way `post_frame_handle` is.

    /// The presentation capabilities, threaded into every `LiveBuildContext` the same
    /// way `post_frame_handle` is; the recovery windows read the error view
    /// factory from it.
    pub(crate) capabilities: &'a super::PresentationCapabilities,

    /// The host's flush registry, threaded into every `LiveBuildContext` the same way
    /// `capabilities` is; crate-private, for `Persisted`.
    pub(crate) flush_registry: &'a Option<crate::flush_registry::FlushRegistry>,

    /// The binding's owner-local interaction dispatch capability (ADR-0027),
    /// threaded into render-object lifecycle contexts.
    pub(crate) interaction_dispatch:
        &'a Option<flui_interaction::pointer::InteractionDispatchHandle>,

    /// Whether the presentation collects its semantics tree, threaded into
    /// render-object lifecycle contexts.
    pub(crate) collects_semantics: bool,

    /// This presentation's fresh-hit-test capability, threaded into every
    /// `LiveBuildContext` the same way `text_input_handle` is.
    pub(crate) hit_test_handle: &'a Option<flui_interaction::pointer::HitTestHandle>,

    /// This owner's identity for [`GlobalKeyScope`] claim tagging (ADR-0043).
    /// `Copy`, so every split-borrow construction site just copies it — no
    /// second borrow of `BuildOwner` needed.
    pub(crate) owner_tag: OwnerTag,

    /// Split-borrow view of `BuildOwner::global_key_scope` (ADR-0043), so
    /// `register_global_key`/`unregister_global_key` can claim/release
    /// through the shared scope without a full `&mut BuildOwner` borrow.
    pub(crate) global_key_scope: &'a mut Option<GlobalKeyScope>,
}

impl ElementOwner<'_> {
    /// Register a `GlobalKey` → element mapping.
    ///
    /// Called by `Element::mount` when the mounted element carries a
    /// `GlobalKey`. Idempotent for THIS owner: re-registering the same key
    /// with the same `id` is a no-op; with a different `id` the new mapping
    /// wins (last-write-wins). If a [`GlobalKeyScope`] is installed (or this
    /// owner's lazily self-owned private one), this first claims `key`
    /// there: a DIFFERENT owner already holding it is a cross-owner
    /// collision, traced then panicked (ADR-0043) rather than silently
    /// aliased.
    ///
    /// # Panics
    ///
    /// Panics if `key` is already claimed, in the installed
    /// [`GlobalKeyScope`], by a *different* owner (see [`GlobalKeyScope`]'s
    /// contract). Re-registering a key this same owner already holds never
    /// panics. This panic is fatal, not recoverable: it fires from a
    /// post-mount registration site, the same timing the pre-existing
    /// intra-tree duplicate-key panic already has, so this owner's tree is
    /// left with an incomplete mount. A host must not catch it and keep
    /// using this owner's tree.
    pub fn register_global_key(&mut self, key: &dyn ViewKey, id: ElementId) {
        global_key_scope::claim_and_register(
            self.global_key_scope,
            self.owner_tag,
            key,
            id,
            self.global_keys,
        );
    }

    /// Take back the claim of the element `id` on `key`, as it leaves the
    /// tree.
    ///
    /// The key goes back to the element `id` took it from, while that one is
    /// in the tree; a key another element has taken since stays with it. With
    /// no claimant left the registration goes, and this owner's scope claim on
    /// `key` with it: tag-checked, so this never touches a claim a different
    /// owner has since taken (ADR-0043).
    pub fn unregister_global_key(&mut self, key: &dyn ViewKey, id: ElementId) {
        global_key_scope::release_claim(
            self.global_key_scope.as_ref(),
            self.owner_tag,
            key,
            id,
            self.global_keys,
        );
    }

    /// Look up the element holding a given `GlobalKey`.
    ///
    /// Returned `None` means no element with that key is currently
    /// mounted. Resolution is by key identity: a different key that merely
    /// hashes alike never answers this lookup.
    pub fn element_for_global_key(&self, key: &dyn ViewKey) -> Option<ElementId> {
        self.global_keys.get(key)
    }

    /// Atomically remove and return the element registered under
    /// `key` for a reparent operation. Wrapper around
    /// [`BuildOwner::take_global_key_for_reparent`](crate::owner::BuildOwner::take_global_key_for_reparent)
    /// for the split-borrow `ElementOwner` handle that the
    /// reconciler holds.
    pub fn take_global_key_for_reparent(&mut self, key: &dyn ViewKey) -> Option<ElementId> {
        self.global_keys.remove(key)
    }

    /// Record that `parent` declared a child carrying `key` in this frame.
    ///
    /// Every path that attaches or re-declares a keyed child funnels through
    /// here, so the frame boundary can tell an ordinary `GlobalKey` reparent
    /// (one declaring parent) from a duplicate (two). Verified and cleared
    /// by [`BuildOwner::finalize_tree`](crate::owner::BuildOwner::finalize_tree).
    pub fn reserve_global_key(&mut self, parent: ElementId, child: ElementId, key: &dyn ViewKey) {
        self.global_key_reservations.reserve(parent, child, key);
    }

    /// Record that `taken_by` grafted `child`, which carries `key`, out of
    /// `losing_parent`.
    ///
    /// A graft out of a *live* parent is only legitimate if that parent
    /// agrees, which it does by rebuilding without the child. One that never
    /// rebuilds ends the frame describing a child it no longer has, and the
    /// reservation ledger cannot see it because it never reserved. This is
    /// the record that closes that hole.
    pub fn displace_global_key(
        &mut self,
        losing_parent: ElementId,
        child: ElementId,
        key: &dyn ViewKey,
        taken_by: ElementId,
    ) {
        self.global_key_reservations
            .displace(losing_parent, child, key, taken_by);
    }

    /// Schedule an element for rebuild at the next frame.
    ///
    /// Pushed onto the depth-sorted heap so parents rebuild before
    /// children. Reentrant scheduling accumulates the additional cause without
    /// adding a second heap entry. Fires `on_build_scheduled` for a fresh
    /// entry, or retries a wake that panicked after an earlier commit;
    /// inside a build pass the wake is owed to the end of the pass.
    pub fn schedule_build_for(&mut self, id: ElementId, depth: usize, reason: RebuildReason) {
        self.external_inbox.note_local_admission();
        let newly_queued = match self.dirty_reasons.entry(id) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(RebuildReasons::from_reason(reason));
                self.dirty_elements.push(id, depth);
                true
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                entry.get_mut().insert(reason);
                false
            }
        };
        match &mut self.frame_wake {
            FrameWake::Now(request_frame) => self
                .external_inbox
                .request_frame_contained(newly_queued, *request_frame),
            FrameWake::AfterPass(owed) => **owed |= newly_queued,
        }
    }

    /// Build an owned [`ExternalBuildScheduler`] for an element to capture at
    /// mount. Its mark-dirty callback — fired by a listenable tick *outside* a
    /// frame, with no owner in scope — uses it to enqueue the element onto the
    /// shared inbox `build_scope` drains, and to request a frame. It stands in for a
    /// backreference to the owner, which arena elements cannot hold.
    pub(crate) fn external_scheduler(&self) -> ExternalBuildScheduler {
        ExternalBuildScheduler::from_parts(
            Arc::clone(self.external_inbox),
            self.external_request_frame.map(Arc::clone),
        )
    }

    /// Mark a dependent as having received an inherited-dependency
    /// change.
    ///
    /// Called by `InheritedBehavior::on_view_updated` when
    /// `update_should_notify == true` for each dependent in addition to
    /// `schedule_build_for`. `BuildOwner::build_scope` consults this
    /// set immediately before each dependent's `perform_build` and, if
    /// the id is present, fires the typed
    /// [`ViewState::did_change_dependencies`](crate::view::ViewState::did_change_dependencies)
    /// hook (via `ElementBase::notify_dependency_change`) BEFORE the
    /// actual rebuild.
    ///
    /// Idempotent: re-marking the same id is a no-op (SlotSet dedup) —
    /// `did_change_dependencies` fires at most once per
    /// dependency-change-then-rebuild cycle even if multiple inherited
    /// ancestors fire in the same update phase.
    pub fn note_dependency_change(&mut self, id: ElementId) {
        self.pending_dependency_changes.insert(id);
    }

    /// Discard any pending `did_change_dependencies` for this id.
    ///
    /// Called from `ElementBase::unmount` paths so a dependent that
    /// leaves the tree before its rebuild ever runs does not leave a
    /// stale entry behind. No-op if the id is not present.
    pub fn clear_pending_dependency_change(&mut self, id: ElementId) {
        self.pending_dependency_changes.remove(id);
    }

    /// The element left the tree: drop its signal reads and release every
    /// signal created on its behalf (ADR-0074 §5.7).
    pub(crate) fn release_reactive(&self, element: ElementId) {
        self.reactive.release_element(element);
    }

    /// Schedule every element that read a field of `changed` from `provider`, in the
    /// order they first read it, with its `did_change_dependencies` pending.
    pub(crate) fn notify_dependents(
        &mut self,
        provider: ElementId,
        changed: crate::view::FieldSet,
    ) {
        if changed.is_empty() {
            return;
        }
        let mut at = self.inherited_dependencies.first_dependent(provider);
        while let Some(dependent) = self.inherited_dependencies.dependent_at(at) {
            at = dependent.next;
            if !dependent.fields.intersects(changed) {
                continue;
            }
            // The flag is set here and the hook fires inside
            // `BuildOwner::build_scope`, right before the dependent's build:
            // `did_change_dependencies` runs once per change, before the build.
            self.note_dependency_change(dependent.id);
            self.schedule_build_for(
                dependent.id,
                dependent.depth,
                crate::RebuildReason::DependencyChange,
            );
        }
    }

    /// Whether the given id has a pending `did_change_dependencies`
    /// dispatch queued. Used by tests; `BuildOwner::build_scope` reads
    /// (and removes) the entry directly via field access.
    pub fn has_pending_dependency_change(&self, id: ElementId) -> bool {
        self.pending_dependency_changes.contains(id)
    }

    /// Push an element onto the inactive-elements queue.
    ///
    /// Called from `Element::deactivate` (typically during
    /// reconciliation, when a parent drops a child without unmounting
    /// it). `BuildOwner::finalize_tree` drains the queue at frame end
    /// and unmounts each entry deepest-first.
    pub fn push_inactive(&mut self, id: ElementId, depth: usize) {
        self.inactive_elements.push(InactiveElement::new(id, depth));
    }

    /// Push an inactive element together with its exclusive render-relocation token.
    pub(crate) fn push_inactive_with_detached_render_subtrees(
        &mut self,
        id: ElementId,
        depth: usize,
        detached_render_subtrees: flui_rendering::pipeline::DetachedRenderSubtrees,
    ) {
        self.inactive_elements
            .push(InactiveElement::with_detached_render_subtrees(
                id,
                depth,
                detached_render_subtrees,
            ));
    }

    /// Whether the queued entry for `id` still owns a render-relocation token.
    ///
    /// `false` when `id` is not queued at all. A retake asks this *before*
    /// [`Self::remove_inactive`], because dequeueing is the point of no
    /// return: the entry is the element's only finalization record and its
    /// token the only right to reattach the detached render subtree.
    pub(crate) fn inactive_holds_detached_render_subtrees(&self, id: ElementId) -> bool {
        self.inactive_elements
            .iter()
            .find(|entry| entry.id() == id)
            .is_some_and(super::build_owner::InactiveElement::holds_detached_render_subtrees)
    }

    /// The render-relocation token of the queued entry for `id`, for a retake
    /// that takes part of what it holds.
    pub(crate) fn inactive_detached_render_subtrees(
        &mut self,
        id: ElementId,
    ) -> Option<&mut flui_rendering::pipeline::DetachedRenderSubtrees> {
        self.inactive_elements
            .iter_mut()
            .find(|entry| entry.id() == id)?
            .detached_render_subtrees_mut()
    }

    /// Remove an element from the inactive queue.
    ///
    /// Used when an element is re-activated mid-frame (reparenting via
    /// `GlobalKey`). No-op if the id isn't queued.
    pub(crate) fn remove_inactive(
        &mut self,
        id: ElementId,
    ) -> Option<flui_rendering::pipeline::DetachedRenderSubtrees> {
        let position = self
            .inactive_elements
            .iter()
            .position(|entry| entry.id() == id)?;
        self.inactive_elements
            .remove(position)
            .take_detached_render_subtrees()
    }

    /// Whether the given element is currently queued for finalization.
    ///
    /// Used by `ElementTree::insert` to gate the state-migration
    /// retake: the GlobalKey registry's `Some(_)` entry could be stale
    /// (the element is still active elsewhere) — only an entry that's
    /// actually in the inactive queue is safe to re-attach.
    /// Whether `id` is in the inactive QUEUE.
    ///
    /// This is queue membership, **not** `Lifecycle`. Callers that queue an
    /// element for possible revival must call `deactivate()` first (see
    /// `ElementTree::remove`), because `retake_inactive_global_key` activates
    /// from `Inactive`. The unmount-only pushes in `sliver_adaptor` leave the
    /// element `Active` on purpose and rely on never being retake candidates.
    pub fn is_inactive(&self, id: ElementId) -> bool {
        self.inactive_elements.iter().any(|entry| entry.id() == id)
    }

    /// Iterate over inactive entries without draining.
    ///
    /// `BuildOwner::finalize_tree` uses an owned-drain pattern with
    /// `mem::take` to avoid re-entrancy hazards during recursive
    /// unmounts; this iterator is for introspection / debug-only.
    pub fn finalize_inactive(&self) -> impl Iterator<Item = ElementId> + '_ {
        self.inactive_elements.iter().map(InactiveElement::id)
    }

    /// Number of elements queued for end-of-frame unmount.
    pub fn inactive_len(&self) -> usize {
        self.inactive_elements.len()
    }

    /// Number of `GlobalKey`s currently registered.
    pub fn global_key_count(&self) -> usize {
        self.global_keys.len()
    }

    /// Number of `GlobalKey` declarations recorded so far this frame.
    ///
    /// Diagnostic surface for tests that assert the reservation ledger is
    /// being populated at all; the verification itself reads the ledger by
    /// identity, never by size.
    pub fn global_key_reservation_is_empty(&self) -> bool {
        self.global_key_reservations.is_empty()
    }

    /// Number of dirty elements pending rebuild.
    pub fn dirty_count(&self) -> usize {
        self.dirty_elements.len() + self.partitioned_dirty_count
    }

    // ========================================================================
    // Panic containment
    // ========================================================================

    /// Record a lifecycle-hook panic after its containment seam has committed
    /// its local recovery, and log it.
    ///
    /// Every containment seam funnels through here instead of logging
    /// separately: the `tracing::error!` below is this panic's ONE log
    /// line, so a seam that calls this must not also emit its own error
    /// line for the same panic (a fallback path with no element id to
    /// attach — see `build_or_recover` — logs directly instead, because it
    /// has nothing to push here).
    pub(crate) fn push_recovered_panic(&mut self, panic: RecoveredPanic) {
        self.recovered_panics.push(panic);
        let panic = self
            .recovered_panics
            .last()
            .expect("BUG: just recorded a recovered panic");
        // A tracing subscriber's panic must not lose the recorded panic.
        FirstPanic::new().contain(|| {
            tracing::error!(
                at = ?panic.at,
                hook = %panic.hook,
                internal_invariant = panic.internal_invariant,
                panic_message = %panic.error.message,
                "lifecycle hook panicked; contained"
            );
        });
    }

    /// Stage a behavior-attributed panic while its containing transaction is
    /// still deciding whether recovery can commit.
    ///
    /// Reporting is transaction-neutral and cannot discard the staged token.
    /// The containing seam commits it only after the replacement succeeds.
    fn stage_recovered_panic(panic: RecoveredPanic) -> StagedRecoveredPanic {
        // A tracing subscriber's panic must not discard the staged token.
        FirstPanic::new().contain(|| {
            tracing::error!(
                at = ?panic.at,
                hook = %panic.hook,
                internal_invariant = panic.internal_invariant,
                panic_message = %panic.error.message,
                "lifecycle hook panicked; recovery transaction pending"
            );
        });
        StagedRecoveredPanic::new(panic)
    }

    /// Record a lifecycle-hook panic whose subject is the panicking element
    /// itself (`RecoveredAt::Element`) — the shape used by removal-side
    /// seams (`dispose`, `deactivate`, `did_unmount_render_object`). Bounded
    /// lifecycle windows use [`Self::record_armed_lifecycle_panic`] instead so
    /// recording and their unwind-local handoff transition stay atomic;
    /// unbounded calls record nothing.
    ///
    /// `element` is `core.self_id()` at the call site: `None` means a
    /// hand-rolled element that bypassed `ElementTree::insert` (test
    /// fixtures only) — there is no slab id to attach a record to, so this
    /// logs the one `tracing::error!` and pushes nothing. `Some`
    /// builds a [`RecoveredAt::Element`] with no parent, since these hooks
    /// know the element through its core, and pushes through
    /// [`Self::push_recovered_panic`] (which logs at error level itself, so
    /// this never double-logs). `site` is where the element's view was
    /// created, kept on the record because the element may be gone by the
    /// time it is drained. Records nothing when `caught` holds no panic.
    pub(crate) fn record_hook_panic(
        &mut self,
        element: Option<ElementId>,
        site: CreationSite,
        view_type_id: TypeId,
        hook: LifecycleHook,
        caught: &FirstPanic,
        context: impl Into<String>,
    ) {
        let Some(payload) = caught.held() else {
            return;
        };
        let Some(element) = element else {
            let error = FrameworkError::from_panic(payload, context);
            tracing::error!(
                hook = %hook,
                panic_message = %error.message,
                "lifecycle hook panicked outside the slab; nothing to record (no element id)"
            );
            return;
        };
        self.push_recovered_panic(
            RecoveredPanic::from_payload(
                RecoveredAt::Element {
                    element,
                    parent: None,
                },
                view_type_id,
                hook,
                payload,
                caught.held_location(),
                context,
            )
            .with_site(site),
        );
    }

    /// Stage a lifecycle panic only while its containing tree-level seam owns
    /// the transient handoff.
    ///
    /// Keeping the gate and transition in this helper prevents a direct,
    /// unbounded lifecycle call from publishing a [`RecoveredPanic`] even
    /// when its caller catches the propagated unwind. If an inner behavior
    /// already staged the handoff, an outer catch leaves its more accurate
    /// record untouched. An armed call with `element == None` stages nothing,
    /// allowing the outer seam to emit its coarser recovery record. The
    /// staged record's single trace is transaction-neutral because the
    /// containing seam has not yet committed its substitute. `site` is where
    /// the element's view was created. Stages nothing when `caught` holds no
    /// panic, and leaves the handoff as it was.
    pub(crate) fn record_armed_lifecycle_panic(
        &mut self,
        element: Option<ElementId>,
        site: CreationSite,
        view_type_id: TypeId,
        hook: LifecycleHook,
        caught: &FirstPanic,
        context: impl Into<String>,
    ) {
        let Some(payload) = caught.held() else {
            return;
        };
        let handoff = self.lifecycle_panic_handoff.take();
        if !matches!(handoff, LifecyclePanicHandoff::Armed) {
            self.lifecycle_panic_handoff.set(handoff);
            return;
        }
        let Some(element) = element else {
            return;
        };
        let staged = Self::stage_recovered_panic(
            RecoveredPanic::from_payload(
                RecoveredAt::Element {
                    element,
                    parent: None,
                },
                view_type_id,
                hook,
                payload,
                caught.held_location(),
                context,
            )
            .with_site(site),
        );
        self.lifecycle_panic_handoff
            .set(LifecyclePanicHandoff::Staged(staged));
    }

    /// Arm the unwind-local handoff immediately before a bounded lifecycle
    /// call. While disarmed, behavior-level records never mutate owner state,
    /// so a direct lifecycle unwind cannot leak a handoff even if its caller
    /// catches it.
    pub(crate) fn arm_lifecycle_panic_handoff(&self) {
        let handoff = self
            .lifecycle_panic_handoff
            .replace(LifecyclePanicHandoff::Armed);
        debug_assert!(
            handoff.is_disarmed(),
            "lifecycle panic handoffs must not be nested"
        );
    }

    /// Take and disarm the staged diagnostic at the immediate boundary of the
    /// lifecycle unwind that owns it.
    pub(crate) fn take_staged_lifecycle_panic(&self) -> Option<StagedRecoveredPanic> {
        self.lifecycle_panic_handoff.take().into_staged()
    }

    /// Publish a staged behavior-attributed diagnostic after its containing
    /// recovery transaction committed. The neutral trace was already emitted
    /// while staging, so this consumes into the queue without logging again.
    pub(crate) fn commit_staged_lifecycle_panic(&mut self, staged: StagedRecoveredPanic) {
        self.recovered_panics.push(staged.into_recovered());
    }

    // ========================================================================
    // Child-manager registry (lazy sliver backend)
    // ========================================================================

    /// Register a `ChildManager` for the given sliver render id.
    ///
    /// Called from the first build of a `SliverAdaptorBehavior`. Idempotent:
    /// re-registering the same `render_id` with a new manager replaces the old
    /// entry (last-write wins; a single sliver has exactly one live manager at
    /// a time).
    /// Tell the lazy sliver whose render node is `host_render_id` — if one is
    /// registered — that `child` was grafted away by a `GlobalKey` retake.
    ///
    /// The manager `Rc` is cloned out first so the registry borrow is not
    /// held across the call. The manager itself is borrowed with
    /// `try_borrow_mut`: the only way it can already be borrowed is a retake
    /// running *inside* that same manager's `service` (a child moving within
    /// one list, which the retake path rejects earlier as a duplicate), so a
    /// refused borrow here is a bug worth a loud debug failure, never a
    /// release-build panic.
    pub(crate) fn forget_lazy_child(&self, host_render_id: RenderId, child: ElementId) {
        let manager = self
            .child_manager_registry
            .borrow()
            .get(&host_render_id)
            .map(Rc::clone);
        let Some(manager) = manager else {
            return;
        };
        if let Ok(mut manager) = manager.try_borrow_mut() {
            manager.forget_child(child);
        } else {
            debug_assert!(
                false,
                "BUG: forget_lazy_child re-entered a lazy sliver's own service pass"
            );
            tracing::error!(
                ?host_render_id,
                ?child,
                "a GlobalKey retake could not notify the losing lazy sliver (manager busy)"
            );
        }
    }

    pub(crate) fn register_child_manager(
        &mut self,
        render_id: RenderId,
        manager: Rc<RefCell<dyn ChildManager>>,
    ) {
        self.child_manager_registry
            .borrow_mut()
            .insert(render_id, manager);
    }

    /// Unregister the `ChildManager` for `render_id`.
    ///
    /// Called from `SliverAdaptorBehavior::on_unmount` so that a stale
    /// registry entry for the dismounted sliver cannot be serviced post-frame.
    /// No-op if the id is not present.
    pub(crate) fn unregister_child_manager(&mut self, render_id: RenderId) {
        let _prev = self.child_manager_registry.borrow_mut().remove(&render_id);
    }

    /// Register a build-during-layout node.
    ///
    /// Called from the first build of a layout-builder element, which creates
    /// the render object and so knows its id, the element's and the constraints
    /// cell together. A later [`RebuildHandle`](crate::RebuildHandle) can
    /// schedule the element, but it deliberately cannot mutate this registry.
    ///
    /// `cell` must be the same `Rc` the render object registered under
    /// `render_id` publishes into. The registry is payload-blind (a
    /// `LayoutBuilder` publishes box constraints, a `SliverLayoutBuilder` sliver
    /// constraints, a sliver persistent header its shrink state), so what
    /// matters here is only that both halves hold the same mailbox.
    pub(crate) fn register_layout_builder(
        &mut self,
        render_id: RenderId,
        element: ElementId,
        cell: Rc<dyn BuildDuringLayoutCell>, // the registry services heterogeneous build-during-layout nodes (the `owner::layout_builder` module docs list them) and needs only needs_build/has_published/commit; a generic would monomorphise the registry per payload type, so one map could not hold them all
    ) {
        self.layout_builder_registry
            .insert(render_id, LayoutBuilderEntry { element, cell });
    }

    /// Unregister the build-during-layout node for `render_id`.
    ///
    /// Must run in `on_unmount`, before the render object is disposed.
    /// `service_layout_builders` prunes entries that outlive their element or
    /// render node anyway, but relying on that is how the sliver adaptor grew
    /// its stale-entry bug.
    pub(crate) fn unregister_layout_builder(&mut self, render_id: RenderId) {
        self.layout_builder_registry.remove(render_id);
    }
}

impl std::fmt::Debug for ElementOwner<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElementOwner")
            .field("global_keys", &self.global_keys.len())
            .field("dirty_count", &self.dirty_count())
            .field("inactive_elements", &self.inactive_elements.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::BuildOwner;

    #[test]
    fn lifecycle_panic_handoff_stages_then_commits() {
        let mut owner = BuildOwner::new();
        let mut handle = owner.element_owner_mut();
        let mut caught = FirstPanic::new();
        caught.record(Box::new("boom"));
        let element = ElementId::new(1);

        assert!(handle.take_staged_lifecycle_panic().is_none());

        handle.record_armed_lifecycle_panic(
            Some(element),
            CreationSite::unknown(),
            TypeId::of::<()>(),
            LifecycleHook::Activate,
            &caught,
            "direct activation",
        );
        assert!(handle.take_staged_lifecycle_panic().is_none());
        assert!(
            handle.recovered_panics.is_empty(),
            "an unbounded activation is not a recovered panic"
        );

        handle.arm_lifecycle_panic_handoff();
        handle.record_armed_lifecycle_panic(
            None,
            CreationSite::unknown(),
            TypeId::of::<()>(),
            LifecycleHook::Activate,
            &caught,
            "bounded activation without an element id",
        );
        assert!(handle.take_staged_lifecycle_panic().is_none());
        assert!(
            handle.recovered_panics.is_empty(),
            "an absent element id cannot produce an exact record"
        );

        handle.arm_lifecycle_panic_handoff();
        handle.record_armed_lifecycle_panic(
            Some(element),
            CreationSite::unknown(),
            TypeId::of::<()>(),
            LifecycleHook::Activate,
            &caught,
            "bounded activation",
        );
        handle.record_armed_lifecycle_panic(
            Some(ElementId::new(2)),
            CreationSite::unknown(),
            TypeId::of::<String>(),
            LifecycleHook::Activate,
            &caught,
            "outer behavior catch",
        );
        assert!(
            handle.recovered_panics.is_empty(),
            "staging must not publish before the recovery transaction commits"
        );
        let staged = handle
            .take_staged_lifecycle_panic()
            .expect("the armed catch must receive the exact staged record");
        assert!(handle.recovered_panics.is_empty());
        handle.commit_staged_lifecycle_panic(staged);
        assert_eq!(handle.recovered_panics.len(), 1);
        assert_eq!(handle.recovered_panics[0].element(), Some(element));

        handle.arm_lifecycle_panic_handoff();
        assert!(handle.take_staged_lifecycle_panic().is_none());
    }
}
