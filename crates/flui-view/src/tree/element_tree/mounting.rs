//! Mounting: the root, child insertion and replacement, and the ancestor parent data a new child inherits.

use std::any::Any;

use flui_foundation::{ElementId, ViewKey};
use flui_rendering::pipeline::PipelineCell;
use smallvec::SmallVec;

use crate::owner::LifecycleHook;
use crate::view::{BoxedView, View};

use super::super::containment::{ChildHookPanic, contain_cleanup, contain_window};
use super::global_key_retake::{
    GlobalKeyRetake, RetakeDestination, global_key_of, register_global_key_with_collision_check,
    try_retake_global_key,
};
use super::{ElementNode, ElementTree, InheritedScope, SubtreeRemoval, compute_inherited_scope};

/// What an insert did with the child it was asked to produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InsertedChild {
    /// A fresh node entered the slab at this id. It is announced, by the
    /// `Mount` event and to the tree's observer, as the last step of the
    /// insert; its parent's `child_ids` is its caller's to write.
    Minted(ElementId),
    /// An existing element was relocated here by a `GlobalKey` retake, with
    /// its state and its subtree.
    Retaken(ElementId),
}

impl InsertedChild {
    /// The element now standing at the slot the insert was asked for.
    pub(crate) fn id(self) -> ElementId {
        match self {
            Self::Minted(id) | Self::Retaken(id) => id,
        }
    }
}

/// Where an insert stands among its parent's other children: the child order
/// committed so far, which the `GlobalKey` retake preflight consults to decide
/// whether a candidate can be relocated into this parent, and whether a render
/// object attached now needs its render parent reordered.
#[derive(Clone, Copy)]
pub(crate) struct ProvisionalOrder<'a> {
    reconciled_prefix: &'a [ElementId],
    unclaimed_old_slots: &'a [Option<ElementId>],
    /// Whether a render object the insert attaches stands after every sibling
    /// before it in slot order, so its render parent needs no reorder once the
    /// build ends.
    attaches_in_order: bool,
}

impl<'a> ProvisionalOrder<'a> {
    /// No order committed yet — a fresh insert with nothing to preflight.
    pub(crate) const NONE: Self = Self {
        reconciled_prefix: &[],
        unclaimed_old_slots: &[],
        attaches_in_order: false,
    };

    /// The next child of a first build, after the children `earlier`.
    const fn during_first_build(earlier: &'a [ElementId], attaches_in_order: bool) -> Self {
        Self {
            reconciled_prefix: earlier,
            unclaimed_old_slots: &[],
            attaches_in_order,
        }
    }

    /// The order committed so far by dense reconciliation.
    pub(in crate::tree) const fn during_reconcile(
        reconciled_prefix: &'a [ElementId],
        unclaimed_old_slots: &'a [Option<ElementId>],
    ) -> Self {
        Self {
            reconciled_prefix,
            unclaimed_old_slots,
            attaches_in_order: false,
        }
    }
}

impl ElementTree {
    /// Mount a View as the root of the tree.
    ///
    /// Returns the ElementId of the root element, which keeps `view`'s shared
    /// allocation as its configuration.
    ///
    /// Note: This method does NOT pass PipelineOwner to the element.
    /// For RenderObjectElements that need PipelineOwner, use
    /// `mount_root_with_pipeline_owner` instead.
    pub fn mount_root(
        &mut self,
        view: &BoxedView,
        owner: &mut crate::ElementOwner<'_>,
    ) -> ElementId {
        self.mount_root_with_pipeline_owner(view, None, owner)
    }

