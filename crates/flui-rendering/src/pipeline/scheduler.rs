//! `DirtyTracker` — the dirty-work scheduling subsystem for the rendering
//! pipeline.
//!
//! This module owns:
//!
//! - The two [`DirtySets`] pairs (`dirty` and `mid_layout_marks`).
//! - The three phase flags (`is_laying_out`, `is_painting`,
//!   `is_assembling_semantics`).
//! - A clone of the pipeline's [`SharedNotifier`] (the wake sink — the owner
//!   holds its own clone for the callback setters; both share one notifier).
//!
//! **Correctness contract (the wake-on-mark invariant):**
//! Every *new* queue entry admits one visual wake so a quiescent platform event
//! loop can produce the frame. Canonical `commit_*` helpers complete numeric
//! admission first; mark wrappers or the scoped owner then deliver an owned
//! snapshot outside the notifier lock. A duplicate mark
//! (the frame is already scheduled) fires *no* second wake. Mid-phase marks
//! (while a phase flag is set) route into the matching
//! `mid_layout_marks` side queue and are drained back into `dirty` at phase
//! exit via [`DirtyTracker::drain_mid_marks`].
//!
//! # Why a subsystem
//!
//! Dirty-queue membership and wake dispatch must change together: a node
//! enters the queue and the wake fires in one step, and a duplicate mark fires
//! none. That contract is a subsystem of its own rather than a field group,
//! so the invariant is auditable in one place and a `(DirtyTracker,
//! RenderTree)` pair can be constructed in tests without a full
//! `PipelineOwner`, channel, or `Arc<RwLock>` setup.

use flui_foundation::RenderId;
use rustc_hash::FxHashSet;
use smallvec::smallvec;

use crate::storage::RenderTree;

use super::{
    dirty::{DirtyNode, DirtySets, PaintEntry, PaintKind},
    notifier::SharedNotifier,
};

// ============================================================================
// PhaseKind — the three phase flags DirtyTracker tracks
// ============================================================================

/// Accepted layout-input changes, independent of queued-work transport.
#[derive(Debug, Clone, Copy)]
pub(super) enum LayoutStamp {
    Tracked(u64),
    Untrackable,
}

impl LayoutStamp {
    fn advance(&mut self) {
        *self = match *self {
            Self::Tracked(value) => value
                .checked_add(1)
                .map_or(Self::Untrackable, Self::Tracked),
            Self::Untrackable => Self::Untrackable,
        };
    }

    pub(super) fn compatible(self, saved: Self) -> bool {
        matches!((self, saved), (Self::Tracked(now), Self::Tracked(previous)) if now == previous)
    }
}

/// Identifies one of the three pipeline phases that set a phase
/// flag.
///
/// Compositing does NOT have its own flag — mid-compositing marks route via
/// [`PhaseKind::Layout`] (the compositing pass runs as part of the layout
/// pipeline's passes). This enum models the cross-product
/// without hiding it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PhaseKind {
    /// The layout phase, sets `is_laying_out`.
    /// Also governs mid-compositing mark routing.
    Layout,
    /// The paint phase, sets `is_painting`.
    Paint,
    /// The semantics phase, sets `is_assembling_semantics`.
    Semantics,
}

// ============================================================================
// DirtyTracker
// ============================================================================

/// The dirty-work scheduling subsystem for the rendering pipeline.
///
/// Owns the two [`DirtySets`] (active work + mid-phase side queue), the three
/// phase-guard flags, and a clone of the pipeline's [`SharedNotifier`] for
/// wake-on-mark.
#[derive(Debug)]
pub(super) struct DirtyTracker {
    /// Active dirty work for the next pipeline frame.
    dirty: DirtySets,

    /// Side queue for marks made WHILE a phase is running.
    ///
    /// While a phase flag is set the outer phase loop is iterating
    /// its dirty snapshot — pushing into `dirty` mid-iteration would either be
    /// silently ignored (the loop already snapshot via `std::mem::take`) or
    /// processed in the wrong order. Marks made in that window route here;
    /// [`DirtyTracker::drain_mid_marks`] moves them back into `dirty` at phase
    /// exit so the outer `while` condition picks them up.
    mid_layout_marks: DirtySets,

    /// True while `run_layout` is iterating `dirty.needs_layout`.
    ///
    /// Also gates mid-compositing mark routing (compositing runs inside the
    /// layout pipeline; compositing roots selected by the canonical ancestor
    /// walk are routed here while layout is active.
    is_laying_out: bool,

    /// True while `run_paint` is iterating `dirty.needs_paint`.
    is_painting: bool,

    /// True while `run_semantics` is iterating `dirty.needs_semantics`.
    is_assembling_semantics: bool,
    /// Dirty layout entries drained by every `run_layout` so far — monotonic,
    /// so a caller measures a frame as the difference across it (`run_layout`
    /// can run several times per frame, so a per-run reset would report only
    /// the last, usually empty, pass; ADR-0074 §8 telemetry).
    layout_drained_total: u64,

    /// Nodes the layout-invalidation walks have marked so far — monotonic,
    /// like `layout_drained_total`.
    layout_mark_steps: u64,

    /// A continuation's premise changes on admission, even when queues dedup.
    layout_stamp: LayoutStamp,

    /// The epoch layout-mark walks stamp the nodes they pass with; 0 once
    /// exhausted, which turns stamping off. See `commit_needs_layout`.
    layout_walk_epoch: u64,

    /// Rejected layout retains its work until a live layout invalidation.
    blocked_layout: Option<RenderId>,

    /// The layout batch buffer, lent out per `run_layout` pass and returned.
    layout_batch: Vec<DirtyNode>,

    /// Shared wake sink — a clone of the notifier `PipelineOwner` holds for
    /// its callback setters. A wake takes an owned snapshot of the callback
    /// and runs it with no notifier guard held.
    notifier: SharedNotifier,
}

impl DirtyTracker {
    /// Creates a new `DirtyTracker` sharing `notifier` with the owner.
    pub(super) fn new(notifier: SharedNotifier) -> Self {
        Self {
            dirty: DirtySets::new(),
            mid_layout_marks: DirtySets::new(),
            is_laying_out: false,
            is_painting: false,
            is_assembling_semantics: false,
            layout_drained_total: 0,
            layout_mark_steps: 0,
            layout_stamp: LayoutStamp::Tracked(0),
            layout_walk_epoch: 1,
            blocked_layout: None,
            layout_batch: Vec::new(),
            notifier,
        }
    }

    /// Gives back the room the dirty queues grew beyond what they hold now.
    ///
    /// Outside a phase only: a phase iterates its queue, so a release
    /// mid-phase is skipped and the next one frees the room.
    pub(super) fn release_room(&mut self) {
        if self.is_laying_out || self.is_painting || self.is_assembling_semantics {
            return;
        }
        self.dirty.release_room();
        self.mid_layout_marks.release_room();
        self.layout_batch = Vec::new();
    }

