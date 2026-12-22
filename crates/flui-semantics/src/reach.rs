//! Which children past the edge of a clipping node assistive technology
//! reaches, and how an adapter hears that one came into reach (ADR-0483 §7).
//!
//! AccessKit's filter (`accesskit_consumer::common_filter`) leaves out a child
//! that lies wholly outside a parent that clips its children, unless the
//! sibling next to it lies inside. It is judged again on every read, but an
//! adapter is told only of nodes whose own data changed, and the AT-SPI one
//! registers a node with the desktop when it is told that the filter no longer
//! leaves it out. Content that scrolls moves its container and no row, so a row
//! that comes into reach is told of here: its data changes by a distance no
//! reader sees.

use flui_foundation::SemanticsId;
use flui_foundation::geometry::{Offset, Rect};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::accesskit_translation::{PublishView, is_transparent_to_readers};
use crate::identity::AccessibilityNodeId;
use crate::node::SemanticsNode;
use crate::tree::SemanticsTree;

/// How far a node told of anew lies from where it was last published, in
/// logical pixels.
const TOLD_ANEW: f64 = 1.0 / 1_048_576.0;

/// How close to an edge a child's side may lie for the adapter's own
/// arithmetic, which scales by the device pixel ratio, to put it on either
/// side of it.
const UNSURE: f64 = 1.0 / 1_048_576.0;

/// Where a child lies against the rect of the node that clips it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Inside,
    /// Its side touches the edge.
    Unsure,
    Outside,
}

/// Whether the filter leaves a child of a clipping node in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    InReach,
    /// A child or the sibling next to it touches the edge, so the adapter may
    /// judge it either way.
    Unsure,
    OutOfReach,
}

/// What an adapter was last told of a child of a clipping node.
#[derive(Debug, Clone, Copy)]
struct Told {
    reach: Reach,
    /// The node is published [`TOLD_ANEW`] from its place.
    shifted: bool,
}

/// The children of clipping nodes whose reach the adapter was told of, but for
/// those in reach and published in their place, which is what a node without
/// an entry is.
#[derive(Debug, Default)]
pub(crate) struct ReachTable {
    told: FxHashMap<AccessibilityNodeId, Told>,
}

impl ReachTable {
    /// What publication reads of `node`: the tree's view of it, moved by its
    /// shift.
    pub(crate) fn view<'a>(
        &self,
        tree: &SemanticsTree,
        node: &'a SemanticsNode,
    ) -> Option<PublishView<'a>> {
        let mut view = tree.publish_view(node)?;
        view.origin += self.shift(view.id);
        Some(view)
    }

    /// How far from its place the node `id` is published.
    fn shift(&self, id: AccessibilityNodeId) -> Offset {
        match self.told.get(&id) {
            Some(told) if told.shifted => Offset::new(TOLD_ANEW, 0.0),
            _ => Offset::ZERO,
        }
    }

    /// Finds the children that came into reach or left it since the last call
    /// and marks them dirty, so the publication that follows sends them. Only
    /// the children of clipping nodes at or above a dirty node are looked at.
    pub(crate) fn settle(&mut self, tree: &mut SemanticsTree) {
        let mut clipping: FxHashSet<SemanticsId> = FxHashSet::default();
        for id in tree.dirty_nodes() {
            clipping.extend(clips_for_readers(tree, id).then_some(id));
            clipping.extend(reader_parent(tree, id).filter(|&id| clips_for_readers(tree, id)));
        }
        let mut anew = Vec::new();
        let mut sides = Vec::new();
        for id in clipping {
            sides.clear();
            list_children(tree, id, &mut sides);
            for (index, &(child, _)) in sides.iter().enumerate() {
                let next_to_it = index.saturating_sub(1)..(index + 2).min(sides.len());
                let reach =
                    sides[next_to_it]
                        .iter()
                        .fold(Reach::OutOfReach, |reach, &(_, side)| match (reach, side) {
                            (Reach::InReach, _) | (_, Side::Inside) => Reach::InReach,
                            (Reach::Unsure, _) | (_, Side::Unsure) => Reach::Unsure,
                            (Reach::OutOfReach, Side::Outside) => Reach::OutOfReach,
                        });
                if let Some(identity) = tree.get(child).and_then(SemanticsNode::accessibility_id)
                    && self.tell(identity, reach)
                {
                    anew.push(child);
                }
            }
        }
        for id in anew {
            tree.mark_dirty(id);
        }
    }

    /// Records that `id` has `reach`; `true` when the adapter has to hear of
    /// it again.
    fn tell(&mut self, id: AccessibilityNodeId, reach: Reach) -> bool {
        let last = self.told.get(&id).copied().unwrap_or(Told {
            reach: Reach::InReach,
            shifted: false,
        });
        let anew = last.reach != reach || reach == Reach::Unsure;
        let shifted = last.shifted != anew;
        if reach == Reach::InReach && !shifted {
            self.told.remove(&id);
        } else if anew {
            self.told.insert(id, Told { reach, shifted });
        }
        anew
    }

    /// Forgets the nodes that left the tree.
    pub(crate) fn retain_live(&mut self, tree: &SemanticsTree) {
        self.told
            .retain(|id, _| tree.is_accessibility_id_live(id.as_u64()));
    }
}

