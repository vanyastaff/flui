//! Per-frame `GlobalKey` reservations, and the end-of-frame verification
//! that turns a silent last-writer graft into a reported duplicate.
//!
//! # The problem this closes
//!
//! Resolving a `GlobalKey` is *optimistic*: when a parent declares a child
//! carrying a key that some other parent currently holds, the framework
//! grafts the existing element across rather than mounting a second one.
//! The graft assumes the holder is about to be deactivated, and the only way
//! that assumption could be false is if the global key is being duplicated.
//!
//! The graft alone therefore cannot tell a legal reparent from an illegal
//! duplicate: both look identical at the moment they happen. What separates
//! them is what the *frame* looks like once every parent has built. If only
//! one parent ends up declaring the key, the graft was a reparent. If two
//! do, the element ping-pongs and the tree is illegal — and before this
//! module existed FLUI never noticed, leaving whichever parent asked last
//! holding the child and the other silently empty.
//!
//! # The mechanism
//!
//! Two ledgers, both per-frame, both read by [`verify`] and then cleared.
//!
//! **Reservations.** Every time a parent declares a child carrying a
//! `GlobalKey` — a fresh mount, a graft, or an in-place update of a child it
//! already had — that declaration is recorded: `parent -> (child -> key)`.
//! A key reserved by two parents, or by one for two children, is a duplicate.
//!
//! **Displacements.** A graft can also take a keyed child out of a parent
//! that never runs at all this frame, and a parent that never runs never
//! reserves — so the reservation ledger alone is blind to the most ordinary
//! cross-parent duplicate there is. Each such robbery is recorded against
//! the parent that lost the child, and dropped again the moment that parent
//! rebuilds (which is how it consents to the loss), or, if it is a lazy host,
//! the moment it goes through its items. Whatever is left at the frame boundary
//! is a parent still describing a child it no longer has.
//!
//! A parent rebuilding clears **both** of its ledgers before the rebuild
//! re-states them, so a parent's newest build is the whole truth about what
//! it declares.
//!
//! Reservations and displacements are per-frame, so a key legally moving
//! from parent A in one frame to parent B in the next is never reported.
//!
//! Both ledgers are verified in `finalize_tree`.
//!
//! # Four deliberate properties
//!
//! 1. **It is not debug-only.** FLUI records and verifies in every profile:
//!    the cost is two small maps per frame, and a duplicate `GlobalKey`
//!    corrupts a release tree exactly as badly as a debug one.
//! 2. **It reports, it does not throw.** A duplicate key is caller-controlled
//!    input, so FLUI surfaces a typed [`DuplicateGlobalKey`] through the
//!    owner's diagnostic drain (`BuildOwner::take_global_key_diagnostics`)
//!    and a `tracing::error!`, and the frame completes — the same split the
//!    eager same-parent check already has.
//! 3. **Verification order is deterministic.** Both ledgers are held in
//!    declaration order rather than hash order, so the report is
//!    reproducible. The order is of parents, by when each began to declare; a
//!    parent that rebuilds begins again. A parent robbed of a child it did not
//!    declare stands before the one that took it.
//! 4. **One parent declaring a key for two children is reported here.** There
//!    is no separate mechanism to leave it to: the eager check in
//!    `element_tree::retake_active_global_key` catches the shape in debug
//!    and is compiled out in release, where the second attachment therefore
//!    mounts a genuine second element under one key. Folding it in here is
//!    what keeps property 1 true.
//!
//! # Repair before reporting
//!
//! A duplicate leaves at most one parent actually holding the child; any
//! other parent still listing it has a dangling child edge that would make
//! teardown cascade secondary failures. [`verify`] therefore repairs first
//! — dropping the child from every parent that is not its real parent —
//! and only then records the report.
//!
//! # Keys that panic
//!
//! The keys are the application's, and so is the subscriber told of a
//! duplicate. A panic of either is held until the frame's ledger is verified
//! and cleared, and costs what it interrupted at most: a key that cannot be
//! hashed or compared makes no claim.

