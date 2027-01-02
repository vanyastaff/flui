//! The children a host builds on demand, and what one service does with them.
//!
//! An ordinary multi-child element keeps a *dense* `Vec<ElementId>` reconciled top-down. A lazy
//! host builds only the children its render object asks for, in any order, and drops them when
//! the object's region leaves them. [`LazyChildren`] is the one record of which child sits at
//! which key; it names no render type, so its body is compiled once for a key type.
//!
//! # Invariant: the host's `child_ids` stays empty
//!
//! A host never lists its lazy children in `ElementNode::child_ids`. If it did, a dense reconcile
//! of the host (a rebuild triggered by an unrelated state change) would delete them all. The
//! render object finds a child through the position stamped in its parent data
//! ([`LazySlot::stamp`]), and the tree reaches a host's children through its manager.

use flui_foundation::ShortSort as _;
use std::any::TypeId;
use std::fmt;

use flui_foundation::panic::{FirstPanic, catch};
use flui_foundation::{ElementId, SaltedKey, ViewKey};
use flui_rendering::lazy::LazySlot;
use flui_rendering::lazy::{KeyRegion, LazyKey, MAX_BUILT_PER_SERVICE};

use crate::element::child_manager::ServicePass;
use crate::key::hash_index::KeyHashIndex;
use crate::owner::{LifecycleHook, RecoveredAt, RecoveredPanic};
use crate::tree::id_reconcile::can_update_by_id;
use crate::tree::{ChildPlace, ElementNode, ElementTree, ProvisionalOrder, SubtreeRemoval};
use crate::view::{NoErrorViewAbove, View, recovery_view_for};
use crate::{BoxedView, ElementOwner, RebuildReason};

/// A child of a lazy host and the key it sits at.
#[derive(Clone, Copy, Debug)]
struct Resident<K> {
    key: K,
    child: ElementId,
}

/// A lazy host's children by key, and the buffers one service of them works in. The buffers keep
/// their capacity, so a service that builds and drops nothing asks nothing of the heap.
#[derive(Debug)]
pub(crate) struct LazyChildren<K: LazyKey> {
    /// Ascending by key, one entry for a key and one for a child.
    residents: Vec<Resident<K>>,
    /// The buffer a reconcile or a building service fills and swaps with `residents`.
    spare: Vec<Resident<K>>,
    /// The delegate changed since the last reconcile: the next service calls the builder again
    /// for the residents, whose content it cannot compare. It is cleared once every resident was
    /// refreshed, so a service that panicked on the way owes the reconcile again.
    stale: bool,
    /// The keys taken from the demand, ascending.
    wanted: Vec<K>,
    /// The keys the builder answered `None` for in this service.
    declined_keys: DeclinedKeys<K>,
    /// How many children this service built.
    built: usize,
    /// The keys this service took and did not build, ascending: given back to the demand.
    unbuilt: Vec<K>,
    /// The children a keep-alive lease holds, ascending by id.
    held: Vec<ElementId>,
    /// The children a pin holds, ascending by id.
    pinned: Vec<ElementId>,
    /// The keys of the residents a pin holds outside the region, ascending.
    pinned_keys: Vec<K>,
    /// The residents as the last reconcile found them, aligned with `residents` until it moved one.
    /// Which it moved is asked until a later `Build` finds nothing to build.
    old: Vec<OldResident<K>>,
    /// The keys a reconcile builds.
    keys: Vec<K>,
    /// Reusable staging buffer of built views during a stale-delegate reconcile.
    new_scratch: Vec<NewChild<K>>,
    /// Reusable key-hash bucket index during a stale-delegate reconcile (`None` until first use).
    key_index_scratch: Option<KeyHashIndex>,
}

/// The key an item's view key names now, as [`FindKey`](super::FindKey) answers it.
type KeyLookup<'a, K> = dyn Fn(&dyn ViewKey) -> Option<K> + 'a;

/// Where a host's children come from, as its view gives it now.
pub(crate) struct ChildSource<'a, K> {
    pub(crate) builder: &'a dyn Fn(K) -> Option<BoxedView>,
    pub(crate) find_key: Option<&'a KeyLookup<'a, K>>,
    /// Whether the source, as long as the render object knows it, has a child at a key.
    pub(crate) holds: &'a dyn Fn(K) -> bool,
    /// The position of a key, with its place in the semantic set.
    pub(crate) slot_of: &'a dyn Fn(K) -> LazySlot,
    /// [`LazyRender::ENDS_AT_DECLINE`](super::LazyRender::ENDS_AT_DECLINE) of the render object.
    pub(crate) ends_at_decline: bool,
}

