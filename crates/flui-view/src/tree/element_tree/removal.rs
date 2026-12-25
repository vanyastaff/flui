//! Removal and unmount of subtrees, including the inherited-dependency and unmount-hook bookkeeping they run.

use flui_foundation::generation::Release;
use flui_foundation::panic::{FirstPanic, catch};
use flui_foundation::{ElementId, RenderId};

use super::render_children::{RenderRelocation, collect_render_frontier, detach_render_relocation};
use super::{ElementNode, ElementTree};

/// How [`ElementTree::remove_subtree`] treats a `GlobalKey`'d element it finds.
///
/// The two modes exist because "this subtree is going away" means two
/// different things. A parent dropping a child is a within-frame event: a key
/// may be declared again before the frame ends, so the element is deactivated
/// and `finalize_tree` unmounts whatever no key claimed. Tearing a
/// presentation down is not — there is no frame left to run a retake or a
/// finalize, so a deactivated element would sit in the inactive queue with its
/// `dispose` never run, and a later attach could retake stale state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SubtreeRemoval {
    /// A keyed element is deactivated for a same-frame retake; the walk stops
    /// there so the retake keeps its children.
    DeactivateKeyed,
    /// Everything goes, keys included. For permanent teardown, where nothing
    /// will run `finalize_tree` afterwards.
    Finalize,
}

/// The buffers [`ElementTree::remove_subtree`] walks a subtree into, kept on
/// the tree so that removing many subtrees in one frame (a filter that drops
/// half a list) allocates for the largest of them rather than for each.
///
/// A removal takes the buffers out of the tree and puts them back empty, so
/// one that re-enters through a nested removal finds empty ones and
/// allocates its own. Capacity above [`RemovalScratch::KEPT_CAPACITY`] is
/// given back, so one large teardown does not hold its peak for the life of
/// the tree.
#[derive(Debug, Default)]
pub(super) struct RemovalScratch {
    /// The subtree's ids in pre-order, the root first.
    subtree: Vec<ElementId>,
    /// `GlobalKey`'d descendants the walk stopped at.
    keyed_descendants: Vec<ElementId>,
    /// The walk's pending ids.
    work_stack: Vec<ElementId>,
    /// The render objects the subtree's teardown takes out.
    render_members: Vec<RenderId>,
}

impl RemovalScratch {
    /// Ids a buffer keeps room for between removals: 4 KiB of `ElementId`s.
    const KEPT_CAPACITY: usize = 512;

    /// Empty every buffer, keeping at most [`Self::KEPT_CAPACITY`] of room.
    fn reset(&mut self) {
        for buffer in [
            &mut self.subtree,
            &mut self.keyed_descendants,
            &mut self.work_stack,
        ] {
            buffer.clear();
            buffer.shrink_to(Self::KEPT_CAPACITY);
        }
        self.render_members.clear();
        self.render_members.shrink_to(Self::KEPT_CAPACITY);
    }
}

impl ElementTree {
    /// Run the unmount hooks `id`'s state registered, right after its
    /// `dispose`; the first panic among them is recorded as the element's
    /// `dispose` failure.
    fn run_unmount_hooks(&self, index: usize, id: ElementId, owner: &mut crate::ElementOwner<'_>) {
        let Some(payload) = owner.unmount_hooks.run(id) else {
            return;
        };
        let node = &self.nodes[index];
        let mut panic = crate::owner::RecoveredPanic::from_payload(
            crate::owner::RecoveredAt::Element {
                element: id,
                parent: node.parent(),
            },
            node.element().view_type_id(),
            crate::owner::LifecycleHook::Dispose,
            payload.as_ref(),
            "running an unmount hook",
        )
        .with_site(node.element().creation_site());
        // The element is freed right after its hooks run; read its path while it is a node.
        panic.locate_in(self);
        owner.push_recovered_panic(panic);
        flui_foundation::panic::discard_payload(payload);
    }
    /// Forget what the element read and held, now that it leaves for good.
    fn release_reads(dependent: ElementId, owner: &mut crate::ElementOwner<'_>) {
        owner.inherited_dependencies.unmount(dependent);
        owner.clear_pending_dependency_change(dependent);
        // A keep-alive lease normally releases through its own `Drop` when the
        // holder's state drops. An element can be torn down without that
        // happening in the same step, and a stranded holder would keep
        // resolving to whatever sparse child it last sat under, so the unmount
        // seam clears it too. This is the liveness half of the lease.
        //
        // There is no matching "forget the held child" step: nothing records a
        // held child any more. A hold is resolved from its holder when eviction
        // asks, so an unmounted child simply stops being resolved to.
        owner.keep_alive.forget_holder(dependent);
        // Last: a signal value of the element is dropped here, and may panic.
        owner.release_reactive(dependent);
    }

