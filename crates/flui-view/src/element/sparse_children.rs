//! Sparse, on-demand child storage for lazy slivers.
//!
//! A normal multi-child element keeps a *dense* `Vec<ElementId>` reconciled
//! top-down. A lazy sliver instead builds only the children whose logical
//! indices fall inside the viewport's visible-plus-cache band, in arbitrary
//! order, and disposes them when they scroll off. [`SparseChildren`] is that
//! bookkeeping: a `logical index -> ElementId` map plus mount/evict operations
//! that reuse [`ElementTree::insert`]/[`ElementTree::remove`] and stamp each
//! freshly-built child's render node with its [`SliverMultiBoxAdaptorParentData`](flui_rendering::parent_data::SliverMultiBoxAdaptorParentData)
//! index. Stamping is what lets the lazy sliver recover `logical -> dense slot`
//! from parent-data alone (ADR-0003), so children may be attached in any order —
//! there is no insertion cursor.

use smallvec::SmallVec;
use std::any::TypeId;
use std::collections::BTreeMap;

use flui_foundation::panic::{FirstPanic, catch};
use flui_foundation::{ElementId, RenderId, SaltedKey, ViewKey};
use flui_rendering::pipeline::PipelineCell;

use crate::BoxedView;
use crate::ElementOwner;
use crate::key::hash_index::KeyHashIndex;
use crate::owner::{LifecycleHook, RecoveredAt, RecoveredPanic};
use crate::tree::ElementNode;
use crate::tree::ElementTree;
use crate::tree::ProvisionalOrder;
use crate::tree::SeatedReplacement;
use crate::tree::SubtreeRemoval;
use crate::tree::contain_cleanup;
use crate::view::{NoErrorViewAbove, View, recovery_view_for};

/// Bookkeeping for a lazy sliver's on-demand children.
///
/// Children are keyed by *logical index* (their position in the data source),
/// not by dense slot — the map is sparse because only the visible-plus-cache
/// band is built. Ordered (`BTreeMap`) so band eviction sweeps in index order.
///
/// # Invariant: host `child_ids` stays empty
///
/// The adaptor element that owns a `SparseChildren` must **never** append its
/// lazy children to the host's `ElementNode::child_ids` list. If it did, a
/// dense reconcile of the host (e.g. on a rebuild triggered by an unrelated
/// state change) would call `reconcile(host, [])` and delete all lazy children
/// via the normal dense teardown path before `SparseChildren` can evict them
/// gracefully. `RenderSliverList` indexes children by their
/// `SliverMultiBoxAdaptorParentData.index` field (stamped at `ensure` time),
/// not by dense slot order, so the empty `child_ids` is safe and intentional.
#[derive(Debug, Default)]
pub(crate) struct SparseChildren {
    by_logical_index: BTreeMap<usize, ElementId>,
}

impl SparseChildren {
    /// An empty manager — no children built yet.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Number of currently-built children.
    pub(crate) fn len(&self) -> usize {
        self.by_logical_index.len()
    }

    /// The `ElementId` of the child built at `logical_index`, if any.
    pub(crate) fn get(&self, logical_index: usize) -> Option<ElementId> {
        self.by_logical_index.get(&logical_index).copied()
    }