/// The host a service works for, and what it works on.
pub(crate) struct ServiceScope<'a, 'o> {
    pub(crate) host: ElementId,
    /// What a panic of the builder or of the key lookup is recorded against: there is no item
    /// view to name yet when either panics.
    pub(crate) host_view_type: TypeId,
    pub(crate) tree: &'a mut ElementTree,
    pub(crate) owner: &'a mut ElementOwner<'o>,
}

/// What a service tells the render object when it ends, each list ascending.
pub(crate) struct ServiceOutcome<'a, K> {
    /// The keys the builder answered `None` for.
    pub(crate) declined: &'a [K],
    /// The keys of the residents a pin holds outside the region.
    pub(crate) pinned: &'a [K],
    /// The keys the service took and did not build.
    pub(crate) unbuilt: &'a mut Vec<K>,
}

/// A resident as a reconcile found it. Its view key stays on its node, where it is read when a
/// built view is matched, and only the hash is copied.
#[derive(Debug)]
struct OldResident<K> {
    key: K,
    child: ElementId,
    key_hash: Option<u64>,
    claimed: bool,
    /// Keyless, outside the region and held by nothing: left to the eviction that follows, so a
    /// scroll that rebuilds the host never calls the builder for an item it is about to drop.
    carried_over: bool,
    /// Moved to another key by the reconcile, or by one before it since the last `Build` that found
    /// nothing to build. Extents are kept by key, so a region stated before the children at the new
    /// keys were laid out may leave out one the viewport shows.
    moved: bool,
}

/// A view a reconcile built.
#[derive(Debug)]
struct NewChild<K> {
    key: K,
    view: BoxedView,
    /// The index among the old residents of the one this view updates.
    resident: Option<usize>,
    /// The position of `key`, asked for when the view is mounted or moves a resident.
    slot: Option<LazySlot>,
}

impl<K: LazyKey> LazyChildren<K> {
    /// No children, and no service yet.
    pub(crate) const fn new() -> Self {
        Self {
            residents: Vec::new(),
            spare: Vec::new(),
            stale: false,
            wanted: Vec::new(),
            declined_keys: DeclinedKeys::NONE,
            built: 0,
            unbuilt: Vec::new(),
            held: Vec::new(),
            pinned: Vec::new(),
            pinned_keys: Vec::new(),
            old: Vec::new(),
            keys: Vec::new(),
            new_scratch: Vec::new(),
            key_index_scratch: None,
        }
    }

    /// How many children stand.
    pub(crate) const fn len(&self) -> usize {
        self.residents.len()
    }

