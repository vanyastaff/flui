//! Render-tree wiring of the element tree: render-parent order after a build, lazy sliver children, and render subtree relocation.

use flui_foundation::arena::{FrameArena, FrameVec};
use flui_foundation::{ElementId, RenderId};
use flui_rendering::{parent_data::SliverMultiBoxAdaptorParentData, pipeline::PipelineCell};

use super::{ElementNode, ElementTree, InheritedScope, compute_inherited_scope};

/// Render-bearing elements and parentless non-render roots whose direct render
/// frontiers need post-build slot-order synchronization.
#[derive(Debug, Default)]
pub(super) struct DirtyRenderOrder {
    parents: flui_foundation::SlotSet<ElementId>,
    roots: flui_foundation::SlotSet<ElementId>,
}

impl DirtyRenderOrder {
    fn is_empty(&self) -> bool {
        self.parents.is_empty() && self.roots.is_empty()
    }

    fn clear(&mut self) {
        self.parents.clear();
        self.roots.clear();
    }

    pub(super) fn remove(&mut self, id: ElementId) {
        self.parents.remove(id);
        self.roots.remove(id);
    }
}

fn append_sparse_sliver_children<A: std::alloc::Allocator + Copy>(
    render_tree: &flui_rendering::storage::RenderTree,
    parent_render: RenderId,
    desired_children: &mut Vec<RenderId, A>,
) {
    // Lazy sliver children intentionally stay out of ElementNode::child_ids;
    // their render order is recovered from SliverMultiBoxAdaptorParentData.
    let Some(parent_node) = render_tree.get(parent_render) else {
        return;
    };

    // A child the walk did not reach is a lazy sliver child when its parent
    // data says so; most parents have none, so membership in the walk's own
    // list is built only once the first such child turns up.
    let mut desired_membership: Option<flui_foundation::SlotSet<RenderId>> = None;
    let mut sparse_children: Vec<(usize, RenderId), A> = Vec::new_in(*desired_children.allocator());
    for &child in parent_node.children() {
        let Some(child_node) = render_tree.get(child) else {
            continue;
        };
        if render_tree.parent(child) != Some(parent_render) {
            continue;
        }
        let Some(index) = child_node
            .parent_data()
            .and_then(|data| data.downcast_ref::<SliverMultiBoxAdaptorParentData>())
            .map(|data| data.index)
        else {
            continue;
        };
        let desired = desired_membership.get_or_insert_with(|| {
            let mut desired = flui_foundation::SlotSet::new();
            for &child in desired_children.iter() {
                desired.insert(child);
            }
            desired
        });
        if !desired.contains(child) {
            if sparse_children.capacity() == 0 {
                // Reserved before the sparse list, so in an arena the sparse list frees last.
                desired_children.reserve(parent_node.children().len());
            }
            sparse_children.push((index, child));
        }
    }

    sparse_children.sort_unstable_by_key(|&(index, child)| (index, child));
    desired_children.reserve(sparse_children.len());
    for &(_, child) in &sparse_children {
        desired_children.push(child);
    }
}

/// The lazy sliver child `from` lives inside — the direct child of the nearest
/// element that hosts sparse children.
///
/// **Not** the nearest ancestor carrying a `sliver_slot`: a component element
/// passes its slot down to its own children, so several elements in one item
/// carry the same value and the nearest is usually a descendant
/// `SparseChildren` has never heard of. Nesting resolves correctly for the same
/// reason — the *inner* list's host is found first.
///
/// Self-inclusive, because an item whose parent is the host is itself that
/// child. Ancestors are read through `element_opt`, so a node extracted by
/// `build_scope`'s take/put window is a clean miss rather than a panic — the
/// contract for every walk reachable during a build.
///
/// Shared by the keep-alive capability (which resolves it when a lease is
/// taken) and by band eviction (which re-resolves it for every live holder, so
/// a holder grafted between slivers is re-targeted rather than pinning the row
/// it left). Two copies of this rule would drift, and the drift would be a
/// silent leak.
pub(crate) fn enclosing_sparse_child(tree: &ElementTree, from: ElementId) -> Option<ElementId> {
    let mut current_id = from;
    loop {
        let parent_id = tree.get(current_id)?.parent()?;
        let hosts = tree
            .get(parent_id)?
            .element_opt()
            .is_some_and(crate::view::ElementBase::hosts_sparse_children);
        if hosts {
            return Some(current_id);
        }
        current_id = parent_id;
    }
}

