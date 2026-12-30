//! The subtrees a pass takes over from the last one without walking them (ADR-0483 §2).
//!
//! A pass records what a child it walked contributed and everything that result was computed from,
//! where the tree branches and beside a mark. The next one compares, and where all of it still holds
//! the child's semantics nodes stay in the arena as they are, wherever the child has moved.

use std::rc::Rc;

use flui_foundation::arena::FrameArena;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_foundation::{RenderId, SemanticsId, SlotSet};
use flui_semantics::{AccessibilityNodeId, SemanticsNode, SemanticsTree};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::lazy::LazySlot;
use crate::storage::RenderNode;

use super::super::eviction::evict_records;
use super::clips::{Reach, SemanticsClips, edges_meet};
use super::collections::Membership;
use super::marks::MarkedPaths;
use super::regions::{AssemblyRegions, SemanticsSource};
use super::{
    Inherited, LastPass, SemanticsAssemblyContext, SemanticsChild, SemanticsFragment,
    SemanticsFragments, stamped_slot,
};

/// All a subtree's semantics take from above it but where it stands.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Surroundings {
    /// The transform to the window without its translation, column-major.
    linear: [f64; 16],
    clips: SemanticsClips,
    context: SemanticsAssemblyContext,
    blocks_user_actions: bool,
}

impl Surroundings {
    /// The surroundings of a node that inherits `above`, and where it stands.
    pub(super) fn split(above: &Inherited) -> (Self, Offset) {
        let Inherited {
            transform,
            clips,
            context,
            blocks_user_actions,
        } = *above;
        let mut linear = transform.to_col_major_array();
        let at = Offset::new(linear[12], linear[13]);
        linear[12] = 0.0;
        linear[13] = 0.0;
        (
            Self {
                linear,
                clips,
                context,
                blocks_user_actions,
            },
            at,
        )
    }

    /// Where a node whose transform to the window is `transform` stands.
    pub(super) fn translation_of(transform: Matrix4) -> Offset {
        let transform = transform.to_col_major_array();
        Offset::new(transform[12], transform[13])
    }

    /// Whether another translation moves everything under the transform by the difference: under a
    /// perspective it does not.
    fn moves_whole(&self) -> bool {
        let [.., x, _, _, _, y, _, _, _, z, _, _, _, w] = self.linear;
        x == 0.0 && y == 0.0 && z == 0.0 && w == 1.0
    }

    /// Whether these are `then` for a subtree that reached `reach` under those and has moved by
    /// `moved` since.
    fn stand_as(&self, then: &Self, reach: &Reach, moved: Offset) -> bool {
        self.linear == then.linear
            && (moved == Offset::ZERO || self.moves_whole())
            && self.context == then.context
            && self.blocks_user_actions == then.blocks_user_actions
            && self.clips.leave_the_same_as(&then.clips, reach, moved)
    }
}

/// A child the walk may keep, as it comes to it.
#[derive(Clone, Copy)]
pub(super) struct ChildPlace<'a> {
    pub(super) id: RenderId,
    pub(super) node: &'a RenderNode,
    pub(super) parent: RenderId,
    pub(super) surroundings: &'a Surroundings,
    pub(super) at: Offset,
}

/// What the nodes above read of a semantics node they do not look into.
#[derive(Debug, Clone)]
pub(super) struct NodeFacts {
    /// See [`BuiltSemanticsNode::contained`](super::BuiltSemanticsNode::contained).
    pub(super) contained: bool,
    /// See [`ClippedRect::is_shown`](super::clips::ClippedRect::is_shown).
    pub(super) is_shown: bool,
    /// See [`BuiltSemanticsNode::holds_popup`](super::BuiltSemanticsNode::holds_popup).
    pub(super) holds_popup: bool,
    /// It holds a position in a set numbered above it: see
    /// [`BuiltSemanticsNode::declares_position`](super::BuiltSemanticsNode::declares_position).
    pub(super) declares_position: bool,
    /// What the sets and tables above it have to do with it, when anything in it has a place.
    pub(super) membership: Option<Membership>,
}

/// A semantics node, with all below it, that stays in the arena as it is.
#[derive(Debug, Clone)]
pub(super) struct KeptNode {
    pub(super) id: SemanticsId,
    identity: AccessibilityNodeId,
    /// Where the node's space lies in the window now.
    pub(super) window: Offset,
    /// Where it lies in its parent's; set when the tree is placed.
    pub(super) origin: Offset,
    /// The node's rect in window coordinates.
    pub(super) rect: Rect<f64>,
    /// Its unclipped rect in window coordinates.
    pub(super) reveal_rect: Rect<f64>,
    pub(super) facts: NodeFacts,
}