    /// The children, ascending by key.
    pub(crate) fn iter(&self) -> impl Iterator<Item = ElementId> + '_ {
        self.residents.iter().map(|resident| resident.child)
    }

    /// The key of the resident `child`.
    pub(crate) fn key_of(&self, child: ElementId) -> Option<K> {
        self.residents
            .iter()
            .find(|resident| resident.child == child)
            .map(|resident| resident.key)
    }

    /// Drops the entry of `child` without touching the tree.
    pub(crate) fn forget(&mut self, child: ElementId) {
        if let Some(at) = self.residents.iter().position(|held| held.child == child) {
            self.residents.remove(at);
        }
    }

    /// Records `child` at the vacant `key`. The tree edit is the caller's.
    pub(crate) fn seat(&mut self, key: K, child: ElementId) {
        match self.residents.binary_search_by_key(&key, |held| held.key) {
            Ok(at) => {
                debug_assert!(
                    false,
                    "BUG: a key is vacant before a child takes it: {key:?}"
                );
                self.residents[at].child = child;
            }
            Err(at) => self.residents.insert(at, Resident { key, child }),
        }
    }

    /// Drops every entry without touching the tree: the children retire with their host.
    pub(crate) fn clear(&mut self) {
        self.residents.clear();
        self.old.clear();
    }

    /// The delegate changed: the next service updates the residents from it.
    pub(crate) const fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// Begins a service, and lends the buffer the demand's keys go to.
    pub(crate) fn begin(&mut self) -> &mut Vec<K> {
        self.wanted.clear();
        self.declined_keys.clear();
        self.built = 0;
        self.unbuilt.clear();
        &mut self.wanted
    }

    /// One service, after [`begin`](Self::begin): reconciles when the delegate changed, evicts
    /// what `region` does not hold, builds the wanted keys and derives the pinned ones. Says
    /// whether a child was built, evicted, moved or left to rebuild.
    ///
    /// The reconcile runs before the eviction: a keyed child whose old key is outside the region
    /// and whose item moved into it is found first, and the eviction then judges it by its new
    /// key.
    ///
    /// On an unwind the map holds every child that stands, and [`outcome`](Self::outcome)
    /// answers for the keys.
    pub(crate) fn serve(
        &mut self,
        pass: ServicePass,
        region: K::Region,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) -> bool {
        let mut worked = false;
        // A layout runs before the delegate changes and the service after it when a layout builder
        // rebuilds the host between them, so the keys may lie past the end of the source.
        self.wanted.retain(|&key| (source.holds)(key));
        self.resolve_held(scope);
        let mut judged = true;
        let reconciles = self.stale;
        if reconciles {
            let owner = &mut *scope.owner;
            owner.global_key_reservations.note_items_refresh(scope.host);
            worked |= self.reconcile(region, source, scope);
            self.stale = false;
            // An update may have taken a hold or released one.
            self.resolve_held(scope);
            // The region may be of a layout older than the data, whose kept key is another item's
            // now. The next one judges what this one would evict.
            judged = !region.follows_a_child();
        }
        if judged {
            worked |= self.evict(region, scope);
        } else {
            worked |= self.has_leaving(region);
        }
        let built = self.build_wanted(region, source, scope);
        worked |= built;
        if pass == ServicePass::Build
            && !reconciles
            && !built
            && self.old.iter().any(|old| old.moved)
        {
            self.old.clear();
            worked |= self.evict(region, scope);
        }
        self.collect_pinned(region, scope);
        worked
    }

    /// What a service, one that unwound included, has to tell the render object. It calls no
    /// builder.
    pub(crate) fn outcome(&mut self) -> ServiceOutcome<'_, K> {
        self.declined_keys.sort();
        self.collect_unbuilt();
        ServiceOutcome {
            declined: &self.declined_keys.keys,
            pinned: &self.pinned_keys,
            unbuilt: &mut self.unbuilt,
        }
    }

    /// Resolves the children the keep-alive leases hold now. Asked of the table at each service
    /// and not remembered, so a holder grafted from one host to another holds the child it lives
    /// in now.
    fn resolve_held(&mut self, scope: &ServiceScope<'_, '_>) {
        let holds = &scope.owner.keep_alive;
        holds.held_children(scope.tree, &mut self.held);
    }

    /// Whether an eviction by `region` would take a resident.
    fn has_leaving(&self, region: K::Region) -> bool {
        self.residents.iter().any(|resident| {
            !region.contains(resident.key) && self.held.binary_search(&resident.child).is_err()
        })
    }

    /// Evicts every resident but those `region` holds, those a lease holds and those that moved. Says
    /// whether it evicted one or left one that moved for a later region.
    fn evict(&mut self, region: K::Region, scope: &mut ServiceScope<'_, '_>) -> bool {
        let held = &self.held;
        let has_moved = |child| self.old.iter().any(|old| old.moved && old.child == child);
        let mut sweep = Sweep::over(&mut self.residents);
        let mut worked = false;
        while let Some((_, resident)) = sweep.next() {
            if region.contains(resident.key) || held.binary_search(&resident.child).is_ok() {
                sweep.keep(resident);
            } else if has_moved(resident.child) {
                sweep.keep(resident);
                worked = true;
            } else {
                evict_child(resident, scope);
                worked = true;
            }
        }
        drop(sweep);
        // What a page holds is the application's to bound, and a leaked hold shows up as nothing
        // but a list that stops giving memory back: this is the one place that sees both halves.
        let holders = scope.owner.keep_alive.holder_count();
        if holders > 0 {
            tracing::trace!(
                ?region,
                resident = self.residents.len(),
                holders,
                held = self.held.len(),
                "a lazy host evicted with keep-alive holds"
            );
        }
        worked
    }

    /// Builds the wanted keys that are absent, at most [`MAX_BUILT_PER_SERVICE`] with those the
    /// reconcile mounted, and says whether it built one. When the service took more keys than it
    /// may build, those the viewport shows come first.
    fn build_wanted(
        &mut self,
        region: K::Region,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) -> bool {
        if self.wanted.len() > MAX_BUILT_PER_SERVICE - self.built {
            let shown = self.build_wanted_where(&|key| region.shows(key), source, scope);
            let rest = self.build_wanted_where(&|key| !region.shows(key), source, scope);
            shown || rest
        } else {
            self.build_wanted_where(&|_| true, source, scope)
        }
    }

    /// One merge into the residents of the wanted keys `admits` lets through, ascending.
    fn build_wanted_where(
        &mut self,
        admits: &dyn Fn(K) -> bool,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) -> bool {
        if self.wanted.is_empty() {
            return false;
        }
        let mut merge = Merge::of(&mut self.residents, &mut self.spare);
        let mut mounted = false;
        for &key in self.wanted.iter().filter(|&&key| admits(key)) {
            if self.built == MAX_BUILT_PER_SERVICE || self.declined_keys.ends_before(key) {
                break;
            }
            if merge.resident_at(key).is_some() {
                continue;
            }
            let Some(view) = build_item_or_report(key, source, scope) else {
                self.declined_keys.note(key, source.ends_at_decline);
                continue;
            };
            let child = mount_lazy_child(key, (source.slot_of)(key), &view, scope);
            merge.seat(key, child);
            self.built += 1;
            mounted = true;
        }
        mounted
    }

    /// Adds to the keys the reconcile left at the cap every wanted key that has neither a child
    /// nor a `None` of the builder.
    fn collect_unbuilt(&mut self) {
        let mut residents = self
            .residents
            .iter()
            .map(|resident| resident.key)
            .peekable();
        for &key in &self.wanted {
            while residents.next_if(|&held| held < key).is_some() {}
            if residents.peek() != Some(&key) && !self.declined_keys.covers(key) {
                self.unbuilt.push(key);
            }
        }
        self.unbuilt.sort_short();
        self.unbuilt.dedup();
    }

    /// Resolves the pins, and keeps the keys of the residents they hold outside `region`. One
    /// inside it is laid out by the region's own walk.
    fn collect_pinned(&mut self, region: K::Region, scope: &ServiceScope<'_, '_>) {
        let holds = &scope.owner.keep_alive;
        holds.pinned_children(scope.tree, &mut self.pinned);
        self.pinned_keys.clear();
        if self.pinned.is_empty() {
            return;
        }
        let pinned = &self.pinned;
        self.pinned_keys.extend(
            self.residents
                .iter()
                .filter(|resident| {
                    !region.contains(resident.key) && pinned.binary_search(&resident.child).is_ok()
                })
                .map(|resident| resident.key),
        );
    }

    /// Brings the residents to what the changed delegate says of them, and says whether a child
    /// was evicted, moved, replaced, mounted or left to rebuild.
    ///
    /// 1. **Build.** The view at the key of every resident that stays, and at the key `find_key`
    ///    answers for each keyed one: that is how a keyed child whose item moved *out of the
    ///    residents' run* is still found. A builder or a lookup that panics yields an error view,
    ///    or no answer, for its key alone.
    /// 2. **Match.** A view with a key claims the first unclaimed resident with an equal key,
    ///    wherever that one sits, so a keyed child that moves among the residents needs no
    ///    callback at all; a keyless view claims the keyless resident at its own key.
    /// 3. **Apply.** The unclaimed residents leave, the claimed ones all take their keys, and
    ///    then the views update and mount, ascending. Every resident is matched before an entry
    ///    is written, so a shift or a swap overwrites none.
    ///
    /// A key inside the source for which the builder answers `None` is declined, and its resident
    /// leaves. A held child outside the region is updated as one inside it is: it persists, so it
    /// shows its current data, and the update is what may release its hold (ADR-0056). A view
    /// built for a key outside the region that claims no resident is dropped.
    fn reconcile(
        &mut self,
        region: K::Region,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) -> bool {
        self.snapshot_residents(region, scope.tree);
        self.collect_reconciled_keys(source, scope);
        let mut new = self.build_reconciled(source, scope);
        self.match_residents(&mut new, scope.tree);
        // A survivor may take the key of a resident the eviction was to drop, which then leaves
        // here.
        for child in new.iter().filter(|child| child.resident.is_some()) {
            if let Ok(at) = self.old.binary_search_by_key(&child.key, |old| old.key) {
                self.old[at].carried_over = false;
            }
        }
        // The semantic mapping is the application's, so it is asked before a child changes.
        for child in &mut new {
            if child.resident.is_some() || region.contains(child.key) {
                child.slot = Some((source.slot_of)(child.key));
            }
        }

        let mut worked = false;
        let mut caught = FirstPanic::new();
        caught.contain(|| {
            worked |= self.evict_unclaimed(scope);
            worked |= self.place_survivors(&new, scope.tree);
            worked |= self.update_and_mount(&new, scope);
        });
        if caught.is_held() {
            // A failed update may have taken its child out of the tree.
            let tree = &*scope.tree;
            self.residents
                .retain(|resident| tree.get(resident.child).is_some());
            caught.resume();
        }
        new.clear();
        if new.capacity() > 512 {
            new.shrink_to(512);
        }
        self.new_scratch = new;
        worked
    }

    /// Records the residents as they stand, before anything moves one.
    fn snapshot_residents(&mut self, region: K::Region, tree: &ElementTree) {
        let held = &self.held;
        let snapshot = |resident: &Resident<K>, moved| {
            let key_hash = tree.get(resident.child).and_then(ElementNode::key_hash);
            OldResident {
                key: resident.key,
                child: resident.child,
                key_hash,
                claimed: false,
                carried_over: key_hash.is_none()
                    && !region.contains(resident.key)
                    && held.binary_search(&resident.child).is_err(),
                moved,
            }
        };
        // Of the last snapshot, only what moved is still asked for.
        self.old.retain(|old| old.moved);
        let before = self.old.len();
        self.old.reserve(self.residents.len());
        for resident in &self.residents {
            let moved = self.old[..before]
                .iter()
                .any(|old| old.child == resident.child);
            self.old.push(snapshot(resident, moved));
        }
        self.old.drain(..before);
    }

    /// Collects the keys to build, ascending: the residents' own, and where the lookup says the
    /// keyed ones went.
    fn collect_reconciled_keys(
        &mut self,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) {
        self.keys.clear();
        self.keys.reserve(self.old.len());
        self.keys.extend(
            self.old
                .iter()
                .filter(|old| !old.carried_over)
                .map(|old| old.key),
        );
        let Some(find_key) = source.find_key else {
            return;
        };
        let resident_keys = self.keys.len();
        for old in &self.old {
            // A per-item wrapper carries the item's key salted, and the callback knows the item's
            // own.
            if let Some(key) = resident_key(scope.tree, old.child)
                && let Some(found) = find_key_or_none(
                    find_key,
                    SaltedKey::unsalt(key),
                    scope.host,
                    scope.host_view_type,
                    scope.owner,
                )
                && (source.holds)(found)
            {
                self.keys.push(found);
            }
        }
        if self.keys.len() > resident_keys {
            self.keys.sort_short();
            self.keys.dedup();
        }
    }

    /// Builds the collected keys, ascending. A key past the end of the source is not asked for.
    fn build_reconciled(
        &mut self,
        source: &ChildSource<'_, K>,
        scope: &mut ServiceScope<'_, '_>,
    ) -> Vec<NewChild<K>> {
        let mut new = std::mem::take(&mut self.new_scratch);
        new.clear();
        new.reserve(self.keys.len());
        for &key in &self.keys {
            if !(source.holds)(key) || self.declined_keys.ends_before(key) {
                continue;
            }
            match build_item_or_report(key, source, scope) {
                Some(view) => new.push(NewChild {
                    key,
                    view,
                    resident: None,
                    slot: None,
                }),
                None => self.declined_keys.note(key, source.ends_at_decline),
            }
        }
        // The keys are ascending, and so is what was declined among them. A wanted key among
        // those was asked for in this service already.
        let declined_keys = &self.declined_keys;
        self.wanted.retain(|&key| !declined_keys.covers(key));
        new
    }

    /// Has each new view claim the resident it updates.
    fn match_residents(&mut self, new: &mut [NewChild<K>], tree: &ElementTree) {
        let old = &mut self.old;
        let mut by_hash = self.key_index_scratch.take().unwrap_or_default();
        by_hash.reset_for(old.len());
        for (at, resident) in old.iter().enumerate() {
            if let Some(key_hash) = resident.key_hash {
                by_hash.insert(key_hash, at);
            }
        }
        for child in new {
            let view: &dyn View = &child.view;
            let candidate = if let Some(key) = view.key() {
                by_hash.claim(key.key_hash(), |at| {
                    !old[at].claimed
                        && resident_key(tree, old[at].child).is_some_and(|held| held.key_eq(key))
                })
            } else {
                old.binary_search_by_key(&child.key, |old| old.key)
                    .ok()
                    .filter(|&at| old[at].key_hash.is_none() && !old[at].claimed)
            };
            if let Some(at) = candidate
                && can_update_by_id(tree, old[at].child, view)
            {
                old[at].claimed = true;
                child.resident = Some(at);
            }
        }
        by_hash.recycle();
        self.key_index_scratch = Some(by_hash);
    }

    /// Evicts the residents no view claimed, but for those the eviction judges.
    fn evict_unclaimed(&mut self, scope: &mut ServiceScope<'_, '_>) -> bool {
        let mut sweep = Sweep::over(&mut self.residents);
        let mut evicted = false;
        while let Some((at, resident)) = sweep.next() {
            let old = &self.old[at];
            if old.claimed || old.carried_over {
                sweep.keep(resident);
            } else {
                evict_child(resident, scope);
                evicted = true;
            }
        }
        evicted
    }

    /// Writes every claimed resident at its new key, and its position with it. A layout may run
    /// before a failed pass is repeated, and finds no two children under one key.
    ///
    /// The positions are written on every reconcile and not only on a move: the host mints them
    /// from its semantic mapping, which changes without a child changing its key.
    fn place_survivors(&mut self, new: &[NewChild<K>], tree: &mut ElementTree) -> bool {
        for child in new {
            if let Some(at) = child.resident
                && self.old[at].key != child.key
            {
                self.old[at].moved = true;
            }
        }
        let old = &self.old;
        let survivors = || {
            new.iter().filter_map(|child| {
                let old = &old[child.resident?];
                let slot = child
                    .slot
                    .expect("BUG: a view that claimed a resident has a position");
                Some((child.key, old, slot))
            })
        };
        self.spare.clear();
        self.spare.reserve(old.len());
        self.spare.extend(
            old.iter()
                .filter(|old| old.carried_over)
                .map(|old| Resident {
                    key: old.key,
                    child: old.child,
                }),
        );
        self.spare.extend(survivors().map(|(key, old, _)| Resident {
            key,
            child: old.child,
        }));
        self.spare.sort_short_by_key(|resident| resident.key);
        std::mem::swap(&mut self.residents, &mut self.spare);
        self.spare.clear();
        debug_assert!(
            self.residents.is_sorted_by(|a, b| a.key < b.key),
            "BUG: a reconcile leaves one resident at a key"
        );

        let mut worked = false;
        for (key, old, slot) in survivors() {
            if old.key == key {
                tree.stamp_lazy_child(old.child, slot);
            } else {
                tree.relocate_lazy_child(old.child, slot);
                tracing::trace!(from = ?old.key, to = ?key, child = ?old.child, "moved a lazy child");
                worked = true;
            }
        }
        worked
    }

    /// Updates the residents the views claimed and mounts the other views inside the region, each
    /// into the map as its key is reached. A view past the cap gives its key back.
    fn update_and_mount(&mut self, new: &[NewChild<K>], scope: &mut ServiceScope<'_, '_>) -> bool {
        let mut merge = Merge::of(&mut self.residents, &mut self.spare);
        let mut worked = false;
        for NewChild {
            key,
            view,
            resident,
            slot,
        } in new
        {
            // A view with neither a resident nor a position is outside the region.
            let Some(slot) = *slot else {
                continue;
            };
            if resident.is_some() {
                let resident = merge
                    .resident_at(*key)
                    .expect("BUG: a survivor was written at its key before the updates");
                worked |= update_lazy_child(resident, slot, view, scope);
            } else if self.built == MAX_BUILT_PER_SERVICE {
                self.unbuilt.push(*key);
            } else {
                let child = mount_lazy_child(*key, slot, view, scope);
                merge.seat(*key, child);
                self.built += 1;
                worked = true;
            }
        }
        worked
    }
}

