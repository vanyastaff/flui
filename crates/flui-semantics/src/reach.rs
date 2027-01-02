//! Which children past the edge of a clipping node assistive technology
//! reaches, and how an adapter hears that one came into reach (ADR-0483 §7).
//!
//! AccessKit's filter (`accesskit_consumer::common_filter`) leaves out a child
//! that lies wholly outside a parent that clips its children, unless the
//! sibling next to it lies inside. It is judged again on every read, but an
//! adapter is told only of nodes whose own data changed, and the AT-SPI one
//! registers a node with the desktop when it is told that the filter no longer
//! leaves it out. Content that scrolls moves its container and no row, so a row
//! that comes into reach is told of here: its data changes by a flag no adapter
//! reads ([`PublishView::told_anew`]).

use flui_foundation::SemanticsId;
use flui_foundation::ShortSort as _;
use flui_foundation::geometry::{Offset, Rect};
use rustc_hash::FxHashMap;

use crate::accesskit_translation::{PublishView, is_transparent_to_readers, lies_at};
use crate::identity::AccessibilityNodeId;
use crate::node::SemanticsNode;
use crate::tree::SemanticsTree;

/// How close to an edge a child's side may lie for the adapter's own
/// arithmetic, which scales by the device pixel ratio, to put it on either
/// side of it.
const UNSURE: f64 = 1.0 / 1_048_576.0;

/// The most entries [`ReachTable::commit`] keeps room for: emptying a table costs
/// its room, so one grown by a jump over a long list is let go.
const KEPT_TELLING_ROOM: usize = 256;

/// Where a child lies against the rect of the node that clips it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Inside,
    /// Its side touches the edge.
    Unsure,
    Outside,
}

/// Whether the filter leaves a node in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    Within,
    /// A child or the sibling next to it touches the edge, so the adapter may
    /// judge it either way.
    Unsure,
    Beyond,
}

/// What an adapter was last told of a node.
#[derive(Debug, Clone, Copy)]
struct ReportedNode {
    reach: Reach,
    /// The node is published with the flag of one told of anew.
    flagged: bool,
}

impl ReportedNode {
    /// In reach and published without the flag: what a node without an entry is.
    const PLAINLY: Self = Self {
        reach: Reach::Within,
        flagged: false,
    };
}

/// A child the filter lists, and where it lies against the rect of the node
/// that clips it.
type Listed = (SemanticsId, AccessibilityNodeId, Side);

/// What [`ReachTable::settle`] fills and empties, kept for its capacity.
#[derive(Debug, Default)]
struct SettleLists {
    /// Sorted for its repeats: a set emptied each time costs the room it once took,
    /// which the first publication makes that of the whole tree.
    parents: Vec<SemanticsId>,
    children: Vec<Listed>,
    /// The nodes [`list_children`] has yet to come to, each with where its
    /// space lies.
    pending: Vec<(SemanticsId, Offset)>,
    anew: Vec<SemanticsId>,
}

/// The nodes an adapter was told of as anything but in reach and without the
/// flag.
#[derive(Debug, Default)]
pub(crate) struct ReachTable {
    /// What the last delivered update told.
    reported_nodes: FxHashMap<AccessibilityNodeId, ReportedNode>,
    /// What the publication under way tells: [`Self::commit`] takes it over
    /// once it is delivered, so a retry tells the same again.
    telling: FxHashMap<AccessibilityNodeId, ReportedNode>,
    lists: SettleLists,
    /// How many nodes the last [`Self::settle`] went over among the children of
    /// the nodes it looked at.
    #[cfg(any(test, feature = "testing"))]
    looked_at: usize,
}