    /// Mount a View as the element-tree slab root, optionally threading a
    /// [`PipelineCell`] into the root element before `mount`.
    ///
    /// This is the **low-level element-tree attach** primitive. It does **not**
    /// install [`PipelineOwner::root_id`](flui_rendering::PipelineOwner::root_id)
    /// for an ordinary render-producing view — only
    /// [`crate::view::RootRenderView`] / `RootRenderElement` owns that invariant.
    /// The UI runtime therefore wraps the user view in
    /// `RootRenderView` before calling this (`WidgetsBinding::attach_root_widget`).
    ///
    /// Callers that need a live render pipeline must use that
    /// root-bootstrap APIs (or an equivalent `RootRenderView` wrap). Direct
    /// use here remains appropriate for element-tree unit tests that never
    /// drive layout/paint from `root_id`.
    ///
    /// # Arguments
    ///
    /// * `view` - The root View to mount; its element keeps this shared
    ///   allocation as its configuration
    /// * `pipeline_owner` - Optional PipelineOwner for render tree management
    /// * `owner` - Split-borrow handle into the `BuildOwner`
    ///   ([`ElementOwner`](crate::ElementOwner)) threaded into the
    ///   element's `mount` call so `GlobalKey` registration / dirty
    ///   scheduling can take effect during initial mount.
    ///
    /// Returns the ElementId of the root element.
    pub fn mount_root_with_pipeline_owner(
        &mut self,
        view: &BoxedView,
        pipeline_owner: Option<PipelineCell>,
        owner: &mut crate::ElementOwner<'_>,
    ) -> ElementId {
        let mut element = view.create_shared_element();

        // Pass the pipeline cell to the element BEFORE mounting.
        // This is critical for RenderObjectElements to create their RenderObjects
        if let Some(ref pipeline) = pipeline_owner {
            element.element_mut().set_pipeline_owner(pipeline.clone());
            tracing::debug!(
                "ElementTree::mount_root_with_pipeline_owner: passed PipelineCell to root element"
            );
        }

        let node = ElementNode::new(element, None, 0);

        // A root an earlier image's view created is adopted by its type before it mounts, as an
        // inserted child is. It is adopted before its node enters the slab, so a panic of the
        // loader's `ImageCode` leaves no node behind.
        #[cfg(any(flui_dev_reload, feature = "testing"))]
        let node = {
            let mut node = node;
            if let Some(image) = &owner.kept_image.image {
                // A refused one mounts with the code that matches its memory.
                let _adopted = super::adoption::adopt_node(
                    &mut node,
                    &**image,
                    None,
                    &mut owner.kept_image.adoptions,
                );
            }
            node
        };

        let slab_index = self.nodes.insert(node);
        owner.element_counts.mounted_one();
        // Mint the generational id from the slot's current generation
        // (fresh slot → gen 1; reused slot → the bumped post-free value).
        let id = self.alloc_id(slab_index);

        // Stamp the element with its own ElementId BEFORE
        // `mount` so the Variable-arity reconciler can read it back
        // when emitting ReconcileEvent's `parent` field.
        self.nodes[slab_index].element_mut().set_self_id(id);

        // Root inherited scope: empty parent map, plus self if the root is
        // itself a provider. Set before `mount` (see `insert`).
        self.nodes[slab_index].inherited = {
            let empty = InheritedScope::EMPTY;
            let node = &self.nodes[slab_index];
            compute_inherited_scope(&empty, node.element(), id)
        };

        // Mount the element (now it has PipelineOwner set)
        self.nodes[slab_index].element_mut().mount(None, 0, owner);

        // Register GlobalKey on mount. The root element's view is
        // queried here because the dispatch boundary at `Element::mount`
        // can't read the typed `View::key()` (V isn't bounded by View
        // there). Doing the check here keeps the wiring at the level
        // where both `view: &dyn View` and `id` are simultaneously in
        // scope.
        //
        // No reservation is recorded here: a reservation names the PARENT
        // that declared the key, and a root has none.
        if let Some(key) = global_key_of(view) {
            register_global_key_with_collision_check(self, owner, key, id);
            self.nodes[slab_index].registered_global_key = Some(key.clone_key());
        }

        // ADR-0040: a fresh root was minted and mounted.
        crate::owner::emit_observation(owner.tree_observer, |o| {
            o.element_mounted(&flui_foundation::observe::ElementMounted::new(
                id,
                None,
                0,
                view.view_type_id(),
            ));
        });

        self.root = Some(id);
        id
    }

