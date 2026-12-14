//! Keep-alive holds for lazy sliver children.
//!
//! A lazy sliver evicts every child outside its cache band
//! (`SparseChildren::retain_band`), which costs the child its state: a half-typed field, a playing video, a nested
//! scroll offset. Keep-alive is the opt-out — while anything holds a child, the
//! band eviction skips it.
//!
//! # Why a lease and not a flag
//!
//! The decision is usually a *descendant's*: the text field deep inside a row
//! knows it has unsaved input; the row itself does not. Several descendants may
//! each want a hold independently, so a boolean resolves last-writer-wins and
//! loses one of them.
//!
//! FLUI keeps the decision where the decision is made — the element side, next
//! to the eviction it modifies — and expresses a hold as an RAII lease:
//!
//! - **`Drop` is the release.** A separate `release()` call gets forgotten,
//!   and the subtree would stay kept alive until the list itself is disposed.
//!   A `#[must_use]` guard makes that unrepresentable.
//! - **N holders are a refcount.**
//! - **Nothing is cached but the holder.** A lease records the element that took
//!   it; the child it keeps alive is resolved from the tree when eviction asks.
//!   So a held child whose logical index changes under reconcile keeps its hold,
//!   and so does one whose *host* changes — a `GlobalKey` graft from one list
//!   into another re-targets with no bookkeeping, where a cached target would
//!   pin the row the holder left (forever, since nothing would release it) while
//!   leaving the row it moved to evictable.
//!
//! # Where the parked child goes: nowhere
//!
//! A kept-alive child stays attached to the render child list and is simply
//! not laid out — the band walk only visits `cache_first
//! ..cache_last`. Every phase that could observe it consults the
//! placed-generation stamp, so an unlaid child is skipped by paint, both
//! hit-test walks, and semantics alike. That makes the stamp load-bearing here
//! rather than defence-in-depth, which is recorded in the ADR.
//!
//! # A pinned child is laid out
//!
//! A pin ([`KeepAliveHandle::pin`]) is a hold whose child the sliver also
//! lays out outside the band: measured, placed at its estimated offset, seen
//! by semantics and by focus geometry, and skipped by paint and hit testing
//! explicitly, since a placed child would otherwise be painted. It adds nothing
//! to the sliver's geometry or measured extents. The host's manager resolves
//! the pins to logical indices after each band eviction and hands them to the
//! render object; a pin taken or released marks every watching sliver for
//! layout, so the render object hears of it on the next frame.

use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_foundation::ElementId;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use crate::tree::ElementTree;
use smallvec::SmallVec;

/// Holders of one child. Two inline slots: a row with more than a couple of
/// independently-keeping descendants is rare.
type HolderIds = SmallVec<[ElementId; 2]>;

#[derive(Default)]
struct Inner {
    /// Live holder -> how many leases it currently holds.
    ///
    /// Deliberately **not** `held -> holders`. Caching the target at
    /// acquisition pinned the sparse child the holder happened to live in
    /// then, which a `GlobalKey` graft between two lists makes wrong in both
    /// directions at once: the row the holder left stays pinned forever, and
    /// the row it moved to is evictable despite something asking to keep it.
    /// Resolving the target when eviction asks makes relocation free the same
    /// way keying by element rather than index does.
    holders: FxHashMap<ElementId, usize>,
    /// Live holder -> how many of its leases are pins ([`KeepAliveHandle::pin`]).
    /// Every pin is also counted in `holders`: a pin is a hold that the
    /// sliver additionally lays out.
    pins: FxHashMap<ElementId, usize>,
    /// The lazy slivers that lay out pinned children, by host element: each
    /// is asked to lay out again when a pin is taken or released, so a
    /// released row leaves the semantics tree without waiting for a scroll.
    /// An entry whose render node has detached is dropped the first time it
    /// refuses the mark.
    pin_watchers: FxHashMap<ElementId, LocalRenderInvalidationHandle>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("holders", &self.holders)
            .field("pins", &self.pins)
            .finish_non_exhaustive()
    }
}

/// The sparse children `holders` sit under, each once.
fn resolve_children<'a>(
    tree: &ElementTree,
    holders: impl Iterator<Item = &'a ElementId>,
) -> HolderIds {
    let mut children = HolderIds::new();
    for holder in holders {
        if let Some(child) = crate::tree::enclosing_sparse_child(tree, *holder)
            && !children.contains(&child)
        {
            children.push(child);
        }
    }
    children
}

/// Ask every watching sliver to lay out again: a pin was taken or released.
///
/// The handles are copied out before any is marked, so no borrow of the table
/// is held while the render side records the mark and asks for a frame. A
/// handle whose node has detached refuses, and its entry is dropped.
#[expect(
    clippy::needless_collect,
    reason = "the collect ends the table borrow before any handle runs"
)]
fn notify_pin_watchers(inner: &RefCell<Inner>) {
    let watchers: Vec<(ElementId, LocalRenderInvalidationHandle)> = inner
        .borrow()
        .pin_watchers
        .iter()
        .map(|(host, handle)| (*host, handle.clone()))
        .collect();
    let gone: Vec<ElementId> = watchers
        .into_iter()
        .filter(|(_, handle)| handle.mark_needs_layout().is_err())
        .map(|(host, _)| host)
        .collect();
    if !gone.is_empty() {
        let mut inner = inner.borrow_mut();
        for host in gone {
            inner.pin_watchers.remove(&host);
        }
    }
}