/// One of the nodes a recorded subtree formed under no other.
#[derive(Debug)]
struct RecordedNode {
    identity: AccessibilityNodeId,
    /// Where the arena has it, once the pass that recorded it is over.
    id: Option<SemanticsId>,
    /// Where the node's space lies from the subtree's translation.
    space: Offset,
    facts: NodeFacts,
}

impl RecordedNode {
    fn find<'a>(&self, arena: &'a SemanticsTree) -> Option<(SemanticsId, &'a SemanticsNode)> {
        // A slot of the arena may have gone to another node since.
        let at_id = self.id.and_then(|id| Some((id, arena.get(id)?)));
        at_id
            .filter(|(_, node)| node.accessibility_id() == Some(self.identity))
            .or_else(|| {
                let id = arena.find_by_accessibility_id(self.identity)?;
                Some((id, arena.get(id)?))
            })
    }
}

/// What a child contributed, and what that was computed from.
#[derive(Debug)]
pub(super) struct SubtreeRecord {
    surroundings: Rc<Surroundings>,
    /// The translation of the child's transform to the window.
    at: Offset,
    reach: Reach,
    /// The child's, which every layout of it advances.
    layout_generation: u32,
    parent: RenderId,
    /// Its position under the lazy host `parent`.
    lazy_slot: Option<LazySlot>,
    /// Its place among its siblings.
    reading_rank: i32,
    blocks_previous_siblings: bool,
    nodes: SmallVec<[RecordedNode; 1]>,
}

impl SubtreeRecord {
    /// The record of `child`, which contributed `fragments`; `None` where the parent has to see
    /// into them: a fragment without a node of its own, which the parent may absorb; a region,
    /// whose identity is reserved after the walk.
    ///
    /// `recorded` is the child's surroundings where an earlier record has them, for this one to share.
    pub(super) fn of(
        child: ChildPlace<'_>,
        fragments: &SemanticsFragments<'_>,
        recorded: Option<&Rc<Surroundings>>,
    ) -> Option<Self> {
        let nodes = fragments
            .nodes
            .iter()
            .map(|fragment| match fragment {
                SemanticsFragment::Formed(SemanticsChild::Kept(kept)) => Some(RecordedNode {
                    identity: kept.identity,
                    id: Some(kept.id),
                    space: Offset::ZERO,
                    facts: kept.facts.clone(),
                }),
                SemanticsFragment::Formed(SemanticsChild::Built(built)) => match built.source {
                    SemanticsSource::Render(id) => Some(RecordedNode {
                        identity: AccessibilityNodeId::from(id),
                        id: None,
                        space: Offset::ZERO,
                        facts: NodeFacts {
                            contained: built.contained,
                            is_shown: built.is_shown,
                            holds_popup: built.holds_popup,
                            declares_position: built.declares_position(),
                            membership: None,
                        },
                    }),
                    SemanticsSource::Region(_) => None,
                },
                SemanticsFragment::Pending(_) => None,
            })
            .collect::<Option<SmallVec<[RecordedNode; 1]>>>()?;
        Some(Self {
            surroundings: recorded.map_or_else(|| Rc::new(child.surroundings.clone()), Rc::clone),
            at: child.at,
            reach: fragments.reach,
            layout_generation: child.node.layout_generation(),
            parent: child.parent,
            lazy_slot: stamped_slot(child.node),
            reading_rank: child.node.reading_rank(),
            blocks_previous_siblings: fragments.blocks_previous_siblings,
            nodes,
        })
    }

    pub(super) fn surroundings(&self) -> &Rc<Surroundings> {
        &self.surroundings
    }

    /// Whether the node `identity` is one of those the subtree formed under no other.
    pub(super) fn lists(&self, identity: AccessibilityNodeId) -> bool {
        self.nodes.iter().any(|node| node.identity == identity)
    }

    /// Whether everything the record was computed from holds for `child`, but for the marks.
    fn holds_for(&self, child: ChildPlace<'_>) -> bool {
        self.layout_generation == child.node.layout_generation()
            && !child.node.layout_unsettled()
            && self.parent == child.parent
            && self.lazy_slot == stamped_slot(child.node)
            && self.reading_rank == child.node.reading_rank()
            && (std::ptr::eq(&raw const *self.surroundings, child.surroundings)
                && self.at == child.at
                || child
                    .surroundings
                    .stand_as(&self.surroundings, &self.reach, child.at - self.at))
    }