    /// Insert a new element as a child of the given parent.
    ///
    /// Returns the ElementId of the new element, which keeps `view`'s shared
    /// allocation as its configuration.
    ///
    /// The split-borrow `owner` handle is threaded into the new
    /// element's `mount` call.
    ///
    /// # GlobalKey state migration
    ///
    /// If `view` carries a `GlobalKey` that is already registered
    /// to an element AND that element is currently in the inactive
    /// queue (from a prior soft-remove this frame), the inactive
    /// element is pulled back to the new parent/slot instead of a
    /// fresh element being created. Its `ElementId` and persistent
    /// state survive.
    ///
    /// # Panics
    ///
    /// Raises the panic of a hook of `view` or of its element. The element has
    /// left the tree by then, one brought here by a `GlobalKey` included.
    pub fn insert(
        &mut self,
        view: &BoxedView,
        parent: ElementId,
        slot: usize,
        owner: &mut crate::ElementOwner<'_>,
    ) -> ElementId {
        self.try_insert_with_provisional_order(view, parent, slot, owner, ProvisionalOrder::NONE)
            .unwrap_or_else(|panic| panic.resume())
            .id()
    }

    /// Finalize one child subtree and mount a keyless replacement in its exact slot.
    ///
    /// Validation completes before mutation. The old parent-child
    /// `GlobalKey` reservation is then withdrawn, the old subtree is finalized,
    /// and the replacement is inserted through the unbounded insertion path.
    /// Only after insertion succeeds is the parent's child-id slot committed,
    /// render reordering armed and notified, and the replacement scheduled for
    /// its initial build.
    ///
    /// A destructor of the old subtree that panics is contained: the old child
    /// already failed, and its replacement takes its place all the same. A
    /// panic from replacement creation or mounting propagates after the old
    /// subtree has been removed. The slot is then left empty and the parent
    /// scheduled, so its next build mounts the child it declares there again.
    ///
    /// # Panics
    ///
    /// Panics with a `BUG:` invariant failure before mutation if the replacement
    /// is keyed, the parent or old child is missing, the slot does not exist, or
    /// the old child's reverse parent/slot edge disagrees. Also propagates any
    /// panic raised while creating or mounting the replacement, with the
    /// post-removal failure state described above.
    pub(crate) fn replace_child_with(
        &mut self,
        parent: ElementId,
        slot: usize,
        view: &BoxedView,
        owner: &mut crate::ElementOwner<'_>,
    ) -> ElementId {
        assert!(
            view.key().is_none(),
            "BUG: a failure replacement must be keyless",
        );
        let (index, old_child, parent_depth, render_notification) = {
            let parent_node = self
                .get(parent)
                .expect("BUG: a failure replacement parent must remain live");
            let index = self
                .child_index(parent_node, slot)
                .expect("BUG: a failure replacement slot must exist on its parent");
            let old_child = parent_node.child_ids()[index];
            let parent_element = parent_node.element();
            let render_notification = parent_element.render_id().map(|render_id| {
                let pipeline = parent_element
                    .pipeline_owner()
                    .expect("BUG: an active render replacement parent must have a PipelineOwner");
                (pipeline, render_id)
            });
            (index, old_child, parent_node.depth(), render_notification)
        };
        let old_node = self
            .get(old_child)
            .expect("BUG: a failure replacement slot must name a live child");
        assert!(
            old_node.parent() == Some(parent) && old_node.slot() == slot,
            "BUG: a replacement child's reverse edge must match its containing parent and slot",
        );

        owner.forget_global_key_reservation(parent, old_child);
        contain_cleanup(|| self.remove_subtree(old_child, owner, SubtreeRemoval::Finalize));
        let replacement = contain_window(|| self.insert(view, parent, slot, owner))
            .unwrap_or_else(|payload| self.abandon_replacement(parent, old_child, payload, owner));
        self.get_mut(parent)
            .expect("BUG: a replacement parent must remain live through child mount")
            .commit_child_replacement(index, old_child, replacement);
        self.mark_render_reorder_needed_for(parent);
        if let Some((pipeline, render_id)) = render_notification {
            pipeline.with_mut(|owner| owner.note_render_children_reordered(render_id));
        }
        owner.schedule_build_for(
            replacement,
            parent_depth + 1,
            crate::RebuildReason::InitialMount,
        );
        replacement
    }