/// The keep-alive table owned by one element tree.
///
/// Cheap to clone (one `Rc`), so the split-borrow `ElementOwner` and the
/// leases can all reach the same table without threading a lifetime through
/// every seam.
#[derive(Debug, Clone, Default)]
pub(crate) struct KeepAliveHolds {
    inner: Rc<RefCell<Inner>>,
}

impl KeepAliveHolds {
    /// A retained handle for `holder`, so holds can be taken after
    /// `init_state` — see [`KeepAliveHandle`].
    pub(crate) fn handle(&self, holder: ElementId) -> KeepAliveHandle {
        KeepAliveHandle {
            inner: Rc::downgrade(&self.inner),
            holder,
        }
    }

    /// The sparse children currently kept alive, resolved through `tree`.
    ///
    /// Called once per band eviction rather than per candidate child: the
    /// holder set is small (it is the items a user asked to keep), and each
    /// resolution is one walk to the nearest sparse host. A holder whose
    /// element is gone from the tree resolves to nothing and is skipped, so a
    /// stale entry cannot pin a row.
    pub(crate) fn held_children(&self, tree: &ElementTree) -> HolderIds {
        let inner = self.inner.borrow();
        resolve_children(tree, inner.holders.keys())
    }

    /// The sparse children currently pinned ([`KeepAliveHandle::pin`]),
    /// resolved through `tree` the same way as [`Self::held_children`]. Every
    /// pinned child is also held.
    pub(crate) fn pinned_children(&self, tree: &ElementTree) -> HolderIds {
        let inner = self.inner.borrow();
        resolve_children(tree, inner.pins.keys())
    }

    /// Ask the lazy sliver hosted by `host` to lay out again whenever a pin
    /// is taken or released, through its render node's `handle`. Replaces an
    /// earlier registration for the same host.
    pub(crate) fn watch_pins(&self, host: ElementId, handle: LocalRenderInvalidationHandle) {
        self.inner.borrow_mut().pin_watchers.insert(host, handle);
    }

    /// Drops every lease `holder` had.
    ///
    /// Called when an element unmounts. A lease's own `Drop` normally does
    /// this, but an element can be torn down without its state being dropped
    /// in the same step, and a stranded holder would keep resolving to
    /// whatever sparse child it last sat under.
    pub(crate) fn forget_holder(&self, holder: ElementId) {
        let had_pins = {
            let mut inner = self.inner.borrow_mut();
            if !inner.holders.is_empty() {
                inner.holders.remove(&holder);
            }
            // A lazy sliver's host unmounting stops watching for pins.
            if !inner.pin_watchers.is_empty() {
                inner.pin_watchers.remove(&holder);
            }
            !inner.pins.is_empty() && inner.pins.remove(&holder).is_some()
        };
        if had_pins {
            notify_pin_watchers(&self.inner);
        }
    }

    /// How many holders are live. Diagnostics and tests.
    pub(crate) fn holder_count(&self) -> usize {
        self.inner.borrow().holders.len()
    }
}

/// A retained capability to take keep-alive holds, obtained once and used
/// later.
///
/// This is the acquisition path for the case that matters most and that a
/// one-shot lease cannot serve: a state that becomes keep-worthy *after*
/// `init_state` — an editor that becomes dirty, a video that starts playing —
/// or one that releases a hold and later needs another. There is no second
/// lifecycle hook to ask from: `did_update_view` and `activate` receive no
/// context, `did_change_dependencies` is not guaranteed to run, and acquiring
/// from `build` is forbidden by the frame-capability rule. So the *capability*
/// is acquired once, in `init_state`, and the holds are taken from it whenever
/// the answer changes — the same shape `RebuildHandle` uses for the same
/// reason.
///
/// ```rust,ignore
/// struct EditorState {
///     keep_alive: KeepAliveHandle,
///     lease: Option<KeepAliveLease>,
/// }
///
/// fn init_state(&mut self, ctx: &dyn LifecycleContext) {
///     self.keep_alive = ctx.keep_alive_handle();
/// }
///
/// fn on_text_changed(&mut self, dirty: bool) {
///     // false -> true and true -> false, any number of times.
///     self.lease = dirty.then(|| self.keep_alive.hold());
/// }
/// ```
#[derive(Clone, Debug)]
pub struct KeepAliveHandle {
    inner: Weak<RefCell<Inner>>,
    holder: ElementId,
}

