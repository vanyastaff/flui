//! Layout phase implementation: the body of `FramePass<Layout>::run_layout`.

use flui_foundation::geometry::Size;
use flui_foundation::work_track::WorkKind;
use flui_foundation::{RenderId, SlotSet};

use crate::{constraints::BoxConstraints, pipeline::scheduler::PhaseKind};

use super::{PipelineOwner, poison::LayoutFailureKind, subtree_arena::SubtreeArena};
use crate::pipeline::dirty::DirtyNode;

// ============================================================================
// Layout phase: run_layout + helpers
// ============================================================================

impl PipelineOwner {
    /// Updates layout for all dirty render objects.
    ///
    /// This is phase 1 of the rendering pipeline. During layout:
    /// - Sizes and positions are calculated
    /// - Objects may dirty paint
    ///
    /// Nodes are sorted by depth (shallow first) so parents are laid out
    /// before their children.
    ///
    /// # Synchronous Child Layout
    ///
    /// The pre-acquired subtree lends each render object to its parent-driven
    /// walk. `layout_child()` lays out the child synchronously and returns its
    /// result; a rejected measurement propagates before the parent can publish
    /// dependent geometry.
    pub(super) fn flush_layout(&mut self) -> crate::error::RenderResult<()> {
        let _span =
            tracing::debug_span!(target: "flui.frame", "layout", dirty_nodes = self.scheduler.layout_queue_len(),)
                .entered();

        // Paint owed by the relayout roots is committed as each root finishes
        // and announced by one wake once the batches are back in the scheduler:
        // a wake is user code, so it runs only after the state it reports is
        // committed (ADR-0287).
        //
        // The wake goes out on every exit, an error or a panic included. When
        // the pass already failed, that failure is the first one: a wake that
        // panics after it is discarded (ADR-0281 §2).
        let has_work = self.scheduler.has_layout_work();
        // Written before the wake: a subscriber's code is no layout.
        let track = has_work.then(|| self.work_track.upgrade()).flatten();
        let pass = track
            .as_deref()
            .map(|track| track.open_pass(WorkKind::Layout, "layout pass"));
        let mut paint_queued = false;
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the layout batches' panic still lets the paint wake go out"
        )]
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_layout_batches(&mut paint_queued)
        }));
        drop(pass);
        if has_work {
            self.layout_buffers.end_pass();
        }
        if paint_queued {
            if matches!(outcome, Ok(Ok(()))) {
                self.scheduler.notify_visual_update();
            } else {
                flui_foundation::panic::FirstPanic::new()
                    .contain(|| self.scheduler.notify_visual_update());
            }
        }
        match outcome {
            Ok(result) => result,
            Err(payload) => std::panic::resume_unwind(payload),
        }
    }

    /// Runs layout batches until no layout work is left, handing each batch
    /// back to the scheduler however its pass ends.
    fn run_layout_batches(&mut self, paint_queued: &mut bool) -> crate::error::RenderResult<()> {
        // While loop to handle nodes added during layout
        while self.scheduler.has_layout_work() {
            self.scheduler.enter_phase(PhaseKind::Layout);

            // Take the dirty nodes and replace with empty set
            // This allows new nodes to be added during layout (routed
            // to mid_layout_marks; drained back at end of
            // iteration below).
            let dirty_nodes = self
                .scheduler
                .take_layout_batch_shallow_first(&self.render_tree);
            let mut origins = self.scheduler.take_layout_origins();
            if !dirty_nodes.is_empty() {
                self.counters.layout_passes += 1;
            }

            // The batch is out of the scheduler from here on. A pass that
            // stops early, with an error or with a panic out of user code (a
            // `tracing` subscriber, a render object, a wake), leaves the phase
            // and puts its unfinished entries back before the failure goes on,
            // so the retry lays out what this pass did not.
            let mut next = 0;
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0287: a layout pass's panic puts unfinished entries back first"
            )]
            let pass = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.lay_out_from_origins(&mut origins, &dirty_nodes, paint_queued);
                self.layout_batch(&dirty_nodes, &mut next, paint_queued)
            }));

            // The roots this batch laid out may have moved a line, however the
            // batch ended. The comparison contains the user code it runs.
            *paint_queued |= self.mark_readers_of_moved_lines();

            // exit_phase clears is_laying_out AND drains
            // mid_layout_marks back into `dirty` so the outer while
            // condition picks up marks routed to the side queue
            // during this iteration's `is_laying_out = true`
            // window.
            let _ = self.scheduler.exit_phase(PhaseKind::Layout);
            match pass {
                Ok(Ok(())) => self.scheduler.recycle_layout_batch(dirty_nodes),
                Ok(Err(stop)) => {
                    // `resume_at` is `next` or the entry after it: in bounds.
                    self.scheduler
                        .retain_layout_batch(&dirty_nodes[stop.resume_at..], stop.wait_for_input);
                    self.scheduler.recycle_layout_batch(dirty_nodes);
                    return Err(stop.error);
                }
                Err(payload) => {
                    // The entry the panic interrupted may have laid out before
                    // it: its layout flag is clear, so the retry skips it, and
                    // the paint its new geometry owes is committed here. An
                    // entry that never laid out (a skipped one) over-queues one
                    // repaint, the safe direction.
                    if let Some(entry) = dirty_nodes.get(next)
                        && self
                            .render_tree
                            .get(entry.id)
                            .is_some_and(|node| !node.needs_layout())
                    {
                        *paint_queued |= self
                            .scheduler
                            .commit_needs_paint(&self.render_tree, entry.id);
                    }
                    self.scheduler
                        .retain_layout_batch(&dirty_nodes[next..], false);
                    self.scheduler.recycle_layout_batch(dirty_nodes);
                    std::panic::resume_unwind(payload)
                }
            }
        }

        Ok(())
    }

    /// Lays out one batch of relayout roots, shallow-first.
    ///
    /// `next` stays at the first entry not yet finished, so a pass that stops
    /// early leaves the rest of the batch for [`Self::run_layout_batches`] to
    /// retain. Every new paint queue entry sets `paint_queued`, and so does a
    /// layout mark a recovery leaves above its root, which a later batch of
    /// the same flush serves.
    fn layout_batch(
        &mut self,
        dirty_nodes: &[DirtyNode],
        next: &mut usize,
        paint_queued: &mut bool,
    ) -> Result<(), BatchStop> {
        tracing::debug!(
            "run_layout: sorted order (shallow-first) = {:?}",
            dirty_nodes
                .iter()
                .map(|n| (n.id, n.depth))
                .collect::<Vec<_>>()
        );

        // Process each dirty node.
        //
        // layout_dirty_root replaces the legacy
        // layout_node_with_children no-op recursion. Each dirty
        // entry is laid out via the leased walk, whose frames refuse
        // a layout cycle. Constraints come from
        // cached state (post-frame-1) OR the binding-set
        // root_constraints (frame-1 root).
        for (index, dirty_node) in dirty_nodes.iter().enumerate() {
            *next = index;

            // Layout-poison backstop: a poisoned node that still
            // landed in the dirty queue (queue pushes do not lift
            // poison; the mark_needs_layout walk and a reassemble do) is
            // skipped.  Clearing NEEDS_LAYOUT here too keeps paint
            // from treating the node as perpetually mid-layout.
            if self.layout_poison.is_poisoned(dirty_node.id) {
                if let Some(node) = self.render_tree.get(dirty_node.id) {
                    node.clear_needs_layout();
                }
                tracing::trace!(
                    id = %dirty_node.id,
                    "run_layout: skipping layout-poisoned dirty entry",
                );
                continue;
            }

            // Skip entries whose NEEDS_LAYOUT flag was already
            // cleared earlier in this iteration. Common case: a
            // parent's layout_child callback recursively lays out
            // a child whose own mark queued it, being a relayout
            // boundary. Re-laying out the child would be redundant +
            // potentially side-effectful.
            let already_clean = self
                .render_tree
                .get(dirty_node.id)
                .is_some_and(|n| !n.needs_layout());
            if already_clean {
                tracing::trace!(
                    id = %dirty_node.id,
                    "run_layout: skipping dirty-queue entry whose NEEDS_LAYOUT \
                     was already cleared this iteration",
                );
                continue;
            }

            let Some(constraints) = self.cached_or_root_constraints(dirty_node.id) else {
                // No constraints to lay out against. The two cases
                // this hits, one a bug and one routine:
                //   1. Root id with root_constraints unset — the
                //      binding should have called
                //      set_root_constraints BEFORE run_frame.
                //      set_root_constraints auto-marks root dirty
                //      when constraints land, so the next
                //      run_layout picks up the deferred work
                //      automatically.
                //   2. Non-root id with no cached constraints: a
                //      node inserted with no parent and not made
                //      the root, one that lost its parent before
                //      it was laid out, or, after a `reassemble`,
                //      which queues every node, a child its parent
                //      does not lay out. No constraints reach it
                //      until a parent lays it out, so the entry is
                //      dropped and the node keeps NEEDS_LAYOUT for
                //      that parent. A child mounted under its
                //      parent has no entry of its own
                //      (`insert_child_render_object`), so mounting
                //      an off-screen list item does not come here.
                // Case 1 stays at warn: the root having no
                // constraints is a binding bug, and a launch that
                // draws nothing is what it looks like.
                if self.root_id() == Some(dirty_node.id) {
                    tracing::warn!(
                        id = %dirty_node.id,
                        "run_layout: the root has no root_constraints; skipping its \
                         dirty entry. The binding must call set_root_constraints \
                         before run_frame (it auto-marks the root dirty)."
                    );
                } else {
                    tracing::debug!(
                        id = %dirty_node.id,
                        "run_layout: non-root dirty entry has no cached constraints \
                         because no parent has laid it out yet; it keeps \
                         NEEDS_LAYOUT until a parent's perform_layout calls \
                         ctx.layout_child for it"
                    );
                }
                continue;
            };
            // One span per relayout root, not per node: the walk below it is the root's cost.
            let root_span = tracing::trace_span!(
                target: "flui.frame",
                "layout_root",
                node = %dirty_node.id,
            )
            .entered();
            let (laid_out, reports) =
                self.layout_relayout_root(dirty_node.id, constraints, paint_queued, false);
            match laid_out {
                Ok(_) => {
                    self.layout_poison.note_success(dirty_node.id);
                }
                Err(e) => {
                    // The root's error is the walk's first failure; a poison
                    // report that panicked after it is discarded.
                    drop(reports);
                    if e.is_recoverable_layout_error() {
                        let wait_for_input = matches!(
                            e,
                            crate::RenderError::TextLayout(_) | crate::RenderError::TextContextBusy
                        );
                        return Err(BatchStop {
                            error: e,
                            resume_at: index,
                            wait_for_input,
                        });
                    }
                    let kind = LayoutFailureKind::of(&e);
                    match self.layout_poison.note_failure(
                        dirty_node.id,
                        kind,
                        Some(crate::storage::ErasedConstraints::from(constraints)),
                    ) {
                        // Re-poison after a fresh invalidation lifted
                        // the poison: the caller was already signaled
                        // on the first transition, so skip the node
                        // and let the frame complete with the
                        // healthy rest of the tree. The error is reported
                        // as a child's is, at each attempt: it may name
                        // another defect than the first did.
                        Some(false) => {
                            if let Some(node) = self.render_tree.get(dirty_node.id) {
                                node.clear_needs_layout();
                            }
                            // The failed layout may have laid out descendants
                            // before it failed: their new geometry owes a paint
                            // no later layout of this root will commit.
                            *paint_queued |= self
                                .scheduler
                                .commit_needs_paint(&self.render_tree, dirty_node.id);
                            tracing::error!(
                                id = %dirty_node.id,
                                error = ?e,
                                "layout poison re-engaged after a fresh \
                                 invalidation; the node still fails layout \
                                 and stays skipped.",
                            );
                            continue;
                        }
                        // First poison transition (Some(true)) or budget
                        // not yet exhausted (None): surface the failure —
                        // a structural break (or an exhausted retry
                        // budget) is a bug the embedder must see once.
                        // This cannot storm: once poisoned, later
                        // run_layout passes skip the node via the
                        // backstop above, so the Err is a one-frame
                        // signal rather than a perpetual frame drop.
                        //
                        // The rest of the batch goes back to the queue
                        // either way: the failed frame's retry lays out the
                        // healthy roots after this one. A root with budget
                        // left goes back with them and is attempted again; a
                        // poisoned one does not.
                        first @ (Some(true) | None) => {
                            let poisoned = first.is_some();
                            if poisoned {
                                if let Some(node) = self.render_tree.get(dirty_node.id) {
                                    node.clear_needs_layout();
                                }
                                // As above: what it laid out before failing
                                // owes a paint.
                                *paint_queued |= self
                                    .scheduler
                                    .commit_needs_paint(&self.render_tree, dirty_node.id);
                                tracing::error!(
                                    id = %dirty_node.id,
                                    ?kind,
                                    error = ?e,
                                    "layout poison engaged: dirty-root layout \
                                     failed with a structural error (or \
                                     exhausted its retry budget); the node is \
                                     skipped in later layout passes until \
                                     freshly invalidated (mark_needs_layout) or reassembled.",
                                );
                            }
                            return Err(BatchStop {
                                error: e,
                                resume_at: if poisoned { index + 1 } else { index },
                                wait_for_input: false,
                            });
                        }
                    }
                }
            }

            // A subtree that re-laid out must repaint, otherwise a
            // pure-layout invalidation (setState moving a child)
            // leaves stale pixels on screen.
            //
            // The mark must be per OBJECT, and the difference is not
            // cosmetic. `mark_needs_paint` walks UP to the nearest
            // established boundary, so marking only the relayout root
            // reaches the boundary ABOVE the subtree and never the
            // boundaries INSIDE it — which also re-laid out and whose
            // content is therefore stale. A full-tree paint descent
            // hides that; a paint pass that lets a clean boundary reuse
            // its previous layers would show the stale pixels.
            *paint_queued |= self
                .scheduler
                .commit_needs_paint(&self.render_tree, dirty_node.id);

            // A poison report that panicked goes on only now, with the root's
            // own success recorded and its paint committed. The span closes
            // after that too. Either panic leaves this entry queued, and the
            // retry skips it because its layout flag is clear.
            reports.resume();
            drop(root_span);
        }
        *next = dirty_nodes.len();
        Ok(())
    }

    /// Returns the constraints to apply when laying out `id` as a
    /// dirty root.
    ///
    /// Sourced from (in priority order):
    ///
    /// 1. The node's cached `state.constraints()` — set on the
    ///    previous frame's successful layout. This is the common
    ///    case for re-layout (constraints unchanged → cache hit
    ///    fast path inside `layout_dirty_root`).
    /// 2. The binding-set [`PipelineOwner::root_constraints`] if `id` is the
    ///    tree root (`root_id`). Used on the very first frame
    ///    before any layout has cached its own constraints.
    /// 3. Otherwise `None` — caller skips this dirty entry with a
    ///    warning (no constraints available means the parent's
    ///    perform_layout must propagate constraints first; the
    ///    dirty queue's shallow-first ordering ensures parents are
    ///    processed before children).
    fn cached_or_root_constraints(&self, id: RenderId) -> Option<BoxConstraints> {
        // The binding-set root constraints are AUTHORITATIVE for the
        // root: on resize, set_root_constraints updates them and marks
        // the root dirty — if the stale cached constraints won here,
        // the resize relayout would run at the OLD window size and the
        // newly exposed area would stay unpainted.
        if self.root_id() == Some(id)
            && let Some(root) = self.root_constraints
        {
            return Some(root);
        }
        if let Some(node) = self.render_tree.get(id)
            && let Some(entry) = node.as_box()
            && let Some(cached) = entry.state().constraints()
        {
            return Some(*cached);
        }
        if self.root_id() == Some(id) {
            return self.root_constraints;
        }
        None
    }

    /// Production disjoint-borrow layout walk.
    ///
    /// Lays out the subtree rooted at `id` with the supplied
    /// `constraints`, running `RenderObject::perform_layout_raw` of each node over the
    /// erased answers of the walk ([`crate::protocol::ErasedLayoutContext`]). Returns the
    /// root's computed `Size` on success. `run_layout` calls it for each dirty root.
    ///
    /// # Mechanism (a lease, nodes acquired on demand)
    ///
    /// 1. **Lease**: `RenderTree::lease` takes the exclusive borrow of the
    ///    tree once and lends its slots as shared (ADR-0252). Nothing is
    ///    collected or borrowed up front, so the cost of preparing a walk is
    ///    constant.
    /// 2. **Wrap**: the lease goes into a private `SubtreeArena`. The lease
    ///    resolves an id by the seal and count it carries and lends a node
    ///    only through an entry (`EnteredNode`, `storage/node_slab.rs`) that
    ///    holds the node's in-flight bit while it lives. The in-flight bit
    ///    and the parent link live in the slot headers, outside the node.
    /// 3. **Recursive walk**: a private `layout_subtree_borrowed`
    ///    helper enters one node at each call level as a `LayoutFrame`, which
    ///    refuses a cycle or an id that is not a child of the frame asking.
    ///    The leaf path delegates to
    ///    [`RenderEntry::layout_leaf_only`](crate::storage::RenderEntry::layout_leaf_only).
    ///    The non-leaf path builds the walk's driver context
    ///    ([`crate::protocol::DriverBoxLayoutContext`]) over the node's child states, with
    ///    a closure that captures `&SubtreeArena` (`!Send`, and never needs to be: it
    ///    runs on this thread) and re-enters `layout_subtree_borrowed` for
    ///    each child. `perform_layout_raw` wraps it in the typed
    ///    [`BoxLayoutContext`](crate::context::BoxLayoutContext) of the object's arity and
    ///    parent data and calls `RenderBox::perform_layout`.
    ///    Synchronous `ctx.layout_child(i, c)` calls dispatch through
    ///    the callback, recursing into the child's subtree, which the
    ///    callee enters in turn.
    /// 4. **Per-level cleanup**: on success **AND when no descendant
    ///    errored**, updates `state.set_geometry` /
    ///    `state.set_constraints`, bootstraps `IS_RELAYOUT_BOUNDARY`,
    ///    clears `NEEDS_LAYOUT`. When a descendant errored
    ///    mid-callback, geometry + constraints are still recorded but
    ///    `NEEDS_LAYOUT` stays set on the parent so the next dirty
    ///    walk re-runs the subtree — with one bound: a descendant that
    ///    exhausts the layout-poison retry budget is skipped in place
    ///    from then on (its last committed geometry stands in), and
    ///    the flags it left set are cleared by the poison bookkeeping
    ///    instead of retrying forever.
    ///
    /// # Soundness (Miri-clean)
    ///
    /// The lease holds the one `&mut RenderTree` for the walk, so no
    /// `&mut RenderTree` ever appears inside the callback chain, and each
    /// call level borrows its node only through the entry it holds. At any
    /// moment the entries live are one per active call level, plus the
    /// short entry a frame takes to seed or place a child; `enter` refuses
    /// a slot whose entry is live, so no two borrow one node. The slot
    /// pointers behind the entries, and the `unsafe` that turns them into
    /// references, are confined to `storage/node_slab.rs`; Miri checks them
    /// on the unit tests under `storage::` and `pipeline::owner`.
    ///
    /// # Error handling
    ///
    /// - **Rejected text input** propagates through typed child layout and
    ///   query results. It never supplies stand-in geometry or engages layout
    ///   poison. `run_layout` retains the failed root and unprocessed batch.
    ///
    /// - **Leaf-path panics** in user `perform_layout` → caught by
    ///   `layout_leaf_only`'s `catch_unwind`, returned as
    ///   [`crate::error::RenderError::Poisoned`].
    /// - **Non-leaf-path panics**: wrapped in
    ///   `catch_unwind` at the non-leaf `perform_layout_raw` call site,
    ///   returned as the same [`crate::error::RenderError::Poisoned`].
    ///   Symmetric with the leaf path.
    /// - **Descendant `Err` returned through the callback** → tracking
    ///   flag (a `Cell<bool>`) set; outer `perform_layout` still completes
    ///   with `Size::ZERO` for that child; outer `Ok` is returned to the
    ///   caller, BUT parent's `NEEDS_LAYOUT` is **not cleared** — unless
    ///   the failure tips the child over its layout-poison budget, in
    ///   which case the failed child (and its direct layout parent) have
    ///   the flag cleared by the poison bookkeeping below and the child
    ///   is skipped in later walks.  The child layout callback returns
    ///   a `RenderResult`, but the walk's `settle` answers a descendant
    ///   failure with an `Ok` stand-in (`Size::ZERO`) and records it in
    ///   the arena's failure sink as a `(parent, failed, kind)` triple,
    ///   which is what the poison counters consume.  A recoverable error
    ///   (`RenderError::is_recoverable_layout_error`: busy or pending
    ///   text, a text layout error, a changed viewport offset) reaches
    ///   the parent's `perform_layout` as `Err`.
    /// - **Stale tree state** (id not in tree → `NodeNotFound`; id is
    ///   present but wrong protocol → `ProtocolMismatch`).
    ///
    /// # Parent data
    ///
    /// The driver context lends each child's parent data untyped, from the child's own
    /// state. The typed context names `T::ParentData` and refuses, in a debug build, children
    /// whose parent data is of another type; the element tree refuses such a pair at attach,
    /// before any layout.
    ///
    /// # Cycle / depth safety
    ///
    /// Cycle protection:
    ///
    /// 1. Nothing is collected up front, so a cyclic `children()` edge
    ///    cannot hang or exhaust memory in a preparation phase.
    /// 2. `layout_subtree_borrowed` sets each `id`'s in-flight bit in its
    ///    slot header by entering it as a `LayoutFrame`. A `perform_layout`
    ///    body that calls `layout_child` for an ancestor id already
    ///    in flight is refused by that entry →
    ///    returns [`crate::error::RenderError::LayoutCycle`]
    ///    immediately, with no second borrow of the ancestor's node.
    ///
    /// The cycle error collapses through the layout-child callback
    /// (Size::ZERO + `descendant_error_flag`) so the parent stays
    /// `NEEDS_LAYOUT` for next-frame retry. A layout cycle is a
    /// structural failure, so the first occurrence already engages the
    /// layout poison on the re-entered node: the retry is attempted at
    /// most once per fresh external invalidation rather than every
    /// frame — predictably, never as panic/UB/hang. The user can fix the
    /// tree (remove the cyclic `add_child`) and the next invalidation
    /// lifts the poison, so the retry succeeds.
    ///
    /// Frame-cross panic safety: the `LayoutFrame`'s drop runs on
    /// every exit path including unwind from a panicking
    /// `perform_layout`. Combined with the non-leaf path's
    /// `catch_unwind` wrapper, the cycle set stays consistent across
    /// frames — a panic does not leak an in-flight id.
    ///
    /// `run_layout`'s dirty-queue iteration runs the same walk, announcing the
    /// work of a whole batch with one wake instead of one per root.
    pub(super) fn layout_dirty_root(
        &mut self,
        id: RenderId,
        constraints: BoxConstraints,
    ) -> crate::error::RenderResult<Size> {
        // The wake goes out on every exit. The first failure is the one that
        // goes on: the walk's error or panic, then a poison report's panic,
        // then the wake's; a later one is discarded (ADR-0281 §2).
        let mut queued = false;
        let mut first = flui_foundation::panic::FirstPanic::new();
        let laid_out = first
            .contain(|| self.layout_relayout_root(id, constraints, &mut queued, false))
            .map(|(laid_out, reports)| {
                first.absorb(reports);
                laid_out
            });
        if laid_out.is_some() {
            queued |= self.mark_readers_of_moved_lines();
        }
        if queued {
            first.contain(|| self.scheduler.notify_visual_update());
        }
        match laid_out {
            Some(Ok(size)) => {
                first.resume();
                Ok(size)
            }
            // Dropping `first` discards a panic that came after the error.
            Some(Err(error)) => Err(error),
            None => first
                .into_caught()
                .expect("BUG: a walk that unwound holds its panic")
                .raise(),
        }
    }

    /// [`Self::layout_dirty_root`] without its wake: a new paint or semantics
    /// queue entry sets `queued`, and the caller announces the work once.
    ///
    /// The walk's poison reports have run when this returns; a panic out of
    /// one is held in the returned [`FirstPanic`], for the caller to resume
    /// once it has recorded the dirty root's own result. A panic out of the
    /// walk itself goes on from here, after everything the walk finished is
    /// committed and the reports have run.
    ///
    /// `is_tried` says that the walk of the boundary over `id` follows where this one fails.
    ///
    /// [`FirstPanic`]: flui_foundation::panic::FirstPanic
    pub(super) fn layout_relayout_root(
        &mut self,
        id: RenderId,
        constraints: BoxConstraints,
        queued: &mut bool,
        is_tried: bool,
    ) -> (
        crate::error::RenderResult<Size>,
        flui_foundation::panic::FirstPanic,
    ) {
        // Layout clears flags and fills caches under any stamped walk path.
        self.scheduler.forget_layout_walks();
        // Whether this walk can be a recovery: the root failed before, or
        // laid out against a stand-in before. Read before the walk rewrites
        // both. A walk below a parent that stays degraded for another
        // child's sake is no recovery, and marks nothing above its root.
        let was_failing = self.layout_poison.failed_attempt(id).is_some()
            || self
                .render_tree
                .get(id)
                .is_some_and(crate::storage::RenderNode::geometry_degraded);
        // Steps 1–2: lease the tree and wrap the lease in a SubtreeArena, which
        // acquires nodes by id as the recursive walk reaches them.  The unsafe aliasing machinery lives entirely inside
        // `subtree_arena::SubtreeArena`; this call site is safe.  The arena
        // also borrows the poison table read-only for the walk so poisoned
        // nodes are skipped in place.
        // The ui_runtime's text context, lent to every node the walk measures.
        // One `Rc` clone per dirty root; the walk borrows the cell once per
        // measurement, never across a child's layout.
        let text = self.text_handle();
        let work_track = self.work_track.upgrade();
        let mut arena = match SubtreeArena::from_tree(
            &mut self.render_tree,
            id,
            &self.layout_poison,
            &self.layout_buffers,
            // The lines this walk's layouts read across a relayout boundary,
            // compared after a later walk below them (ADR-0433 §2).
            &self.baseline_reads,
            &self.pending_lazy_hosts,
            crate::pipeline::TextLender::new(
                text.cell(),
                &self.text_measurers,
                &self.text_sizing,
                crate::pipeline::RatioLender::new(
                    self.device_pixel_ratio.get(),
                    &self.ratio_readers,
                ),
            ),
        ) {
            Ok(arena) => arena,
            Err(error) => return (Err(error), flui_foundation::panic::FirstPanic::new()),
        };
        arena.track_work(work_track);

        // Step 4: recursive walk via the arena, which enters one node per call
        // level and refuses a node already entered up the stack.
        //
        // The walk contains each render object's own hooks, but a panic can
        // still leave it from user code outside them, a `tracing` subscriber
        // reporting on the dirty root, say. It is caught here: the work the
        // walk finished before the panic is committed below exactly as a
        // completed walk's is, and only then does the panic go on.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: the layout walk's panic is held until its committed work lands"
        )]
        let walked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            arena.layout_child(id, constraints)
        }));

        let layout_failures = arena.take_layout_failures();
        let layout_successes = arena.take_layout_successes();
        let dry_cache_invalidations = arena.take_dry_cache_invalidations();
        let mut laid_out = arena.take_laid_out();
        let few_laid_out = arena.take_few_laid_out();
        let laid_out_count = arena.take_laid_out_count();
        let acquired_count = arena.take_acquired_count();
        let walk_degraded = arena.degraded();
        drop(arena);
        self.counters.nodes_laid_out += laid_out_count;
        self.counters.nodes_acquired += acquired_count;

        for invalidated in dry_cache_invalidations {
            let mut ancestor = self.render_tree.parent(invalidated);
            while let Some(parent_id) = ancestor {
                if let Some(node) = self.render_tree.get_mut(parent_id) {
                    node.clear_dry_layout_cache();
                }
                ancestor = self.render_tree.parent(parent_id);
            }
        }

        // Everything the walk produced is committed before the first callout
        // (ADR-0287): the poison records, then the paint and semantics queue entries. The baseline
        // comparison and the poison reports run after them.

        // A node with a failure record that laid out in this walk recovered.
        let recovered = was_failing || !layout_successes.is_empty();

        // Poison bookkeeping for the walk's descendant failures/successes.
        // A success clears the node's failure record; failures are deduped
        // to one count per node per walk (a node failing both layout and
        // an intrinsic query in one pass burns its budget once), and on
        // the 0 → 1 poison transition the failed node AND its direct
        // layout parent have their NEEDS_LAYOUT flags cleared: the
        // parent's geometry with the poisoned child's stand-in size is the
        // same value any further retry would produce, so keeping the flag
        // would only hide the subtree from paint without changing it.
        for succeeded in layout_successes {
            self.layout_poison.note_success(succeeded);
        }
        // A panic below the dirty root is caught by its parent's containment,
        // so a walk that unwound did so from the root's own frame, which may
        // not have finished. The root keeps its flag then, and the retry lays
        // it out again; every other parent finished its frame.
        let unwound = walked.is_err();
        // A layout that failed advanced no generation, yet the object may describe or show
        // something else since.
        self.semantics_regions.kept.evict(
            &layout_failures
                .iter()
                .map(|&(_, failed, _, _)| failed)
                .collect::<SlotSet<RenderId>>(),
        );
        // A failure that may pass is counted by the walk of the boundary, which tries again, once for the
        // frame. One that stands is poisoned now, so that the walk runs its node no second time.
        let (left, counted): (Vec<_>, Vec<_>) =
            (layout_failures.iter().copied()).partition(|&(parent, _, kind, _)| {
                is_tried
                    && kind == LayoutFailureKind::Retriable
                    && self.is_laid_out_again(parent, id)
            });
        let poison_reports = self.layout_poison.note_failures(&counted);
        for &(parent, failed, _, _) in &poison_reports {
            if let Some(node) = self.render_tree.get(failed) {
                node.clear_needs_layout();
            }
            let parent_has_open_failure = (left.iter()).any(|&(holder, ..)| holder == parent)
                || layout_failures
                    .iter()
                    .any(|&(failure_parent, child, _, _)| {
                        failure_parent == parent && self.layout_poison.has_open_failures(child)
                    });
            if parent != failed
                && !(unwound && parent == id)
                && !parent_has_open_failure
                && let Some(node) = self.render_tree.get(parent)
            {
                node.clear_needs_layout();
            }
        }

        // A walk that recovered a failure (its root failed or was degraded
        // before, or a node with a failure record laid out in it), read no
        // stand-in and laid out this root healthy may end what the root's
        // parent laid out against: that parent still carries the stand-in's
        // geometry and its flag, and the relayout boundary at the root kept
        // the root's mark from reaching it. Its layout is marked here, so its
        // next pass re-decides from the geometry the root has now. The walk of
        // that pass starts at a degraded root, so it marks the next degraded
        // parent above a boundary the same way. A walk that recovered nothing
        // marks nothing, so a boundary that relays out each frame below a
        // parent another child keeps degraded costs that parent nothing. The
        // mark is served by this flush's next batch; `queued` carries its
        // wake for a caller outside a flush.
        if recovered && !walk_degraded && matches!(walked, Ok(Ok(_))) {
            *queued |= self.mark_degraded_parent_for_layout(id);
        }

        // Needs-paint is marked per object that laid out, applied once per
        // walk to exactly the boundaries that reached layout. Anything else is
        // covered by `mark_needs_paint` finding its enclosing boundary.
        for id in laid_out.drain(..) {
            *queued |= self.scheduler.commit_needs_paint(&self.render_tree, id);
        }
        self.layout_buffers.keep_laid_out(laid_out);

        // A node that lays out has its semantics assembled again. A frame that only
        // laid out would otherwise publish nothing, and a scroll is exactly that
        // frame, since the viewport's offset listener requests layout and nothing
        // else: the accessibility tree would go on describing where the content
        // used to be.
        //
        // ONE entry, on the dirty root, not one per laid-out node. The nodes the layout went through are
        // told beside it where they are few and none failed: each may stand (ADR-0483 §2). Of the others
        // each advanced its layout generation, which the semantics pass compares before it keeps a
        // subtree. A session with no accessibility client attached pays one predictable branch.
        if self.semantics_enabled()
            && let Some(node) = self.render_tree.get(id)
        {
            let all_stood =
                layout_failures.is_empty() && !walk_degraded && matches!(walked, Ok(Ok(_)));
            *queued |= self.scheduler.commit_layout_for_semantics(
                DirtyNode::new(id, usize::from(node.depth())),
                few_laid_out.as_deref().filter(|_| all_stood),
            );
        }

        // A parent that read a line of this root, or of a box above it whose
        // line the root's may be, is cut off from the root's relayout by the
        // boundary at the root. The caller compares the lines noted here once
        // its roots are laid out (`mark_readers_of_moved_lines`).
        // The climb asks the boxes whose line is theirs, which is user code,
        // so it runs after the walk's work is committed. A walk that unwound
        // left the root's own frame unfinished, and the root still needs
        // layout: the walk that lays it out climbs again.
        if walked.is_ok() {
            self.note_lines_to_compare(id);
        }

        // A poison report reaches a `tracing` subscriber, which is user code.
        // Each report runs even when an earlier one panics, so a first
        // transition is never left unreported, and the first panic goes on
        // once they all have.
        let mut reports = flui_foundation::panic::FirstPanic::new();
        for (parent, failed, kind, first_report) in poison_reports {
            reports.contain(|| report_layout_poison(parent, failed, kind, first_report));
        }
        match walked {
            Ok(result) => (result, reports),
            // The walk's panic came first; dropping `reports` discards a
            // later one under containment (ADR-0281 §2).
            Err(payload) => {
                drop(reports);
                std::panic::resume_unwind(payload)
            }
        }
    }

    /// Whether a later layout of `root` comes to `id`, which is in it, with every node on the way.
    fn is_laid_out_again(&self, id: RenderId, root: RenderId) -> bool {
        let mut at = Some(id);
        while let Some(id) = at
            && let Some(node) = self.render_tree.get(id)
            && node.needs_layout()
        {
            if id == root {
                return true;
            }
            at = self.render_tree.parent(id);
        }
        false
    }

    /// Marks the layout of `root`'s parent when the geometry that parent last
    /// committed came from a degraded pass, and returns whether the mark
    /// queued a new relayout root ([`Self::mark_parent_for_layout`]).
    fn mark_degraded_parent_for_layout(&mut self, root: RenderId) -> bool {
        if !self
            .render_tree
            .parent(root)
            .and_then(|parent| self.render_tree.get(parent))
            .is_some_and(crate::storage::RenderNode::geometry_degraded)
        {
            return false;
        }
        self.mark_parent_for_layout(root)
    }

    /// Marks the layout of `root`'s parent, and returns whether the mark
    /// queued a new relayout root.
    ///
    /// The mark is the invalidation walk [`Self::mark_needs_layout`] runs,
    /// without its wake: it clears the layout caches on its path, lifts the
    /// poison of each node it visits, whose input (a child's geometry)
    /// changed, and queues the relayout boundary at or above the parent.
    fn mark_parent_for_layout(&mut self, root: RenderId) -> bool {
        let Some(parent) = self.render_tree.parent(root) else {
            return false;
        };
        self.scheduler
            .commit_needs_layout(&mut self.render_tree, parent, &mut |visited| {
                self.layout_poison.unpoison(visited);
            })
    }

    /// Notes the boxes to compare after a layout of `root`: `root` and the
    /// boxes above it whose line may be that of the child the climb comes from
    /// ([`LineOwner`](crate::traits::LineOwner)), of which a parent recorded a
    /// read. A parent that asked one of them read through to `root`. A box with
    /// no recorded read costs one lookup.
    fn note_lines_to_compare(&mut self, root: RenderId) {
        use crate::traits::{LineOwner, TextBaseline};

        if self.baseline_reads.is_empty() {
            return;
        }
        let mut asked = Some(root);
        // Each hop climbs one level, so the tree's depth bounds the climb.
        while let Some(id) = asked {
            self.baseline_reads.compare_later(id);
            asked = self.render_tree.parent(id).filter(|&parent| {
                self.render_tree.get(parent).is_some_and(|node| {
                    node.as_box().is_some_and(|entry| {
                        let object = entry.render_object();
                        [TextBaseline::Alphabetic, TextBaseline::Ideographic]
                            .into_iter()
                            .any(|kind| match object.line_owner(kind) {
                                LineOwner::Itself => false,
                                LineOwner::FirstChild
                                | LineOwner::Child(_)
                                | LineOwner::HighestChild => true,
                            })
                    })
                })
            });
        }
    }

    /// Marks the parent of each noted box whose line moved from what that
    /// parent's layout read, and returns whether a mark queued a new relayout
    /// root.
    ///
    /// Runs once for the roots of a batch, not once for each: the line of a box
    /// may be the highest of many children, each a root. The current line
    /// is read as the parent reads it; a read that panics is a refusal, and
    /// its panic is discarded here: the reader's layout asks again, and a
    /// panic there is the reader's own contained layout failure (ADR-0281 §2).
    fn mark_readers_of_moved_lines(&mut self) -> bool {
        use super::baseline_reads::ReadLine;
        use super::subtree_arena::distance_to_actual_baseline;

        if !self.baseline_reads.has_to_compare() {
            return false;
        }
        let mut moved = Vec::new();
        let lease = self.render_tree.lease();
        self.baseline_reads.take_moved(&mut moved, |id, baseline| {
            flui_foundation::panic::catch(|| {
                ReadLine::of(&distance_to_actual_baseline(&lease, id, baseline))
            })
            .unwrap_or(ReadLine::Refused)
        });
        let mut queued = false;
        for id in moved {
            queued |= self.mark_parent_for_layout(id);
        }
        queued
    }
}