    /// Iterate over all currently-built `(logical_index, ElementId)` pairs.
    ///
    /// Supplies the owned-child walk while keeping lazy residents out of the
    /// host's dense reconciliation slots.
    pub(crate) fn iter_built(&self) -> impl Iterator<Item = (usize, ElementId)> + '_ {
        self.by_logical_index
            .iter()
            .map(|(&logical_index, &id)| (logical_index, id))
    }

    /// Ensure a child exists at `logical_index`, building it from `view` under
    /// `host` if absent. Returns the child's `ElementId` (existing or freshly
    /// mounted). A freshly-mounted child has its render node stamped with
    /// `SliverMultiBoxAdaptorParentData { index: logical_index }` so the lazy
    /// sliver can map it back to a dense slot regardless of attach order.
    ///
    /// Idempotent: a second call for an already-built index returns the existing
    /// id and does **not** rebuild (reconciling a changed `view` is a later
    /// concern).
    pub(crate) fn ensure(
        &mut self,
        logical_index: usize,
        view: &BoxedView,
        host: ElementId,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
        pipeline: &PipelineCell,
    ) -> ElementId {
        if let Some(&existing) = self.by_logical_index.get(&logical_index) {
            return existing;
        }
        let child = mount_sparse_child(logical_index, view, host, tree, owner, pipeline);
        self.by_logical_index.insert(logical_index, child);
        child
    }

    /// Drop the bookkeeping for `child` without touching the tree: a
    /// `GlobalKey` retake grafted it to another parent, or it failed and is
    /// about to leave, and it is no longer this sliver's to evict or refresh.
    /// Returns the logical index it held, if it was resident.
    pub(crate) fn forget(&mut self, child: ElementId) -> Option<usize> {
        let index = self
            .by_logical_index
            .iter()
            .find_map(|(&index, &id)| (id == child).then_some(index))?;
        self.by_logical_index.remove(&index);
        Some(index)
    }

    /// Record `child`, which [`replace_failed_resident`] mounted in the place
    /// of a failed one, at the vacant `logical_index`. Bookkeeping only: the
    /// tree edit is the caller's.
    pub(crate) fn seat(&mut self, logical_index: usize, child: ElementId) {
        let vacated = self.by_logical_index.insert(logical_index, child);
        debug_assert!(
            vacated.is_none(),
            "BUG: a lazy index is vacant before a child takes it"
        );
    }

    /// Evict the child at `logical_index`, unmounting its element subtree (and
    /// thus its render nodes). Returns whether a child was removed; a `false`
    /// means no child was built at that index.
    pub(crate) fn evict(
        &mut self,
        logical_index: usize,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
    ) -> bool {
        // Out of the map first: a destructor that panics while the subtree
        // leaves must not leave the id of a freed element behind.
        let Some(child) = self.by_logical_index.remove(&logical_index) else {
            return false;
        };
        // Use `remove_subtree` so the child's entire descendant subtree is
        // freed.  A single-node `tree.remove` only removes the top-level element
        // and leaks every descendant (e.g. the Padding and Text inside a
        // Container child stay as orphaned slab entries and dangling render nodes).
        tree.remove_subtree(child, owner, SubtreeRemoval::DeactivateKeyed);
        tracing::trace!(logical_index, ?child, "SparseChildren evicted lazy child");
        true
    }

    /// The children kept outside the band for one service pass: the ones
    /// `owner`'s keep-alive leases hold, and the resident at `kept_index`, the
    /// index the render object asks to keep
    /// (`LazyMultiBoxRender::kept_outside_band`).
    ///
    /// Formed before the reconcile, for the reconcile and the build admission;
    /// the band eviction resolves the holds again after it
    /// ([`Self::retain_band`]). Each holder costs one walk to its nearest
    /// sparse host, and resolving it per pass rather than caching it at
    /// acquisition is what makes a holder grafted between two lists re-target
    /// instead of pinning the row it left. The kept index is read from the
    /// last layout, which may have run before or after the data moved: its
    /// resident before the reconcile stays kept wherever a key moves it, and
    /// whichever resident the reconcile places at the index is kept too
    /// ([`KeptOutsideBand::asked`]).
    pub(crate) fn kept_outside_band(
        &self,
        kept_index: Option<usize>,
        tree: &ElementTree,
        owner: &ElementOwner<'_>,
    ) -> KeptOutsideBand {
        KeptOutsideBand {
            held: owner.keep_alive.held_children(tree),
            resident: kept_index.and_then(|index| self.get(index)),
            index: kept_index,
        }
    }

    /// Evict every child whose logical index falls outside the half-open band
    /// `[first, last)`, the children that have scrolled out of the cache band,
    /// unless a keep-alive lease holds it now or `kept` names it as the render
    /// object's kept index. `O(K)` in the currently-built child count `K`
    /// (bounded by the band and the kept set).
    ///
    /// Returns `true` if at least one child was evicted, `false` if all built
    /// children were already inside the band (no work done). Callers use this
    /// to decide whether to mark the sliver dirty for re-layout.
    pub(crate) fn retain_band(
        &mut self,
        first: usize,
        last: usize,
        kept: &KeptOutsideBand,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
    ) -> bool {
        // Keep-alive is honoured by band eviction. Band eviction is the "this
        // scrolled away" path, which is exactly what a hold or the kept index
        // opts out of. A removal by the data source is the reconcile's and
        // destroys unconditionally: a held child squatting on index 3 while a
        // keyed resident relocates onto 3 would leave two attached children
        // stamped 3 and trip the uniqueness assertion in the band walk.
        // The holds are resolved here, after the reconcile, and not taken from
        // `kept`: the reconcile updates residents, and a `did_update_view` may
        // take or release a hold that this eviction must see.
        let held = owner.keep_alive.held_children(tree);
        let mut out_of_band: smallvec::SmallVec<[usize; 8]> = smallvec::SmallVec::new();
        let should_evict = |logical_index: usize, child: ElementId| {
            !held.contains(&child) && !kept.asked(logical_index, child)
        };
        if first >= last {
            for (&logical_index, &child) in &self.by_logical_index {
                if should_evict(logical_index, child) {
                    out_of_band.push(logical_index);
                }
            }
        } else {
            for (&logical_index, &child) in self
                .by_logical_index
                .range(..first)
                .chain(self.by_logical_index.range(last..))
            {
                if should_evict(logical_index, child) {
                    out_of_band.push(logical_index);
                }
            }
        }
        let any_evicted = !out_of_band.is_empty();
        for logical_index in out_of_band {
            self.evict(logical_index, tree, owner);
        }
        // The parked set is unbounded and user-controlled, and nothing else
        // reports it: a leaked hold shows up as a list that quietly stops
        // reclaiming memory. Emitting the count here is the one place that
        // sees both halves.
        let holders = owner.keep_alive.holder_count();
        if holders > 0 {
            tracing::trace!(
                band = ?(first, last),
                resident = self.by_logical_index.len(),
                holders,
                held = held.len(),
                "SparseChildren retained a band with keep-alive holds"
            );
        }
        any_evicted
    }

    /// Reconcile the resident children against a (possibly changed) data
    /// source: a new delegate re-consults the builder for every resident
    /// index, not only the newly-visible ones.
    ///
    /// Two-phase, into a fresh map, so that a shift or swap of several keyed
    /// residents can never overwrite one of them:
    ///
    /// 1. **Snapshot and build.** Record every resident `(index, element,
    ///    key)`. The indices to build are the resident ones plus, for every
    ///    keyed resident, the index `find_index_by_key` reports for its key —
    ///    that is how a keyed child whose data moved *out of the resident
    ///    band* is still found (a static child list derives the map from its
    ///    children). Every
    ///    index is built through [`build_item_or_report`], so a panicking
    ///    builder yields an error child at that index and nothing else.
    /// 2. **Match and apply.** A built view with a key claims the first
    ///    unclaimed resident carrying an equal key (first wins on duplicate
    ///    keys, as the dense reconciler does) — wherever that resident sat,
    ///    so a keyed child moving *within* the band needs no callback at all;
    ///    a keyless view claims the resident at its own index when the types
    ///    agree. A claimed resident is updated in place, relocated first if
    ///    its index changed ([`ElementTree::relocate_sparse_child`] re-slots
    ///    it, then its render descendants are re-stamped); an unclaimed
    ///    resident is evicted; an
    ///    unclaimed view is mounted fresh. Keys are compared as the
    ///    residents carry them (a per-item wrapper carries the item's key
    ///    salted, and so does the freshly built wrapper); the callback sees
    ///    the item's own key through [`SaltedKey::unsalt`].
    ///
    /// `item_count` bounds the indices worth building. A builder answering
    /// `None` below it means the data source shrank: the index is left
    /// empty and reported in [`ReconcileOutcome::end_reached_at`] so the
    /// caller can clamp the render object's count.
    ///
    /// `retain_band` bounds the work: a keyless resident outside the band the
    /// layout pass retained is neither built nor evicted here — it is carried
    /// over for the band eviction that follows, so a scroll that rebuilds the
    /// host never calls the builder for an item it is about to drop.
    /// A **kept** resident ([`KeptOutsideBand`]: a kept-alive one, or the
    /// render object's kept index) is the exception, and reconciles like an
    /// in-band one: it is not about to be dropped, so carrying it over would
    /// freeze its content at whatever the data said when it left the band
    /// ([ADR-0056](../../../../docs/adr/ADR-0056-keep-alive-is-an-element-side-lease.md)). A view
    /// built for an out-of-band index that claims no resident is dropped, not
    /// mounted, unless it is the kept index: a kept resident whose view type
    /// changed is replaced in this pass.
    ///
    /// `host` is the adaptor element's own id (the parent for fresh mounts).
    pub(crate) fn reconcile(
        &mut self,
        source: ReconcileSource<'_>,
        host: ElementId,
        tree: &mut ElementTree,
        owner: &mut ElementOwner<'_>,
        pipeline: &PipelineCell,
    ) -> ReconcileOutcome {
        let ReconcileSource {
            builder,
            find_index_by_key,
            item_count,
            retain_band: (band_first, band_last),
            kept,
        } = source;
        let in_band = |index: usize| index >= band_first && index < band_last;
        // The identity a lazy-delegate panic (the item builder or
        // `find_index_by_key`) is recorded against: there is no item view to
        // name yet when either panics, so the host that owns the delegate is
        // the closest identity available (`RecoveredAt::LazyDelegate`'s
        // doc). Resolved once for the whole reconcile rather than per call —
        // it cannot change mid-pass.
        let host_view_type_id = tree
            .get(host)
            .map(|node| node.element().view_type_id())
            .expect("BUG: host must be live while reconciling its own lazy children");
        // ── Phase 1: snapshot the residents, decide what to build, build ──
        // A resident's key stays on its node: neither the user callbacks of
        // this pass (`find_index_by_key`, the item builder) nor the matching
        // reach the tree, so it is read there where it is needed, and the
        // snapshot keeps only its hash.
        struct Resident {
            index: usize,
            id: ElementId,
            key_hash: Option<u64>,
            claimed: bool,
            /// Keyless and outside the band: left to the band eviction.
            carried_over: bool,
        }
        let mut residents: Vec<Resident> = self
            .by_logical_index
            .iter()
            .map(|(&index, &id)| {
                let key_hash = tree.get(id).and_then(ElementNode::key_hash);
                // Carrying over is an optimisation for a resident that is
                // *about to be dropped* by the band eviction that follows, so
                // rebuilding it would call the builder for an item on its way
                // out. A kept child (held, or the render object's kept index)
                // is the exact opposite: it persists, so skipping it would leave
                // it showing whatever its data said when it left the band, and
                // would deny it the update that might release a hold. Kept
                // children therefore reconcile like in-band residents.
                let carried_over = key_hash.is_none() && !in_band(index) && !kept.keeps(index, id);
                Resident {
                    index,
                    id,
                    key_hash,
                    claimed: false,
                    carried_over,
                }
            })
            .collect();
        let mut targets: Vec<usize> = residents
            .iter()
            .filter(|r| !r.carried_over)
            .map(|r| r.index)
            .collect();
        if let Some(find) = find_index_by_key {
            let mut added_any = false;
            for resident in &residents {
                if let Some(key) = resident_key(tree, resident.id)
                    && let Some(new_index) = find_index_or_none(
                        find,
                        SaltedKey::unsalt(key),
                        host,
                        host_view_type_id,
                        owner,
                    )
                    && new_index < item_count
                {
                    targets.push(new_index);
                    added_any = true;
                }
            }
            if added_any {
                targets.sort_unstable();
                targets.dedup();
            }
        }
        let mut end_reached_at: Option<usize> = None;
        let built: Vec<(usize, Option<BoxedView>)> = targets
            .into_iter()
            .map(|index| {
                let view = if index < item_count {
                    build_item_or_report(builder, index, host, host_view_type_id, tree, owner)
                } else {
                    None
                };
                if view.is_none() && index < item_count {
                    end_reached_at = Some(end_reached_at.map_or(index, |end| end.min(index)));
                }
                (index, view)
            })
            .collect();

        // ── Phase 2: match built views to residents ──
        // `matched[k] = Some(resident position)` for built entry `k`. Keyed
        // residents are bucketed by key hash (decided by `key_eq` inside the
        // bucket, as the dense reconciler does); keyless ones are searched via
        // `residents.binary_search_by_key`, since `residents` comes from
        // `BTreeMap` in strictly ascending logical-index order.
        let mut keyed_by_hash = KeyHashIndex::over(residents.len());
        for (pos, resident) in residents.iter().enumerate() {
            if let Some(key_hash) = resident.key_hash {
                keyed_by_hash.insert(key_hash, pos);
            }
        }
        let mut matched: Vec<Option<usize>> = vec![None; built.len()];
        for (k, (index, view)) in built.iter().enumerate() {
            let Some(view) = view else {
                continue;
            };
            let view: &dyn View = view;
            let candidate = if let Some(key) = view.key() {
                keyed_by_hash.candidates(key.key_hash()).find(|&pos| {
                    let resident = &residents[pos];
                    !resident.claimed
                        && resident_key(tree, resident.id).is_some_and(|rk| rk.key_eq(key))
                })
            } else {
                residents
                    .binary_search_by_key(index, |r| r.index)
                    .ok()
                    .filter(|&pos| residents[pos].key_hash.is_none() && !residents[pos].claimed)
            };
            if let Some(pos) = candidate
                && resident_type_matches(tree, residents[pos].id, view)
            {
                residents[pos].claimed = true;
                matched[k] = Some(pos);
            }
        }

        // A survivor may move to the index of a resident outside the band that
        // was to be left to the band eviction: it takes the place, and the
        // other one is evicted here.
        for (index, _) in built
            .iter()
            .zip(&matched)
            .filter_map(|(built, pos)| pos.map(|_| built))
        {
            if let Ok(at) = residents.binary_search_by_key(index, |r| r.index) {
                residents[at].carried_over = false;
            }
        }

        // ── Apply: evict, relocate, update, mount ──
        //
        // The map lists every resident at each step that runs code of the
        // application, so a panic there strands none: the ids it may still
        // name in vain are those a failed update took out of the tree.
        let mut any_work = false;
        let mut caught = FirstPanic::new();
        caught.contain(|| {
            for resident in residents.iter().filter(|r| !r.claimed && !r.carried_over) {
                self.by_logical_index.remove(&resident.index);
                tree.remove_subtree(resident.id, owner, SubtreeRemoval::DeactivateKeyed);
                tracing::trace!(
                    logical_index = resident.index,
                    child = ?resident.id,
                    "SparseChildren evicted an unclaimed resident"
                );
                any_work = true;
            }

            // Every survivor takes its index before the first one is updated,
            // into a fresh map, so that a shift or a swap overwrites none.
            self.by_logical_index = residents
                .iter()
                .filter(|resident| resident.carried_over)
                .map(|resident| (resident.index, resident.id))
                .collect();
            let survivors = || {
                let placed = built.iter().zip(&matched);
                placed.filter_map(|((index, _), pos)| Some((*index, &residents[(*pos)?])))
            };
            for (index, resident) in survivors() {
                if resident.index != index {
                    tree.relocate_sparse_child(resident.id, index);
                }
                self.by_logical_index.insert(index, resident.id);
            }
            // Stamped on EVERY reconcile, not only on a move. The host
            // mints the slot from its current mapping, and that mapping
            // changes without any child changing index: a list shrinking from
            // 100 items to 40 leaves every resident where it is, and a
            // resident that kept its old stamp goes on announcing "of 100".
            // Stamped before the first update or mount, which may fail and end
            // the pass: a layout may run before the pass is repeated, and it
            // finds no two children under one index.
            for (index, resident) in survivors() {
                stamp_logical_index(tree, pipeline, host, resident.id, index);
            }
            for (index, resident) in survivors().filter(|(index, r)| r.index != *index) {
                tracing::trace!(
                    from = resident.index,
                    to = index,
                    child = ?resident.id,
                    "SparseChildren relocated a keyed resident"
                );
                any_work = true;
            }

            for ((index, view), pos) in built.iter().zip(&matched) {
                let Some(view) = view else {
                    continue;
                };
                if let Some(pos) = *pos {
                    let resident = &residents[pos];
                    let live = match update_or_replace_resident(
                        resident.id,
                        *index,
                        view,
                        host,
                        tree,
                        owner,
                        pipeline,
                    ) {
                        Ok(()) => resident.id,
                        Err(replacement) => {
                            self.by_logical_index.insert(*index, replacement);
                            any_work = true;
                            replacement
                        }
                    };
                    // Mirrors the dense reconciler's post-update scheduling
                    // (`tree/id_reconcile.rs`): an update that left the child
                    // clean (its own `should_skip_rebuild` memoization fired)
                    // must not be pushed onto the build heap.
                    if let Some(node) = tree.get(live)
                        && node.element().is_dirty()
                    {
                        let depth = node.depth();
                        owner.schedule_build_for(live, depth, crate::RebuildReason::ParentUpdate);
                        any_work = true;
                    }
                } else if in_band(*index) || kept.admits(*index) {
                    let child = mount_sparse_child(*index, view, host, tree, owner, pipeline);
                    self.by_logical_index.insert(*index, child);
                    any_work = true;
                }
                // Any other unclaimed view outside the band would be evicted by
                // the band before it was ever laid out: not mounted. The kept
                // index is spared by the eviction, so its view is mounted here,
                // in the pass that built it, as an in-band one is.
            }
        });
        if caught.is_held() {
            self.by_logical_index
                .retain(|_, resident| tree.get(*resident).is_some());
            caught.resume();
        }
        ReconcileOutcome {
            did_work: any_work,
            end_reached_at,
        }
    }
}

