//! Insertion of render objects into the owner's render tree and the dirty marks a new node starts
//! with.

use flui_foundation::RenderId;
use flui_foundation::panic::FirstPanic;

use crate::protocol::{BoxProtocol, Protocol};
use crate::storage::RenderNode;
use crate::traits::RenderObject;

use super::PipelineOwner;
use super::removed_nodes::RemovedNodes;

/// A render object that entered the tree of a
/// [`PipelineCell`](super::PipelineCell).
///
/// It stands there whatever the visual-update callback did, which belongs to
/// the host and not to the render object: whoever inserted it learns its id
/// first and then goes on with the panic of the callback.
#[derive(Debug)]
#[must_use = "`wake` may hold a panic of the host, and the id is the only way back to the node"]
pub struct InsertedRenderObject {
    /// The id of its node.
    pub id: RenderId,
    /// The panic of the visual-update callback, if it was asked and panicked.
    pub wake: FirstPanic,
}

impl PipelineOwner {
    /// Inserts a render object with no parent and queues it for layout, for
    /// compositing bits and for its first paint: with no parent whose layout
    /// and paint reach it, it is the root of that work itself.
    ///
    /// A node that has a parent enters through
    /// [`Self::insert_child_render_object`], which gives it no entry of its own.
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted node.
    ///
    /// # Panics
    ///
    /// Resumes a panic of the render object's `attach` or of the visual-update
    /// callback. The node leaves the tree first, since no caller holds its id.
    pub fn insert<P>(&mut self, render_object: Box<dyn RenderObject<P>>) -> RenderId
    where
        P: Protocol,
        RenderNode: From<Box<dyn RenderObject<P>>>,
    {
        self.insert_render_node(render_object.into())
    }

    /// Inserts a render object of either protocol as the last child of
    /// `parent_id` and marks the parent for what its child membership decides:
    /// layout, compositing bits and, while semantics is on, semantics.
    ///
    /// The layout mark climbs to the nearest relayout boundary and queues that
    /// one, as any layout mark does, and the compositing mark climbs likewise;
    /// a parent already marked queues nothing more. The child gets no entry of
    /// its own in the layout, compositing or paint queue. Its constraints come
    /// from the parent's layout, so an entry of a node never laid out is one
    /// the layout pass drops; and a new node starts in need of both, so the
    /// pass that serves the parent reaches it. Building a subtree of `n` nodes
    /// top-down therefore adds one entry to the layout queue, not `n`.
    /// Semantics has no such climb: each node that gains a child is queued.
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted child, or `None`, with `render_object`
    /// dropped, when `parent_id` is not in the tree.
    ///
    /// # Panics
    ///
    /// Resumes a panic of the render object's `attach` or of the visual-update
    /// callback. The child leaves the tree first, since no caller holds its id,
    /// and the parent stays marked.
    pub fn insert_child_render_object<P>(
        &mut self,
        parent_id: RenderId,
        render_object: Box<dyn RenderObject<P>>,
    ) -> Option<RenderId>
    where
        P: Protocol,
        RenderNode: From<Box<dyn RenderObject<P>>>,
    {
        let inserted = self
            .try_insert_child_node(parent_id, render_object.into())
            .transpose()?;
        Some(self.keep_unless_failed(inserted))
    }

    /// Inserts a raw `RenderNode` directly into the tree, with no parent.
    ///
    /// [`Self::insert`] for a caller that holds the node already wrapped in its
    /// protocol.
    ///
    /// # Returns
    ///
    /// The `RenderId` of the inserted node.
    pub fn insert_render_node(&mut self, node: RenderNode) -> RenderId {
        let inserted = self.try_insert_node(node);
        self.keep_unless_failed(inserted)
    }

    /// The id of the inserted node, for a caller that gets nothing where the
    /// insertion unwinds: a node whose wake panicked leaves the tree again.
    fn keep_unless_failed(
        &mut self,
        inserted: Result<InsertedRenderObject, RemovedNodes>,
    ) -> RenderId {
        let removed = match inserted {
            Ok(InsertedRenderObject { id, wake }) => {
                if !wake.is_held() {
                    return id;
                }
                let mut removed = self.take_removed_render_object(id);
                // A hook that panics on the way out panics second.
                removed.failure = wake;
                removed
            }
            Err(removed) => removed,
        };
        removed.refuse()
    }

