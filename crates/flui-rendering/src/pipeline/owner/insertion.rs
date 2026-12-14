//! Insertion of render objects into the owner's render tree and the dirty marks a new node starts
//! with.

use flui_foundation::RenderId;

use crate::protocol::{BoxProtocol, SliverProtocol};

use super::PipelineOwner;

impl PipelineOwner {
    /// Inserts a render object into the tree and marks it as needing layout.
    ///
    /// This method:
    /// 1. Inserts the render object into the RenderTree
    /// 2. Adds the node to the dirty layout list (since new nodes need layout)
    /// 3. Adds the node to the dirty paint list (since new nodes need paint)
    ///
    /// The tree's own insert does none of this; outside this crate this is the
    /// way to add a parentless node with proper dirty
    /// tracking.
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted node.
    pub fn insert<P>(&mut self, render_object: Box<dyn crate::traits::RenderObject<P>>) -> RenderId
    where
        P: crate::protocol::Protocol,
        crate::storage::RenderNode: From<Box<dyn crate::traits::RenderObject<P>>>,
    {
        let node: crate::storage::RenderNode = render_object.into();
        let id = self.render_tree.insert(node);
        let depth = self.render_tree.depth(id).unwrap_or(0) as usize;
        self.finish_rootless_insert(id, depth)
    }

    /// Inserts a Box-protocol child and records canonical membership impacts.
    ///
    /// This method:
    /// 1. Inserts the render object as a child in the RenderTree
    /// 2. Adds the child to the dirty layout list
    /// 3. Applies `LAYOUT | COMPOSITING_BITS | SEMANTICS` to the parent
    ///    (semantics queueing remains gated by whether semantics is enabled)
    /// 4. Defers paint queueing until the successful layout pass
    ///
    /// The tree's own child insert does none of this; outside this crate this is
    /// the way to add a child with proper
    /// dirty tracking.
    ///
    /// # Arguments
    ///
    /// * `parent_id` - The parent node ID
    /// * `render_object` - The render object to insert as child
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted child, or `None` if parent doesn't exist.
    pub fn insert_child_render_object(
        &mut self,
        parent_id: RenderId,
        render_object: Box<dyn crate::traits::RenderObject<BoxProtocol>>,
    ) -> Option<RenderId> {
        let parent_depth = self.render_tree.depth(parent_id)?;
        let child_id = self
            .render_tree
            .insert_box_child(parent_id, render_object)?;
        Some(self.finish_child_insert(parent_id, parent_depth, child_id))
    }

    /// Inserts a Sliver-protocol child and records canonical membership
    /// impacts.
    ///
    /// The Sliver-protocol counterpart of [`Self::insert_child_render_object`]
    /// — same dirty tracking and ADR-0013 attach wiring. The tree's own
    /// Sliver-child insert, which this wraps, does neither: a Sliver render
    /// object that subscribes to a `Listenable` in `attach` (e.g. a
    /// snap-animation controller) would never get its self-dirty handle.
    ///
    /// This method:
    /// 1. Inserts the render object as a Sliver child in the RenderTree
    /// 2. Adds the child to the dirty layout list
    /// 3. Applies `LAYOUT | COMPOSITING_BITS | SEMANTICS` to the parent
    ///    (semantics queueing remains gated by whether semantics is enabled)
    /// 4. Defers paint queueing until the successful layout pass
    /// 5. Hands it its ADR-0013 self-dirty handle via `attach`
    ///
    /// # Arguments
    ///
    /// * `parent_id` - The parent node ID
    /// * `render_object` - The Sliver render object to insert as child
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted child, or `None` if parent doesn't exist.
    pub fn insert_sliver_child_render_object(
        &mut self,
        parent_id: RenderId,
        render_object: Box<dyn crate::traits::RenderObject<SliverProtocol>>,
    ) -> Option<RenderId> {
        let parent_depth = self.render_tree.depth(parent_id)?;
        let child_id = self
            .render_tree
            .insert_sliver_child(parent_id, render_object)?;
        Some(self.finish_child_insert(parent_id, parent_depth, child_id))
    }