/// A borrowed key → index callback.
pub(crate) type FindIndexByKeyRef<'a> = &'a dyn Fn(&dyn ViewKey) -> Option<usize>;

/// The data source [`SparseChildren::reconcile`] reconciles against.
pub(crate) struct ReconcileSource<'a> {
    /// The delegate's item builder.
    pub(crate) builder: &'a dyn Fn(usize) -> Option<BoxedView>,
    /// The delegate's key → index callback, if it has one.
    pub(crate) find_index_by_key: Option<FindIndexByKeyRef<'a>>,
    /// The data source length as the render object currently knows it.
    pub(crate) item_count: usize,
    /// The `[first, last)` band the layout pass retained. A keyless resident
    /// outside it is about to be evicted by the band and is carried over
    /// untouched rather than rebuilt; nothing is mounted fresh outside it.
    /// Keyed residents are always reconciled — their data may have moved
    /// into the band.
    pub(crate) retain_band: (usize, usize),
    /// The children kept outside the band for this service pass: a keyless
    /// one among them is reconciled like an in-band resident, not carried over.
    pub(crate) kept: &'a KeptOutsideBand,
}

/// What [`SparseChildren::reconcile`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReconcileOutcome {
    /// Whether any child was evicted, relocated, remounted, or left dirty —
    /// callers mark the sliver for re-layout on `true`.
    pub(crate) did_work: bool,
    /// The lowest index below `item_count` for which the builder answered
    /// `None`: the data source shrank and the render object's count should
    /// be clamped to it.
    pub(crate) end_reached_at: Option<usize>,
}