impl ElementTree {
    /// Reorder dirty render parents' direct children to match element-slot
    /// order.
    ///
    /// A render child appends itself to its render parent during mount, so when
    /// a component ancestor (a `StatelessView` or `ParentDataView`) builds its
    /// render descendant in a *later* `build_scope` iteration than a render
    /// sibling that already attached, the parent's children list ends up in
    /// attach order, not slot order. Rather than walking the whole element
    /// tree, insertions, replacements, reconciliations, and relocations record
    /// the enclosing render parent in `dirty_render_order`, and this pass walks
    /// only each dirty render parent's direct render frontier in top-down depth
    /// order.
    ///
    /// No-op when `dirty_render_order` is empty. The element walk completes
    /// before the pipeline owner is locked; the lock guards only the render
    /// tree.
    pub(crate) fn reorder_render_children_after_build(&mut self, arena: &mut FrameArena) -> usize {
        if self.dirty_render_order.is_empty() {
            return 0;
        }
        // Reset after the walk: between frames the arena holds one chunk, not the chain that grew.
        let visited = self.synchronize_render_children(arena);
        arena.reset();
        visited
    }

    /// Record the nearest enclosing render-bearing element (or the parentless
    /// non-render root above `scope` when none exists) so the post-build pass
    /// settles its direct render frontier.
    pub(in crate::tree) fn mark_render_reorder_needed_for(&mut self, scope: ElementId) {
        let mut cursor = scope;
        loop {
            let Some(node) = self.get(cursor) else {
                return;
            };
            let has_render = node
                .element_opt()
                .is_some_and(|element| element.render_id().is_some());
            if has_render {
                self.dirty_render_order.parents.insert(cursor);
                return;
            }
            if let Some(parent) = node.parent() {
                cursor = parent;
            } else {
                self.dirty_render_order.roots.insert(cursor);
                return;
            }
        }
    }