    /// The bytes the dirty queues and the layout batch hold, used or not.
    pub(super) fn room_bytes(&self) -> usize {
        self.dirty.room_bytes()
            + self.mid_layout_marks.room_bytes()
            + self.layout_batch.capacity() * std::mem::size_of::<DirtyNode>()
    }

    // =========================================================================
    // Phase entry / exit
    // =========================================================================

    /// Sets the flag of `phase`.
    ///
    /// Call at the top of a `run_*` method, before the phase loop starts.
    /// Pair with [`Self::exit_phase`] to clear the flag and drain mid-phase
    /// marks.
    pub(super) fn enter_phase(&mut self, phase: PhaseKind) {
        match phase {
            PhaseKind::Layout => {
                self.is_laying_out = true;
                self.forget_layout_walks();
            }
            PhaseKind::Paint => self.is_painting = true,
            PhaseKind::Semantics => self.is_assembling_semantics = true,
        }
    }

    /// Clears the flag of `phase` and drains mid-phase marks
    /// back into `dirty`.
    ///
    /// Returns the number of mid-phase entries moved (informational). All
    /// callers currently use `let _ =`; the outer loop re-checks the queue
    /// via `has_layout_work()` / `has_paint_work()` etc. rather than
    /// branching on this count.
    ///
    /// Always drains mid-marks regardless of whether the phase completed
    /// successfully or exited early on error — marks routed to the side
    /// queue during the phase window survive into the next frame rather
    /// than being lost.
    #[must_use]
    pub(super) fn exit_phase(&mut self, phase: PhaseKind) -> usize {
        match phase {
            PhaseKind::Layout => self.is_laying_out = false,
            PhaseKind::Paint => self.is_painting = false,
            PhaseKind::Semantics => self.is_assembling_semantics = false,
        }
        self.drain_mid_marks()
    }

    // =========================================================================
    // mark_needs_layout — the boundary-walking dirty enqueue
    // =========================================================================

    /// Marks a node as needing layout, propagating the `NEEDS_LAYOUT` flag
    /// up the ancestor chain and pushing the **relayout boundary** onto
    /// `dirty.needs_layout` for the next `run_layout` pass.
    ///
    /// Takes `&mut RenderTree` because the boundary walk calls
    /// `node.clear_layout_cache()` (a mutable operation) at each visited
    /// ancestor so that any ancestor whose layout consumed this node's
    /// intrinsics re-invalidates. The borrow is disjoint from `&mut self`
    /// (separate fields on `PipelineOwner`) so the split borrow compiles at
    /// the call site.
    ///
    /// `on_invalidated` fires once per visited node (the mark target and
    /// every ancestor the walk reaches, boundary included). The owner uses
    /// it to lift layout poison: an invalidation mark is the signal that a
    /// node's properties, children, or tree position actually changed, so a
    /// previously poisoned node earns another layout attempt exactly here.
    ///
    /// The walk is idempotent, and stops where an earlier walk already
    /// settled the path (see [`Self::commit_needs_layout`]). Missing `RenderId`s
    /// (post-removal stale references) are silent no-ops.
    ///
    /// Delivers a visual wake only after a new boundary entry is committed.
    pub(super) fn mark_needs_layout(
        &mut self,
        tree: &mut RenderTree,
        id: RenderId,
        on_invalidated: &mut dyn FnMut(RenderId),
    ) {
        if self.commit_needs_layout(tree, id, on_invalidated) {
            self.notify_visual_update();
        }
    }

    /// Commit the complete invalidation walk without entering user code.
    ///
    /// A walk stamps every node it passes with the current layout-walk
    /// epoch, and a later walk that reaches a stamped node stops there: the
    /// rest of its path is already marked, uncached, un-poisoned and ends at
    /// a queued boundary, so N sibling marks cost O(N + depth) rather than
    /// O(N · depth). The epoch is forgotten by everything that can undo such
    /// a path — a layout pass, an intrinsic or dry-layout query, a queue
    /// eviction — and a node forgets its stamp whenever its ancestry
    /// changes (`RenderTree`'s edge primitives re-derive depth). While a
    /// layout pass runs, flags clear under the walk's feet, so walks neither
    /// stamp nor stop early.
    pub(super) fn commit_needs_layout(
        &mut self,
        tree: &mut RenderTree,
        id: RenderId,
        on_invalidated: &mut dyn FnMut(RenderId),
    ) -> bool {
        let epoch = if self.is_laying_out {
            0
        } else {
            self.layout_walk_epoch
        };
        let mut current = id;
        loop {
            // Snapshot the per-node decision under a short-lived borrow so
            // we can release before stepping to the parent in the next
            // iteration.
            let step = {
                // Read before `node` borrows the tree mutably.
                let parent = tree.parent(current);
                let Some(node) = tree.get_mut(current) else {
                    // Stale reference (e.g. node removed mid-frame). Stop.
                    return false;
                };
                if current == id {
                    self.invalidate_layout_premise();
                }
                if epoch != 0 && node.links().layout_walk() == epoch {
                    #[cfg(debug_assertions)]
                    self.debug_assert_walk_settled(tree, current, epoch);
                    return self.blocked_layout.take().is_some();
                }
                node.mark_layout_flag();
                self.layout_mark_steps = self.layout_mark_steps.saturating_add(1);
                on_invalidated(current);
                // A non-empty layout cache means an
                // ANCESTOR's layout consumed this node's intrinsics/dry
                // layout/baseline, so the invalidation must reach that
                // ancestor: keep walking past a relayout boundary (the
                // boundary only isolates constraint-driven layout, not
                // intrinsic queries). Each ancestor visited clears its own
                // cache the same way, so the escalation chains exactly as
                // far as the cached dependencies go and no further.
                let had_cached_queries = node.clear_layout_cache();
                if epoch != 0 {
                    node.links_mut().set_layout_walk(epoch);
                }
                let is_boundary =
                    (node.is_relayout_boundary() && !had_cached_queries) || parent.is_none();
                let depth = node.depth() as usize;
                (is_boundary, depth, parent)
            };
            let (is_boundary, depth, parent) = step;
            if is_boundary {
                // Always enqueue the boundary for this invalidation, with a
                // dedup check so multiple marks-in-same-frame don't push
                // duplicate entries.
                let resumed = self.blocked_layout.take().is_some();
                return self.dirty.needs_layout.push(DirtyNode::new(current, depth)) || resumed;
            }
            // `parent.is_none()` is folded into `is_boundary` above, so
            // reaching this branch guarantees `Some(_)`.
            current = parent.expect(
                "parent must be Some: parent.is_none() case is already handled as is_boundary",
            );
        }
    }