    /// Ends [`Self::replace_child_with`] when the replacement cannot be mounted
    /// either: nothing stands at the slot of `old_child`, so it is left empty and
    /// `parent` waits for the build that mounts its child again. Goes on with
    /// the panic `payload` holds.
    #[cold]
    #[inline(never)]
    fn abandon_replacement(
        &mut self,
        parent: ElementId,
        old_child: ElementId,
        payload: Box<dyn Any + Send>,
        owner: &mut crate::ElementOwner<'_>,
    ) -> ! {
        if let Some(node) = self.get_mut(parent) {
            node.release_child(old_child);
            node.element_mut().mark_needs_build();
            let depth = node.depth();
            owner.schedule_build_for(parent, depth, crate::RebuildReason::InitialMount);
        }
        std::panic::resume_unwind(payload)
    }

    /// Mount `view` as the next child of `parent`, whose child list holds the
    /// children before `slot` and none after, and append it to that list.
    ///
    /// The step of a first build ([`BuildOwner`](crate::owner::BuildOwner) mounts and
    /// builds a new subtree depth first), where a reconcile would have no old
    /// child to match. Substitutes the error view for a child whose mount
    /// panics, as a reconcile does. `attaches_in_order` says that every render
    /// object below `parent`'s render ancestor that comes before this child in
    /// slot order is attached and none after it is.
    pub(crate) fn mount_next_child(
        &mut self,
        view: &BoxedView,
        parent: ElementId,
        slot: usize,
        attaches_in_order: bool,
        owner: &mut crate::ElementOwner<'_>,
    ) -> InsertedChild {
        let _reconcile_guard = self.begin_reconcile(parent);
        // Only a `GlobalKey` retake reads the children before this one.
        let earlier: SmallVec<[ElementId; 8]> = match (global_key_of(view), self.get(parent)) {
            (Some(_), Some(node)) => SmallVec::from_slice(node.child_ids()),
            _ => SmallVec::new(),
        };
        let inserted = self.mount_or_substitute(
            view,
            parent,
            slot,
            owner,
            ProvisionalOrder::during_first_build(&earlier, attaches_in_order),
            "mounting child in a first build",
        );
        self.get_mut(parent)
            .expect("BUG: a parent whose child is being mounted stays in the tree")
            .push_child(inserted.id(), slot);
        inserted
    }

    /// Make room for exactly `count` children of `parent`, which has none yet.
    pub(crate) fn reserve_children(&mut self, parent: ElementId, count: usize) {
        if let Some(node) = self.get_mut(parent) {
            node.reserve_children(count);
        }
    }

    /// Where the child standing at `slot` is in `parent`'s child list: at
    /// `slot` itself unless a child before it was released.
    fn child_index(&self, parent: &ElementNode, slot: usize) -> Option<usize> {
        let children = parent.child_ids();
        if children.len() == parent.child_slots() {
            return (slot < children.len()).then_some(slot);
        }
        children
            .iter()
            .position(|&child| self.get(child).is_some_and(|node| node.slot() == slot))
    }

    /// The children of `parent` by slot, `None` at a slot whose child was
    /// released since the last build.
    ///
    /// What a child is matched by is where the last build put it, not how many
    /// children before it are still here: a `GlobalKey` may take a child before
    /// or after its old parent is built again, and both orders match the
    /// children it leaves behind alike.
    pub(in crate::tree) fn children_by_slot(
        &self,
        parent: &ElementNode,
    ) -> SmallVec<[Option<ElementId>; 8]> {
        let children = parent.child_ids();
        let slots = parent.child_slots();
        if children.len() == slots {
            return children.iter().copied().map(Some).collect();
        }
        let mut by_slot = SmallVec::with_capacity(slots);
        for &child in children {
            if let Some(node) = self.get(child) {
                while by_slot.len() < node.slot() {
                    by_slot.push(None);
                }
            }
            by_slot.push(Some(child));
        }
        while by_slot.len() < slots {
            by_slot.push(None);
        }
        by_slot
    }

