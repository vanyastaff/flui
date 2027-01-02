//! `PipelineCell` -- owner-local shared handle to one presentation's
//! [`PipelineOwner`].
//!
//! Replaces the historical `Arc<RwLock<PipelineOwner>>` shape: a
//! `PipelineOwner` belongs to exactly one presentation running on exactly
//! one thread, so the concurrency machinery an `RwLock` provided was never
//! load-bearing -- it only ever guarded a checkout slot. A frame runs on the
//! owner in place ([`PipelineCell::run_frame`], [`PipelineCell::run_layout`]),
//! which keeps the owner in the slot on every exit, a panic included.

use std::{
    cell::{Cell, RefCell},
    fmt,
    num::NonZeroUsize,
    rc::Rc,
};

use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::inspect::{SnapshotError, SnapshotNode, SnapshotQuery};
use flui_foundation::panic::{CaughtPanic, FirstPanic, catch};
use flui_foundation::{RenderId, RetiredStack};

use flui_layer::LayerLink;
use flui_scheduler::PostFrameHandle;

use crate::protocol::Protocol;
use crate::storage::{CheckedOutObject, RemovedNode, RenderNode};
use crate::traits::RenderObject;

use super::removed_nodes::RemovedNodes;
use super::{InsertedRenderObject, LeaderWatch, LeaderWatches, PipelineOwner, drafts};

/// Owner-local shared handle to one presentation's [`PipelineOwner`].
///
/// `!Send + !Sync` by construction (via the inner `Rc<RefCell<_>>`) --
/// closure-scoped access only, no guard type. Cloning a `PipelineCell`
/// shares the same underlying owner (shallow share, like `Rc::clone`); it
/// does not copy the owner's state.
///
/// # Reentrancy
///
/// [`with`](Self::with) calls nest freely -- `RefCell` shared borrows
/// coexist. [`with_mut`](Self::with_mut) does **not** nest: calling it
/// while any `with`/`with_mut` borrow from the *same* cell is still on the
/// call stack panics with a `BUG:` message:
///
/// ```should_panic
/// use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
///
/// let cell = PipelineCell::new(PipelineOwner::new(flui_rendering::TextContextHandle::standalone()));
/// cell.with_mut(|_owner| {
///     // Reentrant with_mut on the same cell -- panics:
///     // "BUG: PipelineCell::with_mut called reentrantly -- ..."
///     cell.with_mut(|_owner| {});
/// });
/// ```
///
/// # Leak hazard
///
/// Render objects must **not** store a `PipelineCell`. Nothing prevents it
/// at the type level -- the anti-cycle argument only closes the two
/// back-pointers that used to exist (`RenderTree::owner`,
/// `RenderView::owner`, both deleted as part of this same change). A render object holding a
/// `PipelineCell` would close `cell -> owner -> tree -> object -> cell`, an
/// `Rc` cycle nothing frees. Dirty-marking from inside a render object goes
/// through [`RenderInvalidationHandle`](crate::pipeline::RenderInvalidationHandle) instead -- a
/// weak, generational, least-privilege handle built for exactly this seam.
#[derive(Clone)]
pub struct PipelineCell(Rc<PipelineSlot>);

struct PipelineSlot {
    /// The render objects that left the tree and wait to be freed (ADR-0541). Outside `owner`, so
    /// that a destructor finds neither borrowed, and before it, so that a dropped slot destroys
    /// them while the text context they measured through is still held.
    retired_stack: RefCell<RetiredStack<RemovedNode>>,
    owner: RefCell<PipelineOwner>,
    layout_available: Cell<bool>,
    /// The owner's live leader watches, registered here without a checkout.
    leader_watches: Rc<LeaderWatches>,
    /// Whether [`PipelineCell::inspect_render`] is walking the tree.
    inspecting: Cell<bool>,
    /// Whether [`PipelineCell::run_frame`] is handing the drafts of its layout over.
    handing_over: Cell<bool>,
    /// The presentation's one store of its ratio, shared with the owner and
    /// handed to the presentation's animation registry driver: the cell answers it without
    /// borrowing the owner, so a reader during a frame sees the
    /// presentation's ratio (ADR-0415 §3).
    device_pixel_ratio: Rc<Cell<DevicePixelRatio>>,
}

/// A render object lent out of its slot with no borrow of the cell held. Dropping it, a panic of
/// the borrower included, puts the object back and applies `impact`.
struct RenderObjectLease<'a> {
    cell: &'a PipelineCell,
    id: flui_foundation::RenderId,
    /// `None` once the object is back, or taken by who puts it back.
    object: Option<CheckedOutObject>,
    impact: crate::RenderUpdateImpact,
}