    /// Proves the path a walk stopped on is settled: every stamped node up
    /// from `from` still needs layout, and the first one whose parent was
    /// not passed in `epoch` — the boundary some walk ended at — is queued.
    #[cfg(debug_assertions)]
    fn debug_assert_walk_settled(&self, tree: &RenderTree, from: RenderId, epoch: u64) {
        let mut current = from;
        while let Some(node) = tree.get(current) {
            debug_assert!(
                node.needs_layout(),
                "layout walk stopped at {from:?}, but {current:?} on its stamped path no longer \
                 needs layout: a NEEDS_LAYOUT clearer did not forget the layout-walk epoch"
            );
            let Some(parent) = tree.parent(current).filter(|&parent| {
                tree.get(parent)
                    .is_some_and(|p| p.links().layout_walk() == epoch)
            }) else {
                debug_assert!(
                    self.dirty.needs_layout.contains(&current),
                    "layout walk stopped at {from:?}, but the boundary {current:?} its path \
                     ended at is no longer queued"
                );
                return;
            };
            current = parent;
        }
    }

    /// Forgets every layout-walk stamp: the next mark on any node walks its
    /// whole path again. Once the epoch counter is exhausted, walks stop
    /// stamping for good rather than reuse an old epoch.
    pub(super) fn forget_layout_walks(&mut self) {
        if self.layout_walk_epoch != 0 {
            self.layout_walk_epoch = self.layout_walk_epoch.checked_add(1).unwrap_or(0);
        }
    }

    // =========================================================================
    // mark_needs_paint — the repaint-boundary-walking dirty enqueue
    // =========================================================================

    /// Marks a node as needing paint and schedules the nearest established
    /// repaint boundary.
    ///
    /// Every visited node receives `NEEDS_PAINT`. The walk stops at the first
    /// node that is both a repaint boundary now and was one during the previous
    /// successful paint. A newly-created boundary has no retained layer yet, so
    /// invalidation continues to its parent; the existing ancestor boundary
    /// must repaint once to install it. A parentless node is the final paint
    /// root regardless of its boundary flag.
    ///
    /// This is the canonical paint invalidation path. Callers must not enqueue
    /// an arbitrary dirty render object: doing so loses the isolation contract
    /// that retained layer reuse depends on.
    pub(super) fn mark_needs_paint(&mut self, tree: &RenderTree, id: RenderId) {
        if self.commit_needs_paint(tree, id) {
            self.notify_visual_update();
        }
    }

    /// Complete the canonical paint walk and queue admission without callouts.
    ///
    /// `id` alone also receives `PAINT_CHANGED`, before the idempotence rule
    /// below: a node a descendant's walk already marked still has to tell
    /// the paint walk that its own paint changed (ADR-0304 §2).
    pub(super) fn commit_needs_paint(&mut self, tree: &RenderTree, id: RenderId) -> bool {
        if let Some(node) = tree.get(id) {
            node.mark_paint_changed();
        }
        let mut current = id;
        loop {
            let Some(node) = tree.get(current) else {
                return false;
            };

            // Idempotence rule: an already-dirty node proves that
            // an earlier walk has marked or reached the same paint owner.
            // Initial attachment uses `schedule_initial_paint` because fresh
            // RenderState deliberately starts dirty.
            if node.needs_paint() {
                return false;
            }
            node.mark_paint_flag();
            let parent = tree.parent(current);
            let owns_retained_layer =
                node.is_repaint_boundary_flag() && node.was_repaint_boundary();

            if owns_retained_layer || parent.is_none() {
                // Upgrades any composited-layer update already queued for this
                // boundary, in place, rather than withdrawing a separate
                // record — see `PaintQueue::enqueue`. A repaint subsumes an
                // update, and expressing that as a join on one entry is what
                // makes it hold no matter which mark arrived first or whether a
                // pass failed in between.
                return self.enqueue_paint(current, node.depth() as usize, PaintKind::Repaint);
            }

            current = parent
                .expect("parent must be Some: parentless nodes are scheduled in the branch above");
        }
    }

    // =========================================================================
    // Low-level enqueue + wake — one per dirty list
    // =========================================================================

    /// Adds a node to the layout dirty list.
    ///
    /// Routes into `mid_layout_marks.needs_layout` when `is_laying_out`
    /// is true (mid-phase routing); otherwise into `dirty.needs_layout`.
    /// Fires the wake only on a new entry.
    pub(super) fn add_node_needing_layout(&mut self, node_id: RenderId, depth: usize) {
        if self.commit_node_needing_layout(node_id, depth) {
            self.notify_visual_update();
        }
    }

    /// Commits `node_id` into the active layout dirty queue without firing
    /// `notify_visual_update`, returning `true` when new work was queued.
    pub(super) fn commit_node_needing_layout(&mut self, node_id: RenderId, depth: usize) -> bool {
        self.invalidate_layout_premise();
        let resumed = self.blocked_layout.take().is_some();
        let target = if self.is_laying_out {
            &mut self.mid_layout_marks.needs_layout
        } else {
            &mut self.dirty.needs_layout
        };
        target.push(DirtyNode::new(node_id, depth)) || resumed
    }

    /// Commits initial paint for `node_id` without firing `notify_visual_update`.
    pub(super) fn commit_initial_paint(&mut self, node_id: RenderId, depth: usize) -> bool {
        self.enqueue_paint(node_id, depth, PaintKind::Repaint)
    }

    /// Schedules a render object that is already known to own the paint output
    /// being invalidated.
    ///
    /// Routes into `mid_layout_marks.needs_paint` when `is_painting`
    /// is true; otherwise into `dirty.needs_paint`.
    /// Fires the wake only on a new entry.
    ///
    /// This primitive deliberately does not walk the render tree. It is used
    /// only for initial attachment, before a node can have an established
    /// retained layer, and by scheduler-level tests. Runtime invalidation goes
    /// through [`Self::mark_needs_paint`].
    pub(super) fn schedule_paint_boundary(&mut self, node_id: RenderId, depth: usize) {
        if self.enqueue_paint(node_id, depth, PaintKind::Repaint) {
            self.notify_visual_update();
        }
    }

    /// The ONE place a paint-queue entry is written.
    ///
    /// Routing comes FIRST, and the cross-queue join is deferred to
    /// [`PaintQueue::append`](super::dirty::PaintQueue::append). While a pass
    /// is running every mark goes to the
    /// side queue, even for a boundary already in the main one.
    ///
    /// The obvious-looking alternative — find the id in either queue and
    /// upgrade it in place — is the one that loses work, which is why it is
    /// named here rather than left to be rediscovered: an upgrade written to
    /// the main queue during a pass is invisible to that pass, and
    /// `clear_paint_queue` then deletes it before `exit_phase` drains the side
    /// queue.
    ///
    /// `PaintQueue::enqueue` never downgrades, so callers do not need to check
    /// what is already there — a repaint wins whatever order the marks arrive
    /// in, which is what makes the whole ordering family a non-issue rather
    /// than a set of guards.
    fn enqueue_paint(&mut self, node_id: RenderId, depth: usize, kind: PaintKind) -> bool {
        if self.is_painting {
            // ALWAYS the side queue while a pass is running, even when the id
            // is already in the main one. The running pass snapshotted its
            // dispositions before the walk, so an upgrade written to the main
            // queue cannot affect it — and `run_paint` ends with
            // `clear_paint_queue`, which would then discard that upgrade before
            // `exit_phase` drains the side queue. The mark would be lost
            // outright: the boundary grafts this frame and is not queued the
            // next.
            //
            // Routing here defers the join to `PaintQueue::append`, which
            // upgrades on collision precisely so a repaint raised mid-paint
            // survives being merged into whatever the main queue holds.
            return self
                .mid_layout_marks
                .needs_paint
                .enqueue(node_id, depth, kind);
        }
        // Outside a pass, raise the kind wherever the id already lives — the
        // side queue can still hold entries a previous pass left for the drain.
        if self.dirty.needs_paint.contains(&node_id) {
            self.dirty.needs_paint.enqueue(node_id, depth, kind);
            return false;
        }
        if self.mid_layout_marks.needs_paint.contains(&node_id) {
            self.mid_layout_marks
                .needs_paint
                .enqueue(node_id, depth, kind);
            return false;
        }
        self.dirty.needs_paint.enqueue(node_id, depth, kind)
    }