/// The children a lazy element keeps built outside its band for one service
/// pass ([`SparseChildren::kept_outside_band`]): the ones a keep-alive lease
/// holds, and the index the render object asks to keep, resolved to its
/// resident when it has one. The reconcile and the build admission read this
/// set; the band eviction reads its kept index and resolves the holds again,
/// since the reconcile runs user code that may take or drop a hold.
#[derive(Debug, Default)]
pub(crate) struct KeptOutsideBand {
    /// The residents keep-alive leases held when the set formed.
    held: SmallVec<[ElementId; 2]>,
    /// The resident at the kept index when the set formed.
    resident: Option<ElementId>,
    /// The index the render object asks to keep, resident or not.
    index: Option<usize>,
}

impl KeptOutsideBand {
    /// Whether the resident `child`, now at `index`, is kept for the
    /// reconcile: a lease held it when the set formed, or the render object
    /// asks for it ([`Self::asked`]).
    pub(crate) fn keeps(&self, index: usize, child: ElementId) -> bool {
        self.asked(index, child) || self.held.contains(&child)
    }

    /// Whether the resident `child`, now at `index`, is the one the render
    /// object asks to keep: it stood at the kept index when the set formed,
    /// or it stands there now. A layout that ran after the data moved names
    /// the header's new index while its element still stands at the old one,
    /// and the reconcile then moves it there.
    pub(crate) fn asked(&self, index: usize, child: ElementId) -> bool {
        self.index == Some(index) || self.resident == Some(child)
    }

