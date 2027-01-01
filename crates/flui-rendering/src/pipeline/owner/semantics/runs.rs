//! Neighbouring children that a pass keeps as one (ADR-0483 §2): of a long page that scrolls, each
//! run of rows wholly in the window or wholly out of it is asked once what the clips leave of it, and
//! each of its rows only whether the arena still has its nodes.

use std::rc::Rc;

use flui_foundation::arena::FrameVec;
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{RenderId, SemanticsId};
use flui_semantics::SemanticsTree;
use smallvec::SmallVec;

use crate::storage::RenderNode;

use super::clips::{Reach, is_inside, is_nothing};
use super::kept::{Holds, KeptNode, RecordedNode, Surroundings, translation_of};
use super::placing::{meets, settled};
use super::{
    InheritedSemantics, LastPass, PresentedChild, SemanticsChild, SemanticsFragment, Walk,
    present_child,
};

/// How many neighbouring children go together.
const RUN: usize = 16;

/// The fewest children a node keeps in runs.
pub(super) const FEWEST: usize = 2 * RUN;

/// What the children in [`RUN`] neighbouring slots contributed when the clips above cut none of
/// their nodes otherwise than in the pass before, and each stood under its parent by an offset alone.
#[derive(Debug)]
pub(super) struct Run {
    surroundings: Rc<Surroundings>,
    /// The first slot whose child the parent presents, and where that child stood.
    first: usize,
    at: Offset,
    reach: Reach,
    /// How many children the parent presents in the slots.
    children: usize,
    /// Each measured from `at`. Two at least, or none: the one node of several children is left to
    /// stand for itself, as an annotation above may name it.
    nodes: Box<[RecordedNode]>,
    /// All that is shown of the nodes, from `at`; `None` where nothing is.
    shown: Option<Rect<f64>>,
    all_shown: bool,
    /// Every node is contained and has an area.
    may_be_left_out: bool,
}

impl Run {
    /// Of `group`, whose nodes are `fragments`; `None` where a node above has to see one of them.
    fn of(
        group: &Group,
        fragments: &[SemanticsFragment<'_>],
        surroundings: Rc<Surroundings>,
    ) -> Option<Self> {
        let (first, at) = group.first.filter(|_| fragments.len() != 1)?;
        let mut shown: Option<Rect<f64>> = None;
        let mut all_shown = true;
        let mut may_be_left_out = true;
        let nodes = fragments
            .iter()
            .map(|fragment| {
                let SemanticsFragment::Formed(SemanticsChild::Kept(kept)) = fragment else {
                    return None;
                };
                let facts = &kept.facts;
                if facts.holds_popup || facts.declares_position || facts.membership.is_some() {
                    return None;
                }
                let node = RecordedNode::of(kept, at);
                if facts.is_shown {
                    shown = Some(shown.map_or(node.rect, |shown| shown.union(&node.rect)));
                }
                all_shown &= facts.is_shown;
                may_be_left_out &= facts.contained && !is_nothing(&node.rect);
                Some(node)
            })
            .collect::<Option<Box<[RecordedNode]>>>()?;
        Some(Self {
            surroundings,
            first,
            at,
            reach: group.reach,
            children: group.children,
            nodes,
            shown,
            all_shown,
            may_be_left_out,
        })
    }
}

/// The runs of one node's children, by the slots they start at.
#[derive(Debug)]
pub(super) struct Runs {
    /// The node's, which every layout of it advances.
    layout_generation: u32,
    children: usize,
    /// `None` where the children in the slots make none.
    by_number: Box<[Option<Rc<Run>>]>,
}

/// A run a pass took over, in place of the nodes in it.
pub(super) struct TakenRun {
    run: Rc<Run>,
    /// Where its first child stands now.
    at: Offset,
    /// See [`SemanticsFragment::mark_separately_clipped`].
    under_a_clip_of_its_own: bool,
    /// Where the space of the node above lies in the window, once placed, if the nodes' own have to
    /// be laid in it anew.
    above: Option<Offset>,
}

impl TakenRun {
    pub(super) fn mark_separately_clipped(&mut self) {
        self.under_a_clip_of_its_own = true;
    }

    pub(super) fn len(&self) -> usize {
        self.run.nodes.len()
    }

    /// Whether any of the nodes is shown.
    pub(super) fn is_shown(&self) -> bool {
        self.run.shown.is_some()
    }

    /// Whether each of the nodes is.
    pub(super) fn is_all_shown(&self) -> bool {
        self.run.all_shown
    }