    /// [`Self::insert_render_node`], which hands the node of a refused
    /// insertion back undropped, and answers the wake's panic beside the id.
    pub(super) fn try_insert_node(
        &mut self,
        node: RenderNode,
    ) -> Result<InsertedRenderObject, RemovedNodes> {
        let id = self.render_tree.insert(node);
        let woke = self.queue_parentless(id);
        self.finish_insertion(id, woke)
    }

    /// Queues the parentless node `id` for layout, for compositing bits and
    /// for its first paint. Returns whether the host is owed a wake.
    fn queue_parentless(&mut self, id: RenderId) -> bool {
        let depth = self.render_tree.depth(id).unwrap_or(0) as usize;
        let mut woke = self.scheduler.commit_node_needing_layout(id, depth);
        woke |= self
            .scheduler
            .commit_needs_compositing_bits_update(&self.render_tree, id);
        woke |= self.scheduler.commit_initial_paint(id, depth);
        woke
    }

    /// Queues `id`, which is becoming the root, when it was never laid out: a
    /// child that lost its parent before the parent's layout reached it has
    /// no entry of its own.
    pub(super) fn queue_new_root(&mut self, id: RenderId) {
        if self
            .render_tree
            .get(id)
            .is_some_and(RenderNode::needs_layout)
            && self.queue_parentless(id)
        {
            self.scheduler.notify_visual_update();
        }
    }

    /// [`Self::insert_child_render_object`] for a node, which hands the node of
    /// a refused insertion back undropped, and answers the wake's panic beside
    /// the id.
    pub(super) fn try_insert_child_node(
        &mut self,
        parent_id: RenderId,
        node: RenderNode,
    ) -> Result<Option<InsertedRenderObject>, RemovedNodes> {
        let Some(child_id) = self.render_tree.insert_child(parent_id, node) else {
            return Ok(None);
        };
        let mut woke =
            self.scheduler
                .commit_needs_layout(&mut self.render_tree, parent_id, &mut |visited| {
                    self.layout_poison.unpoison(visited);
                });
        // The parent first: under a marked parent the child's own mark adds no entry.
        for id in [parent_id, child_id] {
            woke |= self
                .scheduler
                .commit_needs_compositing_bits_update(&self.render_tree, id);
        }
        if self.semantics_enabled()
            && let Some(parent) = self.render_tree.get(parent_id)
        {
            let parent_depth = usize::from(parent.depth());
            woke |= self
                .scheduler
                .commit_node_needing_semantics(parent_id, parent_depth);
        }
        self.finish_insertion(child_id, woke).map(Some)
    }