    /// Marks a node's own composited-layer properties dirty without dirtying
    /// anything for paint.
    ///
    /// This is the cheap arm of the paint phase: the node's alpha or transform
    /// changed, but nothing it or its children painted did, so the enclosing
    /// repaint boundary can replay its retained output and have just this
    /// node's effect layers rebuilt on the way through.
    ///
    /// Two cases refuse the shortcut:
    ///
    /// - **Paint wins.** A node already needing paint, or already carrying this
    ///   flag, returns immediately. A repaint
    ///   rebuilds the layer from current properties anyway, so an update on top
    ///   of it would be redundant work; and letting the update mark run would
    ///   enqueue a second, weaker entry for a node the walk is going to repaint.
    ///   Efficiency rather than correctness: `run_paint` filters a
    ///   boundary that needs paint out of the update set regardless, so a
    ///   mutation removing this line changes no output — it only lets pointless
    ///   marks through.
    /// - **No retained output, no shortcut.** If no ancestor boundary owns
    ///   output to patch, this degrades to [`Self::mark_needs_paint`]. The flag
    ///   is still left set, so a boundary that gains
    ///   retained output later can serve the node without a fresh mark.
    ///
    /// Unlike `mark_needs_paint` this does **not** flag the nodes it walks
    /// past: the whole point is that they are not dirty. It only finds the
    /// boundary that owns the retained output and enqueues THAT, unflagged, so
    /// `run_paint` reaches it and can tell an update-only entry from a repaint
    /// by asking each queued node whether it needs paint.
    ///
    /// Enters no user code and wakes nobody: `true` asks the caller for the wake.
    pub(super) fn commit_needs_composited_layer_update(
        &mut self,
        tree: &RenderTree,
        id: RenderId,
    ) -> bool {
        let Some(node) = tree.get(id) else {
            return false;
        };
        if node.needs_paint() || node.needs_composited_layer_update() {
            return false;
        }
        node.mark_composited_layer_update_flag();

        // Find the boundary whose retained output contains this node. Same
        // `owns_retained_layer` predicate `mark_needs_paint` stops at, for the
        // same reason: a boundary that has not painted as one yet has nothing
        // to patch.
        //
        // `was_repaint_boundary` is parity and efficiency here rather than
        // correctness — a boundary queued without retained output finds no
        // capture and repaints, which is the same outcome by a longer route, so
        // a mutation dropping it changes no output. It stays because stopping
        // the walk at a boundary that cannot serve the request is the rule the
        // sibling `mark_needs_paint` already follows.
        let mut current = id;
        loop {
            let Some(node) = tree.get(current) else {
                return false;
            };
            if node.is_repaint_boundary_flag() && node.was_repaint_boundary() {
                // The requester is recorded in the entry, not just the fact
                // that the boundary has work. A node whose effect layers did
                // not exist when the boundary was captured has no slot to
                // patch, and a patch pass walking only existing slots cannot
                // see it — it would graft the old output and silently drop the
                // request. Knowing the targets lets the graft refuse instead.
                //
                // No "is a repaint already queued" guard is needed: the queue
                // never downgrades, so an entry that is already `Repaint` stays
                // one whatever order the marks arrive in — including a mark
                // that arrives AFTER a pass failed partway, which is where
                // every flag-based version of this guard went blind.
                let depth = node.depth() as usize;
                return self.enqueue_paint(current, depth, PaintKind::LayerUpdate(smallvec![id]));
            }
            let Some(parent) = tree.parent(current) else {
                // The paint root, and it is not a repaint boundary: there is no
                // retained output to patch, so this is served by repainting.
                return self.commit_needs_paint(tree, id);
            };
            current = parent;
        }
    }

    /// Marks compositing bits dirty and schedules the node responsible for the
    /// update, preserving repaint-boundary transition behavior.
    ///
    /// Established boundaries stop at themselves, introduced or removed
    /// boundaries walk through non-boundary ancestors, and a boundary parent
    /// leaves its child as the responsible queued root.
    pub(super) fn mark_needs_compositing_bits_update(
        &mut self,
        tree: &RenderTree,
        node_id: RenderId,
    ) {
        if self.commit_needs_compositing_bits_update(tree, node_id) {
            self.notify_visual_update();
        }
    }

    /// Commit the compositing walk and its responsible queue root before waking.
    pub(super) fn commit_needs_compositing_bits_update(
        &mut self,
        tree: &RenderTree,
        node_id: RenderId,
    ) -> bool {
        let mut current = node_id;
        loop {
            let Some(node) = tree.get(current) else {
                return false;
            };
            if node.needs_compositing_bits_update() {
                return false;
            }
            node.mark_needs_compositing_bits_update();

            let Some(parent_id) = tree.parent(current) else {
                return self.schedule_compositing_root(current, node.depth() as usize);
            };
            let Some(parent) = tree.get(parent_id) else {
                return self.schedule_compositing_root(current, node.depth() as usize);
            };
            if parent.needs_compositing_bits_update() {
                return false;
            }
            if (!node.was_repaint_boundary() || !node.is_repaint_boundary_flag())
                && !parent.is_repaint_boundary_flag()
            {
                current = parent_id;
                continue;
            }

            return self.schedule_compositing_root(current, node.depth() as usize);
        }
    }

    fn schedule_compositing_root(&mut self, node_id: RenderId, depth: usize) -> bool {
        let target = if self.is_laying_out {
            &mut self.mid_layout_marks.needs_compositing
        } else {
            &mut self.dirty.needs_compositing
        };
        target.push(DirtyNode::new(node_id, depth))
    }

    /// Adds a node to the semantics dirty list.
    ///
    /// Routes via `is_assembling_semantics`. Fires the wake on a new entry only.
    pub(super) fn add_node_needing_semantics(&mut self, node_id: RenderId, depth: usize) {
        if self.commit_node_needing_semantics(node_id, depth) {
            self.notify_visual_update();
        }
    }

    /// Admit semantics work without invoking the presentation wake.
    pub(super) fn commit_node_needing_semantics(
        &mut self,
        node_id: RenderId,
        depth: usize,
    ) -> bool {
        let target = if self.is_assembling_semantics {
            &mut self.mid_layout_marks.needs_semantics
        } else {
            &mut self.dirty.needs_semantics
        };
        target.push(DirtyNode::new(node_id, depth))
    }