    /// [`insert`](Self::insert)'s fallible core: a panic of the containment window comes back as
    /// `Err` instead of unwinding through this call, so a bounding caller
    /// ([`Self::mount_or_substitute`]) can put an error view in the place.
    ///
    /// The insert returns a child or leaves nothing behind: whatever panics, in
    /// the window or outside it, the element is out of the tree again, its
    /// render object, its `GlobalKey` and its parent's claim on the key with it,
    /// before the panic is reported or goes on.
    ///
    /// # The containment window
    ///
    /// A fresh mount's window runs from `View::create_element()` through the
    /// end of `mount` — every call in between can reach user code
    /// (`View::create_element`, `RenderView::create_render_object`).
    /// `ViewState::init_state` is NOT inside this window: it runs later, in
    /// the `build_scope` drain, not during `mount`. A `GlobalKey`
    /// retake's window is reported by `retake_inactive_global_key` /
    /// `retake_active_global_key` themselves, which run `activate_subtree`
    /// and the retake's own `update` under their own catch and hand back a
    /// `Result` here. Framework code before `create_element` (the retake
    /// preflight below) and after `mount` returns
    /// ([`join_parent`](Self::join_parent)) stays outside every window and
    /// propagates: see [`ChildHookPanic`]'s doc for the full rule.
    pub(in crate::tree) fn try_insert_with_provisional_order(
        &mut self,
        view: &BoxedView,
        parent: ElementId,
        slot: usize,
        owner: &mut crate::ElementOwner<'_>,
        order: ProvisionalOrder<'_>,
    ) -> Result<InsertedChild, ChildHookPanic> {
        let ProvisionalOrder {
            reconciled_prefix,
            unclaimed_old_slots,
            attaches_in_order,
        } = order;
        // ADV-1 state migration. Before creating a fresh element,
        // check whether `view` has a `GlobalKey` that points at an
        // existing element. If it is inactive, pull it back; if it is still
        // active under a different parent, forget it from that parent and move
        // it here. In both cases the `ElementId` and state survive.
        if let Some(key) = global_key_of(view) {
            let destination = RetakeDestination {
                parent,
                slot,
                reconciled_prefix,
                unclaimed_old_slots,
            };
            match try_retake_global_key(self, owner, key, view, destination) {
                GlobalKeyRetake::Absent => {}
                GlobalKeyRetake::Retaken(retaken_id) => {
                    return Ok(InsertedChild::Retaken(retaken_id));
                }
                GlobalKeyRetake::RetakePanicked(panic) => return Err(panic),
                GlobalKeyRetake::Rejected => {
                    // The candidate exists but could not be relocated (it is
                    // not idle, has no render frontier to move, or lives in
                    // another pipeline). Fall through to a fresh mount rather
                    // than panicking here: a second live element for one key
                    // is exactly the condition the reservation ledger below
                    // records, and the frame boundary reports it with the
                    // claimants named. Panicking at this point would turn a
                    // reportable duplicate into a crash and would lose that
                    // diagnostic entirely.
                    tracing::debug!(
                        key = ?key,
                        ?parent,
                        "GlobalKey candidate failed the relocation preflight; mounting fresh and \
                         leaving the duplicate to the frame boundary"
                    );
                }
            }
        }

        // Fresh mount. `minted` is written the instant the node exists in the
        // slab, before `mount` runs, so a panic anywhere in the window below
        // still names what to take out again.
        let mut minted: Option<ElementId> = None;
        let mount_result = contain_window(|| -> ElementId {
            let mut element = view.create_shared_element();

            // Read the parent's render-tree propagation context in ONE fresh,
            // immediately-dropped `&ElementTree` borrow, then apply it to the
            // freshly-created child BEFORE mount.
            //
            // A child needs the `PipelineOwner` + parent `RenderId` set
            // *before* it mounts, because
            // `RenderBehavior::on_mount` creates its `RenderObject` only when a
            // `PipelineOwner` is already in scope. Children are
            // slab-resident, so that propagate-before-mount ordering lives
            // here: read `pipeline_owner()` / `child_render_id()` off the
            // parent node, hand them to the child, then mount.
            let (
                parent_depth,
                parent_owner,
                child_parent_render_id,
                child_sliver_slot,
                parent_inherited,
            ) = match self.get(parent) {
                Some(node) => (
                    node.depth(),
                    node.element().pipeline_owner(),
                    node.element().child_render_id(),
                    node.element().child_sliver_slot(slot),
                    node.inherited.clone(),
                ),
                None => (0, None, None, None, InheritedScope::EMPTY),
            };

            if let Some(pipeline_owner) = parent_owner {
                element.element_mut().set_pipeline_owner(pipeline_owner);
            }
            element
                .element_mut()
                .set_parent_render_id(child_parent_render_id);
            element.element_mut().set_sliver_slot(child_sliver_slot);

            let mut node = ElementNode::new(element, Some(parent), slot);
            node.set_depth(parent_depth + 1);

            let slab_index = self.nodes.insert(node);
            owner.element_counts.mounted_one();
            let id = self.alloc_id(slab_index);

            // Same self-id stamping as mount_root.
            self.nodes[slab_index].element_mut().set_self_id(id);

            // Before `mount`: everything from here on can panic through user
            // code (`View::create_render_object`), and this is the only handle
            // to the node that would otherwise be stranded.
            minted = Some(id);

            // An element a view of an earlier image created, as a closure that image's code
            // retains builds one, is adopted by its type before it mounts.
            #[cfg(any(flui_dev_reload, feature = "testing"))]
            if let Some(image) = &owner.kept_image.image {
                // A refused one mounts with the code that matches its memory.
                let _adopted = super::adoption::adopt_node(
                    &mut self.nodes[slab_index],
                    &**image,
                    None,
                    &mut owner.kept_image.adoptions,
                );
            }

            // Resolve this child's inherited scope from the parent's now that the
            // element knows whether it is itself a provider (`as_inherited`) and
            // its `view_type_id`. Computed before `mount` so an
            // `InheritedBehavior::on_mount` (or any mount-time lookup) already sees
            // its own scope.
            self.nodes[slab_index].inherited = {
                let node = &self.nodes[slab_index];
                compute_inherited_scope(&parent_inherited, node.element(), id)
            };

            // Mount the element (PipelineOwner + parent RenderId already set,
            // so `RenderBehavior::on_mount` can create its RenderObject).
            self.nodes[slab_index]
                .element_mut()
                .mount(Some(parent), slot, owner);

            id
        });

        let id = match mount_result {
            Ok(id) => id,
            Err(payload) => {
                if let Some(id) = minted {
                    self.withdraw_insert(parent, InsertedChild::Minted(id), owner);
                }
                return Err(ChildHookPanic {
                    withdrawn: minted,
                    hook: LifecycleHook::Mount,
                    staged: None,
                    payload,
                });
            }
        };

        if let Err(payload) =
            contain_window(|| self.join_parent(id, view, parent, slot, attaches_in_order, owner))
        {
            self.withdraw_insert(parent, InsertedChild::Minted(id), owner);
            std::panic::resume_unwind(payload);
        }
        Ok(InsertedChild::Minted(id))
    }