/// Why a layout batch stopped before its last entry, and where the rest of it
/// resumes.
///
/// A stop always hands the unfinished entries back to the queue: there is no
/// stop that ends the batch. An entry left out would keep `NEEDS_LAYOUT` with
/// nothing queued to clear it, so neither the retry the runtime arms after a
/// failed frame nor a later frame would lay it out until an unrelated mark
/// walked over it.
struct BatchStop {
    error: crate::error::RenderError,
    /// Index of the first entry put back. It is the failed root itself while
    /// that root is to be attempted again, and the entry after it once the
    /// failure poisoned it (the poison skip would only discard it).
    resume_at: usize,
    /// Whether the entries put back wait for changed input (an authored
    /// rejection) or are runnable as they are.
    wait_for_input: bool,
}

/// Reports a node's layout poison to the `tracing` subscriber: an error on
/// the first transition, a debug line when a fresh invalidation re-engages it.
fn report_layout_poison(
    parent: RenderId,
    failed: RenderId,
    kind: LayoutFailureKind,
    first_report: bool,
) {
    if first_report {
        tracing::error!(
            ?failed,
            ?parent,
            ?kind,
            "layout poison engaged: node failed layout with a structural \
             error (or exhausted its retry budget); skipping it in layout \
             until it is freshly invalidated (mark_needs_layout) or \
             reassembled. Its last \
             committed geometry (or ZERO) stands in.",
        );
    } else {
        tracing::debug!(
            ?failed,
            ?parent,
            ?kind,
            "layout poison re-engaged after a fresh invalidation; the \
             node still fails layout and stays skipped.",
        );
    }
}