/// The keys a builder has no child for.
#[derive(Debug)]
struct DeclinedKeys<K> {
    /// In the order the builder was asked, until [`LazyChildren::outcome`] sorts them.
    keys: Vec<K>,
    /// The least of them, when the source ends there: no key from it on has a child.
    end: Option<K>,
}

impl<K: LazyKey> DeclinedKeys<K> {
    const NONE: Self = Self {
        keys: Vec::new(),
        end: None,
    };

    fn clear(&mut self) {
        self.keys.clear();
        self.end = None;
    }

    fn note(&mut self, key: K, ends_at_decline: bool) {
        self.keys.push(key);
        if ends_at_decline {
            self.end = Some(self.end.map_or(key, |end| end.min(key)));
        }
    }

    /// Whether the source ended at `key` or before it.
    fn ends_before(&self, key: K) -> bool {
        self.end.is_some_and(|end| end <= key)
    }

    fn sort(&mut self) {
        self.keys.sort_short();
        self.keys.dedup();
    }

    /// Whether `key` has no child, while the keys are ascending.
    fn covers(&self, key: K) -> bool {
        self.ends_before(key) || self.keys.binary_search(&key).is_ok()
    }
}

/// Goes through the residents once and closes the gaps the dropped ones leave. A resident not
/// kept is out of the buffer before the code that removes it runs, so a panic there leaves no id
/// of a removed element behind and loses no other.
struct Sweep<'a, K> {
    residents: &'a mut Vec<Resident<K>>,
    kept: usize,
    next: usize,
}