    /// Whether a view for `index`, outside the band, is built: it is the
    /// index the render object asks to keep.
    pub(crate) fn admits(&self, index: usize) -> bool {
        self.index == Some(index)
    }
}

/// Mount `view` at `logical_index`, substituting the registered `ErrorView`
/// when [`ElementTree::mount_or_substitute`]'s containment window catches a
/// panic — the boundary one level up from [`build_item_or_report`], which
/// bounds only the *builder*.
///
/// The boundary is [`ElementTree::mount_or_substitute`]'s permanent window
/// invariant: `View::create_element()` through the end of `mount`, or — for
/// a `GlobalKey` retake — two separate windows around `activate_subtree` and
/// the retake's own `update`. The sliver-index stamp and the
/// `schedule_build_for` tail below are OUTSIDE those windows: a panic there is a `BUG:` in this module's own
/// bookkeeping, not user code, and propagates rather than being recovered.
/// Framework code the windows do not cover — the debug-only eager
/// duplicate-GlobalKey rejection, the retake preflight — also propagates,
/// exactly as it does through a dense parent.
fn mount_sparse_child(
    logical_index: usize,
    view: &BoxedView,
    host: ElementId,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
    pipeline: &PipelineCell,
) -> ElementId {
    // Declare `host` as the parent being reconciled for the duration of
    // this insert, including its substitute if the first attempt panics.
    // `ElementTree::insert` refuses to relocate an active GlobalKey onto a
    // parent that is not the one currently reconciling, and its rejection
    // arm panics — so without this, a keyed item scrolling from one lazy
    // list into another aborted the process instead of moving.
    // `service_child_requests` calls `service` (and so this) outside any
    // other reconcile, before its own `build_scope`, so this never nests
    // inside the guard `reconcile_children_by_id` installs — which
    // `begin_reconcile` asserts against.
    let _reconcile_guard = tree.begin_reconcile(host);
    let child = tree
        .mount_or_substitute(
            view,
            host,
            logical_index,
            owner,
            ProvisionalOrder::NONE,
            format!("mounting lazy sliver child {logical_index}"),
        )
        .id();
    stamp_logical_index(tree, pipeline, host, child, logical_index);

    // `ElementTree::insert` (via `ElementCore::mount`) sets the child's
    // `dirty = true` but does NOT push it onto the build heap: the caller that
    // inserts it does, through `schedule_build_for`.  Without
    // this explicit push the follow-up `build_scope` in
    // `BuildOwner::service_child_requests` drains an empty heap and the
    // child's own subtree (e.g. Padding(Text)) never expands.
    let child_depth = tree.get(child).map_or(0, ElementNode::depth);
    owner.schedule_build_for(child, child_depth, crate::RebuildReason::ChildListChange);
    child
}