    /// Appends `id`'s complete owned child graph to `out`, in child order:
    /// its dense children, then the sparse ones its child manager holds,
    /// without exposing sparse rows to dense reconciliation. Internal manager
    /// guards end before lifecycle work. Appending into the caller's buffer
    /// lets a subtree walk reuse one stack instead of a list per node.
    pub(crate) fn extend_owned_children(
        &self,
        id: ElementId,
        registry: &crate::element::child_manager::ChildManagerRegistry,
        out: &mut Vec<ElementId>,
    ) {
        let Some(node) = self.get(id) else {
            return;
        };
        out.extend_from_slice(node.child_ids());
        if node.element().hosts_sparse_children()
            && let Some(render_id) = node.element().render_id()
            && let Some(manager) = registry.borrow().get(&render_id).cloned()
        {
            let start = out.len();
            manager.borrow().extend_children(out);
            let mut write = start;
            for read in start..out.len() {
                let child = out[read];
                if self
                    .get(child)
                    .is_some_and(|child_node| child_node.parent() == Some(id))
                {
                    out[write] = child;
                    write += 1;
                }
            }
            out.truncate(write);
        }
    }

    /// Pushes `id`'s owned children onto a pre-order work `stack` reversed, so
    /// that popping visits them in child order.
    pub(crate) fn stack_owned_children(
        &self,
        id: ElementId,
        registry: &crate::element::child_manager::ChildManagerRegistry,
        stack: &mut Vec<ElementId>,
    ) {
        let start = stack.len();
        self.extend_owned_children(id, registry, stack);
        stack[start..].reverse();
    }

    pub(crate) fn preflight_unmount(&self, ids: &[ElementId]) {
        for &id in ids {
            if let Some(index) = self.resolve_index(id) {
                self.next_generation(index);
            }
        }
    }

    pub(crate) fn retire_sparse_children(
        &self,
        ids: &[ElementId],
        registry: &crate::element::child_manager::ChildManagerRegistry,
    ) {
        for &id in ids {
            let manager = self
                .get(id)
                .and_then(|node| node.element().render_id())
                .and_then(|render_id| registry.borrow().get(&render_id).cloned());
            if let Some(manager) = manager {
                manager.borrow_mut().retire_children();
            }
        }
    }

    /// Remove an element from the tree.
    ///
    /// # Soft vs eager removal
    ///
    /// - **Soft (keyed):** If the element carries a `GlobalKey` (i.e.
    ///   `ElementNode::registered_global_key` is `Some`), the
    ///   element is deactivated and pushed onto
    ///   `BuildOwner::inactive_elements` — the slab entry stays alive.
    ///   This enables same-frame state migration: a subsequent
    ///   `insert` with the same GlobalKey pulls the element back via
    ///   `try_retake_global_key` (private). End-of-frame
    ///   [`BuildOwner::finalize_tree`](crate::owner::BuildOwner::finalize_tree) drains any stragglers via
    ///   [`Self::remove_finalized`] (full slab-remove + unregister).
    /// - **Eager (un-keyed):** Behaves as before — `Element::unmount`
    ///   then slab-remove. No deferred queue entry.
    ///
    /// Only elements reachable by `GlobalKey` are deferred; ordinary
    /// unmounts are processed inline.
    ///
    /// Does NOT automatically remove children — caller must handle that.
    ///
    /// Returns the `ElementNode` for an eager removal (so `BuildOwner`
    /// gets back ownership) OR `None` for a soft removal (the node
    /// still lives in the slab). Returns `None` if `id` doesn't exist.
    ///
    /// Threads the split-borrow `owner` handle.
    ///
    /// # Panics
    ///
    /// Eager removal refuses an exhausted slot generation before teardown.
    /// The current occupant remains live; keyed soft removal does not free a slot.
    pub fn remove(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
    ) -> Option<ElementNode> {
        // Staleness-checked: a stale id (slot already freed/reused) resolves
        // to `None` here rather than touching the slot's new occupant.
        let index = self.resolve_index(id)?;

        // Soft-remove for keyed elements: push to inactive queue
        // without slab-removing. State stays intact for same-frame
        // remount.
        if self.nodes[index].registered_global_key.is_some() || *flui_foundation::wip_mode::DEFER {
            let depth = self.nodes[index].depth();
            let former_parent = self.nodes[index].parent;
            let mut relocation = RenderRelocation {
                pipeline: self.nodes[index].element().pipeline_owner(),
                frontier: collect_render_frontier(self, id).unwrap_or_default(),
                detached_render_subtrees: None,
            };
            if let Some(parent_id) = former_parent {
                if let Some(parent) = self.get_mut(parent_id) {
                    parent.release_child(id);
                }
                self.mark_render_reorder_needed_for(parent_id);
            }
            // The parent has given the child up, so a `detach` or a wake of the
            // host that panics goes on once the child waits to be finalized.
            // It cannot be retaken meanwhile: it has no token to attach.
            let detached = catch(|| detach_render_relocation(&mut relocation));
            self.deactivate_subtree(id, owner);
            if let Some(token) = relocation.detached_render_subtrees {
                owner.push_inactive_with_detached_render_subtrees(id, depth, token);
            } else {
                owner.push_inactive(id, depth);
            }
            // Detach from active tree but keep the slot alive.
            self.nodes[index].parent = None;

            if self.root == Some(id) {
                self.root = None;
            }

            tracing::debug!(
                element_id = ?id,
                key = ?self.nodes[index].registered_global_key,
                "ElementTree::remove soft-removed keyed element into inactive queue"
            );
            if let Err(caught) = detached {
                caught.raise();
            }

            // Soft-remove yields no owned node — the caller doesn't
            // get the element back.
            return None;
        }

        // Refuse an exhausted identity before lifecycle, dependency or slot changes.
        let next_generation = self.next_generation(index);

        // Eager path for un-keyed elements.
        self.unmount_and_free(index, id, next_generation, owner, true, FirstPanic::new())
    }