impl<'a, K: LazyKey> Sweep<'a, K> {
    const fn over(residents: &'a mut Vec<Resident<K>>) -> Self {
        Self {
            residents,
            kept: 0,
            next: 0,
        }
    }

    /// The next resident and its place before the sweep.
    fn next(&mut self) -> Option<(usize, Resident<K>)> {
        let at = self.next;
        let resident = *self.residents.get(at)?;
        self.next += 1;
        Some((at, resident))
    }

    /// Keeps the resident [`next`](Self::next) answered last.
    fn keep(&mut self, resident: Resident<K>) {
        self.residents[self.kept] = resident;
        self.kept += 1;
    }
}

impl<K> Drop for Sweep<'_, K> {
    fn drop(&mut self) {
        self.residents.drain(self.kept..self.next);
    }
}

/// Writes the residents into the spare buffer in key order, with new children seated between
/// them, and swaps the two. Dropped at any point, an unwind included, it leaves every resident
/// and every child seated so far in the map.
struct Merge<'a, K: LazyKey> {
    residents: &'a mut Vec<Resident<K>>,
    merged: &'a mut Vec<Resident<K>>,
    /// The first resident not in `merged`.
    next: usize,
}

impl<'a, K: LazyKey> Merge<'a, K> {
    fn of(residents: &'a mut Vec<Resident<K>>, spare: &'a mut Vec<Resident<K>>) -> Self {
        spare.clear();
        spare.reserve(residents.len());
        Self {
            residents,
            merged: spare,
            next: 0,
        }
    }