    /// Take the element of a failed insert out of the tree again, with the
    /// claim `parent` made on its `GlobalKey`. The insert's own panic is the one
    /// that goes on: one a destructor raises here is destroyed.
    #[cold]
    #[inline(never)]
    pub(super) fn withdraw_insert(
        &mut self,
        parent: ElementId,
        inserted: InsertedChild,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        owner.forget_global_key_reservation(parent, inserted.id());
        contain_cleanup(|| match inserted {
            InsertedChild::Minted(id) => drop(self.discard_unannounced(id, owner)),
            InsertedChild::Retaken(id) => self.remove_subtree(id, owner, SubtreeRemoval::Finalize),
        });
    }

    /// The end of a fresh mount: the mounted `id` takes its `GlobalKey` and the
    /// parent data of its place, has its render parent reordered if it owes
    /// that, and is announced, last, as a child of `parent`.
    fn join_parent(
        &mut self,
        id: ElementId,
        view: &BoxedView,
        parent: ElementId,
        slot: usize,
        attaches_in_order: bool,
        owner: &mut crate::ElementOwner<'_>,
    ) {
        // Register the GlobalKey → id mapping, and record the declaration
        // for the frame boundary's duplicate check. The node holds its key
        // first, so that its removal unregisters whatever was registered.
        if let Some(key) = global_key_of(view) {
            if let Some(node) = self.get_mut(id) {
                node.registered_global_key = Some(key.clone_key());
            }
            register_global_key_with_collision_check(self, owner, key, id);
            owner.reserve_global_key(parent, id, key);
        }

        // A freshly-attached render child reads the parent-data its nearest
        // ancestor `ParentDataView` (`Expanded`, `Positioned`) contributes.
        self.apply_ancestor_parent_data(id);

        // A render-bearing child appended itself to its render parent in
        // *attach* order, which matches element-slot order only when every
        // sibling before it is already built. Otherwise flag a post-build
        // reorder so the render children settle into slot order regardless.
        if !attaches_in_order
            && self
                .get(id)
                .is_some_and(|node| node.element().render_id().is_some())
        {
            self.mark_render_reorder_needed_for(parent);
        }

        // A fresh child node appeared at (parent, slot). Emit `Mount` HERE —
        // `insert` is the single site that mints child nodes, and the
        // GlobalKey-retake path above already emitted `Reparent` and returned
        // early, so the two dispositions can never double-fire for one
        // new-side view (the reconciler must NOT also emit `Mount`).
        super::super::reconcile_event::emit(&super::super::reconcile_event::ReconcileEvent::mount(
            parent,
            slot,
            view.view_type_id(),
            view.key().map(ViewKey::key_hash),
        ));

        // ADR-0040: same single-mint funnel as the tracing Mount above — the
        // GlobalKey-retake early-return can never reach this point, so a
        // retake never double-fires as a mount.
        crate::owner::emit_observation(owner.tree_observer, |o| {
            o.element_mounted(&flui_foundation::observe::ElementMounted::new(
                id,
                Some(parent),
                slot,
                view.view_type_id(),
            ));
        });
    }