    /// Unmount the live element `id` of slot `index` and free the slot: the end
    /// of every removal, which `failure` does not stop.
    ///
    /// # Panics
    ///
    /// Raises the first panic of a destructor or an unmount hook of the
    /// application, `failure` before any here, once the element has left the
    /// tree.
    fn unmount_and_free(
        &mut self,
        index: usize,
        id: ElementId,
        next_generation: Release,
        owner: &mut crate::ElementOwner<'_>,
        announce: bool,
        mut failure: FirstPanic,
    ) -> Option<ElementNode> {
        // Drops any stale `did_change_dependencies` flag as well: the dependent
        // leaves the tree before its rebuild ever runs.
        failure.contain(|| Self::release_reads(id, owner));
        failure.contain(|| self.nodes[index].element_mut().unmount(owner));
        failure.contain(|| self.run_unmount_hooks(index, id, owner));
        if announce {
            // ADR-0040: `Element::unmount` ran and the slot is about to free.
            failure.contain(|| {
                crate::owner::emit_observation(owner.tree_observer, |o| {
                    o.element_unmounted(&flui_foundation::observe::ElementUnmounted::new(id));
                });
            });
        }

        let node = self.nodes.remove(index);
        self.dirty_render_order.remove(id);
        owner.element_counts.unmounted_one();
        // The nonfallible commit follows the preflight of the caller.
        self.generations.commit(next_generation);
        if self.root == Some(id) {
            self.root = None;
        }

        if failure.is_held() {
            failure.retire(node);
            failure.resume();
            return None;
        }
        Some(node)
    }

