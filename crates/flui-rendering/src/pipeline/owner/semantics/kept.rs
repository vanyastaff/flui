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
use super::clips::{Clearance, Reach, SemanticsClips, edges_meet};
use super::collections::Membership;
use super::laid_out::Arrangement;
use super::marks::{MarkedPaths, UnchangedNode};
use super::placing::meets;
use super::regions::{AssemblyRegions, SemanticsSource};
use super::runs::{FEWEST, Runs};
use super::{
    InheritedSemantics, LastPass, SemanticsAssemblyContext, SemanticsChild, SemanticsFragment,
    SemanticsFragments, stamped_slot,
};

/// All a subtree's semantics take from above it but where it stands.
#[derive(Debug)]
pub(super) struct Surroundings {
    /// The transform to the window without its translation, column-major.
    linear: [f64; 16],
    clips: SemanticsClips,
    context: SemanticsAssemblyContext,
    blocks_user_actions: bool,
}

impl Surroundings {
    /// Those of a node that inherits `above`.
    pub(super) fn of(above: &InheritedSemantics) -> Self {
        Self {
            linear: linear_part(above.transform),
            clips: above.clips,
            context: above.context,
            blocks_user_actions: above.blocks_user_actions,
        }
    }

    /// Whether these are the surroundings of a node that inherits `above`.
    pub(super) fn are_of(&self, above: &InheritedSemantics) -> bool {
        self.clips == above.clips && self.are_of_but_for_clips(above)
    }

    fn are_of_but_for_clips(&self, above: &InheritedSemantics) -> bool {
        self.context == above.context
            && self.blocks_user_actions == above.blocks_user_actions
            && self.linear == linear_part(above.transform)
    }

    /// What a subtree that reached `reach` under these takes from `above` as it did, having moved by
    /// `moved` since.
    pub(super) fn stand_as(
        &self,
        above: &InheritedSemantics,
        reach: &Reach,
        moved: Offset,
    ) -> Option<Holds> {
        if !self.are_of_but_for_clips(above)
            || moved != Offset::ZERO && !moves_whole(above.transform)
        {
            return None;
        }
        let revealable = above.context.has_reveal_ancestor;
        let (now, then) = (&above.clips, &self.clips);
        // What is under a node that can scroll to it is neither hidden nor left out by the paint clip.
        if !now.leave_the_same_but_for_paint(then, reach, moved, revealable) {
            None
        } else if now.paint_the_same_as(then, reach, moved) {
            Some(Holds::Whole)
        } else {
            revealable.then_some(Holds::ButForPaintClip)
        }
    }
}

/// What of a record holds for the child it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Holds {
    /// All of it: its nodes stay as they are.
    Whole,
    /// All but what the paint clip leaves of each node.
    ButForPaintClip,
}

/// What a subtree that is not walked contributes.
pub(super) struct CachedContribution<'f> {
    pub(super) fragments: SemanticsFragments<'f>,
    /// The record of the subtree as it is cut now, where the paint clip leaves another part of it.
    pub(super) cut: Option<SubtreeRecord>,
}

/// Where a node whose transform to the window is `transform` stands.
pub(super) fn translation_of(transform: Matrix4) -> Offset {
    Offset::new(transform.m[12], transform.m[13])
}

fn linear_part(transform: Matrix4) -> [f64; 16] {
    let mut linear = transform.m;
    linear[12] = 0.0;
    linear[13] = 0.0;
    linear
}

/// Whether another translation moves everything under `transform` by the difference: under a
/// perspective it does not.
fn moves_whole(transform: Matrix4) -> bool {
    let [.., x, _, _, _, y, _, _, _, z, _, _, _, w] = transform.m;
    x == 0.0 && y == 0.0 && z == 0.0 && w == 1.0
}

/// The surroundings a child shares with the siblings around it, compared once for all of them.
#[derive(Debug)]
pub(super) struct SiblingSurroundings {
    surroundings: Rc<Surroundings>,
    /// They are those of every child its parent only offsets and clips nothing of.
    of_each_offset_child: bool,
    moves_whole: bool,
    clearance: Clearance,
}

