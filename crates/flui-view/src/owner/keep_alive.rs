//! Keep-alive holds for lazy children.
//!
//! A lazy host evicts every child outside the region its render object keeps
//! (`LazyChildren::serve`), which costs the child its state: a half-typed field, a playing video,
//! a nested scroll offset. Keep-alive is the opt-out: while anything holds a child, the eviction
//! skips it.
//!
//! # Why a lease and not a flag
//!
//! The decision is usually a *descendant's*: the text field deep inside a row
//! knows it has unsaved input; the row itself does not. Several descendants may
//! each want a hold independently, so a boolean resolves last-writer-wins and
//! loses one of them.
//!
//! FLUI keeps the decision where the decision is made, on the element side, next
//! to the eviction it modifies, and expresses a hold as an RAII lease:
//!
//! - **`Drop` is the release.** A separate `release()` call gets forgotten,
//!   and the subtree would stay kept alive until the list itself is disposed.
//!   A `#[must_use]` guard makes that unrepresentable.
//! - **N holders are a refcount.**
//! - **Nothing is cached but the holder.** A lease records the element that took
//!   it; the child it keeps alive is resolved from the tree when a service asks.
//!   So a held child that moves to another key under a reconcile keeps its hold,
//!   and so does one whose *host* changes: a `GlobalKey` graft from one list
//!   into another re-targets with no bookkeeping, where a cached target would
//!   pin the row the holder left (forever, since nothing would release it) while
//!   leaving the row it moved to evictable.
//!
//! # Where the parked child goes: nowhere
//!
//! A kept-alive child stays attached to the render child list and is simply
//! not laid out: a layout walk visits the region alone. Every phase that could
//! observe it consults the placed-generation stamp, so an unlaid child is
//! skipped by paint, both hit-test walks, and semantics alike. That makes the
//! stamp load-bearing here rather than defence-in-depth, which is recorded in
//! the ADR.
//!
//! # A pinned child is laid out
//!
//! A pin ([`KeepAliveHandle::pin`]) is a hold whose child the render object
//! also lays out outside the region: measured, placed at its estimated offset,
//! seen by semantics and by focus geometry, and skipped by paint and hit testing
//! explicitly, since a placed child would otherwise be painted. It adds nothing
//! to the object's geometry or measured extents. The host derives the pinned
//! keys in each service and hands them to the render object.
//!
//! # The end of a hold lays the hosts out
//!
//! A child leaves in a service, and a service follows a layout. So the table
//! lays every lazy host of the tree out when a pin is taken or released and when
//! a holder's last lease ends ([`KeepAliveHolds::watch`]), and the child that
//! nothing holds any more leaves in the next frame. Every host, because the
//! table does not know which one a holder sits in: a `Drop` has no tree to ask.
//! A page of holders that unmounts marks them once: a mark that a service pass
//! has not answered yet serves the releases after it too.

use flui_foundation::ShortSort as _;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use flui_foundation::ElementId;
use flui_foundation::panic::FirstPanic;
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use crate::tree::ElementTree;

#[derive(Default)]
struct Inner {
    /// Live holder -> how many leases it currently holds.
    ///
    /// Deliberately **not** `held -> holders`. Caching the target at
    /// acquisition pinned the lazy child the holder happened to live in
    /// then, which a `GlobalKey` graft between two lists makes wrong in both
    /// directions at once: the row the holder left stays pinned forever, and
    /// the row it moved to is evictable despite something asking to keep it.
    /// Resolving the target when a service asks makes relocation free the same
    /// way keying by element rather than by position does.
    holders: FxHashMap<ElementId, usize>,
    /// Live holder -> how many of its leases are pins ([`KeepAliveHandle::pin`]).
    /// Every pin is also counted in `holders`: a pin is a hold that the
    /// render object additionally lays out.
    pins: FxHashMap<ElementId, usize>,
    /// The render node of each lazy host mounted, by host element.
    watchers: FxHashMap<ElementId, LocalRenderInvalidationHandle>,
    /// The watchers were marked since the last service pass began.
    marked: bool,
    /// The buffer a mark copies the watchers into, empty between marks.
    marking: Vec<LocalRenderInvalidationHandle>,
}