    /// Remove `id` and its entire descendant subtree.
    ///
    /// Used by [`crate::element::sparse_children::SparseChildren::evict`] to
    /// evict a lazy sliver child together with all of its own descendant
    /// elements and render nodes (e.g. a `Container(Padding(Text))` child
    /// produces three elements; a single-node `remove` would leak the inner
    /// two). Also the removal path a rebuild takes for any un-keyed child
    /// whose element type changed (`ElementTree::update`'s can't-reuse
    /// branch) — e.g. `LaidOut::pump_widget`'s root-swap in the headless
    /// harness.
    ///
    /// `id_reconcile::remove_child` calls it for a dense parent's dropped
    /// child. The algorithm:
    ///
    /// 1. Peek whether the root is keyed (`registered_global_key`),
    ///    side-effect-free, before touching anything. A keyed root
    ///    soft-removes via `remove` and returns immediately — descendants
    ///    stay untouched, parked for `finalize_tree`'s deferred drain in
    ///    case the root is reclaimed same-frame via `GlobalKey` — so the
    ///    subtree snapshot below is never needed for this branch and would
    ///    be pure wasted work if taken first.
    /// 2. For an un-keyed root, snapshot the subtree in pre-order (parent
    ///    before children) while all `child_ids` lists are intact. Check every
    ///    slot that will be finalized before any detach or teardown occurs.
    /// 3. Free descendants deepest-first via `remove_finalized` BEFORE the
    ///    root's own removal (step 4). Each element's own `unmount` — e.g.
    ///    `RenderView::did_unmount_render_object` for
    ///    `MouseRegion`/`ClipPath`/`Listener`, which unregisters from the
    ///    owner-local interaction lane — needs its OWN render object still
    ///    reachable in the render tree to fire at all
    ///    (`RenderBehavior::on_unmount` looks it up by id and silently skips
    ///    the view-level hook when the lookup misses). Removing the root
    ///    first would cascade-delete every descendant render node in one
    ///    shot (`PipelineOwner::remove_render_object` recurses), so a
    ///    descendant unmounted afterward would find its render object
    ///    already gone and its own unmount hook would silently never run —
    ///    orphaning its interaction-lane registration for the life of the
    ///    owner. Processing descendants first makes each one's own render
    ///    removal a no-op by the time the root's cascade reaches it.
    /// 4. Remove the root: `remove` under `DeactivateKeyed` (so a keyed root
    ///    soft-removes and stays retakeable), `remove_finalized` under
    ///    `Finalize` (nothing survives, including a keyed root).
    ///
    /// Complexity: O(n) time + O(n) peak heap for the walk's buffers (n =
    /// subtree size), O(h) call-stack for the constant-stack iterative walk —
    /// paid only for an un-keyed root; a keyed root is O(1). The buffers are
    /// the tree's [`RemovalScratch`], so a removal no larger than one before
    /// it allocates nothing.
    ///
    /// # Panics
    ///
    /// Raises the first panic of a destructor the removal ran, once the whole
    /// subtree has left the tree.
    pub(crate) fn remove_subtree(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
        mode: SubtreeRemoval,
    ) {
        // A keyed root soft-removes into the inactive queue instead of
        // freeing outright (`remove`'s own branch, keyed on
        // `registered_global_key`); descendants stay untouched. Check
        // this FIRST: it needs no subtree walk, and a keyed root never uses
        // the snapshot below, so paying for that walk before checking would
        // be wasted work for every keyed-root removal.
        let root_is_keyed = mode == SubtreeRemoval::DeactivateKeyed
            && self
                .get(id)
                .is_some_and(|node| node.registered_global_key().is_some());

        if root_is_keyed
            || (mode == SubtreeRemoval::DeactivateKeyed && *flui_foundation::wip_mode::DEFER)
        {
            self.remove(id, owner);
            return;
        }

        // Un-keyed root: snapshot the subtree pre-order (parent before
        // children) before touching any node, while every `child_ids` list
        // is still intact.
        //
        // The walk STOPS at a keyed descendant and collects it separately. A
        // `GlobalKey` inside a removed unkeyed subtree can be retaken in the
        // same frame, so that element and everything under it must survive
        // into the inactive queue rather than being freed here — freeing it
        // loses the state the key exists to preserve. Not descending is the
        // other half: a retaken element keeps its own children, so hard-
        // removing them deepest-first would hand the retake an empty subtree.
        let mut wip_pipeline: Option<flui_rendering::pipeline::PipelineCell>;
        let mut scratch = std::mem::take(&mut self.removal_scratch);
        let RemovalScratch {
            subtree,
            keyed_descendants,
            work_stack,
            render_members,
        } = &mut scratch;
        {
            wip_pipeline = None;
            flui_foundation::wip_time::at(1, || {
                work_stack.push(id);
                while let Some(node_id) = work_stack.pop() {
                    if mode == SubtreeRemoval::DeactivateKeyed
                        && node_id != id
                        && self
                            .get(node_id)
                            .is_some_and(|node| node.registered_global_key().is_some())
                    {
                        keyed_descendants.push(node_id);
                        continue;
                    }
                    subtree.push(node_id);
                    if *flui_foundation::wip_mode::FOLD
                        && let Some(element) = self.get(node_id).map(ElementNode::element)
                        && let Some(render_id) = element.render_id()
                        && let Some(cell) = element.pipeline_owner()
                    {
                        if wip_pipeline.as_ref().is_none_or(
                            |first: &flui_rendering::pipeline::PipelineCell| first.ptr_eq(&cell),
                        ) {
                            render_members.push(render_id);
                        }
                        if wip_pipeline.is_none() {
                            wip_pipeline = Some(cell);
                        }
                    }
                    self.stack_owned_children(node_id, owner.child_manager_registry, work_stack);
                }
            });
        }

        // Admit the whole finalized portion before any keyed detach or teardown.
        // Per-node checks in remove_finalized are too late for a deepest-first
        // walk: an exhausted ancestor would refuse after its children were freed.
        // Keyed boundaries excluded above survive DeactivateKeyed and need no
        // generation advance, including every node under those boundaries.
        flui_foundation::wip_time::at(2, || self.preflight_unmount(subtree));

        // The subtree's render objects leave the tree with their topmost one
        // (`PipelineCell::with_teardown`): every element below still finds its
        // own render object present when it unmounts.
        let mut failure = FirstPanic::new();
        let wip_members = flui_foundation::wip_time::at(3, || {
            if *flui_foundation::wip_mode::FOLD {
                wip_pipeline.take().filter(|_| render_members.len() > 1)
            } else {
                self.teardown_members(subtree, render_members)
            }
        });
        match wip_members {
            Some(pipeline) => {
                let mut teardown = FirstPanic::new();
                teardown.contain(|| {
                    flui_foundation::wip_time::at(6, || {
                        pipeline.with_teardown(render_members, || {
                            failure = flui_foundation::wip_time::at(5, || {
                                self.unmount_snapshot(id, owner, mode, subtree, keyed_descendants)
                            });
                        })
                    });
                });
                failure.absorb(teardown);
            }
            None => failure = self.unmount_snapshot(id, owner, mode, subtree, keyed_descendants),
        }
        scratch.reset();
        self.removal_scratch = scratch;
        failure.resume();
    }