impl ReachTable {
    /// What publication reads of `node`: the tree's view of it, with the flag
    /// where the adapter is to hear of it.
    pub(crate) fn view<'a>(
        &self,
        tree: &SemanticsTree,
        node: &'a SemanticsNode,
    ) -> Option<PublishView<'a>> {
        let mut view = tree.publish_view(node)?;
        let reported_node = self
            .telling
            .get(&view.id)
            .or_else(|| self.reported_nodes.get(&view.id));
        view.told_anew = reported_node.is_some_and(|reported_node| reported_node.flagged);
        Some(view)
    }

    /// Finds the nodes that came into reach or left it since the last delivery
    /// and marks them dirty, so the publication that follows sends them.
    /// `held` is what the adapter has of a node, and `focus` the one it has as
    /// focused.
    ///
    /// Looked at are the children of the dirty nodes and those among which a
    /// dirty node lies elsewhere than the adapter has it: one that changed and
    /// stayed in its place costs no look at its siblings.
    pub(crate) fn settle<'a>(
        &mut self,
        tree: &mut SemanticsTree,
        held: impl Fn(AccessibilityNodeId) -> Option<&'a accesskit::Node>,
        focus: Option<accesskit::NodeId>,
    ) {
        // What an earlier attempt that was not delivered would have told.
        self.telling.clear();
        let SettleLists {
            mut parents,
            mut children,
            mut pending,
            mut anew,
        } = std::mem::take(&mut self.lists);
        for id in tree.dirty_ids() {
            let Some(node) = tree.get(id) else {
                continue;
            };
            let looked_through = !is_seen(tree, id, node);
            if !looked_through {
                parents.push(id);
            }
            if looked_through || !is_read_as_held(node, &held, focus) {
                parents.extend(reader_parent(tree, id));
            }
        }
        parents.sort_short();
        parents.dedup();
        let mut gone_over = 0_usize;
        for id in parents.drain(..) {
            let clips = clips_for_readers(tree, id);
            // Nothing the adapter was told of can have come in otherwise.
            if !clips && self.reported_nodes.is_empty() {
                continue;
            }
            children.clear();
            list_children(tree, id, &mut children, &mut pending, &mut gone_over);
            for (index, &(child, identity, _)) in children.iter().enumerate() {
                let next_to_it = index.saturating_sub(1)..(index + 2).min(children.len());
                let reach = if clips {
                    reach_beside(children[next_to_it].iter().map(|&(.., side)| side))
                } else {
                    Reach::Within
                };
                if self.tell(identity, reach) {
                    anew.push(child);
                }
            }
        }
        #[cfg(any(test, feature = "testing"))]
        {
            self.looked_at = gone_over;
        }
        for id in anew.drain(..) {
            tree.mark_dirty(id);
        }
        self.lists = SettleLists {
            parents,
            children,
            pending,
            anew,
        };
    }

    /// Tells that `id` has `reach`; `true` when the adapter has to hear of it
    /// again.
    fn tell(&mut self, id: AccessibilityNodeId, reach: Reach) -> bool {
        let last = self
            .reported_nodes
            .get(&id)
            .copied()
            .unwrap_or(ReportedNode::PLAINLY);
        let anew = last.reach != reach || reach == Reach::Unsure;
        if anew {
            let flagged = !last.flagged;
            self.telling.insert(id, ReportedNode { reach, flagged });
        }
        anew
    }

    /// Takes over what the update told, now that it is delivered: of the nodes
    /// the adapter has.
    pub(crate) fn commit(&mut self, has: impl Fn(AccessibilityNodeId) -> bool) {
        for (id, reported_node) in self.telling.drain() {
            if !has(id) || reported_node.reach == Reach::Within && !reported_node.flagged {
                self.reported_nodes.remove(&id);
            } else {
                self.reported_nodes.insert(id, reported_node);
            }
        }
        if self.telling.capacity() > KEPT_TELLING_ROOM {
            self.telling = FxHashMap::default();
        }
    }

    /// Forgets a node the adapter dropped.
    pub(crate) fn forget(&mut self, id: accesskit::NodeId) {
        if let Some(id) = AccessibilityNodeId::from_u64(id.0) {
            self.reported_nodes.remove(&id);
        }
    }

    /// Forgets the nodes the adapter does not have.
    pub(crate) fn retain(&mut self, has: impl Fn(AccessibilityNodeId) -> bool) {
        self.reported_nodes.retain(|&id, _| has(id));
    }

    /// Whether every node the adapter has is in reach and without the flag.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.reported_nodes.is_empty()
    }

    /// How many nodes the last flush went over to find those that came into
    /// reach.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn looked_at(&self) -> usize {
        self.looked_at
    }
}