/// Whether the filter judges the children of `id` against its rect: it clips
/// them, is a node a reader sees, since the filter asks the nearest of those,
/// and is not the root, which publishes that it clips nothing.
fn clips_for_readers(tree: &SemanticsTree, id: SemanticsId) -> bool {
    tree.get(id)
        .is_some_and(|node| node.clips_children() && !looks_through(node))
        && tree.root() != Some(id)
}

/// The nearest ancestor of `id` a reader sees.
fn reader_parent(tree: &SemanticsTree, id: SemanticsId) -> Option<SemanticsId> {
    let mut current = tree.parent(id)?;
    for _ in 0..tree.len() {
        if !looks_through(tree.get(current)?) {
            return Some(current);
        }
        current = tree.parent(current)?;
    }
    None
}

/// Whether the filter leaves `node` out and its children in.
fn looks_through(node: &SemanticsNode) -> bool {
    !node.config().is_focused() && is_transparent_to_readers(node.config().attributes())
}

/// The children of `clipping` as the filter lists them, in order, with where
/// each lies against its rect.
fn list_children(
    tree: &SemanticsTree,
    clipping: SemanticsId,
    children: &mut Vec<(SemanticsId, Side)>,
) {
    let Some(node) = tree.get(clipping) else {
        return;
    };
    let edge = node.rect();
    let mut pending: Vec<(SemanticsId, Offset)> = Vec::new();
    let below = |pending: &mut Vec<(SemanticsId, Offset)>, node: &SemanticsNode, space: Offset| {
        pending.extend(node.children().iter().rev().map(|&child| (child, space)));
    };
    below(&mut pending, node, Offset::ZERO);
    // A cycle a hand-built tree can hold ends the walk.
    let mut left = tree.len();
    while let Some((id, space)) = pending.pop() {
        let Some(node) = tree.get(id) else {
            continue;
        };
        if left == 0 {
            return;
        }
        left -= 1;
        let space = space + node.origin();
        if looks_through(node) {
            below(&mut pending, node, space);
        } else if node.config().is_focused() || !node.config().is_hidden() {
            children.push((id, side(&node.rect().translate_offset(space), &edge)));
        }
    }
}

/// Where `rect` lies against `edge`: outside when they share no area, as the
/// filter has it.
fn side(rect: &Rect<f64>, edge: &Rect<f64>) -> Side {
    let across = rect.right().min(edge.right()) - rect.left().max(edge.left());
    let down = rect.bottom().min(edge.bottom()) - rect.top().max(edge.top());
    let shared = across.min(down);
    if shared > UNSURE {
        Side::Inside
    } else if shared < -UNSURE {
        Side::Outside
    } else {
        Side::Unsure
    }
}