impl std::fmt::Debug for Inner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inner")
            .field("holders", &self.holders)
            .field("pins", &self.pins)
            .field("marked", &self.marked)
            .finish_non_exhaustive()
    }
}

/// Writes the lazy children `holders` sit under into `children`, ascending by id, each once.
fn resolve_children<'a>(
    tree: &ElementTree,
    holders: impl Iterator<Item = &'a ElementId>,
    children: &mut Vec<ElementId>,
) {
    children.clear();
    children.extend(holders.filter_map(|holder| crate::tree::enclosing_lazy_child(tree, *holder)));
    children.sort_short();
    children.dedup();
}

/// Lays every watching host out, once until the next service pass begins.
///
/// The handles are copied out before any is marked, so no borrow of the table
/// is held while the render side records the mark and asks for a frame. One
/// that refuses belongs to a node that is detached: the host is laid out when
/// it is attached again, and its next service brings a new handle.
fn lay_out_watchers(inner: &RefCell<Inner>) {
    let mut marking = {
        let mut table = inner.borrow_mut();
        if table.marked || table.watchers.is_empty() {
            return;
        }
        table.marked = true;
        let mut marking = std::mem::take(&mut table.marking);
        marking.extend(table.watchers.values().cloned());
        marking
    };
    // A mark wakes the host of the window, which may panic: every other host is marked all the
    // same.
    let mut failure = FirstPanic::new();
    for handle in marking.drain(..) {
        failure.contain(|| {
            let _detached = handle.mark_needs_layout();
        });
    }
    inner.borrow_mut().marking = marking;
    failure.resume();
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

    /// Writes the children currently kept alive into `children`, resolved
    /// through `tree`, ascending by id.
    ///
    /// Called once per service rather than per candidate child: the
    /// holder set is small (it is the items a user asked to keep), and each
    /// resolution is one walk to the nearest lazy host. A holder whose
    /// element is gone from the tree resolves to nothing and is skipped, so a
    /// stale entry cannot pin a row.
    pub(crate) fn held_children(&self, tree: &ElementTree, children: &mut Vec<ElementId>) {
        resolve_children(tree, self.inner.borrow().holders.keys(), children);
    }

    /// Writes the children currently pinned ([`KeepAliveHandle::pin`]) into
    /// `children`, as [`Self::held_children`] does. Every pinned child is also
    /// held.
    pub(crate) fn pinned_children(&self, tree: &ElementTree, children: &mut Vec<ElementId>) {
        resolve_children(tree, self.inner.borrow().pins.keys(), children);
    }

    /// Lays the lazy host `host` out, through its render node's `handle`, when
    /// a pin is taken or released and when a holder's last lease ends, until
    /// `host` is forgotten.
    ///
    /// The host registers with its render object, and gives the handle of its
    /// present attachment on each service: a handle serves one attachment of
    /// its node, and a `GlobalKey` that moves the host attaches the node again.
    pub(crate) fn watch(&self, host: ElementId, handle: LocalRenderInvalidationHandle) {
        let mut inner = self.inner.borrow_mut();
        // An insert reserves room before it finds the key.
        if let Some(held) = inner.watchers.get_mut(&host) {
            *held = handle;
        } else {
            inner.watchers.insert(host, handle);
        }
    }

    /// Begins a service pass: a release from here on marks the hosts again,
    /// since a host served before it has resolved its leases already.
    pub(crate) fn clear_mark(&self) {
        self.inner.borrow_mut().marked = false;
    }

    /// Drops every lease `holder` had, and its watch when it is a lazy host.
    ///
    /// Called when an element unmounts. A lease's own `Drop` normally does
    /// this, but an element can be torn down without its state being dropped
    /// in the same step, and a stranded holder would keep resolving to
    /// whatever lazy child it last sat under.
    pub(crate) fn forget_holder(&self, holder: ElementId) {
        let released = {
            let mut inner = self.inner.borrow_mut();
            if !inner.watchers.is_empty() {
                inner.watchers.remove(&holder);
            }
            if !inner.pins.is_empty() {
                inner.pins.remove(&holder);
            }
            // Every pin is counted among its holder's leases.
            !inner.holders.is_empty() && inner.holders.remove(&holder).is_some()
        };
        if released {
            lay_out_watchers(&self.inner);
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
/// is acquired once, in `create_state` or `init_state`, and the holds are
/// taken from it whenever the answer changes. `RebuildHandle` has the same
/// shape for the same reason.
///
/// ```rust
/// use flui_view::{
///     BuildContext, IntoView, KeepAliveHandle, KeepAliveLease, LifecycleContext, StatefulView,
///     ViewState,
/// };
///
/// #[derive(Clone)]
/// struct Editor;
///
/// struct EditorState {
///     keep_alive: KeepAliveHandle,
///     lease: Option<KeepAliveLease>,
/// }
///
/// impl StatefulView for Editor {
///     type State = EditorState;
///
///     // The capability is acquired once, with the state.
///     fn create_state(&self, ctx: &dyn LifecycleContext) -> EditorState {
///         EditorState { keep_alive: ctx.keep_alive_handle(), lease: None }
///     }
/// }
///
/// impl EditorState {
///     fn on_text_changed(&mut self, dirty: bool) {
///         // false -> true and true -> false, any number of times.
///         self.lease = dirty.then(|| self.keep_alive.hold());
///     }
/// }
/// # impl ViewState<Editor> for EditorState {
/// #     fn build(&self, _view: &Editor, _ctx: &dyn BuildContext) -> impl IntoView {
/// #         flui_view::ErrorView::new("editor")
/// #     }
/// # }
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
            lay_out_watchers(&inner);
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
/// lives, the lazy child containing it survives scrolling out of the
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
/// ```rust
/// use flui_view::{BuildContext, IntoView, KeepAliveLease, LifecycleContext, StatefulView, ViewState};
///
/// #[derive(Clone)]
/// struct Editor;
///
/// struct EditorState {
///     // Held for as long as there is unsaved text.
///     keep_alive: Option<KeepAliveLease>,
/// }
///
/// impl StatefulView for Editor {
///     type State = EditorState;
///
///     fn create_state(&self, _ctx: &dyn LifecycleContext) -> EditorState {
///         EditorState { keep_alive: None }
///     }
/// }
///
/// impl ViewState<Editor> for EditorState {
///     fn init_state(&mut self, ctx: &dyn LifecycleContext) {
///         self.keep_alive = Some(ctx.keep_alive_lease());
///     }
/// #     fn build(&self, _view: &Editor, _ctx: &dyn BuildContext) -> impl IntoView {
/// #         flui_view::ErrorView::new("editor")
/// #     }
/// }
///
/// impl EditorState {
///     // Release it when the draft is saved:
///     fn saved(&mut self) {
///         self.keep_alive = None;
///     }
/// }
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

/// Takes one lease of `holder` out of `counts`, and says whether `holder` had one and how many it
/// has left.
fn release_one(counts: &mut FxHashMap<ElementId, usize>, holder: ElementId) -> Option<usize> {
    let count = counts.get_mut(&holder)?;
    *count -= 1;
    let left = *count;
    if left == 0 {
        counts.remove(&holder);
    }
    Some(left)
}

impl Drop for KeepAliveLease {
    fn drop(&mut self) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        // Decrement by one, this lease's own. Clearing the holder outright
        // would release a replacement taken before this one dropped, which is
        // the reacquisition case `KeepAliveHandle::hold` documents.
        let released = {
            let mut table = inner.borrow_mut();
            let last = release_one(&mut table.holders, self.holder) == Some(0);
            let unpinned = self.pinned && release_one(&mut table.pins, self.holder).is_some();
            last || unpinned
        };
        if released {
            lay_out_watchers(&inner);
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