use super::global_key_registry::OwnedGlobalKey;
use rustc_hash::FxHashMap;

use flui_foundation::panic::FirstPanic;
use flui_foundation::{ElementId, ViewKey};

use crate::tree::{ElementNode, ElementTree};

/// One reported duplicate: a single `GlobalKey` declared by two different
/// parents within one frame.
///
/// Caller-controlled input, so this is a typed diagnostic rather than a
/// panic. Drain it with
/// [`BuildOwner::take_global_key_diagnostics`](super::BuildOwner::take_global_key_diagnostics).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "multiple views used the same GlobalKey: {key} was declared twice in one frame — by \
     {first_parent:?} for {first_child:?}, and by {second_parent:?} for {second_child:?}. A \
     GlobalKey can only be specified on one view at a time in the view tree"
)]
pub struct DuplicateGlobalKey {
    /// `Debug` rendering of the offending key, captured at report time —
    /// the key itself is not carried because the diagnostic outlives the
    /// element that declared it. `<a key that panicked>` for a key whose
    /// `Debug` or hash did.
    pub key: String,
    /// The key's hash, for correlating with tracing output; zero for a key
    /// that panicked.
    pub key_hash: u64,
    /// The parent whose claim on the key comes **first**: of two that declared
    /// it, the one that began to declare earlier in the frame, where a rebuild
    /// begins again; or the parent that held the child from an earlier frame and
    /// lost it to [`Self::second_parent`].
    pub first_parent: ElementId,
    /// The element the first declaration named.
    pub first_child: ElementId,
    /// The parent that declared the key again.
    ///
    /// Equal to [`Self::first_parent`] when one parent declared the same key
    /// for two different children — the shape that reaches a release build
    /// after the eager same-parent check has been compiled out.
    pub second_parent: ElementId,
    /// The element the second declaration named.
    ///
    /// Equal to [`Self::first_child`] when both parents fought over one
    /// element (the graft case); different when a second element was
    /// actually mounted under the same key.
    pub second_child: ElementId,
}

/// One parent's declaration of one keyed child.
struct Reservation {
    child: ElementId,
    key: OwnedGlobalKey,
}

/// A keyed child taken out of a live parent by another parent's graft.
///
/// A graft is only legitimate if the parent losing the child agrees — which
/// it expresses by rebuilding without that child. A parent that never
/// rebuilds has not agreed to anything: its own configuration still
/// describes the child that was just removed from underneath it, so it ends
/// the frame inconsistent with its own build output. That is the one
/// cross-parent duplicate the reservation ledger alone cannot see, because
/// the losing parent never ran and therefore never reserved.
struct Displacement {
    child: ElementId,
    key: OwnedGlobalKey,
    taken_by: ElementId,
}

/// What a frame recorded against each parent, the parents in the order they came in.
///
/// The order is load-bearing: it makes the duplicate report the same on every run (this module's
/// property 3).
struct Ledger<T> {
    /// A parent that was withdrawn leaves its place empty, and comes in last if it is recorded
    /// again.
    order: Vec<Option<ElementId>>,
    records: FxHashMap<ElementId, Records<T>>,
}

/// What a [`Ledger`] holds against one parent, in the order it was made.
struct Records<T> {
    /// The parent's place in [`Ledger::order`].
    place: usize,
    made: Vec<T>,
}

impl<T> Default for Ledger<T> {
    fn default() -> Self {
        Self {
            order: Vec::new(),
            records: FxHashMap::default(),
        }
    }
}

impl<T> Ledger<T> {
    fn record(&mut self, parent: ElementId, record: T) {
        let records = self.records.entry(parent).or_insert_with(|| {
            self.order.push(Some(parent));
            Records {
                place: self.order.len() - 1,
                made: Vec::new(),
            }
        });
        records.made.push(record);
    }