    /// Whether each of the nodes may be left out of `rect`: see
    /// [`SemanticsChild::may_be_left_out_of`].
    pub(super) fn may_be_left_out_of(&self, rect: &Rect<f64>) -> bool {
        self.run.may_be_left_out
            && self
                .run
                .shown
                .is_none_or(|shown| is_inside(&shown.translate_offset(self.at), rect))
    }

    /// The nodes as a record of the subtree that stands at `at` has them.
    pub(super) fn recorded_from(&self, at: Offset) -> impl Iterator<Item = RecordedNode> {
        let by = self.at - at;
        self.run.nodes.iter().map(move |node| {
            let mut node = node.moved(by);
            node.facts.follows_clips &= !self.under_a_clip_of_its_own;
            node
        })
    }

    /// The nodes one by one, as `arena` has them.
    fn each<'a>(&'a self, arena: &'a SemanticsTree) -> impl Iterator<Item = KeptNode> + 'a {
        self.run.nodes.iter().map(move |node| {
            node.kept_at(self.at, arena)
                .expect("BUG: a run is taken when the arena has its nodes")
        })
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = SemanticsId> {
        self.run.nodes.iter().filter_map(|node| node.id)
    }

    /// Where the space of the node above would have to lie for the nodes to have stayed where they
    /// were in it, when they were under `was`. They stand to each other as they did, so the first of
    /// them tells of all.
    pub(super) fn space_asked_for(&self, was: SemanticsId, last: &SemanticsTree) -> Option<Offset> {
        let first = self.run.nodes.first()?;
        let node = last
            .get(first.id?)
            .filter(|node| node.parent() == Some(was))?;
        Some(self.at + first.space - node.origin())
    }

    /// Puts the nodes under one whose space lies at `window`.
    pub(super) fn place_under(&mut self, window: Offset, last: &SemanticsTree) {
        let stands = self.run.nodes.first().is_some_and(|first| {
            first
                .id
                .and_then(|id| last.get(id))
                .is_some_and(|node| meets(self.at + first.space - window, node.origin()))
        });
        self.above = (!stands).then_some(window);
    }

    /// Lays the spaces of the nodes where [`Self::place_under`] found them to lie.
    pub(super) fn settle_in(&self, tree: &mut SemanticsTree) {
        let Some(window) = self.above else {
            return;
        };
        for node in &self.run.nodes {
            let Some((id, last)) = node.id.and_then(|id| Some((id, tree.get(id)?.origin()))) else {
                continue;
            };
            tree.set_origin(id, settled(self.at + node.space - window, last));
        }
    }
}

/// Puts the nodes of each run among `children` in its place, for one that looks at them one by one.
pub(super) fn take_apart<'f>(
    children: &mut FrameVec<'f, SemanticsChild<'f>>,
    arena: &SemanticsTree,
) {
    if !children
        .iter()
        .any(|child| matches!(child, SemanticsChild::Run(_)))
    {
        return;
    }
    let empty = Vec::new_in(*children.allocator());
    let mut apart = Vec::with_capacity_in(children.len() * RUN, *children.allocator());
    for child in std::mem::replace(children, empty) {
        match child {
            SemanticsChild::Run(run) => apart.extend(run.each(arena).map(SemanticsChild::Kept)),
            child => apart.push(child),
        }
    }
    *children = apart;
}

/// The children in neighbouring slots the walk goes over one by one.
struct Group {
    /// Where the slots start.
    start: usize,
    /// How many fragments their parent listed before them.
    listed: usize,
    /// The slot of the first child presented, and where that child stands.
    first: Option<(usize, Offset)>,
    reach: Reach,
    children: usize,
    /// Nothing about the children so far speaks against a run.
    stands: bool,
}

/// Takes the children of one node in runs where it can, and makes runs of those that came through
/// one by one.
pub(super) struct RunsWalk<'a> {
    /// The runs of the last passes, while they may be taken.
    known: Option<&'a Runs>,
    /// The runs something is marked in, by their number.
    marked: SmallVec<[usize; 4]>,
    /// Those of all children the parent stands an offset from, under its clips.
    surroundings: Option<Rc<Surroundings>>,
    group: Option<Group>,
    runs: Vec<Option<Rc<Run>>>,
}