impl KeepAliveHandle {
    /// Take a hold. Drop the returned lease to release it.
    ///
    /// Repeatable: each call is counted independently, so `hold()` before
    /// dropping a previous lease keeps the child alive across the swap.
    pub fn hold(&self) -> KeepAliveLease {
        if let Some(inner) = self.inner.upgrade() {
            *inner.borrow_mut().holders.entry(self.holder).or_insert(0) += 1;
        }
        KeepAliveLease {
            inner: self.inner.clone(),
            holder: self.holder,
            pinned: false,
        }
    }

    /// Take a pin: a hold under which the lazy sliver also lays the child out
    /// while it is outside the cache band. Drop the returned lease to release
    /// it.
    ///
    /// A pinned child is measured and placed at its estimated offset, so the
    /// semantics tree keeps it and focus can measure it, while paint and hit
    /// testing skip it and it adds nothing to the sliver's geometry, its
    /// anchor or its measured extents. What a focused row needs to stay
    /// focused and announced while a pointer scrolls it away. Every lazy
    /// multi-box sliver honours it; the sliver lays out again as soon as a
    /// pin is taken or released.
    pub fn pin(&self) -> KeepAliveLease {
        if let Some(inner) = self.inner.upgrade() {
            {
                let mut table = inner.borrow_mut();
                *table.holders.entry(self.holder).or_insert(0) += 1;
                *table.pins.entry(self.holder).or_insert(0) += 1;
            }
            notify_pin_watchers(&inner);
        }
        KeepAliveLease {
            inner: self.inner.clone(),
            holder: self.holder,
            pinned: true,
        }
    }

    /// The element this handle takes holds for.
    #[must_use]
    pub fn holder(&self) -> ElementId {
        self.holder
    }
}

/// A live keep-alive hold. Dropping it releases the hold.
///
/// Acquire one from
/// [`LifecycleContext::keep_alive_lease`](crate::context::LifecycleContext::keep_alive_lease)
/// in `init_state` (never during `build`, `perform_layout` or `paint` — see the
/// frame-capability scope rule) and store it in your `ViewState`. While it
/// lives, the lazy sliver child containing it survives scrolling out of the
/// cache band; when the state drops, so does the hold.
///
/// A lease is always issued, even to an element not currently inside a lazy
/// sliver: it names its *holder*, and the child is resolved when eviction
/// asks. So it simply holds nothing there, and begins holding if the element is
/// later grafted into a list — which a `GlobalKey` state moved between subtrees
/// does. Refusing would make that refusal permanent, since `init_state` is the
/// only guaranteed acquisition point.
///
/// A lease outliving the element tree it came from is inert.
///
/// # Example
///
/// ```rust,ignore
/// struct EditorState {
///     // Held for as long as there is unsaved text.
///     keep_alive: Option<KeepAliveLease>,
/// }
///
/// impl ViewState<Editor> for EditorState {
///     fn init_state(&mut self, ctx: &dyn LifecycleContext) {
///         self.keep_alive = ctx.keep_alive_lease();
///     }
/// }
///
/// // Release it when the draft is saved:
/// self.keep_alive = None;
/// ```
#[must_use = "dropping the lease immediately releases the keep-alive hold; \
              store it in your ViewState for as long as the child must survive"]
#[derive(Debug)]
pub struct KeepAliveLease {
    /// Weak, so a lease outliving its element tree is inert rather than
    /// keeping the table alive.
    inner: Weak<RefCell<Inner>>,
    /// The element that took the lease. The child it keeps alive is resolved
    /// from this when eviction asks, never cached — see [`Inner`].
    holder: ElementId,
    /// Whether this lease is a pin ([`KeepAliveHandle::pin`]).
    pinned: bool,
}

impl KeepAliveLease {
    /// The element holding this lease.
    #[must_use]
    pub fn holder(&self) -> ElementId {
        self.holder
    }
}

/// Take one lease of `holder` out of `counts`.
fn release_one(counts: &mut FxHashMap<ElementId, usize>, holder: ElementId) -> bool {
    let Some(count) = counts.get_mut(&holder) else {
        return false;
    };
    *count -= 1;
    if *count == 0 {
        counts.remove(&holder);
    }
    true
}

impl Drop for KeepAliveLease {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        // Decrement by one — this lease's own. Clearing the holder outright
        // would release a replacement taken before this one dropped, which is
        // the reacquisition case `acquire` documents.
        let released_pin = {
            let mut table = inner.borrow_mut();
            release_one(&mut table.holders, self.holder);
            self.pinned && release_one(&mut table.pins, self.holder)
        };
        if released_pin {
            notify_pin_watchers(&inner);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(raw: usize) -> ElementId {
        ElementId::new(raw)
    }

    /// The multi-client law: releasing one holder must not release the others.
    /// A boolean flag would fail exactly here.
    #[test]
    fn the_last_holder_releases_not_the_first() {
        let holds = KeepAliveHolds::default();
        let first = holds.handle(id(2)).hold();
        let second = holds.handle(id(3)).hold();

        drop(first);
        assert_eq!(holds.holder_count(), 1, "one released, another remains");

        drop(second);
        assert_eq!(holds.holder_count(), 0);
    }
}