    /// What the subtree contributes where it stands at `at`: the nodes `arena` has of it, or `None`
    /// when one is not there.
    fn contribution<'f>(
        &self,
        at: Offset,
        arena: &SemanticsTree,
        scratch: &'f FrameArena,
    ) -> Option<SemanticsFragments<'f>> {
        let mut nodes = Vec::with_capacity_in(self.nodes.len(), scratch);
        for node in &self.nodes {
            let (id, kept) = node.find(arena)?;
            let window = at + node.space;
            nodes.push(SemanticsFragment::Formed(SemanticsChild::Kept(KeptNode {
                id,
                identity: node.identity,
                window,
                origin: kept.origin(),
                rect: kept.rect().translate_offset(window),
                reveal_rect: kept.reveal_rect().translate_offset(window),
                facts: node.facts.clone(),
            })));
        }
        Some(SemanticsFragments {
            nodes,
            blocks_previous_siblings: self.blocks_previous_siblings,
            reach: self.reach.moved(at - self.at),
        })
    }

    /// Whether every node the record names is in `arena`: those a later sibling barred are not.
    fn is_in(&self, arena: &SemanticsTree) -> bool {
        self.nodes.iter().all(|node| node.find(arena).is_some())
    }

    /// Completes the record of a subtree that stands at `at` and whose nodes are in `arena` now,
    /// with what `memberships` has on them; `false` when one was left out of the tree, as those a
    /// later sibling bars are.
    fn complete(
        &mut self,
        at: Offset,
        arena: &SemanticsTree,
        memberships: &FxHashMap<AccessibilityNodeId, Membership>,
    ) -> bool {
        for node in &mut self.nodes {
            let Some((id, _)) = node.find(arena) else {
                return false;
            };
            node.id = Some(id);
            node.space = arena.window_origin(id) - at;
            if let Some(membership) = memberships.get(&node.identity) {
                node.facts.membership = Some(membership.clone());
            }
        }
        true
    }
}

/// What the last passes recorded, by the child.
///
/// A record is there only while the pass that made it is the last in which the child contributed
/// anything else, so the nodes it names are in the arena as the record has them.
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct KeptSubtrees {
    records: FxHashMap<RenderId, SubtreeRecord>,
    /// The arena holds what the last pass assembled, and every change since is marked.
    describe_the_tree: bool,
}

impl KeptSubtrees {
    /// Forgets every subtree, so the next pass walks the whole tree.
    pub(in crate::pipeline::owner) fn clear(&mut self) {
        self.records.clear();
        self.describe_the_tree = false;
    }

    /// Whether the next pass may keep anything of the tree.
    pub(super) fn describe_the_tree(&self) -> bool {
        self.describe_the_tree
    }