    /// Moves on to `key`, which no earlier call was past, and answers the resident there.
    fn resident_at(&mut self, key: K) -> Option<&mut Resident<K>> {
        let ahead = &self.residents[self.next..];
        let before = ahead.iter().take_while(|held| held.key < key).count();
        self.merged.extend_from_slice(&ahead[..before]);
        self.next += before;
        self.residents
            .get_mut(self.next)
            .filter(|held| held.key == key)
    }

    /// Records `child` at `key`, where [`resident_at`](Self::resident_at) finds none.
    fn seat(&mut self, key: K, child: ElementId) {
        let vacant = self.resident_at(key).is_none();
        debug_assert!(
            vacant,
            "BUG: a key is vacant before a child takes it: {key:?}"
        );
        self.merged.push(Resident { key, child });
    }
}

impl<K: LazyKey> Drop for Merge<'_, K> {
    fn drop(&mut self) {
        self.merged.extend_from_slice(&self.residents[self.next..]);
        std::mem::swap(self.residents, self.merged);
        self.merged.clear();
    }
}

/// What a lazy child is mounted or updated for, written out only when its hook panics.
struct ChildContext<K> {
    doing: &'static str,
    key: K,
}

impl<K: fmt::Debug> From<ChildContext<K>> for String {
    fn from(context: ChildContext<K>) -> Self {
        format!("{} {:?}", context.doing, context.key)
    }
}