    /// Install or update the nearest ancestor `ParentDataView`'s typed
    /// configuration on `child_id`'s render node.
    ///
    /// No-op unless `child_id` owns a render node. Walks strictly upward from
    /// the child, taking the *nearest* `parent_data_config()` and stopping the
    /// search at the first ancestor render object (the render parent that reads
    /// the data during layout). The nearest config wins.
    /// Existing data is mutated through the typed hook so layout-owned fields
    /// survive; its returned impact controls the render-parent dirty work.
    ///
    /// Before writing, the provider's parent-data [`TypeId`](std::any::TypeId) is
    /// checked against the render parent's
    /// [`child_parent_data_type_id`](flui_rendering::RenderObject::child_parent_data_type_id).
    /// A mismatch panics with a composition diagnostic (offending
    /// `ParentDataView`, typical ancestor family, actual render parent, element
    /// ancestry) — the same failure in debug and release — rather than reaching
    /// layout's `RawBoxLayoutContext::from_erased` TypeId assert.
    ///
    /// Average case O(1) — for a plain render child the very first ancestor is
    /// the render parent, so the walk stops in one hop and never touches the
    /// pipeline owner. Worst case O(proxy-nesting depth) between the render
    /// child and its render parent.
    ///
    /// The element tree and render tree are disjoint stores. The typed element
    /// hook reads widget configuration while the pipeline checkout mutates only
    /// the render node.
    pub(super) fn apply_ancestor_parent_data(&mut self, child_id: ElementId) {
        let Some(child) = self.get(child_id) else {
            return;
        };
        let Some(child_render_id) = child.element().render_id() else {
            return;
        };
        let pipeline_owner = child.element().pipeline_owner();
        let mut cursor = child.parent();

        let mut nearest_parent_data_element: Option<ElementId> = None;
        let mut parent_render_id: Option<flui_foundation::RenderId> = None;
        while let Some(ancestor_id) = cursor {
            let Some(node) = self.get(ancestor_id) else {
                break;
            };
            if let Some(render_id) = node.element().render_id() {
                parent_render_id = Some(render_id);
                break;
            }
            if nearest_parent_data_element.is_none()
                && node.element().parent_data_type_id().is_some()
            {
                nearest_parent_data_element = Some(ancestor_id);
            }
            cursor = node.parent();
        }

        // Nothing to apply unless a ParentDataView sits between this render
        // child and its render parent.
        let Some(parent_data_element_id) = nearest_parent_data_element else {
            return;
        };
        let Some(pipeline_owner) = pipeline_owner else {
            return;
        };

        let (provided_type_id, provider_name, typical_ancestor, provided_pd_name) = {
            let element = self
                .get(parent_data_element_id)
                .expect("BUG: located ParentDataView element must remain live")
                .element();
            (
                element
                    .parent_data_type_id()
                    .expect("BUG: located ParentDataView must report a parent-data TypeId"),
                element
                    .parent_data_debug_type_name()
                    .unwrap_or("ParentDataView"),
                element
                    .parent_data_typical_ancestor_description()
                    .unwrap_or("a render parent whose children use this parent-data type"),
                element
                    .parent_data_storage_type_name()
                    .unwrap_or("unknown parent-data type"),
            )
        };

        // The element-tree borrow and render-tree checkout are disjoint.
        // Ancestry is formatted only inside the assert failure path — not on
        // every successful ParentDataView attach/update.
        pipeline_owner.with_mut(|owner| {
            if let Some(parent_render_id) = parent_render_id
                && let Some(parent_node) = owner.render_tree().get(parent_render_id)
            {
                assert!(
                    provided_type_id == parent_node.child_parent_data_type_id(),
                    "Incorrect use of ParentDataView `{provider_name}`: it contributes \
                     `{provided_pd_name}` but its nearest render parent is `{}` \
                     (incompatible child parent-data TypeId). `{provider_name}` must be \
                     placed under {typical_ancestor}. Element ancestry \
                     (child → … → root): {}",
                    parent_node.kind(),
                    self.format_element_ancestry(child_id),
                );
            }

            let parent_data_element = self
                .get(parent_data_element_id)
                .expect("BUG: located ParentDataView element must remain live");
            // The owner marks the child's render parent, the node that reads
            // its parent data, with the impact the update reports.
            let _ = owner.update_parent_data(child_render_id, |slot| {
                if let Some(parent_data) = slot.get_mut() {
                    parent_data_element
                        .element()
                        .apply_parent_data_config(parent_data)
                } else {
                    let config = parent_data_element
                        .element()
                        .parent_data_config()
                        .expect("BUG: located ParentDataView must create parent data");
                    slot.set(config);
                    flui_rendering::RenderUpdateImpact::NONE
                }
            });
        });
    }

    /// Child → … → root labels for parent-data mismatch diagnostics.
    fn format_element_ancestry(&self, from: ElementId) -> String {
        let mut parts = Vec::new();
        let mut cursor = Some(from);
        while let Some(id) = cursor {
            let Some(node) = self.get(id) else {
                break;
            };
            let label = node
                .element()
                .parent_data_debug_type_name()
                .unwrap_or("Element");
            parts.push(format!("{label}#{id}"));
            cursor = node.parent();
        }
        parts.join(" → ")
    }

    pub(super) fn reset_ancestor_parent_data(&mut self, child_id: ElementId) {
        let Some(child) = self.get(child_id) else {
            return;
        };
        let Some(render_id) = child.element().render_id() else {
            return;
        };
        if let Some(pipeline) = child.element().pipeline_owner() {
            pipeline.with_mut(|owner| {
                let _ = owner.update_parent_data(render_id, |slot| {
                    let _ = slot.clear();
                    flui_rendering::RenderUpdateImpact::NONE
                });
            });
        }
        self.apply_ancestor_parent_data(child_id);
    }
}