    fn of(&self, parent: ElementId) -> &[T] {
        self.records
            .get(&parent)
            .map_or(&[], |records| records.made.as_slice())
    }

    /// Takes out what is held against `parent`, for the caller to drop.
    fn withdraw(&mut self, parent: ElementId) -> Option<Records<T>> {
        let withdrawn = self.records.remove(&parent)?;
        self.order[withdrawn.place] = None;
        if self.records.is_empty() {
            // The end of a frame that has nothing recorded clears nothing, the empty places too.
            self.order.clear();
        }
        Some(withdrawn)
    }

    /// Takes out the records held against `parent` that `is_of` picks, for the caller to drop,
    /// and keeps the rest in the order they were made.
    fn withdraw_where(&mut self, parent: ElementId, is_of: impl Fn(&T) -> bool) -> Vec<T> {
        let Some(records) = self.records.get_mut(&parent) else {
            return Vec::new();
        };
        let (taken, kept): (Vec<T>, Vec<T>) =
            records.made.drain(..).partition(|record| is_of(record));
        records.made = kept;
        if records.made.is_empty() {
            drop(self.withdraw(parent));
        }
        taken
    }

    fn parents(&self) -> impl Iterator<Item = ElementId> {
        self.order.iter().flatten().copied()
    }

    fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Empties the ledger, a record at a time in the order they were made: a map cleared whole
    /// leaks what stands behind a destructor that panics.
    fn clear(&mut self, failure: &mut FirstPanic) {
        for parent in self.order.drain(..).flatten() {
            let records = self.records.remove(&parent);
            for record in records.into_iter().flat_map(|records| records.made) {
                failure.retire(record);
            }
        }
    }
}

/// The two ledgers of a frame (this module's "The mechanism").
#[derive(Default)]
pub(crate) struct GlobalKeyReservations {
    declared: Ledger<Reservation>,
    /// Against the parents robbed of a keyed child by someone else's graft. A parent leaves it
    /// the moment it rebuilds: see [`Displacement`].
    displaced: Ledger<Displacement>,
}

impl GlobalKeyReservations {
    /// An empty reservation set.
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Record that `parent` declared `child` carrying `key` in this frame.
    ///
    /// A `(parent, child)` declared twice is one claim, whichever of the claims on the key it is
    /// ([`SeenKeys::claim`]). A child that leaves the tree again in this frame keeps its record,
    /// which [`verify`] passes over: an [`ElementId`] names one element for good.
    pub(crate) fn reserve(&mut self, parent: ElementId, child: ElementId, key: &dyn ViewKey) {
        let key = OwnedGlobalKey::new(key.clone_key());
        self.declared.record(parent, Reservation { child, key });
    }

    /// Record that `taken_by` grafted `child`, which carries `key`, out of `losing_parent`.
    pub(crate) fn displace(
        &mut self,
        losing_parent: ElementId,
        child: ElementId,
        key: &dyn ViewKey,
        taken_by: ElementId,
    ) {
        let key = OwnedGlobalKey::new(key.clone_key());
        let robbery = Displacement {
            child,
            key,
            taken_by,
        };
        self.displaced.record(losing_parent, robbery);
    }

    /// Drop everything this frame recorded *about* `parent`, because
    /// `parent` is about to rebuild and will re-state its declarations from
    /// scratch.
    ///
    /// Both halves matter. Its reservations go because a parent's newest
    /// build is the whole truth about what it declares — an earlier build in
    /// the same frame that named a keyed child it has since dropped must not
    /// linger as a competing claim. Its displacements go because rebuilding
    /// is exactly how a parent consents to having lost a child: the tree it
    /// is about to produce is the one that will be checked.
    ///
    /// The copies of the keys are dropped last, with both ledgers settled: they
    /// are the application's, and a destructor of one may panic.
    pub(crate) fn note_parent_rebuild(&mut self, parent: ElementId) {
        let declared = self.declared.withdraw(parent);
        let displaced = self.displaced.withdraw(parent);
        drop((declared, displaced));
    }