impl<'a> RunsWalk<'a> {
    /// Of the children of `id`, which may be kept. `None` where they are few.
    pub(super) fn over(walk: Walk<'a>, id: RenderId, node: &RenderNode) -> Option<Self> {
        let children = node.children().len();
        let last = walk.last.filter(|_| children >= FEWEST)?;
        let known = last
            .subtrees
            .runs(id)
            .filter(|known| {
                known.layout_generation == node.layout_generation() && known.children == children
            })
            .filter(|_| !last.marks.is_marked(id) && !last.marks.is_laid_out(id));
        let mut marked = SmallVec::new();
        if known.is_some() {
            for &child in last.marks.below(id) {
                marked.extend(walk.tree.child_index(id, child).map(|slot| slot / RUN));
            }
            marked.sort_unstable();
            marked.dedup();
        }
        Some(Self {
            known,
            marked,
            surroundings: None,
            group: None,
            runs: Vec::with_capacity(children.div_ceil(RUN)),
        })
    }

    /// Whether a run may start at `slot`.
    pub(super) fn starts_at(slot: usize) -> bool {
        slot.is_multiple_of(RUN)
    }

    /// The run that starts at `slot`, with what it reaches and how many children are in it, when what
    /// `handed_down` gives those leaves each of them as it was.
    pub(super) fn take(
        &mut self,
        walk: Walk<'_>,
        last: LastPass<'_>,
        (id, node): (RenderId, &RenderNode),
        slot: usize,
        handed_down: &InheritedSemantics,
    ) -> Option<(TakenRun, Reach, usize)> {
        let number = slot / RUN;
        let run = self.known?.by_number.get(number)?.as_ref()?;
        if self.marked.binary_search(&number).is_ok() {
            return None;
        }
        let first = present_child(
            walk.tree,
            id,
            node,
            run.first,
            *node.children().get(run.first)?,
            handed_down.transform,
            handed_down.clips,
        )
        .filter(|first| first.is_only_offset)?;
        let at = translation_of(first.transform);
        let moved = at - run.at;
        let holds = run.surroundings.stand_as(handed_down, &run.reach, moved);
        if holds != Some(Holds::Whole) || !run.nodes.iter().all(|node| node.is_in(last.arena)) {
            return None;
        }
        self.runs.push(Some(Rc::clone(run)));
        let taken = TakenRun {
            run: Rc::clone(run),
            at,
            under_a_clip_of_its_own: false,
            above: None,
        };
        Some((taken, run.reach.moved(moved), run.children))
    }

    /// The slot after those of the run that starts at `slot`.
    pub(super) fn end_of(slot: usize) -> usize {
        slot + RUN
    }

    /// Goes over the children from `slot` on one by one; `listed` fragments are before theirs.
    pub(super) fn open(&mut self, slot: usize, listed: usize) {
        self.group = Some(Group {
            start: slot,
            listed,
            first: None,
            reach: Reach::NOTHING,
            children: 0,
            stands: true,
        });
    }

    /// Notes `child` in `slot`, which reached `reach`; `is_whole` where it was kept as it is, and
    /// neither ranks nor bars its siblings.
    pub(super) fn note(
        &mut self,
        slot: usize,
        child: &PresentedChild<'_>,
        reach: &Reach,
        is_whole: bool,
    ) {
        let Some(group) = &mut self.group else {
            return;
        };
        group.stands &= is_whole && child.is_only_offset;
        if group.stands {
            group
                .first
                .get_or_insert_with(|| (slot, translation_of(child.transform)));
            group.reach.add_child(reach, None, None);
            group.children += 1;
        }
    }

    /// Makes a run of the children gone over since [`Self::open`], if they can be one; `fragments`
    /// are all their parent listed.
    pub(super) fn close(
        &mut self,
        fragments: &[SemanticsFragment<'_>],
        handed_down: &InheritedSemantics,
    ) {
        let Some(group) = self.group.take() else {
            return;
        };
        debug_assert_eq!(group.start / RUN, self.runs.len(), "BUG: a run is left out");
        let run = fragments
            .get(group.listed..)
            .filter(|_| group.stands)
            .and_then(|fragments| {
                let surroundings = self
                    .surroundings
                    .get_or_insert_with(|| Rc::new(Surroundings::of(handed_down)));
                Run::of(&group, fragments, Rc::clone(surroundings))
            });
        self.runs.push(run.map(Rc::new));
    }

    /// The runs of `node`'s children for the next pass; `None` where there is none.
    pub(super) fn finish(self, node: &RenderNode) -> Option<Runs> {
        self.runs.iter().any(Option::is_some).then(|| Runs {
            layout_generation: node.layout_generation(),
            children: node.children().len(),
            by_number: self.runs.into_boxed_slice(),
        })
    }
}