impl SiblingSurroundings {
    /// Those of a child that inherits `above`: `known` where they are, else what `record` of the child
    /// has where it still holds. `None` where the child has others than were recorded.
    pub(super) fn with(
        known: Option<Self>,
        above: &InheritedSemantics,
        is_only_offset: bool,
        record: Option<&SubtreeRecord>,
    ) -> Option<Self> {
        known
            .filter(|known| {
                known.of_each_offset_child && is_only_offset || known.surroundings.are_of(above)
            })
            .or_else(|| {
                let recorded = &record?.surroundings;
                recorded
                    .are_of(above)
                    .then(|| Self::new(Rc::clone(recorded), above, is_only_offset))
            })
    }

    /// `surroundings`, which are those of a child that inherits `above`.
    pub(super) fn new(
        surroundings: Rc<Surroundings>,
        above: &InheritedSemantics,
        is_only_offset: bool,
    ) -> Self {
        Self {
            surroundings,
            of_each_offset_child: is_only_offset,
            moves_whole: moves_whole(above.transform),
            clearance: above.clips.clearance(above.context.has_reveal_ancestor),
        }
    }
}

/// A child the walk may keep, as it comes to it.
#[derive(Clone, Copy)]
pub(super) struct ChildPlace<'a> {
    pub(super) id: RenderId,
    pub(super) node: &'a RenderNode,
    pub(super) parent: RenderId,
    pub(super) above: &'a InheritedSemantics,
    /// The surroundings `above` gives, where a record has them.
    pub(super) shared: Option<&'a SiblingSurroundings>,
    /// What the last passes recorded of the child.
    pub(super) record: Option<&'a SubtreeRecord>,
}

impl ChildPlace<'_> {
    /// Where the child stands in the window.
    fn at(&self) -> Offset {
        translation_of(self.above.transform)
    }

    /// What the child contributes, when nothing in it is marked and its record holds.
    pub(super) fn take<'f>(
        self,
        last: LastPass<'_>,
        scratch: &'f FrameArena,
    ) -> Option<CachedContribution<'f>> {
        let record = self.record?;
        if last.marks.contains(self.id) || !record.layout_stands(self.node) {
            return None;
        }
        let (holds, fragments) = self.as_cut_here(record, last.arena, scratch)?;
        let cut = match holds {
            Holds::Whole => None,
            Holds::ButForPaintClip => Some(SubtreeRecord::of(self, &fragments)?),
        };
        Some(CachedContribution { fragments, cut })
    }

    /// What `record` of the child contributes where the child stands and as the clips cut it there.
    fn as_cut_here<'f>(
        self,
        record: &SubtreeRecord,
        arena: &SemanticsTree,
        scratch: &'f FrameArena,
    ) -> Option<(Holds, SemanticsFragments<'f>)> {
        let holds = record.holds_for(self)?;
        let mut fragments = record.contribution(self.at(), arena, scratch)?;
        if holds == Holds::ButForPaintClip {
            for fragment in &mut fragments.nodes {
                if let SemanticsFragment::Formed(SemanticsChild::Kept(kept)) = fragment {
                    let left = self.above.clips.apply(kept.reveal_rect, true);
                    kept.rect = left.rect;
                    kept.facts.is_shown = left.is_shown;
                    kept.is_cut_anew = true;
                }
            }
        }
        Some((holds, fragments))
    }

    /// Whether the child stands exactly where its record was made and has its nodes in the last tree, so
    /// that only what is marked in it, or was laid out, can have changed.
    pub(super) fn is_where_it_was(self, last: LastPass<'_>) -> bool {
        self.record.is_some_and(|record| {
            record.at == self.at()
                && record.holds_for(self) == Some(Holds::Whole)
                && (last.marks.is_laid_out(self.id) || record.layout_stands(self.node))
                && record.is_shown_at(self.at(), last.arena)
        })
    }

    /// Whether the child is under the surroundings its record was made in, has its nodes in the last tree,
    /// and nothing in it changed that no mark leads to.
    ///
    /// Where it stood is not asked: the record of one that was kept while it moved has the place from
    /// before.
    pub(super) fn is_as_recorded(self, last: LastPass<'_>) -> bool {
        self.record.is_some_and(|record| {
            let changed = last.marks.contains(self.id);
            self.is_under_what_was_recorded(record)
                && record.is_of_the_place(self)
                && (changed || record.layout_stands(self.node))
                && record.is_in(last.arena)
        })
    }

    /// Whether the surroundings of the child are those of `record`: siblings share them, and each may
    /// have its record from another pass.
    fn is_under_what_was_recorded(self, record: &SubtreeRecord) -> bool {
        self.shared.is_some_and(|shared| {
            Rc::ptr_eq(&record.surroundings, &shared.surroundings)
                || record.surroundings.are_of(self.above)
        })
    }

    /// What the record of the child says it contributes where it stands, when its nodes are in `arena`.
    pub(super) fn read<'f>(
        self,
        arena: &SemanticsTree,
        scratch: &'f FrameArena,
    ) -> Option<SemanticsFragments<'f>> {
        let (_, fragments) = self.as_cut_here(self.record?, arena, scratch)?;
        Some(fragments)
    }

    /// Whether the child, whose parent nothing changed about, contributes to it what it did:
    /// `fragments`, recorded in `now`, look from above as the nodes in `arena` do.
    ///
    /// A control an annotation above may name does not stand: whether it takes the name, which a new
    /// role, state or identifier decides, is asked where the annotation is assembled.
    pub(super) fn stands(
        self,
        now: &SubtreeRecord,
        fragments: &SemanticsFragments<'_>,
        arena: &SemanticsTree,
    ) -> bool {
        let Some(was) = self.record else {
            return false;
        };
        let at = now.at;
        let may_be_named = self.above.context.may_be_named_above
            && matches!(
                fragments.nodes.as_slice(),
                [SemanticsFragment::Formed(SemanticsChild::Built(control))]
                    if control.config.names_a_control(true, false)
            );
        !may_be_named
            && was.blocks_previous_siblings == now.blocks_previous_siblings
            && was.reading_rank == now.reading_rank
            && was.nodes.len() == now.nodes.len()
            // Of the nodes in a run nothing is said one by one.
            && now.nodes.len() == fragments.nodes.len()
            && self.above.clips.ask_the_same_of(
                &was.reach.moved(now.at - was.at),
                &now.reach,
                self.above.context.has_reveal_ancestor,
            )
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
                        // The records above go on, and say of the node that a clip decides its rect
                        // alone.
                        && (now.facts.follows_clips || !was.facts.follows_clips)
                        && was.facts.holds_popup == now.facts.holds_popup
                        && was.facts.declares_position == now.facts.declares_position
                        && arena
                            .window_rect(id)
                            .is_some_and(|rect| edges_meet(&rect, &now.rect.translate_offset(at)))
                        && arena
                            .window_reveal_rect(id)
                            .is_some_and(|rect| edges_meet(&rect, node.reveal_rect()))
                },
            )
    }
}