    /// Drop the record of the children taken from `parent`, a lazy host about to
    /// state its items anew.
    ///
    /// Such a host builds first and goes through its items in the frame's layout,
    /// so another parent may take a child in between. The items are what it
    /// consents by, as another parent does by its build: a key it still wants it
    /// declares again. What it declared so far stands: an item it keeps in place
    /// declares its key again for the element it declared it for, which is the
    /// same claim.
    pub(crate) fn note_items_refresh(&mut self, parent: ElementId) {
        drop(self.displaced.withdraw(parent));
    }

    /// Drop what this frame recorded for `child` under `parent`, a lazy host that evicts the
    /// child: its declaration of the child, and the record of the child taken from it.
    ///
    /// A host gives an item up by its eviction as another parent does by its build: an evicted
    /// item is no claim of the host's, though the host declared it earlier in the frame. What it
    /// records for its other children stands.
    pub(crate) fn note_band_release(&mut self, parent: ElementId, child: ElementId) {
        let declared = self
            .declared
            .withdraw_where(parent, |record| record.child == child);
        let displaced = self
            .displaced
            .withdraw_where(parent, |record| record.child == child);
        drop((declared, displaced));
    }

    /// Whether anything was recorded this frame.
    pub(crate) fn is_empty(&self) -> bool {
        self.declared.is_empty() && self.displaced.is_empty()
    }

    /// Forget everything recorded.
    pub(crate) fn clear(&mut self, failure: &mut FirstPanic) {
        self.declared.clear(failure);
        self.displaced.clear(failure);
    }
}

/// A key seen during verification, remembered by identity.
///
/// Same shape as the registry's: hash picks the bucket, [`ViewKey::key_eq`]
/// decides membership, so two colliding-but-distinct keys are never
/// conflated into a false duplicate report.
#[derive(Default)]
#[expect(
    clippy::disallowed_types,
    reason = "indexed by view-key hashes, which an application-defined global key may derive from its own data, so the table keeps SipHash's random seed against chosen collisions"
)]
struct SeenKeys<'a> {
    buckets: std::collections::HashMap<u64, Vec<SeenKey<'a>>>,
}

/// The parent that declared a key, and the child it declared it for.
type Claim = (ElementId, ElementId);

/// One key claimed during this verification pass, and each claim on it once.
struct SeenKey<'a> {
    key: &'a dyn ViewKey,
    first: Claim,
    others: Vec<Claim>,
}

impl<'a> SeenKeys<'a> {
    /// Claims `key` for `child` under `parent`, or answers the claim that came first.
    ///
    /// A claim made twice is no conflict of its own: two lazy lists that hold one key take the
    /// element from each other in every pass of the frame's layout, and declare it each time.
    fn claim(
        &mut self,
        key: &'a dyn ViewKey,
        parent: ElementId,
        child: ElementId,
    ) -> Option<Claim> {
        let claim = (parent, child);
        let bucket = self.buckets.entry(key.key_hash()).or_default();
        let Some(seen) = bucket.iter_mut().find(|seen| seen.key.key_eq(key)) else {
            bucket.push(SeenKey {
                key,
                first: claim,
                others: Vec::new(),
            });
            return None;
        };
        if seen.first == claim || seen.others.contains(&claim) {
            return None;
        }
        seen.others.push(claim);
        Some(seen.first)
    }

    /// Whether `parent` has claimed `key`, for whichever child.
    fn is_claimant(&self, parent: ElementId, key: &dyn ViewKey) -> bool {
        let bucket = self.buckets.get(&key.key_hash()).into_iter().flatten();
        let mut claims = bucket
            .filter(|seen| seen.key.key_eq(key))
            .flat_map(|seen| std::iter::once(&seen.first).chain(&seen.others));
        claims.any(|(claimant, _)| *claimant == parent)
    }
}

