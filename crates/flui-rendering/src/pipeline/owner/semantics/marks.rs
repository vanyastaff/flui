//! The marked nodes and what is above them, and the walk that stops where a change does
//! (ADR-0483 §2).
//!
//! A node nothing changed about contributes what it did when each of its children does, so it is
//! enough to walk the children that lead to a mark. Where all of those contribute the same again,
//! the nodes they formed take the places of the last ones in the arena, and neither the nodes above
//! nor those beside them are looked at.

use flui_foundation::arena::{FrameArena, FrameBox, FrameVec};
use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SemanticsId, SlotSet};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::storage::{RenderNode, RenderTree};

use super::collections::Membership;
use super::kept::{ChildPlace, SiblingSurroundings, SubtreeRecord, translation_of};
use super::regions::AssemblyRegions;
use super::{
    BuiltSemanticsNode, Contribution, InheritedSemantics, LastPass, SemanticsChild,
    SemanticsFragment, Walk, build_semantics_fragments, present_child, presents_children,
};

/// The most nodes above a mark [`MarkedPaths::find`] keeps room for: each pass goes over the table
/// and empties it, which costs its room, so one grown by a pass that marked a whole tree is let go.
const KEPT_PATHS_ROOM: usize = 256;

/// The nodes marked since the last pass, and the way from the root to each.
#[derive(Debug, Default)]
pub(super) struct MarkedPaths {
    marked: SlotSet<RenderId>,
    /// Those a layout went through, and nothing else marked.
    laid_out: SlotSet<RenderId>,
    /// The children of a node that are noted or above a noted one.
    towards: FxHashMap<RenderId, SmallVec<[RenderId; 1]>>,
}

impl MarkedPaths {
    /// Holds the paths to `marked` and `laid_out` in `tree`, and no others.
    pub(super) fn find(
        &mut self,
        tree: &RenderTree,
        marked: impl IntoIterator<Item = RenderId>,
        laid_out: impl IntoIterator<Item = RenderId>,
    ) {
        self.marked.clear();
        self.laid_out.clear();
        if self.towards.capacity() > KEPT_PATHS_ROOM {
            self.towards = FxHashMap::default();
        } else {
            self.towards.clear();
        }
        for id in marked {
            if self.marked.insert(id) {
                self.find_way_to(tree, id);
            }
        }
        for id in laid_out {
            if !self.is_marked(id) && self.laid_out.insert(id) {
                self.find_way_to(tree, id);
            }
        }
    }

    /// Leads from the root to `id`, which is noted for the first time.
    fn find_way_to(&mut self, tree: &RenderTree, id: RenderId) {
        let mut unseen = !self.towards.contains_key(&id);
        let mut child = id;
        while unseen && let Some(parent) = tree.parent(child) {
            let is_noted = self.is_marked(parent) || self.is_laid_out(parent);
            let towards = self.towards.entry(parent).or_default();
            unseen = towards.is_empty() && !is_noted;
            towards.push(child);
            child = parent;
        }
    }

    pub(super) fn is_marked(&self, id: RenderId) -> bool {
        self.marked.contains(id)
    }

    /// Whether a layout went through `id`, which nothing else marked.
    pub(super) fn is_laid_out(&self, id: RenderId) -> bool {
        self.laid_out.contains(id)
    }

    /// Whether `id` is noted or above one that is.
    pub(super) fn contains(&self, id: RenderId) -> bool {
        self.is_marked(id) || self.is_laid_out(id) || self.towards.contains_key(&id)
    }

    /// Every noted node and every node above one.
    pub(super) fn nodes(&self) -> impl Iterator<Item = RenderId> {
        self.marked
            .as_slice()
            .iter()
            .chain(self.laid_out.as_slice())
            .chain(self.towards.keys())
            .copied()
    }

    /// The children of `id` that are noted or above a noted one.
    pub(super) fn below(&self, id: RenderId) -> &[RenderId] {
        self.towards.get(&id).map_or(&[], SmallVec::as_slice)
    }
}

/// A node that takes the place of the one it was in the last tree, under the same parent.
pub(super) struct InPlace<'f> {
    pub(super) id: SemanticsId,
    pub(super) node: FrameBox<'f, BuiltSemanticsNode<'f>>,
    /// What the last tree held of the node's place among the sets and tables above it.
    pub(super) membership: Option<Membership>,
}

/// A node that contributes what it did though something below it was walked.
#[derive(Debug, Clone, Copy)]
pub(super) struct UnchangedNode {
    pub(super) id: RenderId,
    /// Where it stands in the window.
    pub(super) at: Offset,
    /// The node's, now.
    pub(super) layout_generation: u32,
}

/// What the pass has settled below the nodes that stand.
pub(super) struct Standing<'f> {
    /// The nodes to put in place, those below another before it.
    pub(super) in_place: FrameVec<'f, InPlace<'f>>,
    /// The nodes that contribute what they did though something below them was walked, with where
    /// each stands: their records go on.
    pub(super) nodes: FrameVec<'f, UnchangedNode>,
}

impl<'f> Standing<'f> {
    pub(super) fn new(built: &'f FrameArena) -> Self {
        Self {
            in_place: Vec::new_in(built),
            nodes: Vec::new_in(built),
        }
    }

    pub(super) fn clear(&mut self) {
        self.in_place.clear();
        self.nodes.clear();
    }
}

/// What the children of a node that lead to a mark contribute, walked before the others.
pub(super) enum MarkedChildren<'f> {
    /// The same as in the last tree, all of them, and so does the node.
    Stand,
    /// Something else, or there is no telling: the node is assembled with these.
    Changed(FrameVec<'f, (RenderId, Option<Contribution<'f>>)>),
}