/// What the nodes above read of a semantics node they do not look into.
#[derive(Debug, Clone)]
pub(super) struct NodeFacts {
    /// See [`BuiltSemanticsNode::contained`](super::BuiltSemanticsNode::contained).
    pub(super) contained: bool,
    /// See [`ClippedRect::is_shown`](super::clips::ClippedRect::is_shown).
    pub(super) is_shown: bool,
    /// The clips above the subtree decide only what is left of the node's rect, and so whether it is
    /// shown: it has no children, all merged into it has an area inside its unclipped rect, and it is under
    /// no clip of the subtree's own.
    pub(super) follows_clips: bool,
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
    /// The clips leave another part of the node than the arena has.
    pub(super) is_cut_anew: bool,
    pub(super) facts: NodeFacts,
}

/// One of the nodes a recorded subtree formed under no other.
#[derive(Debug)]
pub(super) struct RecordedNode {
    identity: AccessibilityNodeId,
    /// Where the arena has it, once the pass that recorded it is over.
    pub(super) id: Option<SemanticsId>,
    /// What the clips left of the node, from the subtree's translation.
    ///
    /// The arena may have it cut otherwise since: a pass that keeps a larger subtree cuts the nodes
    /// listed in that one's record, and the records inside it stay as they were.
    pub(super) rect: Rect<f64>,
    /// Where the node's space lies from the subtree's translation.
    pub(super) space: Offset,
    pub(super) facts: NodeFacts,
}

impl RecordedNode {
    /// `kept` in a subtree that stands at `at`.
    pub(super) fn of(kept: &KeptNode, at: Offset) -> Self {
        Self {
            identity: kept.identity,
            id: Some(kept.id),
            rect: kept.rect.translate_offset(-at),
            space: kept.window - at,
            facts: kept.facts.clone(),
        }
    }