/// Verify the frame's reservations, repairing any duplicate and adding its
/// report to `reports`.
///
/// One [`DuplicateGlobalKey`] per conflicting *claim*: a key claimed by three
/// parents yields two reports, each naming the first claimant and the
/// newcomer, so no conflict is collapsed away. A claim made again, in another
/// pass of the frame's layout, is not another conflict.
///
/// The ledger is only read: the caller clears it once every report is made.
/// `failure` holds the first panic of a key or of a subscriber, each of which
/// stops at the declaration it came from.
///
/// Two populations are skipped:
///
/// - a parent that is no longer in the tree — it was unmounted later in the
///   frame, so its declaration cannot conflict with anything live;
/// - a child that is no longer in the tree, or that ends the frame with no
///   parent — it was deactivated and never re-attached, so the reservation
///   describes a claim nobody kept.
///
/// One condition covers the first because of where this runs: `finalize_tree` sweeps the inactive
/// queue immediately before calling it, so a parent that was deactivated
/// this frame and not re-taken is already out of the tree by the time the
/// walk starts, and one that *was* re-taken is active again.
pub(crate) fn verify(
    reservations: &GlobalKeyReservations,
    tree: &mut ElementTree,
    reports: &mut Vec<DuplicateGlobalKey>,
    failure: &mut FirstPanic,
) {
    let mut seen = SeenKeys::default();

    for parent in reservations.declared.parents() {
        if !tree.contains(parent) {
            continue;
        }
        for entry in reservations.declared.of(parent) {
            let Some(child_node) = tree.get(entry.child) else {
                continue;
            };
            if child_node.parent().is_none() {
                continue;
            }
            let claimed = failure.contain(|| seen.claim(entry.key.as_ref(), parent, entry.child));
            let Some(first) = claimed.flatten() else {
                continue;
            };

            // A key claimed twice by ONE parent for two different children
            // is reported here too. There is no
            // second mechanism to leave it to: the eager check in
            // `element_tree::retake_active_global_key` catches it in debug
            // and is compiled out in release, where the second attachment
            // therefore mounts a genuine second element under one key. That
            // release tree must not end the frame with an empty diagnostic
            // drain.
            reports.push(report_duplicate(
                tree,
                entry.key.as_ref(),
                first,
                (parent, entry.child),
                failure,
            ));
        }
    }

    verify_displacements(reservations, &seen, tree, reports, failure);
}

/// Report every parent that was robbed of a keyed child and never rebuilt to
/// consent to it (see [`Displacement`]).
///
/// A parent that declared the key in this frame too, before it lost the child or
/// after, and for that child or another, is a claimant [`verify`] has compared
/// already: reporting it here would report one mistake twice. A key that panics
/// here is reported, since the robbery stands without a comparison.
fn verify_displacements(
    reservations: &GlobalKeyReservations,
    seen: &SeenKeys<'_>,
    tree: &mut ElementTree,
    reports: &mut Vec<DuplicateGlobalKey>,
    failure: &mut FirstPanic,
) {
    for losing_parent in reservations.displaced.parents() {
        if !tree.contains(losing_parent) {
            continue;
        }
        for entry in reservations.displaced.of(losing_parent) {
            // A child that came home is with the parent it was taken from, and
            // one that left the tree is with none.
            let holder = tree.get(entry.child).and_then(ElementNode::parent);
            if holder.is_none_or(|holder| holder == losing_parent) {
                continue;
            }
            let key = entry.key.as_ref();
            if failure.contain(|| seen.is_claimant(losing_parent, key)) == Some(true) {
                continue;
            }
            reports.push(report_duplicate(
                tree,
                key,
                (losing_parent, entry.child),
                (entry.taken_by, entry.child),
                failure,
            ));
        }
    }
}

