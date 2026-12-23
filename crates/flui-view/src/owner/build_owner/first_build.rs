//! The first build of a subtree: an element whose child list is empty has its children mounted and
//! built depth first, each before its next sibling mounts.
//!
//! None of these elements was ever built, so none of them has anything a rebuild has to look up: no
//! queued cause, no pending dependency change, no provider it read before, no old child to match. The
//! dirty queue orders rebuilds of unrelated elements; here the parent is always built before the
//! child, and the child is reached through the view its parent just returned.
//!
//! A sibling mounts once everything before it in the child list is built, so below a render element
//! render objects attach in slot order, and a mount there does not mark the render parent for a
//! reorder. The children of a component the queue built do: their render parent may already hold
//! the render objects of later siblings.

use super::{BuildOwner, raise};
use crate::RebuildReason;
use crate::context::DependentRecord;
use crate::tree::{ElementTree, InsertedChild};
use crate::view::ChildViews;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{ElementId, RebuildReasons};

/// Why every element of a first build is built.
const FIRST_BUILD: RebuildReasons = RebuildReasons::from_reason(RebuildReason::InitialMount);

/// An element whose children are being mounted. Those before `next` are settled: built with their
/// whole subtree, replaced by an error view that waits in the queue, or brought here by a
/// `GlobalKey`, which queues what is dirty; and a `GlobalKey` below a later one may have taken one
/// away again.
struct GrowingElement {
    id: ElementId,
    views: ChildViews,
    next: usize,
    /// Whether every render object below this element attaches after the ones before it in slot
    /// order: true from the first render object built here down.
    attaches_in_order: bool,
}

/// The path from the element a first build started at to the one being built.
///
/// Its own stack rather than the thread's, so the depth of a tree is bounded by memory.
#[derive(Default)]
pub(super) struct GrowingPath {
    elements: Vec<GrowingElement>,
    /// The mounted child whose build has not finished.
    building: Option<ElementId>,
}

impl BuildOwner {
    /// Mount `views` as the children of `root`, whose child list is empty, and build everything
    /// below them.
    ///
    /// A child that panics while it mounts leaves its place to the error view, built here. One
    /// whose lifecycle hook panics while it is built is replaced by the error view, which waits in
    /// the dirty queue. Any other panic, one of the error view itself included, leaves the elements
    /// that miss a child queued, so that the next drain mounts the rest, and then propagates.
    pub(super) fn build_first_children(
        &mut self,
        tree: &mut ElementTree,
        root: ElementId,
        root_reasons: RebuildReasons,
        views: ChildViews,
        owed_frame: &mut bool,
        records: &mut Vec<DependentRecord>,
    ) {
        if views.is_empty() {
            return;
        }
        // What the pass mounts is build input its caller did not author, and it owes a frame, as
        // queued builds do.
        self.external_inbox.note_local_admission();
        *owed_frame = true;

        let mut path = std::mem::take(&mut self.growing_path);
        debug_assert!(path.elements.is_empty(), "every first build ends its path");
        let attaches_in_order = tree.get(root).is_some_and(|node| {
            let element = node.element();
            element.render_id().is_some() && !element.hosts_sparse_children()
        });
        tree.reserve_children(root, views.len());
        path.elements.push(GrowingElement {
            id: root,
            views,
            next: 0,
            attaches_in_order,
        });

        let mut caught = FirstPanic::new();
        let grown = caught.contain(|| self.grow(tree, &mut path, owed_frame, records));
        if grown.is_none() {
            self.requeue_growing_path(tree, &path, root, root_reasons);
            // The views no child was mounted from are dropped here, and a view is user code.
            for element in path.elements {
                caught.contain(|| drop(element));
            }
            raise(caught);
        }
        self.growing_path = path;
    }

    fn grow(
        &mut self,
        tree: &mut ElementTree,
        path: &mut GrowingPath,
        owed_frame: &mut bool,
        records: &mut Vec<DependentRecord>,
    ) {
        while let Some(parent) = path.elements.last_mut() {
            let slot = parent.next;
            let Some(view) = parent.views.get(slot) else {
                path.elements.pop();
                continue;
            };
            let (parent_id, attaches_in_order) = (parent.id, parent.attaches_in_order);
            let inserted = tree.mount_next_child(
                view,
                parent_id,
                slot,
                attaches_in_order,
                &mut self.element_owner_in_pass(owed_frame),
            );
            parent.next += 1;
            let id = match inserted {
                InsertedChild::Minted(id) => id,
                InsertedChild::Retaken(id) => {
                    if let Some(node) = tree.get(id)
                        && node.element().is_dirty()
                    {
                        let depth = node.depth();
                        self.element_owner_in_pass(owed_frame).schedule_build_for(
                            id,
                            depth,
                            RebuildReason::InitialMount,
                        );
                    }
                    continue;
                }
            };

            path.building = Some(id);
            let rebuild_span = tracing::trace_span!(
                target: "flui.tree",
                "element_rebuild",
                element = id.as_u64(),
                reasons = u64::from(FIRST_BUILD.bits()),
            );
            let _rebuild_entered = rebuild_span.enter();
            let built = self.run_build_half(
                tree,
                id,
                Some((parent_id, slot)),
                false,
                owed_frame,
                records,
            );
            let views = match built {
                Ok(built) => built.views,
                Err(caught) => {
                    self.replace_failed_lifecycle_element(
                        tree,
                        id,
                        Some((parent_id, slot)),
                        caught,
                    )
                    .unwrap_or_else(|caught| raise(caught));
                    path.building = None;
                    continue;
                }
            };
            self.note_built(tree, id, FIRST_BUILD);
            self.record_reads(tree, records);
            self.refresh_provided_scope(tree, id);
            path.building = None;

            if !views.is_empty() {
                let (has_render, hosts_sparse) = tree.get(id).map_or((false, false), |node| {
                    let element = node.element();
                    (
                        element.render_id().is_some(),
                        element.hosts_sparse_children(),
                    )
                });
                tree.reserve_children(id, views.len());
                path.elements.push(GrowingElement {
                    id,
                    views,
                    next: 0,
                    attaches_in_order: if has_render {
                        !hosts_sparse
                    } else {
                        attaches_in_order
                    },
                });
            }
        }
    }

    /// After a panic that no error view stands in for: queue every element of the path that still
    /// misses a child, and the one whose build did not finish.
    #[cold]
    fn requeue_growing_path(
        &mut self,
        tree: &mut ElementTree,
        path: &GrowingPath,
        root: ElementId,
        root_reasons: RebuildReasons,
    ) {
        let unfinished = path
            .elements
            .iter()
            .filter(|element| element.next < element.views.len())
            .map(|element| element.id);
        for id in unfinished.chain(path.building) {
            tree.mark_needs_build(id);
            // A child whose mount failed after it attached is in no child list: the reorder takes
            // its render object off the render parent.
            tree.mark_render_reorder_needed_for(id);
            let Some(depth) = tree.get(id).map(crate::tree::ElementNode::depth) else {
                continue;
            };
            let reasons = if id == root {
                root_reasons
            } else {
                FIRST_BUILD
            };
            match self.dirty_reasons.entry(id) {
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(reasons);
                    self.dirty_elements.push(id, depth);
                }
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().merge(reasons);
                }
            }
        }
    }
}