    /// The node in a subtree whose translation is `by` before the one it was recorded from.
    pub(super) fn moved(&self, by: Offset) -> Self {
        Self {
            identity: self.identity,
            id: self.id,
            rect: self.rect.translate_offset(by),
            space: self.space + by,
            facts: self.facts.clone(),
        }
    }

    /// Whether `arena` has the node under its id, cut as it was recorded.
    pub(super) fn is_in(&self, arena: &SemanticsTree) -> bool {
        self.id.and_then(|id| arena.get(id)).is_some_and(|node| {
            node.accessibility_id() == Some(self.identity)
                && edges_meet(&node.rect().translate_offset(self.space), &self.rect)
        })
    }

    /// The node as `arena` has it, in a subtree that stands at `at`; `None` when it is not there.
    pub(super) fn kept_at(&self, at: Offset, arena: &SemanticsTree) -> Option<KeptNode> {
        let (id, kept) = self.find(arena)?;
        let window = at + self.space;
        let in_arena = kept.rect().translate_offset(window);
        let recorded = self.rect.translate_offset(at);
        let is_cut_anew = self.facts.follows_clips && !edges_meet(&in_arena, &recorded);
        Some(KeptNode {
            id,
            identity: self.identity,
            window,
            origin: kept.origin(),
            rect: if is_cut_anew { recorded } else { in_arena },
            reveal_rect: kept.reveal_rect().translate_offset(window),
            is_cut_anew,
            facts: self.facts.clone(),
        })
    }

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
    pub(super) fn of(child: ChildPlace<'_>, fragments: &SemanticsFragments<'_>) -> Option<Self> {
        let mut nodes = SmallVec::new();
        for fragment in &fragments.nodes {
            match fragment {
                SemanticsFragment::Formed(SemanticsChild::Kept(kept)) => {
                    nodes.push(RecordedNode::of(kept, child.at()));
                }
                SemanticsFragment::Formed(SemanticsChild::Run(run)) => {
                    nodes.extend(run.recorded_from(child.at()));
                }
                SemanticsFragment::Formed(SemanticsChild::Built(built)) => match built.source {
                    SemanticsSource::Render(id) => nodes.push(RecordedNode {
                        identity: AccessibilityNodeId::from(id),
                        id: None,
                        rect: built.rect.translate_offset(-child.at()),
                        space: Offset::ZERO,
                        facts: NodeFacts {
                            contained: built.contained,
                            is_shown: built.is_shown,
                            follows_clips: built.follows_clips,
                            holds_popup: built.holds_popup,
                            declares_position: built.declares_position(),
                            membership: None,
                        },
                    }),
                    SemanticsSource::Region(_) => return None,
                },
                SemanticsFragment::Pending(_) => return None,
            }
        }
        Some(Self {
            surroundings: child.shared.map_or_else(
                || Rc::new(Surroundings::of(child.above)),
                |shared| Rc::clone(&shared.surroundings),
            ),
            at: child.at(),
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

    /// What of the record holds for `child`, but for the marks; `None` where the child is to be walked.
    fn holds_for(&self, child: ChildPlace<'_>) -> Option<Holds> {
        if !self.is_of_the_place(child) {
            return None;
        }
        let moved = child.at() - self.at;
        if child
            .shared
            .is_some_and(|shared| self.is_clear_in(shared, moved))
        {
            return Some(Holds::Whole);
        }
        self.surroundings
            .stand_as(child.above, &self.reach, moved)
            .filter(|&holds| {
                // Each node is cut by itself, so with many of them it is less to walk down to where
                // they part, and to take in runs those no edge cuts.
                holds == Holds::Whole
                    || self.nodes.len() < FEWEST
                        && self.nodes.iter().all(|node| node.facts.follows_clips)
            })
    }

    /// Whether `shared` are the very surroundings recorded, and no clip of them takes anything from
    /// the subtree where it was nor `moved` from there.
    ///
    /// It says yes only where [`Surroundings::stand_as`] does, without comparing the surroundings
    /// again: of the rows a scroll moves all but the ones at an edge are told by it.
    fn is_clear_in(&self, shared: &SiblingSurroundings, moved: Offset) -> bool {
        Rc::ptr_eq(&self.surroundings, &shared.surroundings)
            && (moved == Offset::ZERO
                || shared.moves_whole
                    && shared.clearance.holds_before_and_after(&self.reach, moved))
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
            nodes.push(SemanticsFragment::Formed(SemanticsChild::Kept(
                node.kept_at(at, arena)?,
            )));
        }
        Some(SemanticsFragments {
            nodes,
            blocks_previous_siblings: self.blocks_previous_siblings,
            reach: self.reach.moved(at - self.at),
        })
    }

    /// Whether `child` is the one recorded, in the place it had among its parent's children.
    fn is_of_the_place(&self, child: ChildPlace<'_>) -> bool {
        self.parent == child.parent
            && self.lazy_slot == stamped_slot(child.node)
            && self.reading_rank == child.node.reading_rank()
    }

    /// Whether `node` was not laid out since.
    fn layout_stands(&self, node: &RenderNode) -> bool {
        self.layout_generation == node.layout_generation() && !node.layout_unsettled()
    }

    /// Whether every node the record names is in `arena`, and stands there as it does in the subtree at
    /// `at`. One that was kept moved as a whole since, so the first of them tells of all.
    fn is_shown_at(&self, at: Offset, arena: &SemanticsTree) -> bool {
        let is_there = self.nodes.first().is_none_or(|node| {
            let found = node.find(arena);
            found.is_some_and(|(id, _)| meets(arena.window_origin(id), at + node.space))
        });
        is_there && self.is_in(arena)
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
/// anything else, so the nodes it names are in the arena as the record has them, but for what the
/// clips left of them ([`RecordedNode::rect`]).
#[derive(Debug, Default)]
pub(in crate::pipeline::owner) struct KeptSubtrees {
    records: FxHashMap<RenderId, SubtreeRecord>,
    /// Of the nodes a layout went through that say nothing of themselves.
    arrangements: FxHashMap<RenderId, Arrangement>,
    /// The children of a node with many, by the node, as its last walk took them together.
    runs: FxHashMap<RenderId, Runs>,
    /// The arena holds what the last pass assembled, and every change since is marked.
    describe_the_tree: bool,
}

impl KeptSubtrees {
    /// Forgets every subtree, so the next pass walks the whole tree.
    pub(in crate::pipeline::owner) fn clear(&mut self) {
        self.records.clear();
        self.arrangements.clear();
        self.runs.clear();
        self.describe_the_tree = false;
    }

    /// Whether the next pass may keep anything of the tree.
    pub(super) fn describe_the_tree(&self) -> bool {
        self.describe_the_tree
    }

    /// Forgets the subtrees of `removed` nodes.
    pub(in crate::pipeline::owner) fn evict(&mut self, removed: &SlotSet<RenderId>) {
        evict_records(&mut self.records, removed, |_, _| {});
        evict_records(&mut self.arrangements, removed, |_, _| {});
        evict_records(&mut self.runs, removed, |_, _| {});
    }

    /// The record of `child`, whatever became of it since.
    pub(super) fn record(&self, child: RenderId) -> Option<&SubtreeRecord> {
        self.records.get(&child)
    }

    /// How `id` held its children when a pass last came to it, where that is known.
    pub(super) fn arrangement(&self, id: RenderId) -> Option<&Arrangement> {
        self.arrangements.get(&id)
    }

    /// The runs of `id`'s children, where a pass that walked it made any and nothing in it was marked
    /// since but for this pass.
    pub(super) fn runs(&self, id: RenderId) -> Option<&Runs> {
        self.runs.get(&id)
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
            .record(child)?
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
        let mut arranged = Vec::new_in(regions.built);
        for &UnchangedNode {
            id,
            at,
            layout_generation,
        } in &regions.standing.nodes
        {
            arranged.extend(self.arrangements.remove(&id).map(|kept| (id, kept)));
            if let Some(mut record) = self.records.remove(&id)
                && record.complete(at, arena, memberships)
            {
                record.layout_generation = layout_generation;
                standing.push((id, record));
            }
        }
        if !self.records.is_empty() || !self.arrangements.is_empty() || !self.runs.is_empty() {
            for id in regions
                .visited
                .as_slice()
                .iter()
                .copied()
                .chain(marks.nodes())
            {
                self.records.remove(&id);
                self.arrangements.remove(&id);
                self.runs.remove(&id);
            }
        }
        self.records.extend(standing);
        self.arrangements.extend(arranged);
        let noted = std::mem::replace(&mut regions.arranged, Vec::new_in(regions.built));
        self.arrangements.extend(noted);
        let runs = std::mem::replace(&mut regions.runs, Vec::new_in(regions.built));
        self.runs.extend(runs);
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