/// Apply `view` to the resident at `resident_id`, substituting the registered
/// `ErrorView` when [`ElementTree::update_or_substitute`]'s containment
/// window (the resident's own `update`) catches a panic.
///
/// Returns `Err(replacement)` with the id of the freshly mounted error child
/// when it had to substitute; the caller re-points its residency map at it.
///
/// The panic this bounds is a user update hook (`did_update_view`, or the
/// `update_render_object` a self-building behavior pushes from its update) —
/// half-applied, and with
/// `apply_render_update_impact` never reached, so the render object can be
/// left carrying part of a new configuration that nothing marked dirty. That
/// is why the recovery removes the resident outright rather than keeping it:
/// a silently stale subtree is the one outcome worse than a visible error.
/// A render resident's own `update_render_object` runs later, as it rebuilds;
/// a panic there reaches [`replace_failed_resident`] instead.
fn update_or_replace_resident(
    resident_id: ElementId,
    logical_index: usize,
    view: &dyn View,
    host: ElementId,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
    pipeline: &PipelineCell,
) -> Result<(), ElementId> {
    let now = tree.update_or_substitute(
        resident_id,
        view,
        logical_index,
        owner,
        format!("updating lazy sliver child {logical_index}"),
    );
    if now == resident_id {
        Ok(())
    } else {
        stamp_logical_index(tree, pipeline, host, now, logical_index);
        // Same tail `mount_or_substitute`'s own fresh-mount path runs — a
        // substitute is a fresh child too, and needs the same explicit push
        // onto the build heap (see `mount_sparse_child`'s doc).
        let depth = tree.get(now).map_or(0, ElementNode::depth);
        owner.schedule_build_for(now, depth, crate::RebuildReason::ChildListChange);
        Err(now)
    }
}

/// Replace the lazy resident `failed`, whose lifecycle hook panicked while it
/// rebuilt, with the keyless `view` at `logical_index` under `host`, and
/// re-point the host's residency map at the replacement — the sparse
/// counterpart of [`ElementTree::replace_child_with`], whose dense slot a lazy
/// host never has (its `child_ids` stay empty).
///
/// Validation completes before mutation: the host is live with a registered
/// manager, and `failed` is the resident at `logical_index`. The index is then
/// vacated, the failed subtree finalized, the replacement mounted, seated at
/// the index and scheduled for its initial build, and the host marked for
/// layout.
///
/// A destructor of the failed subtree that panics is contained, as in the
/// dense primitive. A panic while mounting the replacement propagates with the
/// index vacant, so the layout the host waits for asks for the item again. A
/// panic of the wake the mark sends is in the answer.
///
/// # Panics
///
/// Panics with a `BUG:` invariant failure before mutation if `view` is keyed,
/// the host or its manager is missing, or `failed` is not resident at
/// `logical_index`.
pub(crate) fn replace_failed_resident(
    host: ElementId,
    logical_index: usize,
    failed: ElementId,
    view: &BoxedView,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) -> SeatedReplacement {
    assert!(
        view.key().is_none(),
        "BUG: a failure replacement must be keyless",
    );
    let (render_id, pipeline, host_depth) = {
        let host_node = tree
            .get(host)
            .expect("BUG: a failure replacement parent must remain live");
        let element = host_node.element();
        let render_id = element
            .render_id()
            .expect("BUG: a lazy host must own its render object");
        let pipeline = element
            .pipeline_owner()
            .expect("BUG: an active lazy host must have a PipelineOwner");
        (render_id, pipeline, host_node.depth())
    };
    let manager = owner
        .child_manager_registry
        .borrow()
        .get(&render_id)
        .map(std::rc::Rc::clone)
        .expect("BUG: a mounted lazy host must register its ChildManager");
    assert!(
        manager.borrow().holds_resident(logical_index, failed),
        "BUG: a failed lazy resident must be resident at its logical index",
    );

    manager.borrow_mut().forget_child(failed);
    contain_cleanup(|| owner.forget_global_key_reservation(host, failed));
    contain_cleanup(|| tree.remove_subtree(failed, owner, SubtreeRemoval::Finalize));
    let mut failure = FirstPanic::new();
    let replacement = failure.contain(|| tree.insert(view, host, logical_index, owner));
    if let Some(replacement) = replacement {
        manager
            .borrow_mut()
            .seat_resident(logical_index, replacement);
        owner.schedule_build_for(
            replacement,
            host_depth + 1,
            crate::RebuildReason::InitialMount,
        );
    }
    // Last, since the mark wakes the host of the window.
    failure.contain(|| {
        pipeline.with_mut(|pipeline_owner| pipeline_owner.mark_needs_layout(render_id));
    });
    match replacement {
        Some(element) => SeatedReplacement {
            element,
            wake: failure,
        },
        None => failure
            .into_caught()
            .expect("BUG: an insert that returned no element holds its panic")
            .raise(),
    }
}