/// How many children leading to a mark are worth walking ahead of the rest. With more of them, the
/// lookup of each child beside them is no longer what a pass costs.
const FEW: usize = 8;

/// Walks the children of `id`, about which nothing changed, that lead to a mark.
pub(super) fn walk_marked_children<'f>(
    walk: Walk<'_>,
    last: LastPass<'_>,
    id: RenderId,
    node: &RenderNode,
    handed_down: &InheritedSemantics,
    regions: &mut AssemblyRegions<'f>,
) -> MarkedChildren<'f> {
    // Marks under one that presents no child change nothing about it.
    let marked = if presents_children(id, node, regions.paint_poison) {
        last.marks.below(id)
    } else {
        &[]
    };
    if marked.len() > FEW {
        return MarkedChildren::Changed(Vec::new_in(regions.arena));
    }
    // In the order a walk of all the children comes to them, so an error names the same node.
    let mut marked: SmallVec<[(usize, RenderId); FEW]> = marked
        .iter()
        .filter_map(|&child_id| Some((walk.tree.child_index(id, child_id)?, child_id)))
        .collect();
    marked.sort_unstable_by_key(|&(slot, _)| slot);
    let mut walked: FrameVec<'f, (RenderId, Option<Contribution<'f>>)> =
        Vec::with_capacity_in(marked.len(), regions.arena);
    let mut records: SmallVec<[(RenderId, SubtreeRecord); 1]> = SmallVec::new();
    let mut stand = true;
    for &(slot, child_id) in &marked {
        // One the node does not present contributes nothing, as before.
        let Some(child) = present_child(
            walk.tree,
            id,
            node,
            slot,
            child_id,
            handed_down.transform,
            handed_down.clips,
        ) else {
            continue;
        };
        // A child without a record cannot be taken from the arena, which it has to be when another
        // of these changed.
        let record = last.subtrees.record(child_id);
        let recorded = record.is_some();
        let above = handed_down.for_child(&child);
        let contribution = build_semantics_fragments(
            walk,
            child_id,
            &above,
            recorded || marked.len() == 1,
            regions,
        );
        stand &= match &contribution {
            Some(Contribution::AsBefore) => true,
            Some(Contribution::Fragments(fragments)) if recorded => {
                let shared = SiblingSurroundings::with(None, &above, child.is_only_offset, record);
                let place = ChildPlace {
                    id: child_id,
                    node: child.node,
                    parent: id,
                    above: &above,
                    shared: shared.as_ref(),
                    record,
                };
                match SubtreeRecord::of(place, fragments)
                    .filter(|record| place.stands(record, fragments, last.arena))
                {
                    Some(record) => {
                        records.push((child_id, record));
                        true
                    }
                    None => false,
                }
            }
            _ => false,
        };
        walked.push((child_id, contribution));
    }
    if !stand {
        return MarkedChildren::Changed(walked);
    }
    for (child_id, contribution) in walked {
        let Some(Contribution::Fragments(fragments)) = contribution else {
            continue;
        };
        for fragment in fragments.nodes {
            // One that was kept is in its place.
            let SemanticsFragment::Formed(SemanticsChild::Built(node)) = fragment else {
                continue;
            };
            let (id, membership) = last
                .subtrees
                .last_place(child_id, node.source, last.arena)
                .expect("BUG: a node that stands was in the last tree");
            regions.standing.in_place.push(InPlace {
                id,
                node,
                membership,
            });
        }
    }
    regions.staged.extend(records);
    regions.standing.nodes.push(UnchangedNode {
        id,
        at: translation_of(handed_down.transform),
        layout_generation: node.layout_generation(),
    });
    MarkedChildren::Stand
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;
    use crate::testing::stale::RenderUnmarked;

    /// A tree of one child under another, `depth` nodes deep, and its nodes from the root.
    fn chain(depth: usize) -> (RenderTree, Vec<RenderId>) {
        let node = || {
            let label = Rc::new(Cell::new("node"));
            Box::new(RenderUnmarked::labeled(label))
        };
        let mut tree = RenderTree::new();
        let mut nodes = vec![tree.insert_box(node())];
        for _ in 1..depth {
            let parent = *nodes.last().expect("the root is there");
            nodes.push(
                tree.insert_box_child(parent, node())
                    .expect("a live parent"),
            );
        }
        (tree, nodes)
    }

    #[test]
    fn a_mark_above_another_is_led_to_once_in_either_order() {
        let (tree, nodes) = chain(4);
        for marked in [[nodes[1], nodes[3]], [nodes[3], nodes[1]]] {
            let mut marks = MarkedPaths::default();
            marks.find(&tree, marked, []);
            for (above, below) in nodes.iter().zip(&nodes[1..]) {
                assert_eq!(marks.below(*above), [*below]);
            }
            assert_eq!(marks.below(nodes[3]), []);
            assert!(nodes.iter().all(|&node| marks.contains(node)));
            assert_eq!(
                nodes
                    .iter()
                    .map(|&node| marks.is_marked(node))
                    .collect::<Vec<_>>(),
                [false, true, false, true]
            );
        }
    }

    /// A pass pays for the paths it finds, not for the most one ever found.
    #[test]
    fn the_table_of_paths_lets_go_of_the_room_a_whole_tree_took() {
        let (tree, nodes) = chain(KEPT_PATHS_ROOM + 2);
        let mut marks = MarkedPaths::default();
        marks.find(&tree, nodes.iter().copied(), []);
        assert_eq!(marks.towards.len(), nodes.len() - 1);
        assert!(marks.towards.capacity() > KEPT_PATHS_ROOM);
        marks.find(&tree, [nodes[1]], []);
        assert_eq!(marks.towards.len(), 1);
        assert!(marks.towards.capacity() <= KEPT_PATHS_ROOM);
    }
}