    /// The pipeline whose teardown `subtree`'s render objects leave the tree
    /// in, and those render objects in `members`: the pipeline of the first
    /// element that has a render object, when it has more than one of them.
    /// A render object on another pipeline leaves the tree on its own.
    fn teardown_members(
        &self,
        subtree: &[ElementId],
        members: &mut Vec<RenderId>,
    ) -> Option<flui_rendering::pipeline::PipelineCell> {
        let mut pipeline: Option<flui_rendering::pipeline::PipelineCell> = None;
        for &id in subtree {
            let Some(element) = self.get(id).map(ElementNode::element) else {
                continue;
            };
            let Some(render_id) = element.render_id() else {
                continue;
            };
            let Some(cell) = element.pipeline_owner() else {
                continue;
            };
            match &pipeline {
                Some(first) if !first.ptr_eq(&cell) => continue,
                Some(_) => {}
                None => pipeline = Some(cell),
            }
            members.push(render_id);
        }
        pipeline.filter(|_| members.len() > 1)
    }

    /// The teardown of a snapshot [`remove_subtree`](Self::remove_subtree)
    /// took: the keyed descendants soft-removed, then every other element
    /// freed deepest first, the root last.
    ///
    /// A panic on the way, of a state's destructor or of a retired sparse
    /// child's, stops nothing: the first is handed back once every element has
    /// left.
    fn unmount_snapshot(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
        mode: SubtreeRemoval,
        subtree: &[ElementId],
        keyed_descendants: &[ElementId],
    ) -> FirstPanic {
        let mut failure = FirstPanic::new();
        // Soft-remove the keyed descendants BEFORE their ancestors are freed,
        // so `remove`'s unlink-from-parent and render detach run against a
        // tree that is still intact. No keyed node here is an ancestor of
        // another — the walk never descended past one — so the order among
        // them does not matter.
        let mut keyed = keyed_descendants.iter();
        while failure
            .contain(|| {
                for &keyed in keyed.by_ref() {
                    self.remove(keyed, owner);
                }
            })
            .is_none()
        {}
        flui_foundation::wip_time::at(4, || {
            failure.contain(|| self.retire_sparse_children(subtree, owner.child_manager_registry))
        });

        // Free descendants deepest-first -- `subtree[0]` is the root itself
        // (removed below, last); iterating the rest in reverse visits each
        // descendant after all of ITS OWN descendants, so a nested unmount
        // hook (e.g. a `MouseRegion` two levels down) always still finds its
        // own render object present.
        failure.absorb(self.remove_finalized_in_reverse(&subtree[1..], owner));
        // The root goes out by the same rule as the rest of the subtree.
        // Under `Finalize` nothing survives — a keyed root soft-removed here
        // would sit in the inactive queue with no frame coming to drain it,
        // which is the leak this mode exists to prevent; and a root removed
        // because its own update panicked must never be retakeable, or the
        // half-configured render object resurfaces on the next retake.
        failure.contain(|| {
            drop(match mode {
                SubtreeRemoval::Finalize => self.remove_finalized(id, owner),
                SubtreeRemoval::DeactivateKeyed => self.remove(id, owner),
            });
        });
        failure
    }