    /// Admit a semantics placement mark (a transform or a translation moved
    /// the node's subtree) without invoking the presentation wake. Routes by
    /// phase the way [`Self::commit_node_needing_semantics`] does.
    pub(super) fn commit_node_needing_semantics_geometry(
        &mut self,
        node_id: RenderId,
        depth: usize,
    ) -> bool {
        let target = if self.is_assembling_semantics {
            &mut self.mid_layout_marks.needs_semantics_geometry
        } else {
            &mut self.dirty.needs_semantics_geometry
        };
        target.push(DirtyNode::new(node_id, depth))
    }

    pub(super) fn notify_visual_update(&self) {
        let wake = self.notifier.visual_update();
        wake.notify();
    }

    // =========================================================================
    // Mid-marks drain
    // =========================================================================

    /// Drains the mid-phase side queue into the active `dirty` set.
    ///
    /// Called by [`Self::exit_phase`] at the end of every phase (success and
    /// error paths alike). Also available for external callers that need to
    /// drain mid-marks between phase invocations without going through the full
    /// phase-exit flow (e.g., the `PipelineOwner::drain_mid_layout_marks` API
    /// used by `flui-app` and integration tests).
    ///
    /// Returns the total entries moved across every set (informational).
    ///
    /// Capacity-preserving: `DirtySet::append` drains the source but keeps its
    /// allocation for the next frame.
    #[must_use]
    pub(super) fn drain_mid_marks(&mut self) -> usize {
        let drained = self.mid_layout_marks.total();
        self.dirty
            .needs_layout
            .append(&mut self.mid_layout_marks.needs_layout);
        self.dirty
            .needs_compositing
            .append(&mut self.mid_layout_marks.needs_compositing);
        self.dirty
            .needs_paint
            .append(&mut self.mid_layout_marks.needs_paint);
        self.dirty
            .needs_semantics
            .append(&mut self.mid_layout_marks.needs_semantics);
        self.dirty
            .needs_semantics_geometry
            .append(&mut self.mid_layout_marks.needs_semantics_geometry);
        drained
    }

    // =========================================================================
    // Eviction and bulk clear
    // =========================================================================

    /// Evicts all entries for `removed_ids` from both `dirty` and
    /// `mid_layout_marks`. Called by `remove_render_object` before the slab
    /// slots are freed so no phase walks a freed id.
    pub(super) fn evict(&mut self, removed_ids: &FxHashSet<RenderId>) {
        self.forget_layout_walks();
        self.dirty.evict(removed_ids);
        self.mid_layout_marks.evict(removed_ids);
        if self
            .blocked_layout
            .is_some_and(|id| removed_ids.contains(&id))
        {
            self.blocked_layout = None;
        }
    }

    /// Clears all dirty work without processing it. Use with caution.
    pub(super) fn clear_all(&mut self) {
        self.forget_layout_walks();
        self.dirty.clear();
        self.mid_layout_marks.clear();
        self.blocked_layout = None;
    }

    // =========================================================================
    // Counts / predicates
    // =========================================================================

    /// Returns the total number of entries in `dirty` (excluding mid-marks).
    #[inline]
    pub(super) fn dirty_node_count(&self) -> usize {
        self.dirty.needs_layout.len()
            + self.dirty.needs_compositing.len()
            + self.dirty.needs_paint.len()
            + self.dirty.needs_semantics.len()
            + self.dirty.needs_semantics_geometry.len()
    }

    /// Returns `true` when `dirty` has at least one entry in any queue.
    #[inline]
    pub(super) fn has_dirty_nodes(&self) -> bool {
        !self.dirty.needs_layout.is_empty()
            || !self.dirty.needs_compositing.is_empty()
            || !self.dirty.needs_paint.is_empty()
            || !self.dirty.needs_semantics.is_empty()
            || !self.dirty.needs_semantics_geometry.is_empty()
    }

    /// Returns `true` when any mid-phase marks are pending drain.
    #[cfg(test)]
    #[inline]
    pub(super) fn has_mid_marks(&self) -> bool {
        self.mid_layout_marks.any()
    }

    /// Returns `true` when `id` is currently queued in `dirty.needs_layout`.
    #[cfg(test)]
    #[inline]
    pub(super) fn has_layout_queued(&self, id: RenderId) -> bool {
        self.dirty.needs_layout.iter().any(|entry| entry.id == id)
    }

    // =========================================================================
    // Per-queue counts (for Debug impl and span fields)
    // =========================================================================

    /// Returns the number of entries in the layout dirty queue.
    #[inline]
    pub(super) fn layout_queue_len(&self) -> usize {
        self.dirty.needs_layout.len()
    }

    /// Returns the number of entries in the paint dirty queue.
    #[inline]
    pub(super) fn paint_queue_len(&self) -> usize {
        self.dirty.needs_paint.len()
    }

    /// Returns the number of entries in the compositing dirty queue.
    #[inline]
    pub(super) fn compositing_queue_len(&self) -> usize {
        self.dirty.needs_compositing.len()
    }

    /// Returns the number of entries in the semantics dirty queue.
    #[inline]
    pub(super) fn semantics_queue_len(&self) -> usize {
        self.dirty.needs_semantics.len()
    }

    // =========================================================================
    // Phase-flag accessors
    // =========================================================================

    /// Returns whether the layout phase is currently active.
    #[inline]
    pub(super) fn is_laying_out(&self) -> bool {
        self.is_laying_out
    }

    /// Returns whether the paint phase is currently active.
    #[inline]
    pub(super) fn is_painting(&self) -> bool {
        self.is_painting
    }

    /// Returns whether the semantics phase is currently active.
    #[inline]
    pub(super) fn is_assembling_semantics(&self) -> bool {
        self.is_assembling_semantics
    }

    /// Returns whether any pipeline phase is currently active.
    #[inline]
    pub(super) fn is_in_any_phase(&self) -> bool {
        self.is_laying_out || self.is_painting || self.is_assembling_semantics
    }

    // =========================================================================
    // Querying phase work (predicates — for outer while/if conditions)
    // =========================================================================

    /// Returns `true` when the layout queue has at least one entry.
    #[inline]
    pub(super) fn has_layout_work(&self) -> bool {
        !self.dirty.needs_layout.is_empty()
    }

    /// Returns `true` when the compositing queue has at least one entry.
    #[inline]
    pub(super) fn has_compositing_work(&self) -> bool {
        !self.dirty.needs_compositing.is_empty()
    }

    /// Returns `true` when the paint queue has at least one entry.
    #[inline]
    pub(super) fn has_paint_work(&self) -> bool {
        !self.dirty.needs_paint.is_empty()
    }

    // =========================================================================
    // Batch-take methods (sort + drain into a reused Vec)
    // =========================================================================