impl RenderObjectLease<'_> {
    fn object(&mut self) -> &mut dyn std::any::Any {
        self.object
            .as_mut()
            .map(CheckedOutObject::as_any_mut)
            .expect("BUG: a lent render object is held until it goes back")
    }
}

impl Drop for RenderObjectLease<'_> {
    fn drop(&mut self) {
        let Some(object) = self.object.take() else {
            return;
        };
        let leftover = self.cell.with_mut(|owner| {
            let leftover = owner.check_in(self.id, object);
            if leftover.is_none() && self.impact != crate::RenderUpdateImpact::NONE {
                owner.apply_render_update_impact(self.id, self.impact);
            }
            leftover
        });
        // Drop any un-restorable object outside the pipeline borrow.
        drop(leftover);
    }
}

impl PipelineCell {
    /// Wraps a fresh, idle [`PipelineOwner`] in an owner-local cell.
    pub fn new(owner: PipelineOwner) -> Self {
        let leader_watches = Rc::clone(&owner.leader_watches);
        let device_pixel_ratio = Rc::clone(&owner.device_pixel_ratio);
        Self(Rc::new(PipelineSlot {
            retired_stack: RefCell::new(RetiredStack::new()),
            owner: RefCell::new(owner),
            leader_watches,
            layout_available: Cell::new(true),
            inspecting: Cell::new(false),
            handing_over: Cell::new(false),
            device_pixel_ratio,
        }))
    }

    /// Runs `f` with shared access to the owner.
    ///
    /// May be called from inside another `with` on the same cell (nesting
    /// is guaranteed); see the type-level docs for the `with_mut`
    /// reentrancy contract.
    ///
    /// ```
    /// use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
    ///
    /// let cell = PipelineCell::new(PipelineOwner::new(flui_rendering::TextContextHandle::standalone()));
    /// let dpr = cell.device_pixel_ratio().get();
    /// assert_eq!(dpr, 1.0, "a fresh PipelineOwner defaults to 1x");
    ///
    /// // Nesting is fine -- two coexisting shared borrows never panic.
    /// cell.with(|outer| {
    ///     let root = cell.with(|inner| inner.root_id());
    ///     assert_eq!(outer.root_id(), root);
    /// });
    /// ```
    pub fn with<R>(&self, f: impl FnOnce(&PipelineOwner) -> R) -> R {
        let owner = self.0.owner.borrow();
        f(&owner)
    }

    /// A non-owning handle to this cell.
    ///
    /// For a holder that must not keep the render tree alive. A presentation's
    /// teardown drops its `PipelineCell`; anything still holding a strong
    /// clone silently keeps that whole tree — and its dirty-request receiver —
    /// alive past the close, which turns "fail closed" into "quietly keeps
    /// working on a presentation the app has shut".
    #[must_use]
    pub fn downgrade(&self) -> WeakPipelineCell {
        WeakPipelineCell(Rc::downgrade(&self.0))
    }

