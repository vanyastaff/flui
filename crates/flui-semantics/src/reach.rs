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

use crate::accesskit_translation::{PublishView, is_transparent_to_readers, lies_at};
use crate::identity::AccessibilityNodeId;
use crate::node::SemanticsNode;
use crate::tree::SemanticsTree;

/// How far the right side of a node told of anew lies from where it was last
/// published, in logical pixels. It moves inwards, so that the whole pixels
/// the node covers stay the same.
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
struct Told {
    reach: Reach,
    /// The node is published with its right side [`TOLD_ANEW`] from its place.
    shifted: bool,
}

impl Told {
    /// In reach and published in its place: what a node without an entry is.
    const PLAINLY: Self = Self {
        reach: Reach::Within,
        shifted: false,
    };
}

/// The nodes an adapter was told of as anything but in reach and in their
/// place.
#[derive(Debug, Default)]
pub(crate) struct ReachTable {
    /// What the last delivered update told.
    told: FxHashMap<AccessibilityNodeId, Told>,
    /// What the publication under way tells: [`Self::commit`] takes it over
    /// once it is delivered, so a retry tells the same again.
    telling: FxHashMap<AccessibilityNodeId, Told>,
    /// How many children the last [`Self::settle`] looked at.
    #[cfg(any(test, feature = "testing"))]
    looked_at: usize,
}

impl ReachTable {
    /// What publication reads of `node`: the tree's view of it, with its side
    /// moved where the adapter is to hear of it.
    pub(crate) fn view<'a>(
        &self,
        tree: &SemanticsTree,
        node: &'a SemanticsNode,
    ) -> Option<PublishView<'a>> {
        let mut view = tree.publish_view(node)?;
        view.rect = self.published_rect(view.id, view.rect);
        Some(view)
    }

    /// Where the node `id`, which lies at `rect`, is published.
    fn published_rect(&self, id: AccessibilityNodeId, rect: Rect<f64>) -> Rect<f64> {
        let told = self.telling.get(&id).or_else(|| self.told.get(&id));
        if !told.is_some_and(|told| told.shifted) {
            return rect;
        }
        // One with no width has no room inwards.
        let anew = if rect.width() > TOLD_ANEW {
            -TOLD_ANEW
        } else {
            TOLD_ANEW
        };
        Rect::from_ltrb(rect.left(), rect.top(), rect.right() + anew, rect.bottom())
    }

    /// Finds the nodes that came into reach or left it since the last delivery
    /// and marks them dirty, so the publication that follows sends them.
    /// `held` is what the adapter has of a node.
    ///
    /// Looked at are the children of the dirty nodes and those among which a
    /// dirty node lies elsewhere than the adapter has it: one that changed and
    /// stayed in its place costs no look at its siblings.
    pub(crate) fn settle<'a>(
        &mut self,
        tree: &mut SemanticsTree,
        held: impl Fn(AccessibilityNodeId) -> Option<&'a accesskit::Node>,
    ) {
        // What an earlier attempt that was not delivered would have told.
        self.telling.clear();
        let mut parents: FxHashSet<SemanticsId> = FxHashSet::default();
        for id in tree.dirty_ids() {
            let Some(node) = tree.get(id) else {
                continue;
            };
            let looked_through = looks_through(node);
            if !looked_through {
                parents.insert(id);
            }
            if looked_through || !self.is_read_as_held(node, &held) {
                parents.extend(reader_parent(tree, id));
            }
        }
        #[cfg(any(test, feature = "testing"))]
        {
            self.looked_at = 0;
        }
        let mut anew = Vec::new();
        let mut sides = Vec::new();
        for id in parents {
            let clips = clips_for_readers(tree, id);
            // Nothing the adapter was told of can have come in otherwise.
            if !clips && self.told.is_empty() {
                continue;
            }
            sides.clear();
            list_children(tree, id, &mut sides);
            #[cfg(any(test, feature = "testing"))]
            {
                self.looked_at += sides.len();
            }
            for (index, &(child, identity, _)) in sides.iter().enumerate() {
                let next_to_it = index.saturating_sub(1)..(index + 2).min(sides.len());
                let reach = if clips {
                    reach_beside(sides[next_to_it].iter().map(|&(.., side)| side))
                } else {
                    Reach::Within
                };
                if self.tell(identity, reach) {
                    anew.push(child);
                }
            }
        }
        for id in anew {
            tree.mark_dirty(id);
        }
    }

    /// Whether the filter reads of `node`, which it does not look through, what
    /// it read of the one the adapter has.
    fn is_read_as_held<'a>(
        &self,
        node: &SemanticsNode,
        held: impl Fn(AccessibilityNodeId) -> Option<&'a accesskit::Node>,
    ) -> bool {
        let Some(id) = node.accessibility_id() else {
            return false;
        };
        held(id).is_some_and(|held| {
            !node.config().is_hidden()
                && !held.is_hidden()
                && held.role() != accesskit::Role::GenericContainer
                && lies_at(held, node.origin(), &self.published_rect(id, node.rect()))
        })
    }

    /// Tells that `id` has `reach`; `true` when the adapter has to hear of it
    /// again.
    fn tell(&mut self, id: AccessibilityNodeId, reach: Reach) -> bool {
        let last = self.told.get(&id).copied().unwrap_or(Told::PLAINLY);
        let anew = last.reach != reach || reach == Reach::Unsure;
        if anew {
            let shifted = !last.shifted;
            self.telling.insert(id, Told { reach, shifted });
        }
        anew
    }

    /// Takes over what the update told, now that it is delivered: of the nodes
    /// the adapter has.
    pub(crate) fn commit(&mut self, has: impl Fn(AccessibilityNodeId) -> bool) {
        for (id, told) in self.telling.drain() {
            if !has(id) || told.reach == Reach::Within && !told.shifted {
                self.told.remove(&id);
            } else {
                self.told.insert(id, told);
            }
        }
    }

    /// Forgets a node the adapter dropped.
    pub(crate) fn forget(&mut self, id: accesskit::NodeId) {
        if let Some(id) = AccessibilityNodeId::from_u64(id.0) {
            self.told.remove(&id);
        }
    }

    /// Forgets the nodes the adapter does not have.
    pub(crate) fn retain(&mut self, has: impl Fn(AccessibilityNodeId) -> bool) {
        self.told.retain(|&id, _| has(id));
    }

    /// How many children the last flush looked at to find those that came into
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

/// The children of `parent` as the filter lists them, in order, with where
/// each lies against its rect.
fn list_children(
    tree: &SemanticsTree,
    parent: SemanticsId,
    children: &mut Vec<(SemanticsId, AccessibilityNodeId, Side)>,
) {
    let Some(node) = tree.get(parent) else {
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
        if left == 0 {
            return;
        }
        left -= 1;
        // One without an identity is not published, nor is anything below it.
        let Some((node, identity)) = tree
            .get(id)
            .and_then(|node| Some((node, node.accessibility_id()?)))
        else {
            continue;
        };
        let space = space + node.origin();
        if looks_through(node) {
            below(&mut pending, node, space);
        } else if node.config().is_focused() || !node.config().is_hidden() {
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