    /// Synchronize only the destination's nearest render parent's direct
    /// children for the provisional GlobalKey order.
    ///
    /// This must run before the moved element's update and observer callbacks,
    /// but a global element-tree walk would make each retake O(tree size). The
    /// walk therefore starts at the destination render element, follows only
    /// its logical descendants, and stops at each first render boundary.
    pub(super) fn synchronize_destination_render_children_for_relocation(
        &mut self,
        parent_id: ElementId,
        provisional_children: &[ElementId],
        frontier: &[(ElementId, RenderId)],
    ) -> usize {
        let mut render_element_id = Some(parent_id);
        let (render_element_id, render_parent_id, hosts_sparse, pipeline) = loop {
            let Some(element_id) = render_element_id else {
                return 0;
            };
            let Some(node) = self.get(element_id) else {
                return 0;
            };
            if let Some(render_id) = node.element().render_id() {
                let Some(pipeline) = node.element().pipeline_owner() else {
                    return 0;
                };
                break (
                    element_id,
                    render_id,
                    node.element().hosts_sparse_children(),
                    pipeline,
                );
            }
            render_element_id = node.parent();
        };

        if hosts_sparse {
            let arriving: Vec<(RenderId, Option<flui_rendering::parent_data::SliverSlot>)> =
                frontier
                    .iter()
                    .map(|&(element_id, render_id)| {
                        let slot = self.get(element_id).and_then(|node| {
                            let parent = self.get(node.parent()?)?;
                            parent.element().child_sliver_slot(node.slot)
                        });
                        (render_id, slot)
                    })
                    .collect();
            pipeline.with_mut(|owner| {
                let mut arriving_set = flui_foundation::SlotSet::new();
                let mut sparse_ordered = Vec::with_capacity(arriving.len());
                for &(render_id, slot) in &arriving {
                    arriving_set.insert(render_id);
                    if let Some(slot) = slot {
                        crate::element::behavior_commons::stamp_sliver_slot(owner, render_id, slot);
                        sparse_ordered.push((slot.logical, render_id));
                    }
                }
                if let Some(parent_node) = owner.render_tree().get(render_parent_id) {
                    for &child in parent_node.children() {
                        if arriving_set.contains(child)
                            || owner.render_tree().parent(child) != Some(render_parent_id)
                        {
                            continue;
                        }
                        if let Some(index) = owner
                            .render_tree()
                            .get(child)
                            .and_then(|node| node.parent_data())
                            .and_then(|data| data.downcast_ref::<SliverMultiBoxAdaptorParentData>())
                            .map(|data| data.index)
                        {
                            sparse_ordered.push((index, child));
                        }
                    }
                }
                sparse_ordered.sort_unstable_by_key(|&(index, child)| (index, child));
                let desired_children: Vec<RenderId> =
                    sparse_ordered.into_iter().map(|(_, child)| child).collect();
                let _ = owner.set_render_children(render_parent_id, &desired_children);
            });
            return frontier.len() + 1;
        }

        let root_children = if render_element_id == parent_id {
            provisional_children
        } else {
            self.get(render_element_id)
                .map_or(&[][..], ElementNode::child_ids)
        };
        let mut desired_children = Vec::new();
        let mut visited = 1;
        let mut stack: Vec<ElementId> = root_children.iter().rev().copied().collect();
        while let Some(element_id) = stack.pop() {
            visited += 1;
            let Some(node) = self.get(element_id) else {
                continue;
            };
            if let Some(render_id) = node.element().render_id() {
                desired_children.push(render_id);
                continue;
            }
            let children = if element_id == parent_id {
                provisional_children
            } else {
                node.child_ids()
            };
            stack.extend(children.iter().rev().copied());
        }

        pipeline.with_mut(|owner| {
            append_sparse_sliver_children(
                owner.render_tree(),
                render_parent_id,
                &mut desired_children,
            );
            let _ = owner.set_render_children(render_parent_id, &desired_children);
        });
        visited
    }