/// Whether the filter leaves in a child of a clipping node, where it and the
/// siblings next to it lie at `sides`.
fn reach_beside(sides: impl Iterator<Item = Side>) -> Reach {
    sides.fold(Reach::Beyond, |reach, side| match (reach, side) {
        (Reach::Within, _) | (_, Side::Inside) => Reach::Within,
        (Reach::Unsure, _) | (_, Side::Unsure) => Reach::Unsure,
        (Reach::Beyond, Side::Outside) => Reach::Beyond,
    })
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
        if is_seen(tree, current, tree.get(current)?) {
            return Some(current);
        }
        current = tree.parent(current)?;
    }
    None
}

/// Whether a reader comes to `node`, which is `id`'s, before what is below it. The root is the
/// window to it, whatever the node says of itself (`to_published_node`).
fn is_seen(tree: &SemanticsTree, id: SemanticsId, node: &SemanticsNode) -> bool {
    tree.root() == Some(id) || !looks_through(node)
}

/// Whether the filter leaves `node` out and its children in, unless it is the root.
fn looks_through(node: &SemanticsNode) -> bool {
    !node.config().is_focused() && is_transparent_to_readers(node.config())
}

/// Whether the filter leaves `node` out with all below it, wherever it lies.
fn is_left_out(node: &SemanticsNode) -> bool {
    node.config().is_hidden() && !node.config().is_focused()
}

/// Whether the filter reads of `node`, which it does not look through, what it
/// read of the one the adapter has.
fn is_read_as_held<'a>(
    node: &SemanticsNode,
    held: impl Fn(AccessibilityNodeId) -> Option<&'a accesskit::Node>,
    focus: Option<accesskit::NodeId>,
) -> bool {
    let Some(id) = node.accessibility_id() else {
        return false;
    };
    held(id).is_some_and(|held| {
        let was_left_out = held.is_hidden() && focus != Some(accesskit::NodeId(id.as_u64()));
        match (was_left_out, is_left_out(node)) {
            (true, true) => true,
            (false, false) => {
                held.role() != accesskit::Role::GenericContainer
                    && lies_at(held, node.origin(), &node.rect())
            }
            _ => false,
        }
    })
}

/// The children of `parent` as the filter lists them, in order, with where
/// each lies against its rect. Adds to `gone_over` every node it came to, those
/// the filter leaves out or looks through included.
fn list_children(
    tree: &SemanticsTree,
    parent: SemanticsId,
    children: &mut Vec<Listed>,
    pending: &mut Vec<(SemanticsId, Offset)>,
    gone_over: &mut usize,
) {
    let Some(node) = tree.get(parent) else {
        return;
    };
    let edge = node.rect();
    pending.clear();
    let below = |pending: &mut Vec<(SemanticsId, Offset)>, node: &SemanticsNode, space: Offset| {
        pending.extend(node.children().iter().rev().map(|&child| (child, space)));
    };
    below(pending, node, Offset::ZERO);
    // A cycle a hand-built tree can hold ends the walk.
    let mut left = tree.len();
    while let Some((id, space)) = pending.pop() {
        if left == 0 {
            return;
        }
        left -= 1;
        *gone_over += 1;
        // One without an identity is not published, nor is anything below it.
        let Some((node, identity)) = tree
            .get(id)
            .and_then(|node| Some((node, node.accessibility_id()?)))
        else {
            continue;
        };
        if is_left_out(node) {
            continue;
        }
        let space = space + node.origin();
        if looks_through(node) {
            below(pending, node, space);
        } else {
            let side = side(&node.rect().translate_offset(space), &edge);
            children.push((id, identity, side));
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A publication pays for what it tells, not for the most one ever told.
    #[test]
    fn the_table_of_what_is_told_lets_go_of_the_room_a_jump_took() {
        let mut table = ReachTable::default();
        for id in 1..=10_000 {
            let id = AccessibilityNodeId::from_u64(id).expect("it is not zero");
            assert!(table.tell(id, Reach::Beyond));
        }
        table.commit(|_| true);
        assert_eq!(table.reported_nodes.len(), 10_000);
        assert!(table.telling.capacity() <= KEPT_TELLING_ROOM);
    }
}