    /// Forgets the subtrees of `removed` nodes.
    pub(in crate::pipeline::owner) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(&mut self.records, removed, |_, _| {});
    }

    /// `surroundings` as the record of `child` has them, when it does.
    pub(super) fn recorded(
        &self,
        child: RenderId,
        surroundings: &Surroundings,
    ) -> Option<Rc<Surroundings>> {
        let record = self.records.get(&child)?;
        (*record.surroundings == *surroundings).then(|| Rc::clone(&record.surroundings))
    }

    /// Whether `child` has a record, whatever became of it since.
    pub(super) fn knows(&self, child: RenderId) -> bool {
        self.records.contains_key(&child)
    }

    /// What `child` contributes, when nothing in it is marked and its record holds.
    pub(super) fn take<'f>(
        &self,
        child: ChildPlace<'_>,
        last: LastPass<'_>,
        scratch: &'f FrameArena,
    ) -> Option<SemanticsFragments<'f>> {
        if last.marks.contains(child.id) {
            return None;
        }
        let record = self.records.get(&child.id)?;
        record
            .holds_for(child)
            .then(|| record.contribution(child.at, last.arena, scratch))?
    }

    /// Whether `child` stands exactly where its record was made, was not laid out since and has its
    /// nodes in `arena`, so that only what is marked in it can have changed.
    pub(super) fn is_where_it_was(&self, child: ChildPlace<'_>, arena: &SemanticsTree) -> bool {
        self.records.get(&child.id).is_some_and(|record| {
            record.at == child.at && record.holds_for(child) && record.is_in(arena)
        })
    }

    /// What the record of `child` says it contributes, when its nodes are in `arena`.
    pub(super) fn read<'f>(
        &self,
        child: ChildPlace<'_>,
        arena: &SemanticsTree,
        scratch: &'f FrameArena,
    ) -> Option<SemanticsFragments<'f>> {
        self.records
            .get(&child.id)?
            .contribution(child.at, arena, scratch)
    }

    /// Whether `child`, whose parent nothing changed about, contributes to it what it did:
    /// `fragments`, recorded in `now`, look from above as the nodes in `arena` do.
    ///
    /// A control an annotation above may name does not stand: whether it takes the name, which a new
    /// role, state or identifier decides, is asked where the annotation is assembled.
    pub(super) fn stands(
        &self,
        child: ChildPlace<'_>,
        now: &SubtreeRecord,
        fragments: &SemanticsFragments<'_>,
        arena: &SemanticsTree,
    ) -> bool {
        let Some(was) = self.records.get(&child.id) else {
            return false;
        };
        let may_be_named = child.surroundings.context.may_be_named_above
            && matches!(
                fragments.nodes.as_slice(),
                [SemanticsFragment::Formed(SemanticsChild::Built(control))]
                    if control.config.names_a_control(true, false)
            );
        !may_be_named
            && was.blocks_previous_siblings == now.blocks_previous_siblings
            && was.reading_rank == now.reading_rank
            && was.nodes.len() == now.nodes.len()
            && child
                .surroundings
                .clips
                .ask_the_same_of(&was.reach.moved(now.at - was.at), &now.reach)
            && was.nodes.iter().zip(&now.nodes).zip(&fragments.nodes).all(
                |((was, now), fragment)| {
                    let (SemanticsFragment::Formed(node), Some((id, _))) =
                        (fragment, was.find(arena))
                    else {
                        return false;
                    };
                    was.identity == now.identity
                        && was.facts.contained == now.facts.contained
                        && was.facts.is_shown == now.facts.is_shown
                        && was.facts.holds_popup == now.facts.holds_popup
                        && was.facts.declares_position == now.facts.declares_position
                        && arena
                            .window_rect(id)
                            .is_some_and(|rect| edges_meet(&rect, node.rect()))
                        && arena
                            .window_reveal_rect(id)
                            .is_some_and(|rect| edges_meet(&rect, node.reveal_rect()))
                },
            )
    }

    /// Which node of `arena` the one `source` forms in `child` was, and what the record has on its
    /// place among the sets and tables above.
    pub(super) fn last_place(
        &self,
        child: RenderId,
        source: SemanticsSource,
        arena: &SemanticsTree,
    ) -> Option<(SemanticsId, Option<Membership>)> {
        let SemanticsSource::Render(source) = source else {
            return None;
        };
        let identity = AccessibilityNodeId::from(source);
        let node = self
            .records
            .get(&child)?
            .nodes
            .iter()
            .find(|node| node.identity == identity)?;
        let (id, _) = node.find(arena)?;
        Some((id, node.facts.membership.clone()))
    }

    /// Takes over what a pass recorded, in place of what was known of the nodes it walked:
    /// `arena` is the tree it left.
    ///
    /// The pass spends every mark, those it did not come to among them: nothing is known any more
    /// of a marked node its parent presents to no one, or of what is above it there.
    pub(super) fn commit(
        &mut self,
        regions: &mut AssemblyRegions<'_>,
        marks: &MarkedPaths,
        memberships: &FxHashMap<AccessibilityNodeId, Membership>,
        arena: &SemanticsTree,
    ) {
        let mut standing = Vec::with_capacity_in(regions.standing.nodes.len(), regions.built);
        for &(id, at) in &regions.standing.nodes {
            if let Some(mut record) = self.records.remove(&id)
                && record.complete(at, arena, memberships)
            {
                standing.push((id, record));
            }
        }
        if !self.records.is_empty() {
            for id in regions
                .visited
                .as_slice()
                .iter()
                .copied()
                .chain(marks.nodes())
            {
                self.records.remove(&id);
            }
        }
        self.records.extend(standing);
        let staged = std::mem::replace(&mut regions.staged, Vec::new_in(regions.built));
        self.records
            .extend(staged.into_iter().filter_map(|(id, mut record)| {
                let at = record.at;
                record
                    .complete(at, arena, memberships)
                    .then_some((id, record))
            }));
        self.describe_the_tree = true;
    }
}