    fn synchronize_render_children(&mut self, arena: &FrameArena) -> usize {
        let mut root_renders: FrameVec<'_, RenderId> = Vec::new_in(arena);
        let mut retained_roots: FrameVec<'_, ElementId> = Vec::new_in(arena);
        let mut retained_parents: FrameVec<'_, ElementId> = Vec::new_in(arena);
        let mut stack: FrameVec<'_, ElementId> = Vec::new_in(arena);
        let mut pipeline_owner: Option<PipelineCell> = None;
        let mut visited = 0;

        for &root_id in self.dirty_render_order.roots.as_slice() {
            let Some(node) = self.get(root_id) else {
                continue;
            };
            if !node.element().lifecycle().is_active() {
                // Keep soft-removed keyed subtrees deferred without touching
                // their detached render tokens until reactivation or finalize.
                retained_roots.push(root_id);
                continue;
            }
            if node.parent().is_none() {
                stack.push(root_id);
            }
        }
        stack.reverse();
        while let Some(element_id) = stack.pop() {
            visited += 1;
            let Some(node) = self.get(element_id) else {
                continue;
            };
            if !node.element().lifecycle().is_active() {
                continue;
            }
            if let Some(render_id) = node.element().render_id() {
                if pipeline_owner.is_none() {
                    pipeline_owner = node.element().pipeline_owner();
                }
                root_renders.push(render_id);
                continue;
            }
            stack.extend(node.child_ids().iter().rev().copied());
        }

        let mut dirty_parents: FrameVec<'_, (usize, ElementId, RenderId)> =
            Vec::with_capacity_in(self.dirty_render_order.parents.len(), arena);
        for &element_id in self.dirty_render_order.parents.as_slice() {
            let Some(node) = self.get(element_id) else {
                continue;
            };
            if !node.element().lifecycle().is_active() {
                retained_parents.push(element_id);
                continue;
            }
            let Some(render_id) = node.element().render_id() else {
                continue;
            };
            if pipeline_owner.is_none() {
                pipeline_owner = node.element().pipeline_owner();
            }
            dirty_parents.push((node.depth(), element_id, render_id));
        }
        self.dirty_render_order.clear();
        for root_id in retained_roots {
            self.dirty_render_order.roots.insert(root_id);
        }
        for parent_id in retained_parents {
            self.dirty_render_order.parents.insert(parent_id);
        }

        if root_renders.is_empty() && dirty_parents.is_empty() {
            return visited;
        }
        let Some(pipeline_owner) = pipeline_owner else {
            return visited;
        };

        // Top-down order settles an ancestor's child list before any descendant
        // moves children under itself, so no intermediate step closes a cycle.
        dirty_parents.sort_unstable_by_key(|&(depth, element_id, _)| (depth, element_id));

        // Allocate the fixed-size slice table before `flat_children` so
        // `flat_children` stays at the top of the bump cursor and can extend
        // in place inside the arena chunk.
        let mut parent_slices: FrameVec<'_, (RenderId, usize, usize)> =
            Vec::with_capacity_in(dirty_parents.len(), arena);
        let mut flat_children: FrameVec<'_, RenderId> = Vec::new_in(arena);
        for &(_, render_element_id, render_parent_id) in &dirty_parents {
            let Some(parent_node) = self.get(render_element_id) else {
                continue;
            };
            visited += 1;
            let start = flat_children.len();
            stack.clear();
            stack.extend(parent_node.child_ids().iter().rev().copied());
            while let Some(element_id) = stack.pop() {
                visited += 1;
                let Some(node) = self.get(element_id) else {
                    continue;
                };
                if let Some(render_id) = node.element().render_id() {
                    flat_children.push(render_id);
                    continue;
                }
                stack.extend(node.child_ids().iter().rev().copied());
            }
            parent_slices.push((render_parent_id, start, flat_children.len()));
        }
        drop(stack);
        drop(dirty_parents);

        let mut desired_children: FrameVec<'_, RenderId> = Vec::new_in(arena);

        // Tree borrows are dropped; the checkout guards only the render tree.
        // The owner marks each parent the batch changed once it ends.
        pipeline_owner.with_mut(|owner| {
            owner.edit_render_children(|edit| {
                for &render_id in &root_renders {
                    if edit.tree().contains(render_id)
                        && let Some(current) = edit.tree().parent(render_id)
                    {
                        edit.detach_child(current, render_id);
                    }
                }

                for &(render_parent_id, start, end) in &parent_slices {
                    if !edit.tree().contains(render_parent_id) {
                        continue;
                    }
                    desired_children.clear();
                    desired_children.extend_from_slice(&flat_children[start..end]);
                    append_sparse_sliver_children(
                        edit.tree(),
                        render_parent_id,
                        &mut desired_children,
                    );
                    let _ = edit.set_children(render_parent_id, &desired_children);
                }

                #[cfg(debug_assertions)]
                {
                    for &render_id in &root_renders {
                        if edit.tree().contains(render_id) {
                            debug_assert_eq!(
                                edit.tree().parent(render_id),
                                None,
                                "reorder pass: root render node {render_id:?} still holds a render parent"
                            );
                        }
                    }
                    for &(render_parent_id, start, end) in &parent_slices {
                        if !edit.tree().contains(render_parent_id) {
                            continue;
                        }
                        for &child in &flat_children[start..end] {
                            if edit.tree().contains(child) {
                                debug_assert_eq!(
                                    edit.tree().parent(child),
                                    Some(render_parent_id),
                                    "reorder pass: render node {child:?}'s parent link disagrees with {render_parent_id:?}"
                                );
                            }
                        }
                    }
                }
            });
        });
        visited
    }