/// Whether `builder` yields an item at `index`, for `sliver_adaptor.rs`'s two
/// COUNT-PROBE callers (`regrown_item_count` and `probe_item_count`), which
/// build the view and discard it purely to learn whether an index exists.
///
/// A builder that panics counts the index as **present**: the item exists and
/// renders an error view, and truncating the list at a panicking index would
/// silently shorten it because one row threw. The substitute view itself is
/// never made, so a probe calls no error-view factory for a view it throws
/// away.
///
/// A probe's panic is unreported by design, not by oversight: an index a
/// probe hits either goes on to be built again through the mount path
/// ([`build_item_or_report`], from `reconcile` or the adaptor's own mount
/// caller) — which DOES report it — or it is never mounted at all (an index
/// past the retained band), in which case there is no production content
/// this panic ever affected. Reporting it here too would count one failing
/// builder as two failures for the indices that go on to be mounted. Its
/// payload is destroyed under containment.
pub(crate) fn item_exists(builder: &dyn Fn(usize) -> Option<BoxedView>, index: usize) -> bool {
    FirstPanic::new()
        .contain(|| builder(index))
        .is_none_or(|view| view.is_some())
}

/// Build the item at `index` through `builder`, substituting the registered
/// `ErrorView` and recording a [`RecoveredPanic`] when the builder panics —
/// the lazy-sliver counterpart of
/// [`build_or_recover`](super::behavior_commons::build_or_recover), and the
/// port of `SliverChildBuilderDelegate.build`'s `try { builder(context,
/// index) } catch { _createErrorWidget(...) }`.
///
/// For the two MOUNT-path callers ([`SparseChildren::reconcile`] and
/// `SliverAdaptorManager::service`, `sliver_adaptor.rs`): the index a
/// panicking builder yields an error view for is either resident already or
/// about to be mounted, so — unlike [`item_exists`]'s probe-only
/// callers — this IS production content, and the panic is reported through
/// `owner` exactly once, at [`LifecycleHook::Build`].
///
/// Recovery is per item: the error child takes exactly the
/// panicking index, is unkeyed (so it can never be mistaken for a user's
/// keyed item by `find_index_by_key`), and updates in place while the panic
/// persists. Everything the caller had already done for other indices
/// stands.
///
/// A list inside an error view gets no error view for its item: the builder's
/// panic goes on, and the drain that serves the list takes the whole error
/// view out (`BuildOwner::withdraw_error_view`).
pub(crate) fn build_item_or_report(
    builder: &dyn Fn(usize) -> Option<BoxedView>,
    index: usize,
    host: ElementId,
    host_view_type_id: TypeId,
    tree: &ElementTree,
    owner: &mut ElementOwner<'_>,
) -> Option<BoxedView> {
    let caught = match catch(|| builder(index)) {
        Ok(built) => return built,
        Err(caught) => caught,
    };
    let Some(place) = NoErrorViewAbove::over(tree, host) else {
        caught.raise()
    };
    let panic = RecoveredPanic::from_payload(
        RecoveredAt::LazyDelegate {
            host,
            index: Some(index),
        },
        host_view_type_id,
        LifecycleHook::Build,
        caught.payload(),
        format!("building lazy sliver child {index}"),
    );
    // Classified, the payload is destroyed under containment before the
    // error-view factory, which is user code, runs.
    drop(caught);
    let substitute = recovery_view_for(&panic.error, owner.capabilities.error_view_builder, place);
    owner.push_recovered_panic(panic);
    Some(substitute)
}

/// Consult a user `find_index_by_key` callback under the same panic boundary
/// as the builder; a panicking callback declines the move (answers `None`,
/// same as a genuine "not found") and is recorded once, at
/// [`LifecycleHook::LazyIndexLookup`], through `owner`.
fn find_index_or_none(
    find: &dyn Fn(&dyn ViewKey) -> Option<usize>,
    key: &dyn ViewKey,
    host: ElementId,
    host_view_type_id: TypeId,
    owner: &mut ElementOwner<'_>,
) -> Option<usize> {
    // A key finder's panic is recorded, its payload destroyed under
    // containment, and the lookup yields none.
    let mut caught = FirstPanic::new();
    let found = caught.contain(|| find(key));
    if let Some(payload) = caught.held() {
        owner.push_recovered_panic(RecoveredPanic::from_payload(
            RecoveredAt::LazyDelegate { host, index: None },
            host_view_type_id,
            LifecycleHook::LazyIndexLookup,
            payload,
            "resolving a lazy sliver child index by key",
        ));
    }
    found.flatten()
}