/// Repair both sides, then build and trace one report.
///
/// Repair comes BEFORE the report: any parent still listing the child that
/// is not its real parent has a dangling edge, and tearing that tree down
/// would cascade secondary failures on top of the real one.
fn report_duplicate(
    tree: &mut ElementTree,
    key: &dyn ViewKey,
    first: Claim,
    second: Claim,
    failure: &mut FirstPanic,
) -> DuplicateGlobalKey {
    let (first_parent, first_child) = first;
    let (second_parent, second_child) = second;
    repair_losing_parent(tree, first_parent, first_child, failure);
    repair_losing_parent(tree, second_parent, second_child, failure);

    let (key, key_hash) = failure
        .contain(|| (format!("{key:?}"), key.key_hash()))
        .unwrap_or_else(|| ("<a key that panicked>".to_owned(), 0));
    let report = DuplicateGlobalKey {
        key,
        key_hash,
        first_parent,
        first_child,
        second_parent,
        second_child,
    };
    failure.contain(|| {
        tracing::error!(
            key = %report.key,
            key_hash,
            ?first_parent,
            ?first_child,
            ?second_parent,
            ?second_child,
            "duplicate GlobalKey: one key was declared twice in one frame"
        );
    });
    report
}

/// Drop `child` from `parent`'s child list when `parent` is not actually
/// the child's parent any more.
///
/// A no-op in the common case — the graft already unlinked the child when
/// it moved it — but the check costs one lookup and closes the window in
/// which a reservation outlives an edge the graft did not clean up.
fn repair_losing_parent(
    tree: &mut ElementTree,
    parent: ElementId,
    child: ElementId,
    failure: &mut FirstPanic,
) {
    if tree
        .get(child)
        .and_then(super::super::tree::ElementNode::parent)
        == Some(parent)
    {
        return;
    }
    let Some(parent_node) = tree.get_mut(parent) else {
        return;
    };
    if !parent_node.release_child(child) {
        return;
    }
    failure.contain(|| {
        tracing::warn!(
            ?parent,
            ?child,
            "duplicate GlobalKey repair: dropped a child edge from a parent that no longer holds it"
        );
    });
}

#[cfg(test)]
mod tests {
    use flui_foundation::{ElementId, ValueKey};

    use super::GlobalKeyReservations;

    /// The children a ledger records against `parent`, in the order they were made.
    fn children<T>(
        ledger: &super::Ledger<T>,
        parent: ElementId,
        child: impl Fn(&T) -> ElementId,
    ) -> Vec<ElementId> {
        ledger.of(parent).iter().map(child).collect()
    }

    /// A host that lets one child go keeps what it recorded for its others, on both ledgers, and
    /// leaves another parent's records alone; one that lets its last child go leaves the ledger.
    #[test]
    fn a_band_release_drops_that_childs_records_and_no_others() {
        let (host, other) = (ElementId::new(1), ElementId::new(2));
        let (gone, stays) = (ElementId::new(10), ElementId::new(11));
        let mut ledgers = GlobalKeyReservations::new();
        ledgers.reserve(host, gone, &ValueKey::new(1_u32));
        ledgers.reserve(host, stays, &ValueKey::new(2_u32));
        ledgers.reserve(other, gone, &ValueKey::new(1_u32));
        ledgers.displace(host, gone, &ValueKey::new(1_u32), other);
        ledgers.displace(host, stays, &ValueKey::new(2_u32), other);

        ledgers.note_band_release(host, gone);
        let declared = |ledgers: &GlobalKeyReservations, parent| {
            children(&ledgers.declared, parent, |record| record.child)
        };
        assert_eq!(declared(&ledgers, host), [stays]);
        assert_eq!(
            declared(&ledgers, other),
            [gone],
            "another parent's claim stands"
        );
        assert_eq!(
            children(&ledgers.displaced, host, |record| record.child),
            [stays]
        );

        ledgers.note_band_release(host, stays);
        assert_eq!(declared(&ledgers, host), []);
        assert!(
            !ledgers.declared.parents().any(|parent| parent == host),
            "a host with no record left is no claimant"
        );
        assert!(!ledgers.displaced.parents().any(|parent| parent == host));
    }
}