/// Removes a child the map no longer names, with everything under it. A keyed descendant waits in
/// the inactive queue for a retake in the same frame.
fn evict_child<K: LazyKey>(resident: Resident<K>, scope: &mut ServiceScope<'_, '_>) {
    // The host gives the child up: a claim it made on the child's key earlier in the frame goes,
    // so another parent may take the child from the inactive queue.
    scope
        .owner
        .global_key_reservations
        .note_band_release(scope.host, resident.child);
    scope
        .tree
        .remove_subtree(resident.child, scope.owner, SubtreeRemoval::DeactivateKeyed);
    tracing::trace!(key = ?resident.key, child = ?resident.child, "evicted a lazy child");
}

/// Mounts `view` at `key`, or the error view that stands in for it when its mount panics
/// ([`ElementTree::mount_or_substitute`]), and queues its first build.
fn mount_lazy_child<K: LazyKey>(
    key: K,
    slot: LazySlot,
    view: &BoxedView,
    scope: &mut ServiceScope<'_, '_>,
) -> ElementId {
    // A keyed item that scrolls from one lazy list into another is an active element under
    // another parent: the retake moves it only to a parent that is reconciling. A service runs
    // outside every other reconcile, so this one nests in none.
    let _reconciling = scope.tree.begin_reconcile(scope.host);
    let child = scope
        .tree
        .mount_or_substitute(
            view,
            scope.host,
            ChildPlace::Lazy(slot),
            scope.owner,
            ProvisionalOrder::NONE,
            ChildContext {
                doing: "mounting lazy child",
                key,
            },
        )
        .id();
    queue_build(child, RebuildReason::ChildListChange, scope);
    child
}