/// Whether `existing`'s live element can be updated in place by `new`.
///
/// Delegates to `tree/id_reconcile.rs`'s `can_update_by_id` — the same
/// type-then-key predicate the dense reconciler uses, so a keyed lazy child
/// (an item wrapper carrying the item's salted key, or an item answering
/// `View::key` itself) remounts on a key mismatch,
/// and a keyless one reconciles by type alone.
///
/// [`ViewKey`]: flui_foundation::ViewKey
fn resident_type_matches(tree: &ElementTree, existing: ElementId, new: &dyn View) -> bool {
    crate::tree::id_reconcile::can_update_by_id(tree, existing, new)
}

/// The key a resident's node carries, borrowed from the tree.
fn resident_key(tree: &ElementTree, resident: ElementId) -> Option<&dyn ViewKey> {
    tree.get(resident).and_then(|node| node.key())
}

// Called from `SparseChildren::ensure` via the lazy-sliver adaptor element.
/// Stamp the render node(s) that carry `child`'s sliver logical index — the
/// first render descendants reachable from `child` without crossing another
/// render element — so the lazy sliver can map `logical -> dense slot` from
/// parent-data alone.
///
/// This is the *relocation* half of the stamp. A render object is stamped as
/// it attaches (`render_custody::create`), from the slot its first build reads
/// off the tree; a subtree that arrives through GlobalKey relocation brings
/// its render objects along, so they are found here and stamped explicitly.
/// A fresh child has no render descendant yet at `ensure` time: the walk
/// stamps nothing, and its first build does.
fn stamp_logical_index(
    tree: &ElementTree,
    pipeline: &PipelineCell,
    host: ElementId,
    child: ElementId,
    logical_index: usize,
) {
    let render_ids = first_render_descendants(tree, child);
    if render_ids.is_empty() {
        return;
    }
    // Minted by the HOST's mapping, not assembled here, so the relocation path
    // and the creation path cannot disagree about a child's semantic position.
    let slot = tree.get(host).map_or_else(
        || flui_rendering::parent_data::SliverSlot::identity(logical_index),
        |node| node.element().sliver_slot_for_child(logical_index),
    );
    pipeline.with_mut(|owner| {
        for render_id in render_ids {
            crate::element::behavior_commons::stamp_sliver_slot(owner, render_id, slot);
        }
    });
}

/// The render ids of the first render elements reachable from `root`
/// (inclusive) walking down through composite elements only. A render
/// element stops the walk on its branch: its own children attach under it,
/// not under the sliver.
fn first_render_descendants(tree: &ElementTree, root: ElementId) -> Vec<RenderId> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if let Some(render_id) = node.element().render_id() {
            found.push(render_id);
        } else {
            stack.extend(node.child_ids().iter().copied());
        }
    }
    found
}

#[cfg(test)]
#[path = "sparse_children/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sparse_children/reconcile_tests.rs"]
mod reconcile_tests;

/// Replace the failed child `failed` of `parent` with `view`.
///
/// A lazy host keeps its residents out of `child_ids`, in its own residency
/// map under their logical index as `slot`: those go through
/// [`replace_failed_resident`], every other parent through
/// [`ElementTree::replace_child_with`].
pub(crate) fn replace_failed_child(
    parent: ElementId,
    slot: usize,
    failed: ElementId,
    view: &BoxedView,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) -> SeatedReplacement {
    let sparse_parent = tree
        .get(parent)
        .is_some_and(|node| node.element().hosts_sparse_children());
    if sparse_parent {
        replace_failed_resident(parent, slot, failed, view, tree, owner)
    } else {
        tree.replace_child_with(parent, slot, view, owner)
    }
}

/// Take the error view `child` of `parent` out of the tree, since it failed too, and leave its
/// place empty: `parent` mounts the child it declares there again, a lazy host at the layout it is
/// marked for and every other parent at the build it is queued for.
pub(crate) fn withdraw_failed_child(
    parent: ElementId,
    child: ElementId,
    tree: &mut ElementTree,
    owner: &mut ElementOwner<'_>,
) {
    let lazy_host = tree
        .get(parent)
        .map(ElementNode::element)
        .filter(|element| element.hosts_sparse_children())
        .and_then(|element| Some((element.render_id()?, element.pipeline_owner()?)));
    let mut failure = FirstPanic::new();
    if let Some((render_id, pipeline)) = lazy_host {
        owner.forget_sparse_child(render_id, child);
        // The mark wakes the host of the window, whose panic keeps no element here.
        failure.contain(|| {
            pipeline.with_mut(|pipeline_owner| pipeline_owner.mark_needs_layout(render_id));
        });
    } else {
        tree.vacate_child(parent, child, owner);
    }
    failure.contain(|| tree.remove_subtree(child, owner, SubtreeRemoval::Finalize));
    failure.resume();
}