    /// Drains the layout queue shallow-first into the tracker's reused batch
    /// buffer; hand it back with [`Self::recycle_layout_batch`].
    ///
    /// Each entry is re-keyed from the node's depth now: a mark records the
    /// depth at mark time, and an adoption between mark and flush moves the
    /// node. Entries whose node is gone keep their recorded depth.
    ///
    /// After this call the layout queue is empty; new marks made during
    /// the iteration (routed to `mid_layout_marks` while
    /// `is_laying_out` is true) are drained back by
    /// [`Self::exit_phase`] so the outer `while has_layout_work()`
    /// loop picks them up in the next iteration.
    pub(super) fn take_layout_batch_shallow_first(&mut self, tree: &RenderTree) -> Vec<DirtyNode> {
        self.forget_layout_walks();
        let mut batch = std::mem::take(&mut self.layout_batch);
        batch.clear();
        batch.extend(self.dirty.needs_layout.drain().map(|entry| {
            tree.get(entry.id).map_or(entry, |node| {
                DirtyNode::new(entry.id, usize::from(node.depth()))
            })
        }));
        batch.sort_unstable_by_key(|entry| entry.depth);
        self.layout_drained_total += batch.len() as u64;
        batch
    }

    /// Returns a batch taken by [`Self::take_layout_batch_shallow_first`] so
    /// its allocation serves the next pass.
    pub(super) fn recycle_layout_batch(&mut self, batch: Vec<DirtyNode>) {
        self.layout_batch = batch;
    }

    /// Retains an aborted batch. Authored rejection waits for changed input;
    /// stale measurement remains runnable against input already accepted.
    pub(super) fn retain_layout_batch(&mut self, batch: &[DirtyNode], wait_for_input: bool) {
        for &node in batch {
            self.dirty.needs_layout.push(node);
        }
        self.blocked_layout = if wait_for_input {
            batch.first().map(|node| node.id)
        } else {
            None
        };
    }

    /// Pending work remains observable, but unchanged rejected input is not runnable.
    pub(super) fn layout_waits_for_input(&self) -> bool {
        self.blocked_layout.is_some()
    }

    pub(super) fn layout_stamp(&self) -> LayoutStamp {
        self.layout_stamp
    }

    pub(super) fn invalidate_layout_premise(&mut self) {
        self.layout_stamp.advance();
    }

    /// Resume existing debt after readiness, without admitting new authored input.
    pub(super) fn resume_retained_layout(&mut self) {
        self.blocked_layout = None;
    }

    /// Retain queued layout without repeatedly measuring unavailable input.
    pub(super) fn defer_layout_until_input(&mut self) {
        self.blocked_layout = self
            .dirty
            .needs_layout
            .as_slice()
            .first()
            .map(|node| node.id);
    }

    /// Dirty layout entries drained by every `run_layout` so far.
    pub(super) fn layout_drained_total(&self) -> u64 {
        self.layout_drained_total
    }

    /// Nodes the layout-invalidation walks have marked so far.
    pub(super) fn layout_mark_steps(&self) -> u64 {
        self.layout_mark_steps
    }

    // =========================================================================
    // Sort-in-place + slice accessors (for compositing / paint / semantics)
    // =========================================================================

    /// Sorts the compositing queue shallow-first.
    ///
    /// Call before borrowing the queue as a slice via
    /// [`Self::compositing_queue_as_slice`]. Two-step idiom because the
    /// compositing walk iterates a shared slice while deferring mutations
    /// — sort cannot happen mid-iteration.
    pub(super) fn sort_compositing_shallow_first(&mut self) {
        self.dirty.needs_compositing.sort_shallow_first();
    }

    /// Returns a shared slice of the compositing queue.
    ///
    /// Call after [`Self::sort_compositing_shallow_first`]. The slice is
    /// valid until the next `&mut self` operation on this tracker.
    #[inline]
    pub(super) fn compositing_queue_as_slice(&self) -> &[DirtyNode] {
        self.dirty.needs_compositing.as_slice()
    }

    /// Removes entries from the paint queue whose id is in `remove_ids`, and
    /// withdraws any composited-layer-update classification they carried.
    ///
    /// Used by the compositing walk's lost-boundary branch: a node that
    /// was a repaint boundary is removed from the paint queue (the old
    /// boundary-targeted entry) and re-enqueued at its new depth.
    ///
    /// The update record has to go with it. It addresses retained output the
    /// node no longer owns, and the re-enqueue that follows walks PAST the node
    /// to an ancestor boundary — so `mark_needs_paint`'s own withdrawal clears
    /// the ancestor's record, never this one. Leaving it behind puts the node
    /// in both classifications at once, which is the state `run_paint` asserts
    /// against and, worse, the one a failed pass turns into a lost repaint.
    pub(super) fn retain_paint_queue(&mut self, remove_ids: &rustc_hash::FxHashSet<RenderId>) {
        self.dirty.needs_paint.retain_not_in(remove_ids);
    }

    /// Clears the compositing queue without processing it.
    ///
    /// Retains the Vec's backing capacity for the next frame.
    #[inline]
    pub(super) fn clear_compositing_queue(&mut self) {
        self.dirty.needs_compositing.clear();
    }

    /// Sorts the paint queue deep-first.
    ///
    /// Deepest-first ordering (leaves before ancestors) means boundary
    /// children emit their layers before
    /// ancestor compositing decisions are resolved.
    pub(super) fn sort_paint_deep_first(&mut self) {
        self.dirty.needs_paint.sort_deep_first();
    }

    /// Clears the paint queue without processing it.
    ///
    /// Retains the Vec's backing capacity for the next frame.
    #[inline]
    pub(super) fn clear_paint_queue(&mut self) {
        self.dirty.needs_paint.clear();
    }

    /// Sorts the semantics queue shallow-first.
    ///
    /// Roots dispatch before their descendants so a parent's config is
    /// assembled before children fold into it.
    pub(super) fn sort_semantics_shallow_first(&mut self) {
        self.dirty.needs_semantics.sort_shallow_first();
        self.dirty.needs_semantics_geometry.sort_shallow_first();
    }

    /// Clears the semantics queue without processing it.
    ///
    /// Retains the Vec's backing capacity for the next frame.
    #[inline]
    pub(super) fn clear_semantics_queue(&mut self) {
        self.dirty.needs_semantics.clear();
        self.dirty.needs_semantics_geometry.clear();
    }

    // =========================================================================
    // Slice accessors (thin views onto dirty sets)
    // =========================================================================

    /// Returns the nodes needing layout.
    #[cfg(any(test, feature = "testing"))]
    #[inline]
    pub(super) fn nodes_needing_layout(&self) -> &[DirtyNode] {
        self.dirty.needs_layout.as_slice()
    }

    /// Returns the nodes needing paint.
    #[inline]
    pub(super) fn nodes_needing_paint(&self) -> &[PaintEntry] {
        self.dirty.needs_paint.as_slice()
    }

    /// Returns the nodes needing compositing bits update.
    #[cfg(any(test, feature = "testing"))]
    #[inline]
    pub(super) fn nodes_needing_compositing_bits_update(&self) -> &[DirtyNode] {
        self.dirty.needs_compositing.as_slice()
    }