    /// [`remove_finalized`](Self::remove_finalized) each of `elements`, which
    /// lists parents before their children, from the last to the first.
    ///
    /// A destructor that panics on the way stops nothing: the first panic is
    /// handed back once every element has left.
    pub(crate) fn remove_finalized_in_reverse(
        &mut self,
        elements: &[ElementId],
        owner: &mut crate::ElementOwner<'_>,
    ) -> FirstPanic {
        let mut failure = FirstPanic::new();
        let mut pending = elements.iter().rev();
        while failure
            .contain(|| {
                for &id in pending.by_ref() {
                    let node = self.remove_finalized(id, owner);
                    if *flui_foundation::wip_drop::LATER {
                        WIP_BIN.with_borrow_mut(|bin| bin.extend(node));
                    }
                }
            })
            .is_none()
        {}
        failure
    }

    /// Fully remove an element that has already been unmounted (e.g.
    /// from `BuildOwner::finalize_tree`'s end-of-frame drain).
    ///
    /// This bypasses the soft-remove path even for keyed elements:
    /// the slab entry is freed and the `GlobalKey` registration is
    /// cleared via `ElementOwner::unregister_global_key` while it still names
    /// this element (a replacement may have taken the key). The finalization
    /// phase that drains the inactive queue doesn't push back into it.
    ///
    /// # Panics
    ///
    /// An exhausted slot generation refuses removal before teardown or key
    /// unregistration, leaving the current occupant live.
    pub fn remove_finalized(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
    ) -> Option<ElementNode> {
        self.remove_finalized_inner(id, owner, true)
    }

    /// Retire a node that `insert` minted but never finished mounting.
    ///
    /// Identical teardown to [`remove_finalized`](Self::remove_finalized) with
    /// the unmount observation suppressed: `insert` emits its `Mount` only
    /// *after* `mount` returns, so a node abandoned mid-mount was never
    /// announced, and reporting an unmount for it would hand an observer an
    /// id it never saw appear (ADR-0040's causal ordering).
    ///
    /// The inactive queue only ever holds an element whose `mount` already
    /// returned, so a node abandoned mid-mount never reaches
    /// `remove_finalized`. This teardown is asymmetric with it for that
    /// reason —
    /// `RenderView::did_unmount_render_object` still runs here on a render
    /// object that WAS created and adopted moments earlier (a real seam,
    /// bounded separately).
    pub(crate) fn discard_unannounced(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
    ) -> Option<ElementNode> {
        self.remove_finalized_inner(id, owner, false)
    }

    fn remove_finalized_inner(
        &mut self,
        id: ElementId,
        owner: &mut crate::ElementOwner<'_>,
        announce: bool,
    ) -> Option<ElementNode> {
        // Staleness-checked entry (mirror of `remove`).
        let index = self.resolve_index(id)?;

        // Even keyed finalization must refuse before unregistering or unmounting.
        let next_generation = self.next_generation(index);

        // Unregister the GlobalKey if this element had one. We do it
        // BEFORE `unmount` so the registry doesn't briefly resolve to
        // a partially-unmounted element. A key another element has taken
        // since (a replacement of another view type mounted while this one
        // waited in the inactive queue) stays with that element, and one this
        // element took from another that still stands goes back to it.
        let mut failure = FirstPanic::new();
        if let Some(key) = self.nodes[index].registered_global_key.take() {
            failure.contain(|| {
                owner.unregister_global_key(key.as_ref(), id);
                drop(key);
            });
        }

        self.unmount_and_free(index, id, next_generation, owner, announce, failure)
    }
}

thread_local! { static WIP_BIN: std::cell::RefCell<Vec<ElementNode>> = const { std::cell::RefCell::new(Vec::new()) }; }
pub(crate) fn wip_empty_bin(portion: usize) -> bool {
    let tail = WIP_BIN.with_borrow_mut(|bin| bin.split_off(bin.len().saturating_sub(portion)));
    !tail.is_empty()
}