    /// The device pixel ratio of the presentation this pipeline draws, read
    /// without borrowing the owner, so a reader inside a frame sees it too
    /// (ADR-0415 §3). The same value as [`PipelineOwner::device_pixel_ratio`],
    /// written by [`PipelineOwner::set_device_pixel_ratio`].
    ///
    /// ```
    /// use flui_foundation::geometry::DevicePixelRatio;
    /// use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
    ///
    /// let cell = PipelineCell::new(PipelineOwner::new(flui_rendering::TextContextHandle::standalone()));
    /// let three = DevicePixelRatio::try_new(3.0).expect("a ratio");
    /// cell.with_mut(|owner| owner.set_device_pixel_ratio(three));
    /// // Read while a frame holds the owner.
    /// cell.with_mut(|_| assert_eq!(cell.device_pixel_ratio(), three));
    /// ```
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.0.device_pixel_ratio.get()
    }

    /// The presentation's one store of its ratio, for the runtime to hand to
    /// the presentation's animation registry driver at assembly (ADR-0415 §3). A reader
    /// reads [`Self::device_pixel_ratio`]; a writer goes through
    /// [`PipelineOwner::set_device_pixel_ratio`], which republishes semantics.
    /// An owner replaced through [`Self::with_mut`] takes this same store.
    #[doc(hidden)]
    #[must_use]
    pub fn shared_device_pixel_ratio(&self) -> Rc<Cell<DevicePixelRatio>> {
        Rc::clone(&self.0.device_pixel_ratio)
    }

    /// [`Self::with`], but answers `None` instead of panicking when a
    /// `with_mut` borrow is live.
    ///
    /// For callers that legitimately might run while a frame holds the tree
    /// checked out, and for whom "the tree is busy" is a real answer rather
    /// than a bug. A fresh hit test is the case: the capability is
    /// lifecycle-acquired, but nothing stops the *call* landing in a callback
    /// that a frame phase happens to drive, and reporting a busy tree beats
    /// both panicking and inventing an empty result.
    ///
    /// Do not reach for this to paper over a genuine reentrancy bug —
    /// [`Self::with_mut`]'s panic is load-bearing for the frame pipeline.
    pub fn try_with<R>(&self, f: impl FnOnce(&PipelineOwner) -> R) -> Option<R> {
        self.0.owner.try_borrow().ok().map(|owner| f(&owner))
    }

    /// [`PipelineOwner::reclaim`] for `level`, unless the owner is checked
    /// out: a notice that lands mid-frame frees nothing, and the next one
    /// reclaims. Returns whether the owner reclaimed.
    #[must_use = "whether the owner reclaimed, or was checked out"]
    pub fn reclaim(&self, level: flui_foundation::memory::MemoryPressureLevel) -> bool {
        self.0
            .owner
            .try_borrow_mut()
            .map(|mut owner| owner.reclaim(level))
            .is_ok()
    }

    /// A typed snapshot of the render tree ([`PipelineOwner::inspect`]).
    ///
    /// A render object's description that panics, a reentrant
    /// [`Self::with_mut`] among them, is recorded on its node as
    /// [`INSPECT_FAILED`](flui_foundation::inspect::INSPECT_FAILED).
    ///
    /// # Errors
    ///
    /// [`SnapshotError::Busy`] while a frame holds the owner checked out or a snapshot of
    /// this cell is already being taken further up the stack, and the tree's own
    /// [`SnapshotError`]s otherwise.
    pub fn inspect_render(&self, query: SnapshotQuery) -> Result<SnapshotNode, SnapshotError> {
        if self.0.inspecting.get() {
            return Err(SnapshotError::Busy("inspecting"));
        }
        let owner = self
            .0
            .owner
            .try_borrow()
            .map_err(|_| SnapshotError::Busy("checked out by a frame"))?;
        self.0.inspecting.set(true);
        let _inspecting = ClearOnDrop(&self.0.inspecting);
        flui_foundation::inspect::snapshot(&owner.inspect(), query)
    }

    /// Read geometry only while the presentation has a complete layout.
    ///
    /// A failed or suspended frame may have changed individual render objects
    /// without completing their ancestors. Such geometry remains unavailable
    /// even after the owner checkout ends.
    pub fn try_with_layout<R>(&self, f: impl FnOnce(&PipelineOwner) -> R) -> Option<R> {
        self.0
            .layout_available
            .get()
            .then(|| self.try_with(f))
            .flatten()
    }

    /// Withdraw externally readable geometry before abandoning an incomplete
    /// presentation segment. Document editing can continue independently.
    #[doc(hidden)]
    pub fn withdraw_layout(&self) {
        self.0.layout_available.set(false);
    }

    /// Publish geometry after the whole presentation segment completes.
    #[doc(hidden)]
    pub fn publish_layout(&self) {
        self.0.layout_available.set(true);
    }

    /// Runs `f` with exclusive access to the owner.
    ///
    /// # Panics
    ///
    /// Panics if called while any `with`/`with_mut` borrow from this same
    /// cell is already live on the call stack (a reentrant checkout) -- see
    /// the type-level "Reentrancy" docs.
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut PipelineOwner) -> R) -> R {
        let mut owner = self.0.owner.try_borrow_mut().expect(
            "BUG: PipelineCell::with_mut called reentrantly -- a with/with_mut borrow from \
             this cell is already live on the call stack",
        );
        let result = f(&mut owner);
        // An owner replaced wholesale (a test rig, a hot reload) takes this
        // cell's watches, so a watch made before keeps hearing its frames,
        // and this cell's ratio store at its current value, so the cell, the
        // owner and every other reader of the store (the presentation's animation registry
        // driver) keep one ratio (ADR-0415 §3).
        if !Rc::ptr_eq(&owner.leader_watches, &self.0.leader_watches) {
            owner.leader_watches = Rc::clone(&self.0.leader_watches);
        }
        if !Rc::ptr_eq(&owner.device_pixel_ratio, &self.0.device_pixel_ratio) {
            owner.device_pixel_ratio = Rc::clone(&self.0.device_pixel_ratio);
            // Through the setter, so a semantics owner the replacement
            // brought publishes at the store's ratio too.
            owner.set_device_pixel_ratio(self.0.device_pixel_ratio.get());
        }
        result
    }

    /// Lends the render object at `id` to `update` with no borrow of this cell
    /// held, then restores it and applies the returned
    /// [`RenderUpdateImpact`](crate::RenderUpdateImpact).
    ///
    /// Checking the render object out of its tree slot before calling `update`
    /// lets application code inside `update` (including a delegate method or a
    /// replaced value's `Drop`) read the pipeline through this cell without
    /// hitting a borrow conflict. If `update` panics, the render object is
    /// still restored with no impact applied and the panic continues unwinding.
    ///
    /// Returns `Some(impact)` when `id` names a live node holding `R`, and
    /// `None` when `id` is stale, holds another type, or is already checked
    /// out.
    pub fn update_render_object<R: 'static>(
        &self,
        id: flui_foundation::RenderId,
        update: impl FnOnce(&mut R) -> crate::RenderUpdateImpact,
    ) -> Option<crate::RenderUpdateImpact> {
        let mut update = Some(update);
        self.update_render_object_any(id, std::any::TypeId::of::<R>(), &mut |object| {
            let render_object = object
                .downcast_mut::<R>()
                .expect("BUG: the checkout compared the render object's type with R's");
            let update = update
                .take()
                .expect("BUG: a checked-out render object is lent to its update once");
            update(render_object)
        })
    }

    /// [`update_render_object`](Self::update_render_object) by the type's id: `update`
    /// takes the object as [`Any`](std::any::Any), of the type `type_id` names.
    ///
    /// It is compiled once: a caller that serves many render object types pays for no
    /// copy of the checkout, the lending and the restore for each (ADR-0405).
    #[inline(never)]
    pub fn update_render_object_any(
        &self,
        id: flui_foundation::RenderId,
        type_id: std::any::TypeId,
        update: &mut dyn FnMut(&mut dyn std::any::Any) -> crate::RenderUpdateImpact,
    ) -> Option<crate::RenderUpdateImpact> {
        let mut lent = RenderObjectLease {
            cell: self,
            id,
            object: Some(self.check_out(id, type_id)?),
            impact: crate::RenderUpdateImpact::NONE,
        };
        let impact = update(lent.object());
        lent.impact = impact;
        drop(lent);
        Some(impact)
    }

    /// [`PipelineOwner::insert`] on this owner, which answers a panic of the
    /// visual-update callback beside the id.
    ///
    /// # Panics
    ///
    /// Resumes a panic of the render object's `attach`. The node has left the
    /// tree by then, and is dropped outside this cell's borrow, as a removed
    /// one is.
    pub fn insert<P>(&self, render_object: Box<dyn RenderObject<P>>) -> InsertedRenderObject
    where
        P: Protocol,
        RenderNode: From<Box<dyn RenderObject<P>>>,
    {
        self.with_mut(|owner| owner.try_insert_node(render_object.into()))
            .unwrap_or_else(|removed| removed.refuse())
    }

    /// [`PipelineOwner::insert_child_render_object`] on this owner, which
    /// answers a panic of the visual-update callback beside the id.
    ///
    /// # Panics
    ///
    /// As [`Self::insert`].
    #[must_use = "`None` means the parent is gone and the render object was dropped"]
    pub fn insert_child_render_object<P>(
        &self,
        parent: RenderId,
        render_object: Box<dyn RenderObject<P>>,
    ) -> Option<InsertedRenderObject>
    where
        P: Protocol,
        RenderNode: From<Box<dyn RenderObject<P>>>,
    {
        self.with_mut(|owner| owner.try_insert_child_node(parent, render_object.into()))
            .unwrap_or_else(|removed| removed.refuse())
    }

    /// Removes the render subtree rooted at `id` and answers how many nodes left. The removed
    /// render objects wait for [`free_retired`](Self::free_retired) (ADR-0541).
    ///
    /// # Panics
    ///
    /// Resumes the first panic of a node's `detach`, or of the wake of the parent it left, once
    /// the whole subtree is out.
    #[must_use]
    pub fn remove_render_object(&self, id: flui_foundation::RenderId) -> usize {
        let removed = self.with_mut(|owner| owner.take_removed_render_object(id));
        self.retire_taken(removed)
    }

    /// Lends the render object at `id` to `release`, as
    /// [`update_render_object_any`](Self::update_render_object_any) lends it, and then removes it, as
    /// [`remove_render_object`](Self::remove_render_object) does: the two steps of an unmount. The
    /// object goes back and its node is removed under one borrow of this owner. `release` does not
    /// run when `id` holds no object of the type `type_id` names; the removal runs all the same.
    ///
    /// # Panics
    ///
    /// As `remove_render_object`. A panic of `release` goes on once the object is back, and
    /// nothing is removed.
    #[inline(never)]
    pub fn release_render_object(
        &self,
        id: flui_foundation::RenderId,
        type_id: std::any::TypeId,
        release: &mut dyn FnMut(&mut dyn std::any::Any),
    ) -> usize {
        let Some(object) = self.check_out(id, type_id) else {
            return self.remove_render_object(id);
        };
        let mut lent = RenderObjectLease {
            cell: self,
            id,
            object: Some(object),
            impact: crate::RenderUpdateImpact::NONE,
        };
        release(lent.object());
        let object = lent.object.take();
        drop(lent);
        let (leftover, removed) = self.with_mut(|owner| {
            let leftover = object.and_then(|object| owner.check_in(id, object));
            (leftover, owner.take_removed_render_object(id))
        });
        // Dropped outside the borrow, as the removed ones are.
        drop(leftover);
        self.retire_taken(removed)
    }

    /// Takes the render object at `id` out of its slot, when it is one of `type_id`.
    fn check_out(
        &self,
        id: flui_foundation::RenderId,
        type_id: std::any::TypeId,
    ) -> Option<CheckedOutObject> {
        self.with_mut(|owner| {
            owner
                .render_tree
                .get_mut(id)
                .and_then(|node| node.checkout_render_object(type_id))
        })
    }

    /// [`retire`](Self::retire) for what a removal took, and how many nodes that was. `None` is a
    /// node an open teardown leaves to its topmost one: nothing left, and nothing is kept.
    fn retire_taken(&self, removed: Option<RemovedNodes>) -> usize {
        let Some(removed) = removed else {
            return 0;
        };
        let count = removed.count();
        self.retire(removed);
        count
    }

    /// Keeps the render objects of a removal until they are freed, gives the owner their buffer
    /// back, and resumes the first panic of the removal.
    fn retire(&self, removed: RemovedNodes) {
        let RemovedNodes { mut nodes, failure } = removed;
        self.0.retired_stack.borrow_mut().append(&mut nodes);
        if nodes.capacity() > 0 {
            self.with_mut(|owner| owner.keep_removal_room(nodes));
        }
        failure.resume();
    }

    /// How many render objects left the tree and wait for [`free_retired`](Self::free_retired).
    #[must_use]
    pub fn retired_count(&self) -> usize {
        self.0.retired_stack.borrow().len()
    }

    /// Frees up to `count` of the render objects that left the tree, the one that left last
    /// first, and answers how many that was. The call that frees the last of them also has the
    /// text context let go of the texts they held.
    ///
    /// Each is destroyed on its own with neither this owner nor its queue borrowed, since it may
    /// hold values of the application whose destructors come back here. A destructor that panics
    /// keeps no other from running: `on_panic` is given the
    /// [`kind`](flui_foundation::inspect::Inspect::kind) of the render object and the panic.
    ///
    /// Frees nothing while the owner is borrowed further up the stack.
    pub fn free_retired(
        &self,
        count: NonZeroUsize,
        on_panic: &mut dyn FnMut(&'static str, CaughtPanic),
    ) -> usize {
        let mut freed = 0;
        for _ in 0..count.get() {
            // The object may come back to the owner, which a borrow further up would refuse.
            if self.0.owner.try_borrow_mut().is_err() {
                break;
            }
            let Some(node) = self.0.retired_stack.borrow_mut().take_newest() else {
                break;
            };
            freed += 1;
            // `Inspect::kind` is the application's too, and only names the object here.
            let kind = catch(|| node.kind()).unwrap_or("render object");
            let mut failure = FirstPanic::new();
            failure.retire(node);
            if let Some(panic) = failure.into_caught() {
                on_panic(kind, panic);
            }
        }

        if freed > 0 && self.retired_count() == 0 {
            self.try_with(PipelineOwner::trim_text);
        }
        freed
    }

    /// Runs `f`, during which every
    /// [`remove_render_object`](PipelineOwner::remove_render_object) of a
    /// child of `parent` on this owner removes its subtree but leaves the
    /// stale id in `parent`'s child list; once `f` ends, that list is
    /// compacted once and `parent` marked. A reconcile that drops `k` of a
    /// parent's `n` children pays `O(n + k)` for the list instead of `O(k·n)`.
    /// A removal under any other parent writes its list at once.
    ///
    /// Until `f` ends `parent`'s list may name a removed node, which a
    /// walk of the list must skip (`RenderTree::get` misses it). A batch for
    /// the same parent nests, and the outermost compacts; one for another
    /// parent while a batch is open, or one opened while the owner is checked
    /// out (a build during layout), runs `f` unbatched.
    ///
    /// # Panics
    ///
    /// Resumes a panic of `f` after the batch has ended, so what `f` removed
    /// before it is compacted, marked and woken for.
    pub fn with_batched_removals<R>(&self, parent: RenderId, f: impl FnOnce() -> R) -> R {
        let opened = self
            .0
            .owner
            .try_borrow_mut()
            .is_ok_and(|mut owner| owner.begin_removal_batch(parent));
        if !opened {
            return f();
        }
        let mut first = FirstPanic::new();
        let result = first.contain(f);
        first.contain(|| self.with_mut(PipelineOwner::end_removal_batch));
        first.resume();
        result.expect("BUG: a batch that did not finish holds its panic")
    }

    /// Runs `f`, the unmount of a subtree of elements whose render objects on
    /// this owner are `members`. During `f`, a
    /// [`remove_render_object`](PipelineOwner::remove_render_object) of a
    /// member whose parent is a member leaves it in place, and the parent's
    /// removal takes it out with the rest of its subtree: a row of `k` render
    /// nodes leaves the tree once, not `k` times. When `f` returns, any member
    /// still in the tree is removed.
    ///
    /// Each member's own element must unmount within `f`, deepest first, so
    /// a member's parent is removed after the member's element let it go. A
    /// teardown opened while one is open, or while the owner is checked out,
    /// runs `f` without one. If `f` unwinds, the teardown closes without
    /// removing: the members left belong to elements that did not finish.
    pub fn with_teardown<R>(&self, members: &[RenderId], f: impl FnOnce() -> R) -> R {
        /// Closes the teardown on an unwind; after `end_teardown` it finds
        /// none open.
        struct Abandon<'c>(&'c PipelineCell);
        impl Drop for Abandon<'_> {
            fn drop(&mut self) {
                if let Ok(mut owner) = self.0.0.owner.try_borrow_mut() {
                    owner.abandon_teardown();
                }
            }
        }

        let opened = self
            .0
            .owner
            .try_borrow_mut()
            .is_ok_and(|mut owner| owner.begin_teardown(members));
        if !opened {
            return f();
        }
        let abandon = Abandon(self);
        let result = f();
        let removed = self.with_mut(PipelineOwner::end_teardown);
        drop(abandon);
        self.retire(removed);
        result
    }

    /// A watch on the leader that publishes under `link` in this pipeline's
    /// frames, delivered through `lane`, the post-frame lane of the frames
    /// that paint them.
    ///
    /// Registers without checking the owner out, so it may be called during a
    /// build. See [`LeaderWatch`] for when listeners run.
    #[must_use]
    pub fn watch_leader(&self, link: LayerLink, lane: PostFrameHandle) -> LeaderWatch {
        self.0.leader_watches.watch(link, lane)
    }

    /// Runs one frame of the owner: layout of whatever is dirty,
    /// the drafts that layout left ([`LayoutContext`](crate::layout::LayoutContext)), paint and
    /// semantics ([`PipelineOwner::run_frame`]). The owner stays in this cell
    /// on every exit: success, error, and a panic that unwinds out of a phase
    /// (a `tracing` subscriber, a visual-update callback), which resumes only
    /// once the owner and its queued work are back, so the frame that retries
    /// paints the same tree.
    ///
    /// # Errors
    ///
    /// The frame's first [`RenderError`](crate::error::RenderError), with the path to the node it
    /// names when it names one ([`PipelineOwner::tree_context`]).
    ///
    /// # Panics
    ///
    /// As [`Self::with_mut`]: when a `with`/`with_mut` borrow from this cell
    /// is live, or when called by whoever decides on a proposal of this frame's
    /// layout. A panic from user code inside the frame continues after the
    /// owner is back in place.
    pub fn run_frame(
        &self,
        writer: &mut flui_layer::SceneWriter<'_>,
    ) -> Result<bool, flui_foundation::TreeError<crate::error::RenderError>> {
        self.refuse_while_handing_over();
        self.with_mut(PipelineOwner::lay_out_frame)?;
        {
            self.0.handing_over.set(true);
            let _handing_over = ClearOnDrop(&self.0.handing_over);
            drafts::hand_over(&mut Checkouts(self));
        }
        self.with_mut(|owner| owner.present_frame(writer))
    }

    /// A layout from inside a [`Decides`](crate::layout::Decides) would replace the drafts being
    /// handed over.
    fn refuse_while_handing_over(&self) {
        assert!(
            !self.0.handing_over.get(),
            "BUG: a frame was started by whoever decides on what the layout of this frame proposed"
        );
    }

    /// Reports that the patch of the last frame was applied to `scene`
    /// ([`PipelineOwner::scene_applied`]).
    ///
    /// # Panics
    ///
    /// As [`Self::with_mut`]: when a `with`/`with_mut` borrow from this cell
    /// is live.
    pub fn scene_applied(&self, scene: &flui_layer::SceneOwner) {
        // Announced once the owner is back in its slot: that runs code the pipeline does not own.
        if let Some(applied) = self.with_mut(|owner| owner.scene_applied(scene)) {
            applied.announce();
            self.with_mut(PipelineOwner::tell_unheard_tracks);
        }
    }

    /// The node the owner publishes its frame at
    /// ([`PipelineOwner::scene_frame_node`]).
    ///
    /// # Panics
    ///
    /// As [`Self::with`]: when a `with_mut` borrow from this cell is live.
    #[must_use]
    pub fn scene_frame_node(&self) -> Option<flui_layer::SceneNodeId> {
        self.with(PipelineOwner::scene_frame_node)
    }

    /// Drains the dirty channel and lays out whatever is dirty, without
    /// painting or assembling semantics: one pass of the
    /// build-during-layout fixpoint (ADR-0017). As with [`Self::run_frame`],
    /// the owner stays in this cell on every exit, an unwind included.
    ///
    /// # Errors
    ///
    /// The pass's first layout error, with the path to the node it names.
    ///
    /// # Panics
    ///
    /// As [`Self::with_mut`]: when a `with`/`with_mut` borrow from this cell
    /// is live.
    pub fn run_layout(&self) -> Result<(), flui_foundation::TreeError<crate::error::RenderError>> {
        self.refuse_while_handing_over();
        self.with_mut(PipelineOwner::run_layout_alone)
    }

    /// Adds each node some render object asked a layout of since the last pass, or
    /// whose animation has ticked since and may ask for one, to `noted`, and answers
    /// whether any of it was new.
    ///
    /// A frame driver asks before it takes the tree as settled: a layout left
    /// for [`Self::run_frame`] runs after the last build, so what it publishes is
    /// built a frame late. A node asked again after the pass that served it is
    /// not new: render objects that ask without end get no pass without end.
    ///
    /// Reads the marks made through [`LocalRenderInvalidationHandle`]s and
    /// leaves them to the next pass. A request of another thread is not among
    /// them.
    ///
    /// [`LocalRenderInvalidationHandle`]: crate::pipeline::LocalRenderInvalidationHandle
    pub fn note_layout_marks(&self, noted: &mut crate::pipeline::NotedLayouts) -> bool {
        self.with(|owner| owner.local_dirty.note_layout_marks(noted))
    }

    /// Runs `build`, which builds what the layout before it asked for, so that no layout it asks for
    /// counts as asked from outside.
    ///
    /// A node that asks for its own layout in every frame is stopped after a few of them, unless
    /// something else asks for layouts too (ADR-0521 §7). What is built for the room such a node gave
    /// is its own doing. A frame driver leaves this out where a build waited before the first layout
    /// of the frame.
    pub fn answering_layout<R>(&self, build: impl FnOnce() -> R) -> R {
        let _restored = AskedBefore {
            cell: self,
            is_asked: self.with_mut(|owner| owner.scheduler.take_asked_from_outside()),
        };
        build()
    }

    /// Reports the semantics diagnostics the last frames queued to `tracing`
    /// ([`flui_semantics::report_diagnostic`]).
    ///
    /// A frame driver calls this once the frame has returned and it holds no
    /// lock of its own: a subscriber is user code and may reach this cell or
    /// the driver. The diagnostics are moved out of the owner under one brief
    /// checkout, so a subscriber that replaces the owner cannot make a report
    /// retire another owner's finding; one that panics unwinds out of here and
    /// the findings not yet reported, its own included, go back to the owner
    /// for the next frame.
    pub fn report_semantics_diagnostics(&self) {
        /// The findings taken and not yet reported; put back on unwind.
        struct Unreported<'a> {
            cell: &'a PipelineCell,
            rest: std::collections::VecDeque<flui_semantics::SemanticsDiagnostic>,
        }
        impl Drop for Unreported<'_> {
            fn drop(&mut self) {
                if self.rest.is_empty() {
                    return;
                }
                let rest = std::mem::take(&mut self.rest).into();
                if let Ok(mut owner) = self.cell.0.owner.try_borrow_mut() {
                    owner.restore_semantics_diagnostics(rest);
                }
            }
        }

        let taken = self.with_mut(PipelineOwner::take_semantics_diagnostics);
        let mut unreported = Unreported {
            cell: self,
            rest: taken.into(),
        };
        while let Some(finding) = unreported.rest.front() {
            flui_semantics::report_diagnostic(finding);
            unreported.rest.pop_front();
        }
    }

    /// Reports whether the owner is currently free for exclusive access.
    ///
    /// Pinned to the strict form -- `try_borrow_mut().is_ok()`, not a
    /// shared-borrow check. The literal translation of the historical
    /// `try_read().is_some()` would be write-only detection, but the actual
    /// precondition callers care about (e.g. "build is about to mount a
    /// child via `with_mut`") is "the owner is free for exclusive access",
    /// and under closure-scoped access no `with` borrow can legally still
    /// be live at any call site that would ask this question.
    ///
    /// ```
    /// use flui_rendering::pipeline::{PipelineCell, PipelineOwner};
    ///
    /// let cell = PipelineCell::new(PipelineOwner::new(flui_rendering::TextContextHandle::standalone()));
    /// assert!(cell.is_free());
    ///
    /// cell.with_mut(|_owner| {
    ///     assert!(!cell.is_free(), "checked out for the duration of with_mut");
    /// });
    ///
    /// assert!(cell.is_free(), "free again once with_mut returns");
    /// ```
    #[must_use]
    pub fn is_free(&self) -> bool {
        self.0.owner.try_borrow_mut().is_ok()
    }

    /// Whether `self` and `other` share the same underlying owner (a shallow
    /// clone of one `Rc`), as opposed to two distinct owners that merely
    /// hold equal-looking state. Mirrors [`Rc::ptr_eq`] without exposing the
    /// private `Rc` field.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// Lends the owner by one checkout for each step.