    /// Runs the code of others an insertion owes the node `id`, once every
    /// mark of the insertion is committed: its `attach`, then, when `woke`,
    /// the visual-update callback.
    ///
    /// A panic of `attach` refuses the node, which is taken back out. The
    /// caller destroys it, outside the borrow of this owner where it has one,
    /// and resumes the panic ([`RemovedNodes::refuse`]). The wake is delivered
    /// even then: the parent of the child stays marked, and a mark may have
    /// resumed a layout that waited for its text, whose own wake it took. A
    /// panic of the wake refuses nothing, and comes after one of `attach`.
    fn finish_insertion(
        &mut self,
        id: RenderId,
        woke: bool,
    ) -> Result<InsertedRenderObject, RemovedNodes> {
        let mut refused = FirstPanic::new();
        refused.contain(|| self.bootstrap_repaint_boundary_flag(id));
        refused.contain(|| self.attach_inserted_node(id));
        let mut wake = FirstPanic::new();
        if woke {
            wake.contain(|| self.scheduler.notify_visual_update());
        }
        if !refused.is_held() {
            return Ok(InsertedRenderObject { id, wake });
        }
        let mut removed = self.take_removed_render_object(id);
        // A hook that panics on the way out panics second.
        removed.failure = refused;
        Err(removed)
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
    /// (`enter_node`) still reads `render_object.is_repaint_boundary()`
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
    /// [`RenderObject::attach`].
    ///
    /// Called by every insertion path (`insert`, `insert_child_render_object`,
    /// `insert_render_node`) right after the id is minted and its `NodeLinks`
    /// are wired, alongside the initial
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
            .and_then(RenderNode::next_attachment_epoch)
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
    use crate::protocol::SliverProtocol;
    use crate::traits::{RenderBox, RenderSliver};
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
    struct PanicInAttachBox {
        detach_panics: bool,
    }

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

        fn detach(&mut self) {
            assert!(!self.detach_panics, "detach boom");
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

    /// An insertion whose `attach` panics leaves no node behind, since it unwinds before it
    /// returns the id, and none when the node's `detach` panics too as it is taken back out. The
    /// parent of the child that did not enter is still marked, queued and woken for, and it lays
    /// out as before; a node with no parent leaves no mark. The host is woken either way: the marks
    /// may have resumed a layout that waited for its text.
    #[test]
    fn an_insertion_whose_attach_panics_leaves_no_node() {
        type Insertion = fn(&mut PipelineOwner, RenderId);
        let insertions: [(&str, Insertion, bool); 5] = [
            (
                "a box child",
                |owner, parent| {
                    let child: Box<dyn RenderObject<BoxProtocol>> = Box::new(PanicInAttachBox {
                        detach_panics: false,
                    });
                    let _ = owner.insert_child_render_object(parent, child);
                },
                true,
            ),
            (
                "a box child whose `detach` panics too",
                |owner, parent| {
                    let child: Box<dyn RenderObject<BoxProtocol>> = Box::new(PanicInAttachBox {
                        detach_panics: true,
                    });
                    let _ = owner.insert_child_render_object(parent, child);
                },
                true,
            ),
            (
                "a sliver child",
                |owner, parent| {
                    let child: Box<dyn RenderObject<SliverProtocol>> =
                        Box::new(PanicInAttachSliver);
                    let _ = owner.insert_child_render_object(parent, child);
                },
                true,
            ),
            (
                "a render object with no parent",
                |owner, _| {
                    let node: Box<dyn RenderObject<BoxProtocol>> = Box::new(PanicInAttachBox {
                        detach_panics: false,
                    });
                    let _ = owner.insert(node);
                },
                false,
            ),
            (
                "a node with no parent",
                |owner, _| {
                    let _ =
                        owner.insert_render_node(RenderNode::new_box(Box::new(PanicInAttachBox {
                            detach_panics: true,
                        })));
                },
                false,
            ),
        ];
        for (name, insertion, has_parent) in insertions {
            let mut owner = PipelineOwner::new(TextContextHandle::standalone());
            let parent = owner.set_root_render_object(Box::new(CleanParentBox));
            owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(100.0, 100.0))));
            owner.layout_pass().run_layout().expect("initial layout");
            owner.clear_all_dirty_nodes();
            crate::testing::raw_tree::clear_dirty_flags(&mut owner, parent);
            let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let woken = std::sync::Arc::clone(&wakes);
            owner.set_on_need_visual_update(move || {
                woken.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
            let nodes = owner.render_tree.len();

            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                insertion(&mut owner, parent);
            }));

            let payload = caught.expect_err("the panic of `attach` goes on");
            assert!(
                flui_foundation::panic::payload_text(payload.as_ref())
                    .is_some_and(|text| text.ends_with("attach boom")),
                "{name}: the first panic is the one raised"
            );
            assert_eq!(owner.render_tree.len(), nodes, "{name}: the node left");
            assert!(owner.render_tree.children(parent).is_empty(), "{name}");
            let parent_node = owner.render_tree.get(parent).expect("the parent stays");
            assert_eq!(
                (
                    parent_node.needs_layout(),
                    parent_node.needs_compositing_bits_update(),
                    owner.scheduler.has_layout_queued(parent),
                    wakes.load(std::sync::atomic::Ordering::Relaxed),
                ),
                (has_parent, has_parent, has_parent, 1),
                "{name}: the parent's marks, its queue entry and the wake"
            );
            if !has_parent {
                assert_eq!(owner.dirty_node_count(), 0, "{name}: no mark is left");
            }
            owner
                .layout_pass()
                .run_layout()
                .expect("the parent lays out");
        }
    }
}