    /// Inserts a raw `RenderNode` directly into the tree.
    ///
    /// This bypasses the `RenderObject<P>` trait requirement and is used for
    /// special nodes like `RenderView` that manage their own layout/paint
    /// lifecycle outside the standard protocol dispatch.
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted node.
    pub fn insert_render_node(&mut self, node: crate::storage::RenderNode) -> RenderId {
        let id = self.render_tree.insert(node);
        let depth = self.render_tree.depth(id).unwrap_or(0) as usize;
        self.finish_rootless_insert(id, depth)
    }

    fn finish_rootless_insert(&mut self, id: RenderId, depth: usize) -> RenderId {
        let mut woke = self.scheduler.commit_node_needing_layout(id, depth);
        woke |= self
            .scheduler
            .commit_needs_compositing_bits_update(&self.render_tree, id);
        woke |= self.scheduler.commit_initial_paint(id, depth);

        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.bootstrap_repaint_boundary_flag(id));
        first.contain(|| self.attach_inserted_node(id));
        if !first.is_held() && woke {
            first.contain(|| self.scheduler.notify_visual_update());
        }
        if first.is_held() {
            // A parentless node whose insertion unwinds before returning `id`
            // has no caller holding its id (for example `render_custody::adopt`),
            // so roll it back before resuming to prevent an orphan render node.
            first.contain(|| {
                let _ = self.remove_render_object(id);
            });
            first.resume();
        }
        id
    }

    fn finish_child_insert(
        &mut self,
        parent_id: RenderId,
        parent_depth: u16,
        child_id: RenderId,
    ) -> RenderId {
        let child_depth = usize::from(parent_depth) + 1;
        let mut woke = self
            .scheduler
            .commit_node_needing_layout(child_id, child_depth);
        woke |=
            self.scheduler
                .commit_needs_layout(&mut self.render_tree, parent_id, &mut |visited| {
                    self.layout_poison.unpoison(visited);
                });
        woke |= self
            .scheduler
            .commit_needs_compositing_bits_update(&self.render_tree, child_id);
        woke |= self
            .scheduler
            .commit_needs_compositing_bits_update(&self.render_tree, parent_id);
        if self.semantics_enabled() {
            woke |= self
                .scheduler
                .commit_node_needing_semantics(parent_id, parent_depth as usize);
        }

        let mut first = flui_foundation::panic::FirstPanic::new();
        first.contain(|| self.bootstrap_repaint_boundary_flag(child_id));
        first.contain(|| self.attach_inserted_node(child_id));
        if woke {
            first.contain(|| self.scheduler.notify_visual_update());
        }
        first.resume();
        child_id
    }

    /// Sets the root render object and marks it as needing layout.
    ///
    /// This is a convenience method that:
    /// 1. Inserts the render object
    /// 2. Sets it as the root
    /// 3. Ensures it's in the dirty lists
    ///
    /// # Returns
    ///
    /// The `RenderId` of the root node.
    pub fn set_root_render_object(
        &mut self,
        render_object: Box<dyn crate::traits::RenderObject<BoxProtocol>>,
    ) -> RenderId {
        let id = self.insert(render_object);
        self.replace_root_id(Some(id));
        id
    }

    /// Bootstraps the `IS_REPAINT_BOUNDARY` storage flag from the render
    /// object's static trait answer (`RenderObject::is_repaint_boundary()`).
    ///
    /// Every node-insert path
    /// ([`Self::insert`], [`Self::insert_child_render_object`],
    /// [`Self::insert_render_node`]; [`Self::set_root_render_object`]
    /// inherits via `insert`) calls this immediately after the tree
    /// `insert` so the compositing-bits walk has accurate
    /// boundary info via the storage flag from frame 1.
    ///
    /// **Current consumer scope:** the compositing-bits walk consults
    /// `RenderNode::is_repaint_boundary_flag()`. The paint walk
    /// (`paint_subtree`) still reads `render_object.is_repaint_boundary()`
    /// directly — equivalent to the storage flag's answer; the bootstrap
    /// flag is the optimization target for a later sweep that swaps the
    /// paint check too.
    ///
    /// Before this bootstrap existed, the storage flag was effectively
    /// `false` for every node from the moment it entered the tree,
    /// which forced the compositing walk to fall through to the trait
    /// answer (`render_object().is_repaint_boundary()`) at every check
    /// site — a virtual dispatch and a divergence risk if a future
    /// caller flipped the flag dynamically.
    ///
    /// No-op if `id` is not present (defensive — every call site holds
    /// a freshly-inserted id, but a stale id passes through silently
    /// rather than panicking).
    #[inline]
    pub(super) fn bootstrap_repaint_boundary_flag(&self, id: RenderId) {
        if let Some(node) = self.render_tree.get(id) {
            let is_boundary = node.is_repaint_boundary();
            node.set_repaint_boundary_flag(is_boundary);
        }
    }

    /// ADR-0013: hands the freshly-inserted node at `id` its self-dirty
    /// [`RenderInvalidationHandle`](crate::pipeline::RenderInvalidationHandle) via
    /// [`RenderObject::attach`](crate::traits::RenderObject::attach).
    ///
    /// Called by every insertion path (`insert`, `insert_child_render_object`,
    /// `insert_sliver_child_render_object`, `insert_render_node`) right after
    /// the id is minted and its `NodeLinks` are wired, alongside the initial
    /// dirty marks those methods already issue. `pub(super)` (rather than
    /// private) so those call sites can reach it. No-op if `id` is somehow
    /// not present (defensive — every call site holds a freshly-inserted id).
    #[inline]
    pub(super) fn attach_inserted_node(&mut self, id: RenderId) {
        // Every insertion path comes through here once per node it inserts.
        #[cfg(any(test, feature = "testing"))]
        self.probes.render_object_created();
        let Some(epoch) = self
            .render_tree
            .get(id)
            .and_then(crate::storage::RenderNode::next_attachment_epoch)
        else {
            return;
        };
        let handle = self.local_dirty.bind(id, epoch);
        if let Some(node) = self.render_tree.get_mut(id) {
            let _ = node.attach(handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constraints::{BoxConstraints, SliverGeometry};
    use crate::context::{BoxLayoutContext, SliverLayoutContext};
    use crate::parent_data::{BoxParentData, SliverPhysicalParentData};
    use crate::pipeline::{LocalRenderInvalidationHandle, TextContextHandle};
    use crate::traits::{RenderBox, RenderObject, RenderSliver};
    use flui_foundation::geometry::Size;
    use flui_foundation::inspect::{Fields, Inspect};
    use flui_foundation::{Leaf, Variable};

    #[derive(Debug, Default)]
    struct CleanParentBox;

    impl Inspect for CleanParentBox {
        fn kind(&self) -> &'static str {
            "CleanParentBox"
        }

        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    impl RenderBox for CleanParentBox {
        type Arity = Variable;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            let c = ctx.constraints().loosen();
            for i in 0..ctx.child_count() {
                let _ = ctx.layout_child(i, c)?;
            }
            Ok(ctx.constraints().biggest())
        }
    }

    #[derive(Debug)]
    struct PanicInAttachBox;

    impl Inspect for PanicInAttachBox {
        fn kind(&self) -> &'static str {
            "PanicInAttachBox"
        }

        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    impl RenderBox for PanicInAttachBox {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(Size::new(10.0, 10.0))
        }

        fn attach(&mut self, _handle: LocalRenderInvalidationHandle) {
            panic!("attach boom");
        }
    }

    #[derive(Debug)]
    struct PanicInAttachSliver;

    impl Inspect for PanicInAttachSliver {
        fn kind(&self) -> &'static str {
            "PanicInAttachSliver"
        }

        fn inspect(&self, _: &mut Fields<'_>) {}
    }

    impl RenderSliver for PanicInAttachSliver {
        type Arity = Leaf;
        type ParentData = SliverPhysicalParentData;

        fn perform_layout(
            &mut self,
            _ctx: &mut SliverLayoutContext<'_, Leaf, SliverPhysicalParentData>,
        ) -> crate::RenderResult<SliverGeometry> {
            Ok(SliverGeometry::ZERO)
        }

        fn attach(&mut self, _handle: LocalRenderInvalidationHandle) {
            panic!("sliver attach boom");
        }
    }

    #[test]
    fn panicking_attach_leaves_inserted_nodes_and_parents_marked_dirty() {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        let parent = owner
            .set_root_render_object(Box::new(CleanParentBox) as Box<dyn RenderObject<BoxProtocol>>);
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
        owner.layout_pass().run_layout().expect("initial layout");
        owner.clear_all_dirty_nodes();
        assert_eq!(owner.dirty_node_count(), 0);
        assert!(!owner.render_tree.get(parent).unwrap().needs_layout());

        // 1. `insert_child_render_object` whose `attach` panics must still have scheduled
        //    both the newly-linked child and parent membership dirty (and compositing bits)
        //    before invoking `attach`.
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.insert_child_render_object(
                parent,
                Box::new(PanicInAttachBox) as Box<dyn RenderObject<BoxProtocol>>,
            )
        }));
        assert!(caught.is_err());
        let inserted_box = *owner
            .render_tree
            .children(parent)
            .last()
            .expect("box child linked");
        assert!(
            owner.scheduler.has_layout_queued(parent)
                && owner.scheduler.has_layout_queued(inserted_box)
                && owner.render_tree.get(parent).unwrap().needs_layout()
                && owner
                    .render_tree
                    .get(inserted_box)
                    .unwrap()
                    .needs_compositing_bits_update(),
            "PipelineOwner must queue both parent and inserted box child for layout and compositing bits before calling RenderObject::attach"
        );

        // Drain layout and clear dirty lists before testing sliver child insertion.
        owner.layout_pass().run_layout().expect("recover layout");
        owner.clear_all_dirty_nodes();
        assert_eq!(owner.dirty_node_count(), 0);
        assert!(!owner.render_tree.get(parent).unwrap().needs_layout());

        // 2. `insert_sliver_child_render_object` must likewise mark child + parent dirty before `attach`.
        let caught_sliver = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.insert_sliver_child_render_object(
                parent,
                Box::new(PanicInAttachSliver) as Box<dyn RenderObject<SliverProtocol>>,
            )
        }));
        assert!(caught_sliver.is_err());
        let inserted_sliver = *owner
            .render_tree
            .children(parent)
            .last()
            .expect("sliver child linked");
        assert!(
            owner.scheduler.has_layout_queued(parent)
                && owner.scheduler.has_layout_queued(inserted_sliver)
                && owner.render_tree.get(parent).unwrap().needs_layout()
                && owner
                    .render_tree
                    .get(inserted_sliver)
                    .unwrap()
                    .needs_compositing_bits_update(),
            "PipelineOwner must queue both parent and inserted sliver child for layout and compositing bits before calling RenderObject::attach"
        );

        // 3. Parentless `insert` and `insert_render_node` whose `attach` panics roll back the
        //    unreturned orphan node so `render_tree` and dirty queues leak nothing.
        owner.clear_all_dirty_nodes();
        let count_before = owner.render_tree.len();
        let caught_rootless = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.insert(Box::new(PanicInAttachBox) as Box<dyn RenderObject<BoxProtocol>>)
        }));
        assert!(caught_rootless.is_err());
        assert_eq!(
            (owner.render_tree.len(), owner.dirty_node_count()),
            (count_before, 0),
            "PipelineOwner::insert must roll back an unreturned rootless node when attach panics"
        );

        let raw_node: crate::storage::RenderNode =
            (Box::new(PanicInAttachBox) as Box<dyn RenderObject<BoxProtocol>>).into();
        let caught_raw = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            owner.insert_render_node(raw_node)
        }));
        assert!(caught_raw.is_err());
        assert_eq!(
            (owner.render_tree.len(), owner.dirty_node_count()),
            (count_before, 0),
            "PipelineOwner::insert_render_node must roll back an unreturned rootless node when attach panics"
        );
    }
}