struct Checkouts<'a>(&'a PipelineCell);

impl drafts::Lend for Checkouts<'_> {
    fn lend<R>(&mut self, step: impl FnOnce(&mut PipelineOwner) -> R) -> R {
        self.0.with_mut(step)
    }
}

impl fmt::Debug for PipelineCell {
    /// Manual, minimal impl: a derived `Debug` would route through
    /// `RefCell`'s `try_borrow` representation (printing the borrowed
    /// owner's own `Debug`, or panicking/showing a placeholder while
    /// checked out), which is noisy and can itself observably contend with
    /// an in-flight `with_mut`. A `PipelineCell` is a handle, not the data
    /// -- print it as one.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PipelineCell")
            .field("is_free", &self.is_free())
            .finish()
    }
}

/// A non-owning [`PipelineCell`] handle, from [`PipelineCell::downgrade`].
///
/// `upgrade` answers `None` once every strong holder is gone — which for a
/// presentation's pipeline means the presentation has closed.
#[derive(Clone, Debug)]
pub struct WeakPipelineCell(std::rc::Weak<PipelineSlot>);

impl WeakPipelineCell {
    /// Reclaim a strong handle, or `None` if the tree is gone.
    #[must_use]
    pub fn upgrade(&self) -> Option<PipelineCell> {
        self.0.upgrade().map(PipelineCell)
    }