    /// Returns the nodes needing semantics update.
    #[inline]
    pub(super) fn nodes_needing_semantics(&self) -> &[DirtyNode] {
        self.dirty.needs_semantics.as_slice()
    }

    /// Returns the nodes whose subtree's semantics only moved.
    #[inline]
    pub(super) fn nodes_needing_semantics_geometry(&self) -> &[DirtyNode] {
        self.dirty.needs_semantics_geometry.as_slice()
    }

    // =========================================================================
    // Test-only construction helpers
    // =========================================================================

    /// Constructs a `(DirtyTracker, RenderTree)` pair for unit tests.
    ///
    /// The notifier has no callbacks set — use
    /// [`Self::new_test_pair_with_wake_counter`] to wire a wake counter.
    #[cfg(test)]
    pub(crate) fn new_test_pair() -> (Self, RenderTree) {
        (Self::new(SharedNotifier::default()), RenderTree::new())
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {

    // Scheduler routing matrix: mid-paint repaint survival and mid-phase layout marks.
    #[test]
    fn scheduler_routing_matrix() {
        let cases: &[(&str, fn())] = &[
            (
                "a_repaint_raised_mid_paint_survives_a_boundary_already_queued_as_an_update",
                a_repaint_raised_mid_paint_survives_a_boundary_already_queued_as_an_update,
            ),
            (
                "mid_phase_layout_marks_route_to_side_queue_then_drain_back",
                mid_phase_layout_marks_route_to_side_queue_then_drain_back,
            ),
            (
                "exhausted_layout_premise_keeps_work_deliverable",
                exhausted_layout_premise_keeps_work_deliverable,
            ),
            (
                "eviction_drops_exactly_the_removed_nodes_whichever_side_is_smaller",
                eviction_drops_exactly_the_removed_nodes_whichever_side_is_smaller,
            ),
            (
                "released_room_keeps_queued_work_and_waits_out_a_running_phase",
                released_room_keeps_queued_work_and_waits_out_a_running_phase,
            ),
        ];
        for &(name, case) in cases {
            if let Err(payload) = std::panic::catch_unwind(case) {
                eprintln!("matrix case `{name}` failed");
                std::panic::resume_unwind(payload);
            }
        }
    }

    // A mount queues every node once and leaves its queues that wide; a
    // release gives the room back, keeps what is still queued, and waits for
    // a running phase to finish iterating.
    fn released_room_keeps_queued_work_and_waits_out_a_running_phase() {
        use flui_foundation::RenderId;
        let (mut tracker, tree) = super::DirtyTracker::new_test_pair();
        // Marks made while layout runs go to the side queue and grow it too.
        tracker.enter_phase(super::PhaseKind::Layout);
        for raw in 1..=2_000 {
            tracker.add_node_needing_layout(RenderId::new(raw), 0);
        }
        let _ = tracker.exit_phase(super::PhaseKind::Layout);
        let batch = tracker.take_layout_batch_shallow_first(&tree);
        tracker.recycle_layout_batch(batch);
        for raw in 1..=1_000 {
            tracker.add_node_needing_layout(RenderId::new(raw), 0);
        }
        let side = tracker.mid_layout_marks.room_bytes();
        let batch_room = tracker.layout_batch.capacity() * std::mem::size_of::<super::DirtyNode>();
        assert!(side > 0 && batch_room > 0);
        assert_eq!(
            tracker.room_bytes(),
            tracker.dirty.room_bytes() + side + batch_room,
            "the room counts the queues, the side queue and the batch"
        );
        let batch = tracker.take_layout_batch_shallow_first(&tree);
        tracker.recycle_layout_batch(batch);
        let kept = RenderId::new(7);
        tracker.add_node_needing_layout(kept, 0);
        let grown = tracker.room_bytes();

        for phase in [
            super::PhaseKind::Layout,
            super::PhaseKind::Paint,
            super::PhaseKind::Semantics,
        ] {
            tracker.enter_phase(phase);
            tracker.release_room();
            assert_eq!(
                tracker.room_bytes(),
                grown,
                "a running phase keeps the room it iterates"
            );
            let _ = tracker.exit_phase(phase);
        }

        tracker.release_room();
        assert_eq!(
            tracker.mid_layout_marks.room_bytes(),
            0,
            "the side queue too"
        );
        assert_eq!(tracker.layout_batch.capacity(), 0, "and the batch");
        assert!(
            tracker.room_bytes() * 50 < grown,
            "the burst's room is given back: {} of {grown} bytes kept",
            tracker.room_bytes()
        );
        let queued: Vec<_> = tracker
            .nodes_needing_layout()
            .iter()
            .map(|n| n.id)
            .collect();
        assert_eq!(queued, [kept], "the queued work stays");
        tracker.add_node_needing_layout(kept, 0);
        assert_eq!(
            tracker.nodes_needing_layout().len(),
            1,
            "the kept entry is still found, so a second mark adds none"
        );
        let far = RenderId::new(5_000);
        tracker.add_node_needing_layout(far, 0);
        assert_eq!(tracker.nodes_needing_layout().len(), 2, "the index regrows");
    }

    // A public consumer cannot reach the terminal counter in a finite test.
    // Only its initial stamp is seeded privately; real admission and transport
    // paths must continue delivering work while compatibility stays refused.
    fn exhausted_layout_premise_keeps_work_deliverable() {
        let (mut tracker, tree) = super::DirtyTracker::new_test_pair();
        tracker.layout_stamp = super::LayoutStamp::Tracked(u64::MAX - 1);
        let first = flui_foundation::RenderId::new(1);
        let second = flui_foundation::RenderId::new(2);
        tracker.add_node_needing_layout(first, 0);
        let last_tracked = tracker.layout_stamp();
        assert!(tracker.layout_stamp().compatible(last_tracked));
        tracker.add_node_needing_layout(first, 0);
        let exhausted = tracker.layout_stamp();
        assert!(!tracker.layout_stamp().compatible(exhausted));
        assert!(!tracker.layout_stamp().compatible(last_tracked));
        let batch = tracker.take_layout_batch_shallow_first(&tree);
        assert_eq!(
            batch.len(),
            1,
            "duplicate admission keeps one deliverable root"
        );
        tracker.retain_layout_batch(&batch, true);
        tracker.resume_retained_layout();
        assert!(!tracker.layout_waits_for_input());
        assert!(!tracker.layout_stamp().compatible(exhausted));
        tracker.add_node_needing_layout(second, 1);
        let delivered = tracker.take_layout_batch_shallow_first(&tree);
        assert_eq!(delivered.len(), 2);
        assert_eq!(delivered[0].id, first);
        assert_eq!(delivered[1].id, second);
        assert!(!tracker.layout_stamp().compatible(tracker.layout_stamp()));
    }

    /// A repaint raised mid-paint for a boundary ALREADY queued as an update
    /// must survive the pass.
    ///
    /// The trap is that the id is already in the MAIN queue, so an
    /// "upgrade wherever it lives" rule raises it there — where the running
    /// pass cannot see it (it snapshotted its dispositions before the walk) and
    /// where `clear_paint_queue` then deletes it, before `exit_phase` drains
    /// the side queue. The mark is lost outright: the boundary grafts this
    /// frame and is not queued the next.
    ///
    /// No production path marks during paint today — `run_paint` takes
    /// `&mut self` while the walk takes `&self` — so this drives the scheduler
    /// directly. `exit_phase` documents the window all the same, and this is
    /// what keeps the routing honest with that contract.
    fn a_repaint_raised_mid_paint_survives_a_boundary_already_queued_as_an_update() {
        let mut tracker = DirtyTracker::new(SharedNotifier::default());
        let boundary = RenderId::new(7);

        tracker.enqueue_paint(
            boundary,
            1,
            PaintKind::LayerUpdate(smallvec![RenderId::new(8)]),
        );
        assert!(tracker.dirty.needs_paint.contains(&boundary));

        // The pass starts, snapshots its dispositions, and a repaint arrives.
        tracker.enter_phase(PhaseKind::Paint);
        tracker.enqueue_paint(boundary, 1, PaintKind::Repaint);
        assert!(
            tracker.mid_layout_marks.needs_paint.contains(&boundary),
            "a mark raised during the pass belongs in the side queue, whatever \
             the main queue already holds for that id",
        );

        // The pass ends the way `run_paint` ends: clear, then drain.
        tracker.clear_paint_queue();
        let drained = tracker.exit_phase(PhaseKind::Paint);
        assert_eq!(drained, 1, "the side queue's one entry must drain");

        assert_eq!(
            tracker.dirty.needs_paint.kind_for_test(boundary),
            Some(PaintKind::Repaint),
            "the repaint must reach the next frame's queue; upgrading the main \
             entry instead loses it to `clear_paint_queue`",
        );
    }

    use flui_foundation::RenderId;

    use super::*;

    // =========================================================================
    // Minimal render-object stub for tree-building tests.
    //
    // Implements `RenderObject<BoxProtocol>` with a zero-size leaf layout
    // and a no-op paint — does not panic. Used to build multi-node trees via
    // `PipelineOwner::insert` / `insert_child_render_object` in the
    // mark_needs_layout boundary-walk tests.
    // =========================================================================

    // =========================================================================
    // Wake-on-mark invariant tests: queue membership and wake dispatch agree
    //
    // These tests exercise DirtyTracker directly via the (tracker, tree) pair
    // — no PipelineOwner, channel, or full Arc<RwLock> construction needed.
    // =========================================================================

    // =========================================================================
    // Mid-phase routing + drain tests
    // =========================================================================

    /// A removal evicts exactly its nodes from every dirty set, by looking
    /// each one up when it removes fewer nodes than a set holds and by one
    /// walk otherwise; the nodes that stay stay queued, and a stale
    /// generation of a queued slot evicts nothing.
    fn eviction_drops_exactly_the_removed_nodes_whichever_side_is_smaller() {
        let (mut tracker, _tree) = DirtyTracker::new_test_pair();
        let ids: Vec<RenderId> = (1..=40).map(RenderId::new).collect();
        for (depth, &id) in ids.iter().enumerate() {
            tracker.add_node_needing_layout(id, depth);
            tracker.enqueue_paint(id, depth, PaintKind::Repaint);
        }
        let queued = |tracker: &DirtyTracker| {
            let mut layout: Vec<RenderId> = tracker
                .nodes_needing_layout()
                .iter()
                .map(|node| node.id)
                .collect();
            layout.sort();
            let mut paint: Vec<RenderId> = ids
                .iter()
                .copied()
                .filter(|id| tracker.dirty.needs_paint.contains(id))
                .collect();
            paint.sort();
            (layout, paint)
        };

        // Fewer removed than queued: each is looked up, the last entry moved
        // into its place stays findable.
        let few: FxHashSet<RenderId> = [ids[0], ids[17], ids[39]].into_iter().collect();
        tracker.evict(&few);
        let kept: Vec<RenderId> = ids.iter().copied().filter(|id| !few.contains(id)).collect();
        assert_eq!(queued(&tracker), (kept.clone(), kept.clone()));
        for &id in &kept {
            assert!(
                tracker.dirty.needs_paint.kind_for_test(id).is_some(),
                "{id:?}"
            );
        }

        // A stale generation of a queued slot names another node.
        let stale = RenderId::new_gen(
            kept[0].index(),
            kept[0].generation().next().expect("a later generation"),
        );
        tracker.evict(&std::iter::once(stale).collect());
        assert_eq!(queued(&tracker), (kept.clone(), kept.clone()));

        // More removed than queued: one walk of each set.
        let many: FxHashSet<RenderId> = ids
            .iter()
            .copied()
            .skip(10)
            .chain((100..200).map(RenderId::new))
            .collect();
        tracker.evict(&many);
        let left: Vec<RenderId> = kept
            .iter()
            .copied()
            .filter(|id| !many.contains(id))
            .collect();
        assert_eq!(queued(&tracker), (left.clone(), left));
    }

    /// Direct test of the mid-phase routing → drain integration using a
    /// DirtyTracker pair directly (no PipelineOwner needed for this path).
    fn mid_phase_layout_marks_route_to_side_queue_then_drain_back() {
        let (mut tracker, _tree) = DirtyTracker::new_test_pair();

        // Before any phase flag: add goes straight to dirty.
        tracker.add_node_needing_layout(RenderId::new(1), 0);
        assert_eq!(tracker.nodes_needing_layout().len(), 1);
        assert!(!tracker.has_mid_marks());
        tracker.clear_all();

        // Simulate mid-phase by flipping the flag directly.
        tracker.is_laying_out = true;
        tracker.add_node_needing_layout(RenderId::new(1), 0);
        tracker.is_laying_out = false;

        assert_eq!(
            tracker.nodes_needing_layout().len(),
            0,
            "mid-phase add must NOT land in dirty.needs_layout",
        );
        assert!(
            tracker.has_mid_marks(),
            "mid-phase add must land in mid_layout_marks",
        );

        // Drain moves the side-queued entry back to dirty.
        let drained = tracker.drain_mid_marks();
        assert_eq!(drained, 1, "drain must report 1 entry moved");
        assert_eq!(
            tracker.nodes_needing_layout().len(),
            1,
            "drained mid-mark must land in dirty.needs_layout",
        );
        assert!(
            !tracker.has_mid_marks(),
            "mid queue must be empty post-drain"
        );
    }

    // =========================================================================
    // mark_needs_layout boundary-walk tests
    //
    // These tests need a tree with parent links, so we build one via
    // PipelineOwner's insert API. The walk logic lives in
    // DirtyTracker::mark_needs_layout; the tests exercise it through the thin
    // forwarder `owner.mark_needs_layout` and verify results on
    // `owner.scheduler.dirty`.
    // =========================================================================

    // =========================================================================
    // enter_phase / exit_phase
    // =========================================================================

    // =========================================================================
    // Eviction
    // =========================================================================

    // =========================================================================
    // Finding 2 — paint error-path mid-marks drain (intentional improvement)
    // =========================================================================
}