    /// Move a lazy sliver's resident child to a new logical index without
    /// remounting it: the node's slot becomes `new_slot`, and the inherited
    /// `sliver_slot` is re-derived down its composite chain (the same walk a
    /// GlobalKey relocation runs). The caller re-stamps the render
    /// descendants afterwards, since `stamp_sliver_logical_index` reads the new
    /// index. Ordering is load-bearing: the ancestry walk derives each child's
    /// `sliver_slot` from its parent's slot, so the slot is written first, and
    /// the enclosing sliver host is marked so its render children settle into
    /// the updated index order.
    pub(crate) fn relocate_sparse_child(
        &mut self,
        id: ElementId,
        new_slot: usize,
        owner: &crate::ElementOwner<'_>,
    ) {
        let mut parent = None;
        if let Some(node) = self.get_mut(id) {
            node.slot = new_slot;
            parent = node.parent();
        }
        self.recompute_subtree_ancestry(id, owner.child_manager_registry);
        if let Some(parent_id) = parent {
            self.mark_render_reorder_needed_for(parent_id);
        }
    }

    /// Recompute ancestry-derived metadata for the subtree rooted at
    /// `root_id`, top-down against each node's current parent.
    ///
    /// Needed after a GlobalKey reparent
    /// ([`try_retake_global_key`](super::global_key_retake::try_retake_global_key)):
    /// the moved subtree carries both inherited scopes and depths derived from
    /// its old ancestor chain. Leaving either stale can resolve the wrong
    /// provider or let the dirty heap rebuild a descendant before its moved
    /// parent.
    ///
    /// A node is processed only after its parent, so each child observes the
    /// parent's already-updated scope and depth. Depth and inherited scope are
    /// both refreshed before reactivating a subtree.
    /// Average/worst case O(subtree size), paid only for a reparent.
    pub(super) fn recompute_subtree_ancestry(
        &mut self,
        root_id: ElementId,
        registry: &crate::element::child_manager::ChildManagerRegistry,
    ) {
        // A `visited` set bounds the walk to each node once. The element tree
        // is acyclic by construction (`child_ids` come from the reconciler),
        // so this never trips in practice — but it converts a malformed
        // `child_ids` cycle from an unbounded hang into clean termination.
        let mut visited = flui_foundation::SlotSet::new();
        let mut stack = vec![root_id];
        while let Some(id) = stack.pop() {
            if !visited.insert(id) {
                continue;
            }
            let Some(node) = self.get(id) else {
                continue;
            };
            let node_slot = node.slot;
            let (parent_map, depth, parent_render_id, sliver_slot) = match node.parent {
                Some(parent_id) => self.get(parent_id).map_or_else(
                    || (InheritedScope::EMPTY, 0, None, None),
                    |parent| {
                        (
                            parent.inherited.clone(),
                            parent.depth() + 1,
                            parent.element().child_render_id(),
                            parent.element().child_sliver_slot(node_slot),
                        )
                    },
                ),
                None => (InheritedScope::EMPTY, 0, None, None),
            };
            let scope = {
                let node = self.get(id).expect("id resolved at loop top");
                compute_inherited_scope(&parent_map, node.element(), id)
            };
            let node = self.get_mut(id).expect("id resolved at loop top");
            node.inherited = scope;
            node.set_depth(depth);
            node.element_mut().set_parent_render_id(parent_render_id);
            node.element_mut().set_sliver_slot(sliver_slot);
            self.extend_owned_children(id, registry, &mut stack);
        }
    }
}