    /// [`PipelineCell::device_pixel_ratio`], or [`DevicePixelRatio::ONE`]
    /// once the presentation is gone.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.0
            .upgrade()
            .map_or(DevicePixelRatio::ONE, |slot| slot.device_pixel_ratio.get())
    }
}

/// Puts back whether something else asked for a layout when dropped, unwinding included.
struct AskedBefore<'a> {
    cell: &'a PipelineCell,
    is_asked: bool,
}

impl Drop for AskedBefore<'_> {
    fn drop(&mut self) {
        // Never blocked in a build that returns. One that unwinds may hold the owner still: its
        // answer is lost then, and a second panic is not raised.
        if let Ok(mut owner) = self.cell.0.owner.try_borrow_mut() {
            owner.scheduler.restore_asked_from_outside(self.is_asked);
        }
    }
}

/// Clears its flag when dropped, unwinding included.
struct ClearOnDrop<'a>(&'a Cell<bool>);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[cfg(test)]
mod tests {

    use static_assertions::assert_not_impl_any;

    use super::*;

    // A manual `impl Send`/`Sync` reappearing on either type would silently
    // reopen the cross-thread aliasing hazard `PipelineCell` exists to close
    // (a `PipelineOwner` sent across threads while another thread holds a
    // `with`/`with_mut` borrow is a data race the old `RwLock` masked as a
    // deadlock instead). Both must stay `!Send + !Sync` for as long as
    // `PipelineCell` wraps `Rc<RefCell<_>>`.
    assert_not_impl_any!(PipelineCell: Send, Sync);
    assert_not_impl_any!(PipelineOwner: Send, Sync);

    // ========================================================================
    // Owner-local traversal — full `run_frame` through a `PipelineCell`
    // checkout (miri coverage: CI's `miri` job, whose `pipeline::owner`
    // filter includes this module).
    // ========================================================================
    //
    // Everything above this point exercises the checkout mechanism in
    // isolation (never touches a real `RenderTree`). The production pattern
    // `BuildOwner::run_frame_with_layout_builders` uses
    // (`flui-view/src/owner/layout_builder.rs`) is `PipelineCell::run_layout`
    // then `PipelineCell::run_frame`, both running the owner in place (layout
    // -> paint -> semantics, every node entered for real inside
    // `layout_dirty_root`), so miri interprets the whole frame through the
    // checkout seam, not just the raw `layout_dirty_root` call the older
    // `subtree_arena` walks use.
}