/// Applies `view` to `resident`, which stands at `slot` already, or puts the error view in its
/// place when an update hook panics ([`ElementTree::update_or_substitute`]). Says whether the
/// child is another one or has to rebuild.
///
/// The resident goes when its update fails: a hook half applied leaves a stale subtree that
/// nothing marked dirty, and a visible error is the better of the two.
fn update_lazy_child<K: LazyKey>(
    resident: &mut Resident<K>,
    slot: LazySlot,
    view: &BoxedView,
    scope: &mut ServiceScope<'_, '_>,
) -> bool {
    let now = scope.tree.update_or_substitute(
        resident.child,
        view,
        ChildPlace::Lazy(slot),
        scope.owner,
        ChildContext {
            doing: "updating lazy child",
            key: resident.key,
        },
    );
    let replaced = now != resident.child;
    if replaced {
        resident.child = now;
        queue_build(now, RebuildReason::ChildListChange, scope);
    } else if let Some(key) = view.key()
        && key.is_global_key()
    {
        // Keeping a keyed item in place declares its key in this frame, as a dense parent's
        // keeping does (ADR-0050 §2): another parent that mounts an element under the key in the
        // same frame is then a duplicate. The error view that replaces a failed update has no key.
        scope.owner.reserve_global_key(scope.host, now, key);
    }
    // An update that skipped its rebuild left the child clean, and a clean child is not queued.
    let dirty = scope
        .tree
        .get(now)
        .is_some_and(|node| node.element().is_dirty());
    if dirty {
        queue_build(now, RebuildReason::ParentUpdate, scope);
    }
    replaced || dirty
}

/// Queues `child` for the build that follows the services of the pass: a mount marks an element
/// dirty and leaves the queue to its caller.
fn queue_build(child: ElementId, reason: RebuildReason, scope: &mut ServiceScope<'_, '_>) {
    let depth = scope.tree.get(child).map_or(0, ElementNode::depth);
    scope.owner.schedule_build_for(child, depth, reason);
}

/// The view at `key`, or the registered error view when the builder panics, which is recorded
/// once, at [`LifecycleHook::Build`].
///
/// Recovery is per item: the error child takes exactly the panicking key, carries no view key
/// (so it is never taken for a keyed item), and updates in place while the panic persists. What
/// the service did for other keys stands.
///
/// A list inside an error view gets no error view for its item: the builder's panic goes on, and
/// the drain that serves the list takes the whole error view out
/// (`BuildOwner::withdraw_error_view`).
fn build_item_or_report<K: LazyKey>(
    key: K,
    source: &ChildSource<'_, K>,
    scope: &mut ServiceScope<'_, '_>,
) -> Option<BoxedView> {
    let caught = match catch(|| (source.builder)(key)) {
        Ok(built) => return built,
        Err(caught) => caught,
    };
    let Some(place) = NoErrorViewAbove::over(scope.tree, scope.host) else {
        caught.raise()
    };
    let panic = RecoveredPanic::from_payload(
        RecoveredAt::LazyDelegate {
            host: scope.host,
            slot: Some((source.slot_of)(key)),
        },
        scope.host_view_type,
        LifecycleHook::Build,
        caught.payload(),
        caught.location(),
        format!("building lazy child {key:?}"),
    );
    // Classified, the payload is destroyed under containment before the error-view factory,
    // which is user code, runs.
    drop(caught);
    let error_view = scope.owner.capabilities.error_view_builder;
    let substitute = recovery_view_for(&panic.error, error_view, place);
    scope.owner.push_recovered_panic(panic);
    Some(substitute)
}

/// Asks the key lookup where `key` went. One that panics declines the move, as a key that is not
/// found does, and is recorded once, at [`LifecycleHook::LazyKeyLookup`].
fn find_key_or_none<K>(
    find_key: &dyn Fn(&dyn ViewKey) -> Option<K>,
    key: &dyn ViewKey,
    host: ElementId,
    host_view_type: TypeId,
    owner: &mut ElementOwner<'_>,
) -> Option<K> {
    let mut caught = FirstPanic::new();
    let found = caught.contain(|| find_key(key));
    if let Some(payload) = caught.held() {
        owner.push_recovered_panic(RecoveredPanic::from_payload(
            RecoveredAt::LazyDelegate { host, slot: None },
            host_view_type,
            LifecycleHook::LazyKeyLookup,
            payload,
            caught.held_location(),
            "finding a lazy child by its key",
        ));
    }
    found.flatten()
}

/// The view key a resident's node carries.
fn resident_key(tree: &ElementTree, resident: ElementId) -> Option<&dyn ViewKey> {
    tree.get(resident).and_then(ElementNode::key)
}

#[cfg(test)]
#[path = "lazy_children/tests.rs"]
mod tests;

#[cfg(test)]
#[path = "lazy_children/reconcile_tests.rs"]
mod reconcile_tests;