#[derive(Debug)]
pub(super) struct RenderRelocation {
    pub(super) pipeline: Option<PipelineCell>,
    pub(super) frontier: Vec<(ElementId, RenderId)>,
    pub(super) detached_render_subtrees: Option<flui_rendering::pipeline::DetachedRenderSubtrees>,
}

pub(super) fn collect_render_frontier(
    tree: &ElementTree,
    candidate_id: ElementId,
) -> Option<Vec<(ElementId, RenderId)>> {
    let mut frontier = Vec::new();
    let mut stack = vec![candidate_id];
    while let Some(element_id) = stack.pop() {
        let node = tree.get(element_id)?;
        if let Some(render_id) = node.element().render_id() {
            frontier.push((element_id, render_id));
            continue;
        }
        stack.extend(node.child_ids().iter().rev().copied());
    }
    Some(frontier)
}

pub(super) fn preflight_render_relocation(
    tree: &ElementTree,
    candidate_id: ElementId,
    new_parent: ElementId,
) -> Option<RenderRelocation> {
    // The destination cannot be inside the candidate's own element subtree.
    let mut cursor = Some(new_parent);
    while let Some(element_id) = cursor {
        if element_id == candidate_id {
            return None;
        }
        cursor = tree.get(element_id).and_then(ElementNode::parent);
    }

    let candidate = tree.get(candidate_id)?;
    let destination = tree.get(new_parent)?;
    let candidate_pipeline = candidate.element().pipeline_owner();
    let destination_pipeline = destination.element().pipeline_owner();
    match (&candidate_pipeline, &destination_pipeline) {
        (Some(candidate), Some(destination)) if !candidate.ptr_eq(destination) => return None,
        (Some(_), None) | (None, Some(_)) => return None,
        _ => {}
    }

    let frontier = collect_render_frontier(tree, candidate_id)?;

    if let Some(pipeline) = &candidate_pipeline {
        let destination_render_parent = destination.element().child_render_id();
        let is_valid = pipeline.with(|owner| {
            let render_tree = owner.render_tree();
            let mut moved_render_nodes = flui_foundation::SlotSet::new();
            let mut stack = Vec::new();
            for &(_, render_root) in &frontier {
                if !render_tree.contains(render_root) {
                    return false;
                }
                stack.push(render_root);
                while let Some(render_id) = stack.pop() {
                    if !moved_render_nodes.insert(render_id)
                        || destination_render_parent == Some(render_id)
                    {
                        return false;
                    }
                    let Some(node) = render_tree.get(render_id) else {
                        return false;
                    };
                    stack.extend(node.children().iter().rev().copied());
                }
            }
            true
        });
        if !is_valid {
            return None;
        }
    } else if !frontier.is_empty() {
        return None;
    }

    Some(RenderRelocation {
        pipeline: candidate_pipeline,
        frontier,
        detached_render_subtrees: None,
    })
}

pub(super) fn detach_render_relocation(relocation: &mut RenderRelocation) {
    if relocation.frontier.is_empty() {
        return;
    }
    let Some(pipeline) = &relocation.pipeline else {
        return;
    };
    let token = pipeline.with_mut(|owner| {
        let roots: Vec<_> = relocation.frontier.iter().map(|&(_, root)| root).collect();
        owner
            .detach_render_subtrees(&roots)
            .expect("BUG: render relocation preflight must guarantee a detachable disjoint batch")
    });
    relocation.detached_render_subtrees = Some(token);
}

pub(super) fn attach_render_relocation(relocation: &mut RenderRelocation) {
    if relocation.frontier.is_empty() {
        return;
    }
    let Some(pipeline) = &relocation.pipeline else {
        return;
    };
    let token = relocation
        .detached_render_subtrees
        .take()
        .expect("BUG: a render relocation with a pipeline must own its detached-subtree token");
    pipeline.with_mut(|owner| {
        owner.attach_render_subtrees(token).expect(
            "BUG: destination edge synchronization must preserve the detached render batch",
        );
    });
}
