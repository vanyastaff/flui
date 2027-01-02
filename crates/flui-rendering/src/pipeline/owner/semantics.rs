//! Semantics phase implementation: the body of `FramePass<Semantics>::run_semantics`.
//!
//! # One walk from the root, around what it can keep
//!
//! A pass assembles the semantics tree by a walk from the root render object. Under a node with
//! several children it asks [`KeptSubtrees`] for each child first: where nothing inside the child
//! was marked and everything its semantics take from above is as it was, but for where it stands,
//! its semantics nodes stay in the arena and the walk does not enter it (ADR-0483). So a pass
//! describes the marked render nodes, all above them, and the subtrees a clip now cuts otherwise.
//!
//! ## Merging decides what can be kept
//!
//! A render object's semantics may be absorbed by a node above it, and a fragment that has no node
//! of its own can make a *sibling* form one (`mark_configuration_conflicts`). That influence ends
//! at the nearest ancestor that forms a node, which absorbs every pending fragment below it. So a
//! subtree is kept only when everything it hands up has formed.
//!
//! ## A node's coordinates
//!
//! The walk computes window coordinates. Committing puts each node into a space of its own
//! ([`placing`]), so that content which moved whole changes one node above it and not itself.

use flui_foundation::arena::{FrameArena, FrameBox, FrameVec};
use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::work_track::WorkKind;
use flui_foundation::{RenderId, TextDirection, ensure_stack};
use flui_semantics::{SemanticsConfiguration, SemanticsRegions, SemanticsTree};
use rustc_hash::FxHashMap;
use std::rc::Rc;

use crate::{
    error::SemanticsError,
    lazy::{LazySlot, lazy_slot_of},
    pipeline::scheduler::PhaseKind,
    storage::{RenderNode, RenderTree},
    traits::SemanticsClip,
};

use super::{PipelineOwner, paint_poison::PaintPoison, placement::popup_placement};

#[cfg(any(test, feature = "testing"))]
mod assembly_record;
mod clips;
mod collections;
#[cfg(any(test, feature = "testing"))]
mod full_walk_check;
mod kept;
mod laid_out;
mod marks;
mod placing;
mod presented;
mod ranked;
mod regions;
mod revealed;
mod runs;
mod text_runs;

#[cfg(any(test, feature = "testing"))]
pub use assembly_record::SemanticsAssembly;
use clips::{
    ClippedRect, Reach, SemanticsClips, child_clips_of, is_inside, is_nothing,
    visits_child_for_semantics,
};
use collections::reconcile_collections;
#[cfg(any(test, feature = "testing"))]
use full_walk_check::walk_the_whole_tree;
use kept::{ChildPlace, KeptNode, KeptSubtrees, SiblingSurroundings, SubtreeRecord};
use laid_out::Arrangement;
use marks::{InPlace, MarkedChildren, MarkedPaths, walk_marked_children};
use placing::{Placement, place, replace_tree};
use ranked::RankedFragments;
pub(super) use regions::RegionIdentities;
use regions::{AssemblyCallbacks, AssemblyRegions, RegionPlacement, RegionSource, SemanticsSource};
use runs::{RunsWalk, TakenRun, take_apart};

// ============================================================================
// Semantics phase: run_semantics
// ============================================================================

impl PipelineOwner {
    /// Updates semantics for all dirty render objects.
    ///
    /// This is phase 4 of the rendering pipeline. During semantics:
    /// - Accessibility information is gathered
    /// - Semantics tree is updated
    pub(super) fn flush_semantics(&mut self) -> crate::error::RenderResult<()> {
        if !self.semantics_enabled() {
            return Ok(());
        }

        let _span = tracing::debug_span!(
            target: "flui.frame",
            "semantics",
            dirty_nodes = self.scheduler.semantics_queue_len(),
        )
        .entered();

        // A pass that finds nothing marked assembles nothing, and is no work to tell of.
        let assembles = self.scheduler.semantics_queue_len() > 0
            || self.semantics_root_vacated
            || self
                .semantics_owner
                .as_ref()
                .is_some_and(|owner| owner.tree().is_empty());
        let track = assembles.then(|| self.work_track.upgrade()).flatten();
        let _pass = track
            .as_deref()
            .map(|track| track.open_pass(WorkKind::Semantics, "semantics"));
        self.scheduler.enter_phase(PhaseKind::Semantics);
        // Assembly runs authored code (configurations, Flow delegates). Every
        // return leaves the phase itself; an unwind leaves it here, so a host
        // that catches the panic keeps an owner routing marks normally.
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: semantics assembly runs authored code; the phase is left on a panic"
        )]
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_semantics_in_phase()
        })) {
            Ok(result) => result,
            Err(payload) => {
                self.semantics_regions.kept.clear();
                let _ = self.scheduler.exit_phase(PhaseKind::Semantics);
                std::panic::resume_unwind(payload)
            }
        }
    }

    /// The body of [`FramePass::run_semantics`](super::FramePass::run_semantics),
    /// entered with the phase set.
    fn run_semantics_in_phase(&mut self) -> crate::error::RenderResult<()> {
        // The last pass's scratch lists and built nodes are gone with its regions; this one
        // starts empty.
        self.frame_arena.reset();
        self.built_arena.reset();
        #[cfg(any(test, feature = "testing"))]
        {
            self.last_semantics_assembly = None;
        }
        let mut callbacks = AssemblyCallbacks::default();
        // The full-walk check's own retained handlers, retired with the pass's.
        #[cfg_attr(
            not(any(test, feature = "testing")),
            expect(unused_mut, reason = "only the testing build runs the full-walk check")
        )]
        let mut check_callbacks: Option<AssemblyCallbacks> = None;

        let render_tree = &self.render_tree;
        let marked = || {
            self.scheduler
                .nodes_needing_semantics()
                .iter()
                .map(|dirty| dirty.id)
                .filter(|&id| render_tree.contains(id))
        };
        let pending_count = marked().count();

        let tree_is_empty = self
            .semantics_owner
            .as_ref()
            .is_some_and(|owner| owner.tree().is_empty());
        // A tree whose root render object left assembles afresh, which empties it.
        // The flag is cleared once the pass completes; a failed pass leaves it for the next.
        let assemble_afresh = tree_is_empty || self.semantics_root_vacated;

        if pending_count > 0 || assemble_afresh {
            if let Some(owner) = self.semantics_owner.as_mut() {
                // The walk, all authored key scopes and the collections are done before
                // identities are reserved or the current arena is touched, so a failure
                // among them leaves the published tree whole.
                let mut regions = AssemblyRegions::reusing(
                    &self.frame_arena,
                    &self.built_arena,
                    std::mem::take(&mut self.semantics_regions.visited),
                    &self.paint_poison,
                );
                let mut marks = std::mem::take(&mut self.semantics_regions.marks);
                if assemble_afresh {
                    self.semantics_regions.kept.clear();
                } else {
                    let laid_out = self.scheduler.laid_out_for_semantics();
                    marks.find(
                        render_tree,
                        marked().filter(|&id| !self.scheduler.is_marked_by_layout_alone(id)),
                        laid_out
                            .iter()
                            .copied()
                            .filter(|&id| render_tree.contains(id)),
                    );
                }
                let kept = &self.semantics_regions.kept;
                let last = kept.describe_the_tree().then(|| LastPass {
                    subtrees: kept,
                    arena: owner.tree(),
                    marks: &marks,
                });
                let mut memberships = FxHashMap::default();
                let assembled_semantics = assemble_and_reconcile(
                    Walk {
                        tree: render_tree,
                        last,
                    },
                    self.root_id.map(crate::storage::ResolvedId::id),
                    &mut regions,
                    &mut memberships,
                );
                self.semantics_regions.marks = marks;
                let mut assembled_semantics = match assembled_semantics {
                    Ok(assembled_semantics) => assembled_semantics,
                    Err(error) => {
                        regions.callbacks.rejected = true;
                        let _ = self.scheduler.exit_phase(PhaseKind::Semantics);
                        return Err(crate::error::RenderError::Semantics(error));
                    }
                };
                // Exit the phase before rejected configurations retire their
                // callback captures. Their destruction is authored code too.
                if let Err(error) = self.semantics_regions.prepare(&regions, render_tree) {
                    regions.callbacks.rejected = true;
                    let _ = self.scheduler.exit_phase(PhaseKind::Semantics);
                    retire_rejected_tree(assembled_semantics);
                    return Err(crate::error::RenderError::Semantics(error));
                }
                self.semantics_regions.assign_text_runs(
                    assembled_semantics.roots_mut(),
                    render_tree,
                    &self.frame_arena,
                );
                #[cfg(any(test, feature = "testing"))]
                let assembly =
                    assembly_record::SemanticsAssembly::of(&assembled_semantics, &regions);
                let placed = place(
                    &mut assembled_semantics,
                    owner.tree(),
                    &self.semantics_regions,
                );
                // Nothing authored runs while the arena changes: the nodes that leave it
                // are handed on to be dropped with the pass's own handlers.
                let mut kept = std::mem::take(&mut self.semantics_regions.kept);
                regions.callbacks.replaced = replace_tree(
                    owner,
                    assembled_semantics,
                    placed,
                    &self.semantics_regions,
                    &mut regions.hit_rects,
                );
                kept.commit(
                    &mut regions,
                    &self.semantics_regions.marks,
                    &memberships,
                    owner.tree(),
                );
                self.semantics_regions.kept = kept;
                #[cfg(any(test, feature = "testing"))]
                {
                    self.last_semantics_assembly = Some(assembly);
                }
                let published = owner.flush();
                let diagnostics = owner.take_diagnostics();
                #[cfg(any(test, feature = "testing"))]
                self.unchecked_semantics_diagnostics
                    .extend(diagnostics.iter().cloned());
                self.semantics_diagnostics.extend(diagnostics);
                self.counters.semantics_nodes_updated += published as u64;
                #[cfg(any(test, feature = "testing"))]
                if assembly.passed_over && self.semantics_regions.checks_full_walk() {
                    let walk = walk_the_whole_tree(
                        render_tree,
                        self.root_id.map(crate::storage::ResolvedId::id),
                        owner,
                        &mut self.semantics_regions,
                        &self.paint_poison,
                    );
                    assert!(
                        walk.parted.is_none(),
                        "BUG: a kept subtree publishes what a walk of the whole tree would \
                         not, {}",
                        walk.parted.unwrap_or_default()
                    );
                    check_callbacks = Some(walk.callbacks);
                }
                callbacks = std::mem::take(&mut regions.callbacks);
                self.semantics_regions.visited = std::mem::take(&mut regions.visited);
            } else if pending_count > 0 {
                // With no owner installed the pass returns early. Keep the
                // warning so enabled-without-owner wiring
                // is visible during integration without panicking in a frame
                // hot path.
                tracing::warn!(
                    count = pending_count,
                    "run_semantics: SemanticsOwner is not installed; \
                     semantics config build for {pending_count} node(s) is skipped"
                );
            }
        } else if let Some(owner) = self
            .semantics_owner
            .as_mut()
            .filter(|owner| owner.needs_flush())
        {
            // Nothing to assemble, but the owner has work of its own: an
            // announcement, or a full publish a new adapter asked for.
            let published = owner.flush();
            self.counters.semantics_nodes_updated += published as u64;
            // A full publish checks the whole tree: report what it found this
            // frame, before the owner can be replaced or disposed.
            let diagnostics = owner.take_diagnostics();
            #[cfg(any(test, feature = "testing"))]
            self.unchecked_semantics_diagnostics
                .extend(diagnostics.iter().cloned());
            self.semantics_diagnostics.extend(diagnostics);
        }

        // `clear()` retains the Vec's allocated capacity; next frame's
        // pushes amortise into the existing buffer.
        self.scheduler.clear_semantics_queue();
        self.semantics_root_vacated = false;

        // exit_phase clears is_assembling_semantics AND drains mid-semantics
        // marks so semantics marks made during this iteration's
        // `is_assembling_semantics = true` window aren't stranded. Drained
        // entries land on dirty.needs_semantics for the NEXT run_semantics.
        let _ = self.scheduler.exit_phase(PhaseKind::Semantics);

        // Losing/filtered handlers retire only after accepted work and phase
        // completion. An unwind during assembly uses the same RAII custody.
        drop(callbacks);
        drop(check_callbacks);

        Ok(())
    }
}

// ============================================================================
// Semantics fragment assembly
// ============================================================================

struct BuiltSemanticsNode<'f> {
    source: SemanticsSource,
    config: SemanticsConfiguration,
    rect: Rect<f64>,
    reveal_rect: Rect<f64>,
    /// A child past `rect` is off screen: see [`PendingSemanticsNode::form`].
    clips_children: bool,
    /// Everything shown below the node, merged content included, lies inside the
    /// rect of the node above it: see [`PendingSemanticsNode::form`].
    contained: bool,
    /// The paint clips leave something of `rect`: see [`ClippedRect::is_shown`].
    is_shown: bool,
    /// See [`NodeFacts::follows_clips`](kept::NodeFacts::follows_clips).
    follows_clips: bool,
    /// See [`PendingSemanticsNode::is_popup`].
    is_popup: bool,
    /// The label is read in parts, which are the children: the first stands for the node where it is
    /// a member of a set.
    label_in_parts: bool,
    /// The node is a popup's page or has one below it.
    holds_popup: bool,
    /// A child, at any depth but not under a set of its own, declares its
    /// place in a set: see [`Self::declares_position`].
    child_declares_position: bool,
    /// Where the node goes; decided when the tree is committed.
    placement: Placement,
    /// From the owner's built-node arena: the pass moves the nodes into the semantics owner and
    /// drops the list.
    children: FrameVec<'f, SemanticsChild<'f>>,
}

impl BuiltSemanticsNode<'_> {
    /// Whether the node declares its place among the members of a set above it,
    /// itself or through a node below: see [`item_declares_position`].
    fn declares_position(&self) -> bool {
        // A part is given the place after the node is formed too: see `fragment_config`.
        let first_part = self.children.first().filter(|_| self.label_in_parts);
        let below = self.child_declares_position
            || first_part.is_some_and(SemanticsChild::declares_position);
        item_declares_position(&self.config, below)
    }
}

/// A node under an assembled one.
enum SemanticsChild<'f> {
    /// Assembled in this pass.
    Built(FrameBox<'f, BuiltSemanticsNode<'f>>),
    /// Left in the arena by it, with all below.
    Kept(KeptNode),
    /// Several nodes of neighbouring render nodes, left there together.
    Run(TakenRun),
}

impl SemanticsChild<'_> {
    fn reveal_rect(&self) -> &Rect<f64> {
        match self {
            Self::Built(built) => &built.reveal_rect,
            Self::Kept(kept) => &kept.reveal_rect,
            Self::Run(_) => unreachable!("BUG: a run is taken apart before its nodes are ordered"),
        }
    }

    /// Whether the clips leave something of it, or of one of a run.
    fn is_shown(&self) -> bool {
        match self {
            Self::Built(built) => built.is_shown,
            Self::Kept(kept) => kept.facts.is_shown,
            Self::Run(run) => run.is_shown(),
        }
    }

    /// Whether the clips leave something of it, and of each of a run.
    fn is_all_shown(&self) -> bool {
        match self {
            Self::Run(run) => run.is_all_shown(),
            one => one.is_shown(),
        }
    }

    /// Whether AccessKit's filter, leaving the node out with all below it where it lies outside
    /// `rect`, leaves out nothing painted in `rect`.
    fn may_be_left_out_of(&self, rect: &Rect<f64>) -> bool {
        let (own, is_shown, contained) = match self {
            Self::Built(built) => (&built.rect, built.is_shown, built.contained),
            Self::Kept(kept) => (&kept.rect, kept.facts.is_shown, kept.facts.contained),
            Self::Run(run) => return run.may_be_left_out_of(rect),
        };
        !is_nothing(own) && (!is_shown || is_inside(own, rect)) && contained
    }

    fn holds_popup(&self) -> bool {
        match self {
            Self::Built(built) => built.holds_popup,
            Self::Kept(kept) => kept.facts.holds_popup,
            Self::Run(_) => false,
        }
    }

    fn declares_position(&self) -> bool {
        match self {
            Self::Built(built) => built.declares_position(),
            Self::Kept(kept) => kept.facts.declares_position,
            Self::Run(_) => false,
        }
    }
}

/// Release draft metadata while the validation error retains first-failure
/// authority. Configuration callbacks are opaque ownership (ADR-0127).
fn retire_rejected_tree(assembled_semantics: AssembledSemantics<'_>) {
    let mut nodes: Vec<BuiltSemanticsNode<'_>> = match assembled_semantics.tree {
        AssembledTree::New(root) => root.into_iter().map(|root| *root).collect(),
        AssembledTree::Stands => Vec::new(),
    };
    nodes.extend(
        assembled_semantics
            .in_place
            .into_iter()
            .map(|placed| *placed.node),
    );
    let mut recovery = flui_foundation::panic::PanicRecovery::new();
    recovery.inherit_failure();
    while let Some(node) = nodes.pop() {
        nodes.extend(node.children.into_iter().filter_map(|child| match child {
            SemanticsChild::Built(built) => Some(*built),
            SemanticsChild::Kept(_) | SemanticsChild::Run(_) => None,
        }));
        node.config.retire(&mut recovery.scope());
    }
    recovery.finish();
}

struct PendingSemanticsNode<'f> {
    source: SemanticsSource,
    config: SemanticsConfiguration,
    rect: Rect<f64>,
    reveal_rect: Rect<f64>,
    /// Each child of the node, and so everything below it, lies under a paint
    /// clip inside its rect.
    clip_inside: bool,
    children: FrameVec<'f, SemanticsChild<'f>>,
    /// The content merged into the node, which has no node of its own, lies, where it is shown,
    /// inside its rect.
    absorbed_inside: bool,
    /// The clips the walk started under decide nothing about the node but what is left of its rect:
    /// what is merged into it lies inside its unclipped rect, so `absorbed_inside` holds wherever they
    /// cut, and no clip in between narrows it.
    follows_clips: bool,
    /// What is read in place of the node's label where the node is formed; merged into an ancestor,
    /// it gives the label and these are dropped.
    label_parts: FrameVec<'f, SemanticsChild<'f>>,
    /// The node is the page of a popup, shown past whatever holds it (ADR-0536 §6): no node
    /// above clips its children, nor is hidden with it.
    is_popup: bool,
    /// The paint clips leave something of `rect`: see [`ClippedRect::is_shown`].
    is_shown: bool,
    /// The clips hide this node's own rect. The hidden flag belongs to the
    /// node it forms, not to its configuration: merged into an ancestor, it
    /// says nothing about the ancestor, whose own rect decides.
    hidden_by_clip: bool,
}

impl<'f> PendingSemanticsNode<'f> {
    /// The node as published. It clips its children when every child has an area
    /// and is contained, the shown ones lie inside the rect of the node, and
    /// either a child is past the paint clip or the clip itself lies inside the
    /// rect. A child is contained when everything shown below it, at any depth,
    /// merged content included, lies inside the rect of the node above it. That
    /// is a scrollable's content past its viewport, which Flutter marks
    /// `isHidden`, and AccessKit's filter leaves it out of navigation except
    /// the first child past each edge, which a reader moves to in order to
    /// scroll it in.
    ///
    /// AccessKit leaves out the whole subtree of a node whose bounds miss its
    /// clipping parent's, and it judges a node against its nearest ancestor
    /// that its filter keeps, looking through generic containers. A shown node
    /// lies, up to the clipping one, in shown nodes only, as clips only narrow
    /// on the way down and a node's rect is what the clip leaves of it. So a
    /// node outside the rect has nothing shown below it, however the filter
    /// flattens the tree. The clip itself may reach past the rect: that of a
    /// list under a header or inside padding does. Content laid out in a row
    /// past the edge but translated back into view, or text a row merges that is
    /// shown past it, keeps the flag off.
    ///
    /// A child with an empty or non-finite rect keeps the flag off: AccessKit
    /// counts a child with no area as outside its clipping parent and drops
    /// it unless a sibling next to it lies inside. For the same reason one child at
    /// least is shown: where none is, no child has such a sibling, and a reader would
    /// find nothing to move to.
    fn form(mut self) -> SemanticsChild<'f> {
        let label_in_parts = !self.label_parts.is_empty();
        if label_in_parts {
            debug_assert!(
                self.children.is_empty(),
                "BUG: an object with label parts has no children"
            );
            self.config.clear_label();
            self.children = self.label_parts;
            if let Some(SemanticsChild::Built(first)) = self.children.first_mut() {
                self.config.move_position_in_set(&mut first.config);
            }
        }
        let holds_popup = self.is_popup || self.children.iter().any(SemanticsChild::holds_popup);
        // A reader leaves out a hidden node with all below it, and a popup below is shown.
        if self.hidden_by_clip && !holds_popup {
            self.config.set_hidden(true);
        }
        let holds_all_shown = self
            .children
            .iter()
            .all(|child| child.may_be_left_out_of(&self.rect));
        let contained = self.absorbed_inside && !holds_popup && holds_all_shown;
        let clips_children = holds_all_shown
            && self.children.iter().any(SemanticsChild::is_shown)
            && (self.clip_inside || self.children.iter().any(|child| !child.is_all_shown()));
        let arena = *self.children.allocator();
        let node = BuiltSemanticsNode {
            source: self.source,
            config: self.config,
            rect: self.rect,
            reveal_rect: self.reveal_rect,
            clips_children,
            contained,
            is_shown: self.is_shown,
            follows_clips: self.follows_clips && !holds_popup && self.children.is_empty(),
            label_in_parts,
            is_popup: self.is_popup,
            holds_popup,
            child_declares_position: self.children.iter().any(SemanticsChild::declares_position),
            placement: Placement::default(),
            children: self.children,
        };
        SemanticsChild::Built(Box::new_in(node, arena))
    }
}

enum SemanticsFragment<'f> {
    Pending(FrameBox<'f, PendingSemanticsNode<'f>>),
    Formed(SemanticsChild<'f>),
}

impl SemanticsFragment<'_> {
    /// Says that a clip in between narrows the node besides those the nodes above it are under.
    fn mark_separately_clipped(&mut self) {
        match self {
            Self::Pending(pending) => pending.follows_clips = false,
            Self::Formed(SemanticsChild::Built(built)) => built.follows_clips = false,
            Self::Formed(SemanticsChild::Kept(kept)) => kept.facts.follows_clips = false,
            Self::Formed(SemanticsChild::Run(run)) => run.mark_separately_clipped(),
        }
    }
}

/// What a walked subtree has to do with the node above it.
enum Contribution<'f> {
    /// What it had in the last tree: nothing changed but below nodes that stand.
    AsBefore,
    Fragments(SemanticsFragments<'f>),
}

/// A subtree's contribution and its still-unconsumed sibling barrier.
/// Transparent render wrappers forward the barrier; a formed boundary consumes
/// descendant barriers while keeping its own directive for its parent.
struct SemanticsFragments<'f> {
    nodes: FrameVec<'f, SemanticsFragment<'f>>,
    blocks_previous_siblings: bool,
    /// What of the subtree meets the clips above it.
    reach: Reach,
}

impl<'f> SemanticsFragments<'f> {
    /// Whether these are few enough nodes for an only child to be recorded with them.
    fn are_few(&self) -> bool {
        let nodes = self.nodes.iter().map(|fragment| match fragment {
            SemanticsFragment::Formed(SemanticsChild::Run(run)) => run.len(),
            _ => 1,
        });
        nodes.sum::<usize>() <= FEW_NODES
    }

    /// No fragment and no barrier; allocates nothing.
    fn none(arena: &'f FrameArena) -> Self {
        Self {
            nodes: Vec::new_in(arena),
            blocks_previous_siblings: false,
            reach: Reach::NOTHING,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SemanticsAssemblyContext {
    is_root: bool,
    parent_requires_explicit_node: bool,
    merge_into_ancestor: bool,
    has_reveal_ancestor: bool,
    /// Whether what a configuration absorbs here names a control
    /// (ADR-0332): `SemanticsConfiguration::names_a_control` of the
    /// configuration above.
    names_a_control: bool,
    /// Whether a node formed here may take the place of a transparent lazy item above it, which
    /// forms none. Such a node is neither recorded nor kept, since the place is written into it
    /// after it is formed.
    may_be_completed_above: bool,
    /// Whether an annotation above gives its name to a control formed here, when the control is all
    /// it holds and it can ([`sole_control_it_names`]).
    may_be_named_above: bool,
}

/// What a node takes from the walk above it.
#[derive(Clone, Copy)]
struct InheritedSemantics {
    /// To the window.
    transform: Matrix4,
    clips: SemanticsClips,
    context: SemanticsAssemblyContext,
    blocks_user_actions: bool,
}

impl InheritedSemantics {
    /// What `child` takes, where its parent hands these down.
    fn for_child(&self, child: &PresentedChild<'_>) -> Self {
        Self {
            transform: child.transform,
            clips: child.clips,
            ..*self
        }
    }
}

/// What a walk reads: the render tree, and what the last pass left, unless the walk is to go
/// over the whole tree.
#[derive(Clone, Copy)]
struct Walk<'a> {
    tree: &'a RenderTree,
    last: Option<LastPass<'a>>,
}

/// The semantics tree of the last pass, what is known of its subtrees, and what was marked since.
#[derive(Clone, Copy)]
struct LastPass<'a> {
    subtrees: &'a KeptSubtrees,
    arena: &'a SemanticsTree,
    marks: &'a MarkedPaths,
}

/// What a walk formed.
struct AssembledSemantics<'f> {
    tree: AssembledTree<'f>,
    /// The nodes that take the places of others in a part of the tree that stands.
    in_place: FrameVec<'f, InPlace<'f>>,
}

enum AssembledTree<'f> {
    /// The last tree stands, but for the nodes in place.
    Stands,
    /// Another tree, which holds what it kept of the last; `None` without a root.
    New(Option<FrameBox<'f, BuiltSemanticsNode<'f>>>),
}

impl<'f> AssembledSemantics<'f> {
    /// The nodes assembled under no other.
    #[cfg(any(test, feature = "testing"))]
    fn roots(&self) -> impl Iterator<Item = &BuiltSemanticsNode<'f>> {
        let root = match &self.tree {
            AssembledTree::New(root) => root.as_deref(),
            AssembledTree::Stands => None,
        };
        self.in_place.iter().map(|placed| &*placed.node).chain(root)
    }

    fn roots_mut(&mut self) -> impl Iterator<Item = &mut BuiltSemanticsNode<'f>> {
        let root = match &mut self.tree {
            AssembledTree::New(root) => root.as_deref_mut(),
            AssembledTree::Stands => None,
        };
        self.in_place
            .iter_mut()
            .map(|placed| &mut *placed.node)
            .chain(root)
    }
}

/// Assembles the tree under `root` and holds the places it declares to their
/// collections; what those have to do with each node goes to `memberships`.
///
/// The walk runs a second time and keeps nothing where a kept subtree turns out
/// to stand under other collections than it was held to, or to be a control an
/// annotation above it names.
fn assemble_and_reconcile<'f>(
    walk: Walk<'_>,
    root: Option<RenderId>,
    regions: &mut AssemblyRegions<'f>,
    memberships: &mut FxHashMap<flui_semantics::AccessibilityNodeId, collections::Membership>,
) -> Result<AssembledSemantics<'f>, SemanticsError> {
    let mut assembled_semantics = assemble_semantics_tree(walk, root, regions)?;
    if regions.kept_too_much
        || reconcile_collections(&mut assembled_semantics, memberships).is_err()
    {
        memberships.clear();
        regions.start_over();
        assembled_semantics = assemble_semantics_tree(Walk { last: None, ..walk }, root, regions)?;
        reconcile_collections(&mut assembled_semantics, memberships)
            .expect("BUG: a walk that kept nothing has no collections to compare");
    }
    Ok(assembled_semantics)
}

fn assemble_semantics_tree<'f>(
    walk: Walk<'_>,
    root: Option<RenderId>,
    regions: &mut AssemblyRegions<'f>,
) -> Result<AssembledSemantics<'f>, SemanticsError> {
    let tree = match root {
        None => AssembledTree::New(None),
        Some(root) => {
            let contribution = build_semantics_fragments(
                walk,
                root,
                &InheritedSemantics {
                    transform: Matrix4::IDENTITY,
                    clips: SemanticsClips::default(),
                    context: SemanticsAssemblyContext {
                        is_root: true,
                        parent_requires_explicit_node: false,
                        merge_into_ancestor: false,
                        has_reveal_ancestor: false,
                        names_a_control: false,
                        may_be_completed_above: false,
                        may_be_named_above: false,
                    },
                    blocks_user_actions: false,
                },
                walk.last.is_some(),
                regions,
            )
            .ok_or(SemanticsError::MissingRootRenderObject { root })?;
            match contribution {
                Contribution::AsBefore => AssembledTree::Stands,
                Contribution::Fragments(fragments) => {
                    AssembledTree::New(Some(extract_formed_root(root, fragments.nodes)?))
                }
            }
        }
    };
    Ok(AssembledSemantics {
        tree,
        in_place: std::mem::replace(&mut regions.standing.in_place, Vec::new_in(regions.built)),
    })
}

fn extract_formed_root<'f>(
    root: RenderId,
    fragments: FrameVec<'f, SemanticsFragment<'f>>,
) -> Result<FrameBox<'f, BuiltSemanticsNode<'f>>, SemanticsError> {
    if fragments.len() != 1 {
        return Err(SemanticsError::InvalidRootFragmentCount {
            actual: fragments.len(),
        });
    }

    match fragments.into_iter().next() {
        Some(SemanticsFragment::Formed(SemanticsChild::Built(root_node))) => Ok(root_node),
        // The root is a child of no node, so nothing of the last pass stands for it.
        Some(
            SemanticsFragment::Formed(SemanticsChild::Kept(_) | SemanticsChild::Run(_))
            | SemanticsFragment::Pending(_),
        ) => Err(SemanticsError::PendingRoot { root }),
        None => Err(SemanticsError::InvalidRootFragmentCount { actual: 0 }),
    }
}

fn build_semantics_fragments<'f>(
    walk: Walk<'_>,
    id: RenderId,
    above: &InheritedSemantics,
    is_where_it_was: bool,
    regions: &mut AssemblyRegions<'f>,
) -> Option<Contribution<'f>> {
    ensure_stack(|| build_semantics_fragments_impl(walk, id, above, is_where_it_was, regions))
}

/// Everything the assembly walk decides about one node from its config and
/// inherited context.
struct NodeAssemblyDecisions {
    /// Whether this node contributes semantic content at all.
    contributes: bool,
    /// Whether this node forms its own semantics node.
    forms_node: bool,
    /// Whether pending child fragments absorb without conflict marking.
    children_merge_into_ancestor: bool,
    /// Whether the node may hand its configuration to the only control under it
    /// ([`sole_control_it_names`]).
    may_name_its_sole_control: bool,
    /// The context this node's children assemble under.
    child_context: SemanticsAssemblyContext,
}

fn assembly_decisions(
    config: &SemanticsConfiguration,
    clipped: &ClippedRect,
    stamped_index: Option<usize>,
    context: SemanticsAssemblyContext,
) -> NodeAssemblyDecisions {
    let boundary = config.is_semantics_boundary() || config.is_merge_boundary();
    // A node the clips hide contributes: as its own node it carries the
    // hidden flag (see `PendingSemanticsNode::hidden_by_clip`).
    let contributes = context.is_root || boundary || config.has_been_annotated() || clipped.hidden;
    // A node that merges its own descendants is a unit a screen reader stops
    // on, even inside an outer merge: the outer one takes it as a child rather
    // than absorbing it (ADR-0206, decision 4). A merge boundary stops the
    // outer merge the same way but merges nothing itself (ADR-0214 §3).
    let nested_merger = context.merge_into_ancestor
        && (config.is_merging_semantics_of_descendants() || config.is_merge_boundary());
    let forms_node = nested_merger
        || (!context.merge_into_ancestor
            && (context.is_root
                || boundary
                || (contributes && context.parent_requires_explicit_node)));
    let children_require_explicit_node = context.is_root
        || config.explicit_child_nodes()
        || (!contributes && context.parent_requires_explicit_node);
    let children_merge_into_ancestor = (context.merge_into_ancestor && !config.is_merge_boundary())
        || config.is_merging_semantics_of_descendants();

    let may_name_its_sole_control = config.has_been_annotated()
        && !boundary
        && !config.explicit_child_nodes()
        && !children_merge_into_ancestor
        && !clipped.hidden;
    // One the semantics clip leaves nothing of forms no node.
    let forms_none = !forms_node || clipped.dropped;

    NodeAssemblyDecisions {
        contributes,
        forms_node,
        children_merge_into_ancestor,
        may_name_its_sole_control,
        child_context: SemanticsAssemblyContext {
            is_root: false,
            names_a_control: config.names_a_control(forms_node, context.names_a_control),
            parent_requires_explicit_node: children_require_explicit_node,
            merge_into_ancestor: children_merge_into_ancestor,
            may_be_completed_above: forms_none
                && (context.may_be_completed_above || (!contributes && stamped_index.is_some())),
            // Asked of a node that stands above the control; another lets it through to the next.
            may_be_named_above: if contributes && !clipped.dropped {
                may_name_its_sole_control
            } else {
                context.may_be_named_above
            },
            has_reveal_ancestor: context.has_reveal_ancestor
                || (config.effective_actions_as_bits()
                    & flui_semantics::SemanticsAction::ScrollIntoView.value()
                    != 0
                    && config
                        .action_handler(flui_semantics::SemanticsAction::ScrollIntoView)
                        .is_some()),
        },
    }
}

/// Whether `node`, which is `id`'s, lets the walk at its children. One whose paint panicked keeps its
/// own semantics node, and the frame drew none of its children: the accessibility tree leaves them out
/// with it (ADR-0478 §4).
fn presents_children(id: RenderId, node: &RenderNode, paint_poison: &PaintPoison) -> bool {
    !node.excludes_semantics_subtree() && !paint_poison.contains(id)
}

/// How many nodes of its own an only child may contribute and still be recorded for them.
const FEW_NODES: usize = 8;

/// A child a node presents to the walk, and how.
struct PresentedChild<'a> {
    node: &'a RenderNode,
    /// To the window.
    transform: Matrix4,
    clips: SemanticsClips,
    /// The child stands an offset away in its parent's space, under the parent's own clips: all that
    /// is above it is the same as for each other child of which this is so.
    is_only_offset: bool,
    /// The clips of the child's slot alone.
    slot_paint: Option<Rect<f64>>,
    slot_semantics: Option<SemanticsClip>,
}

/// How `node`, which is `id`'s, presents the child in `child_slot`; `None` when it does not.
fn present_child<'a>(
    tree: &'a RenderTree,
    id: RenderId,
    node: &RenderNode,
    child_slot: usize,
    child_id: RenderId,
    transform: Matrix4,
    clips: SemanticsClips,
) -> Option<PresentedChild<'a>> {
    // Skip a child this pass did not lay out, as paint and hit-test
    // do. Its rect describes a pass that no longer holds, and a screen
    // reader sent to it lands somewhere with nothing on it, worse
    // than not announcing the row at all.
    //
    // Announcing it would also make the accessibility tree disagree
    // with the two walks that already skip it.
    //
    // A child the parent structurally does not present (`RenderTheater`'s
    // entries beneath the topmost opaque one) is dropped regardless of
    // layout history. The stamp cannot do this: it excludes a
    // child a parent STOPPED laying out, so a child skipped from its
    // very first pass was never stamped and reads as placed.
    let child = tree.get(child_id)?;
    if !child.was_placed_by(id, node.layout_generation())
        || !visits_child_for_semantics(node, child_slot)
    {
        return None;
    }
    let (child_transform, is_offset) =
        child_transform(tree, node, (child_id, child), child_slot, transform)?;
    // A popup is shown whole on a surface of its own: no clip above it takes anything from it
    // (ADR-0536 §6).
    if child.is_popup_boundary() {
        return Some(PresentedChild {
            node: child,
            transform: popup_placement(&child_transform)?,
            clips: SemanticsClips::default(),
            is_only_offset: false,
            slot_paint: None,
            slot_semantics: None,
        });
    }
    let (slot_paint, slot_semantics) = child_clips_of(node, transform, child_slot);
    Some(PresentedChild {
        node: child,
        transform: child_transform,
        clips: clips.descend(slot_paint, slot_semantics),
        is_only_offset: is_offset && slot_paint.is_none() && slot_semantics.is_none(),
        slot_paint,
        slot_semantics,
    })
}

/// Body of [`build_semantics_fragments`].
fn build_semantics_fragments_impl<'f>(
    walk: Walk<'_>,
    id: RenderId,
    above: &InheritedSemantics,
    is_where_it_was: bool,
    regions: &mut AssemblyRegions<'f>,
) -> Option<Contribution<'f>> {
    let InheritedSemantics {
        transform,
        clips,
        context,
        blocks_user_actions: ancestor_blocks_user_actions,
    } = *above;
    let tree = walk.tree;
    let node = tree.get(id)?;
    let staged_before = regions.staged.len();
    if node.layout_unsettled() {
        if !context.is_root {
            return None;
        }
        let mut nodes = Vec::with_capacity_in(1, regions.arena);
        nodes.push(SemanticsFragment::Formed(SemanticsChild::Built(
            Box::new_in(
                BuiltSemanticsNode {
                    source: SemanticsSource::Render(id),
                    config: SemanticsConfiguration::default(),
                    rect: Rect::ZERO,
                    reveal_rect: Rect::ZERO,
                    clips_children: false,
                    contained: true,
                    is_shown: true,
                    follows_clips: false,
                    label_in_parts: false,
                    is_popup: false,
                    holds_popup: false,
                    child_declares_position: false,
                    placement: Placement::default(),
                    children: Vec::new_in(regions.built),
                },
                regions.built,
            ),
        )));
        return Some(Contribution::Fragments(SemanticsFragments {
            nodes,
            ..SemanticsFragments::none(regions.arena)
        }));
    }
    regions.described += 1;
    let mut config = describe_semantics_configuration(node, regions);
    // The runs regions may hold are the authored ones, transformed or not.
    let authored_runs = config
        .text_content()
        .map(flui_semantics::TextContent::run_count);
    // Runs are laid out in the declaring render object's space; its node is
    // published in the window's.
    if let Some(content) = config.text_content() {
        match content.transformed(&transform) {
            Some(content) => config.set_text_content(content),
            None => config.clear_text_content(),
        }
    }
    let blocks_user_actions = ancestor_blocks_user_actions || config.blocks_user_actions();
    config.set_blocks_user_actions(blocks_user_actions);
    config.set_has_reveal_ancestor(context.has_reveal_ancestor);
    let mut reach = Reach::NOTHING;
    let (reveal_rect, clipped) = match node_semantics_rect(node, transform) {
        Some(rect) => {
            reach.add_rect(&rect);
            (rect, clips.apply(rect, context.has_reveal_ancestor))
        }
        // Refuse this node's unrepresentable bound but still visit its
        // children: a smaller child can have representable projected geometry.
        None => (
            Rect::ZERO,
            ClippedRect {
                rect: Rect::ZERO,
                is_shown: false,
                hidden: false,
                dropped: true,
            },
        ),
    };
    let rect = clipped.rect;
    let decisions = assembly_decisions(&config, &clipped, stamped_semantic_index(node), context);

    let handed_down = InheritedSemantics {
        transform,
        clips,
        context: decisions.child_context,
        blocks_user_actions,
    };

    // A node a layout went through that says nothing of itself: how it holds its children is all
    // there is to it.
    let is_laid_out = walk.last.is_some_and(|last| last.marks.is_laid_out(id));
    let says_nothing = is_laid_out
        && !decisions.contributes
        && !clipped.dropped
        && !decisions.child_context.may_be_completed_above
        && !config.blocks_previous_siblings()
        && stamped_semantic_index(node).is_none()
        && regions_of(node).iter().next().is_none();
    let stands_laid_out = |last: LastPass<'_>, regions: &AssemblyRegions<'_>| {
        says_nothing
            && last.subtrees.arrangement(id).is_some_and(|arrangement| {
                let presents = presents_children(id, node, regions.paint_poison);
                arrangement.stands(walk, last, (id, node), reveal_rect, &handed_down, presents)
            })
    };
    // Where nothing changed about the node but below it, only that is walked.
    let mut walked_ahead = Vec::new_in(regions.arena);
    if let Some(last) = walk.last.filter(|&last| {
        is_where_it_was
            && !last.marks.is_marked(id)
            && (!is_laid_out || stands_laid_out(last, regions))
    }) {
        match walk_marked_children(walk, last, id, node, &handed_down, regions) {
            MarkedChildren::Stand => return Some(Contribution::AsBefore),
            MarkedChildren::Changed(children) => walked_ahead = children,
        }
    }

    regions.visited.insert(id);
    let authored = regions_of(node);
    for region in authored.iter() {
        regions.callbacks.retain(&region.config);
    }
    debug_assert_hosted_runs(authored_runs, &authored);

    // Most nodes of a large subtree contribute no fragment (a decoration, a
    // layout box): the list allocates on its first fragment, not per node.
    let arena = regions.arena;
    let mut listed = RankedFragments::new_in(arena);
    // Whether every child, and so everything below the node, lies under a
    // paint clip inside the node's rect: the clips only narrow on the way
    // down, so the clip of the slot a descendant sits under holds it. A
    // region lies under the node's own clip.
    let inside_rect = |clip: Option<Rect<f64>>| clip.is_some_and(|clip| lies_in(&clip, &rect));
    let mut arrangement = says_nothing.then(|| Arrangement::at(reveal_rect));
    let mut clip_inside = authored.iter().next().is_none() || inside_rect(clips.paint);
    let mut children_block_previous = append_region_fragments(
        &mut listed,
        authored.before_children,
        id,
        RegionPlacement::Before,
        transform,
        clips,
        decisions.child_context,
        blocks_user_actions,
        &mut reach,
        regions,
    );
    // Read with one cursor, before the first child at or past an entry's slot, whether or not that
    // child is presented.
    let mut among = authored.among_children.into_iter().peekable();
    listed.start_children();
    if presents_children(id, node, regions.paint_poison) {
        // An only child is walked with its parent, and its subtrees are kept below, where the tree
        // branches, unless there was a mark at one of the two: another is likely to follow, as in an
        // animation, and then either what it moves is kept whole or the change stops there. One with
        // many nodes would cost as much to keep as each of its subtrees does.
        let may_keep = !decisions.child_context.may_be_completed_above;
        let branches = node.children().len() > 1;
        let keeps_each =
            branches || is_laid_out || walk.last.is_some_and(|last| last.marks.is_marked(id));
        let mut shared: Option<SiblingSurroundings> = None;
        let mut runs = (may_keep && among.peek().is_none())
            .then(|| RunsWalk::over(walk, id, node))
            .flatten();
        let mut taken_up_to = 0;
        for (child_slot, &child_id) in node.children().iter().enumerate() {
            if child_slot < taken_up_to {
                continue;
            }
            if let Some(runs) = runs.as_mut().filter(|_| RunsWalk::starts_at(child_slot)) {
                runs.close(listed.as_slice(), &handed_down);
                let taken = walk
                    .last
                    .and_then(|last| runs.take(walk, last, (id, node), child_slot, &handed_down));
                if let Some((run, reached, children)) = taken {
                    regions.kept_subtrees += children;
                    regions.kept_in_runs += children;
                    clip_inside &= inside_rect(clips.paint);
                    reach.add_child(&reached, None, None);
                    listed.start(0);
                    if run.len() > 0 {
                        listed.push(SemanticsFragment::Formed(SemanticsChild::Run(run)));
                    }
                    taken_up_to = RunsWalk::end_of(child_slot);
                    continue;
                }
                runs.open(child_slot, listed.as_slice().len());
            }
            if among
                .peek()
                .is_some_and(|entry| entry.before_child <= child_slot)
            {
                listed.start(0);
            }
            children_block_previous |= append_region_fragments(
                &mut listed,
                std::iter::from_fn(|| among.next_if(|entry| entry.before_child <= child_slot))
                    .map(|entry| entry.region),
                id,
                RegionPlacement::Among,
                transform,
                clips,
                decisions.child_context,
                blocks_user_actions,
                &mut reach,
                regions,
            );
            let Some(child) = present_child(tree, id, node, child_slot, child_id, transform, clips)
            else {
                continue;
            };
            clip_inside &= inside_rect(child.clips.paint);
            let above = handed_down.for_child(&child);
            if let Some(arrangement) = &mut arrangement {
                arrangement.note(child_id, &child, &above, !branches);
            }
            let record = walk
                .last
                .filter(|_| may_keep)
                .and_then(|last| last.subtrees.record(child_id));
            let keeps_this = may_keep
                && (keeps_each
                    || record.is_some()
                    || walk.last.is_some_and(|last| last.marks.is_marked(child_id)));
            shared = keeps_this
                .then(|| {
                    SiblingSurroundings::with(shared.take(), &above, child.is_only_offset, record)
                })
                .flatten();
            let place = keeps_this.then_some(ChildPlace {
                id: child_id,
                node: child.node,
                parent: id,
                above: &above,
                shared: shared.as_ref(),
                record,
            });
            let last = place.zip(walk.last);
            let kept = last.and_then(|(place, last)| place.take(last, arena));
            // A run of rows an edge cuts would be made for nothing: the next step cuts them elsewhere.
            let is_whole = kept.as_ref().is_some_and(|kept| kept.cut.is_none());
            let mut fragments = if let Some(kept) = kept {
                regions.kept_subtrees += 1;
                if let Some(cut) = kept.cut {
                    regions.staged.push((child_id, cut));
                }
                kept.fragments
            } else {
                let ahead = walked_ahead.iter().position(|(id, _)| *id == child_id);
                let contribution = match ahead {
                    Some(ahead) => walked_ahead.swap_remove(ahead).1,
                    None => build_semantics_fragments(
                        walk,
                        child_id,
                        &above,
                        last.is_some_and(|(place, last)| place.is_where_it_was(last)),
                        regions,
                    ),
                };
                match contribution {
                    Some(Contribution::AsBefore) => {
                        let kept = last.and_then(|(place, last)| place.read(last.arena, arena));
                        match kept {
                            Some(_) => regions.kept_subtrees += 1,
                            None => regions.kept_too_much = true,
                        }
                        kept.unwrap_or_else(|| SemanticsFragments::none(arena))
                    }
                    Some(Contribution::Fragments(fragments)) => {
                        let record = place
                            .filter(|_| branches || fragments.are_few())
                            .and_then(|place| SubtreeRecord::of(place, &fragments));
                        if shared.is_none() {
                            shared = record.as_ref().map(|record| {
                                let surroundings = Rc::clone(record.surroundings());
                                SiblingSurroundings::new(surroundings, &above, child.is_only_offset)
                            });
                        }
                        regions
                            .staged
                            .extend(record.map(|record| (child_id, record)));
                        fragments
                    }
                    None => SemanticsFragments::none(arena),
                }
            };
            if child.slot_paint.is_some() || child.slot_semantics.is_some() {
                for fragment in &mut fragments.nodes {
                    fragment.mark_separately_clipped();
                }
            }
            reach.add_child(
                &fragments.reach,
                child.slot_paint.as_ref(),
                child.slot_semantics.as_ref(),
            );
            if fragments.blocks_previous_siblings {
                // Every handler in discarded drafts is pinned by AssemblyCallbacks
                // until phase completion, outside the pipeline borrow.
                listed.clear();
                children_block_previous = true;
            }
            let rank = child.node.reading_rank();
            if let Some(runs) = &mut runs {
                let is_whole = is_whole && rank == 0 && !fragments.blocks_previous_siblings;
                runs.note(child_slot, &child, &fragments.reach, is_whole);
            }
            listed.start(rank);
            // Room for one fragment per child still to come, as a list sized for every child up
            // front would have; a child with several fragments grows it by doubling.
            let still_to_come = node.children().len() - child_slot - 1;
            listed.append(fragments.nodes, still_to_come);
        }
        if let Some(mut runs) = runs {
            runs.close(listed.as_slice(), &handed_down);
            regions
                .runs
                .extend(runs.finish(node).map(|runs| (id, runs)));
        }
    }
    // Those after the last child, and all of them where the node presents none: read among the
    // children at rank 0, wherever they stand.
    listed.start(0);
    children_block_previous |= append_region_fragments(
        &mut listed,
        among.map(|entry| entry.region),
        id,
        RegionPlacement::Among,
        transform,
        clips,
        decisions.child_context,
        blocks_user_actions,
        &mut reach,
        regions,
    );
    listed.order_children(arena);
    children_block_previous |= append_region_fragments(
        &mut listed,
        authored.after_children,
        id,
        RegionPlacement::After,
        transform,
        clips,
        decisions.child_context,
        blocks_user_actions,
        &mut reach,
        regions,
    );

    let mut child_fragments = listed.into_list();
    let blocks_previous_siblings =
        config.blocks_previous_siblings() || (!decisions.forms_node && children_block_previous);

    if let Some(arrangement) = arrangement {
        regions.arranged.push((id, arrangement));
    }
    // A node the semantics clip leaves nothing of publishes no node, but its
    // children have already been walked under their own clips above.
    if !decisions.contributes || clipped.dropped {
        // The stamped node forms no semantics node of its own — a `Padding` or
        // an `Align` at the item's root, which is what a builder most often
        // returns. Its position would be lost here, so it is handed to the
        // fragments travelling up instead: whichever of them ends up carrying
        // the row's label carries its position too.
        //
        // Skipped when the node is dropped rather than merely transparent: a
        // clipped-away row has no position to announce.
        if !clipped.dropped {
            offer_semantic_index_to_fragments(node, tree.parent(id), &mut child_fragments);
        }
        return Some(Contribution::Fragments(SemanticsFragments {
            nodes: child_fragments,
            blocks_previous_siblings,
            reach,
        }));
    }

    if let Some(mut control) =
        sole_control_it_names(walk, &config, &decisions, &mut child_fragments, regions)
    {
        // It is recorded only where it has the name: below, it is another node.
        regions.forget_records_of(control.source, staged_before);
        // The annotation was the item's root: the position stamped on it is
        // the control's now.
        let child_declares_position = control.child_declares_position;
        apply_lazy_child_semantic_index(node, tree.parent(id), &mut control.config, || {
            child_declares_position
        });
        let mut nodes = Vec::with_capacity_in(1, arena);
        nodes.push(SemanticsFragment::Formed(SemanticsChild::Built(control)));
        return Some(Contribution::Fragments(SemanticsFragments {
            nodes,
            blocks_previous_siblings,
            reach,
        }));
    }

    // Of a node whose label goes nowhere else at all, or may yet: whether it is formed is known
    // where it is met by what stands above it.
    let mut label_parts = Vec::new_in(regions.built);
    if !authored.label_parts.is_empty() && !decisions.children_merge_into_ancestor {
        let mut parts = RankedFragments::new_in(arena);
        append_region_fragments(
            &mut parts,
            authored.label_parts,
            id,
            RegionPlacement::LabelPart,
            transform,
            clips,
            SemanticsAssemblyContext {
                parent_requires_explicit_node: true,
                names_a_control: false,
                ..decisions.child_context
            },
            blocks_user_actions,
            &mut reach,
            regions,
        );
        label_parts.extend(parts.into_list().into_iter().filter_map(|part| match part {
            SemanticsFragment::Formed(part) => Some(part),
            SemanticsFragment::Pending(_) => None,
        }));
    }
    let MergedFragments {
        mut children,
        absorbed_inside,
        follows_clips,
    } = merge_child_fragments(
        &mut config,
        &rect,
        &reveal_rect,
        child_fragments,
        regions.built,
        decisions.children_merge_into_ancestor,
        decisions.child_context.names_a_control,
    );
    if config.makes_document_selections() {
        if let Some(last) = walk.last {
            take_apart(&mut children, last.arena);
        }
        in_reading_order(
            &mut children,
            config.text_direction().unwrap_or_default(),
            arena,
        );
    }
    // AFTER the fold, so this is a genuine fallback. An `IndexedSemantics` on
    // the item is a NON-boundary configuration absorbed by its nearest ancestor
    // boundary — the row — which happens in the merge above. Applying the
    // stamped index before that ran would make the stamp win, since `absorb`
    // does not overwrite a value the parent already holds, and hand-indexed
    // content inside a lazy list would become impossible.
    apply_lazy_child_semantic_index(node, tree.parent(id), &mut config, || {
        children.iter().any(SemanticsChild::declares_position)
    });
    let pending = PendingSemanticsNode {
        source: SemanticsSource::Render(id),
        config,
        rect,
        reveal_rect,
        clip_inside,
        children,
        label_parts,
        absorbed_inside,
        follows_clips,
        is_popup: node.is_popup_boundary(),
        is_shown: clipped.is_shown,
        hidden_by_clip: clipped.hidden,
    };

    // Nodes formed beneath inherit a language only from a node, so one that states theirs is not
    // merged away from above them, unless its words name the control it is in.
    let speaks_for_children = pending.config.states_language()
        && !pending.children.is_empty()
        && !context.merge_into_ancestor
        && (!context.names_a_control || !pending.config.says_words());
    let mut nodes = Vec::with_capacity_in(1, arena);
    nodes.push(if decisions.forms_node || speaks_for_children {
        SemanticsFragment::Formed(pending.form())
    } else {
        SemanticsFragment::Pending(Box::new_in(pending, arena))
    });
    Some(Contribution::Fragments(SemanticsFragments {
        nodes,
        blocks_previous_siblings,
        reach,
    }))
}

/// Whether the paint clip `clip` lies in `rect`; one nothing is painted under
/// lies in any.
fn lies_in(clip: &Rect<f64>, rect: &Rect<f64>) -> bool {
    is_nothing(clip) || is_inside(clip, rect)
}

/// The control node an annotation names when the control is all it holds: a
/// `Semantics` around a button, a chip or a FAB names the control's own node
/// instead of forming one above it, as one around a switch does by joining it
/// (ADR-0407 §2). Flutter forms the node above, so a screen reader stops
/// twice, once on a name with no action and once on the nameless button.
///
/// The annotation is none of a boundary, a merge or a part of one, its only
/// child fragment is a formed node whose role its content names, and the two
/// can share a node (`can_absorb`). Anything else is assembled as before.
///
/// A kept control cannot be given the name, so one that is to have it has the
/// whole tree walked again. It is seldom kept: named, it is recorded nowhere
/// below the annotation, so it is met when what stood beside it left.
fn sole_control_it_names<'f>(
    walk: Walk<'_>,
    config: &SemanticsConfiguration,
    decisions: &NodeAssemblyDecisions,
    fragments: &mut FrameVec<'f, SemanticsFragment<'f>>,
    regions: &mut AssemblyRegions<'f>,
) -> Option<FrameBox<'f, BuiltSemanticsNode<'f>>> {
    if !decisions.may_name_its_sole_control {
        return None;
    }
    let [SemanticsFragment::Formed(child)] = fragments.as_mut_slice() else {
        return None;
    };
    let is_named = |control: &SemanticsConfiguration| {
        control.names_a_control(true, false) && config.can_absorb(control, true)
    };
    match child {
        SemanticsChild::Built(control) if is_named(&control.config) => {
            control.config.absorb_enclosing(config);
        }
        // A run holds several nodes.
        SemanticsChild::Built(_) | SemanticsChild::Run(_) => return None,
        SemanticsChild::Kept(kept) => {
            regions.kept_too_much |= walk
                .last
                .and_then(|last| last.arena.get(kept.id))
                .is_some_and(|control| is_named(control.config()));
            return None;
        }
    }
    match fragments.pop() {
        Some(SemanticsFragment::Formed(SemanticsChild::Built(control))) => Some(control),
        _ => None,
    }
}

/// Checks that the regions holding a text's runs (ADR-0214 §2 as amended)
/// hold each of its runs once, in run order: their ranges, in region order,
/// are consecutive and cover every run. Regions hold runs only of the text
/// they are drawn by.
fn debug_assert_hosted_runs(authored_runs: Option<usize>, authored: &SemanticsRegions) {
    if !cfg!(debug_assertions) {
        return;
    }
    let hosted: Vec<std::ops::Range<usize>> = authored
        .iter()
        .filter_map(|region| region.config.hosted_runs())
        .collect();
    if hosted.is_empty() {
        return;
    }
    let runs = authored_runs.expect("BUG: regions hold runs of a text that declares none");
    let mut next = 0;
    for range in &hosted {
        debug_assert_eq!(
            range.start, next,
            "BUG: hosted run ranges overlap, skip runs or leave run order: {hosted:?}"
        );
        next = range.end;
    }
    debug_assert_eq!(
        next, runs,
        "BUG: hosted run ranges do not cover the text's {runs} runs: {hosted:?}"
    );
}

#[expect(
    clippy::too_many_arguments,
    reason = "uses the same assembly context as real child fragments"
)]
fn append_region_fragments<'f>(
    fragments: &mut RankedFragments<'f, SemanticsFragment<'f>>,
    authored: impl IntoIterator<Item = flui_semantics::SemanticsRegion>,
    host: RenderId,
    placement: RegionPlacement,
    transform: Matrix4,
    clips: SemanticsClips,
    context: SemanticsAssemblyContext,
    blocks_user_actions: bool,
    reach: &mut Reach,
    regions: &mut AssemblyRegions<'f>,
) -> bool {
    let mut blocks_previous = false;
    for region in authored {
        let source = RegionSource {
            host,
            placement,
            key: region.key,
        };
        if !regions.authored.insert(source) {
            regions.duplicate = Some(source);
        }
        let to_root = transform * region.transform;
        let Some(reveal_rect) = transformed_rect(to_root, region.rect) else {
            continue;
        };
        reach.add_rect(&reveal_rect);
        let clipped = clips.apply(reveal_rect, context.has_reveal_ancestor);
        if clipped.dropped {
            continue;
        }
        // What the clips leave of each hit rect: a region none of whose hit
        // rects is left is reached nowhere, not everywhere.
        if let Some(hit_rects) = &region.hit_rects {
            let kept = hit_rects
                .iter()
                .filter_map(|&hit_rect| {
                    transformed_rect(to_root, hit_rect)?
                        .intersect(&clipped.rect)
                        .filter(|part| !part.is_empty())
                })
                .collect::<Vec<Rect<f64>>>();
            regions.hit_rects.insert(source, kept);
        }
        let mut config = region.config;
        if config.blocks_previous_siblings() {
            fragments.clear();
            blocks_previous = true;
        }
        config.set_semantics_boundary(true);
        config.set_blocks_user_actions(blocks_user_actions || config.blocks_user_actions());
        config.set_has_reveal_ancestor(context.has_reveal_ancestor);
        let decisions = assembly_decisions(&config, &clipped, None, context);
        let pending = PendingSemanticsNode {
            source: SemanticsSource::Region(source),
            config,
            rect: clipped.rect,
            reveal_rect,
            clip_inside: clips
                .paint
                .is_some_and(|clip| lies_in(&clip, &clipped.rect)),
            children: Vec::new_in(regions.built),
            label_parts: Vec::new_in(regions.built),
            absorbed_inside: true,
            follows_clips: true,
            is_popup: false,
            is_shown: clipped.is_shown,
            hidden_by_clip: clipped.hidden,
        };
        fragments.push(if decisions.forms_node {
            SemanticsFragment::Formed(pending.form())
        } else {
            SemanticsFragment::Pending(Box::new_in(pending, regions.arena))
        });
    }
    blocks_previous
}

/// What a node took of its fragments.
struct MergedFragments<'f> {
    children: FrameVec<'f, SemanticsChild<'f>>,
    /// See [`PendingSemanticsNode::absorbed_inside`].
    absorbed_inside: bool,
    /// See [`PendingSemanticsNode::follows_clips`].
    follows_clips: bool,
}

/// Merges `fragments` into `config`, whose node shows `host` and is `unclipped` where nothing cuts it.
fn merge_child_fragments<'f>(
    config: &mut SemanticsConfiguration,
    host: &Rect<f64>,
    unclipped: &Rect<f64>,
    fragments: FrameVec<'f, SemanticsFragment<'f>>,
    built: &'f FrameArena,
    suppress_conflicts: bool,
    names_a_control: bool,
) -> MergedFragments<'f> {
    let conflicts = (!suppress_conflicts).then(|| {
        mark_configuration_conflicts(config, &fragments, names_a_control, fragments.allocator())
    });
    // A forced merge plans who supplies each action from every part it will
    // absorb before it absorbs one (ADR-0392 §2); an ordinary one needs no plan.
    let mut fold = if suppress_conflicts {
        let receiver_has_text = config.text_content().is_some();
        Fold::Forced(config.forced_merge(forced_parts(receiver_has_text, &fragments)))
    } else {
        Fold::Ordinary(config)
    };
    let total = fragments.len();
    // Allocated on the first child that needs a list of its own: an absorbed pending node's
    // list is taken over instead, so a chain of absorbed nodes over many descendants moves one
    // list up the chain rather than copying it at each level.
    let mut children: FrameVec<'f, SemanticsChild<'f>> = Vec::new_in(built);
    let mut absorbed_inside = true;
    let mut follows_clips = true;

    // The iterator holds the fragments' buffer, below the conflict marks: it is dropped after
    // them, so the arena frees both in the reverse order it handed them out.
    let mut has_text = fold.receiver().text_content().is_some();
    let mut drained = fragments.into_iter();
    for (index, fragment) in drained.by_ref().enumerate() {
        let rest = total - index - 1;
        match fragment {
            SemanticsFragment::Formed(node) => {
                make_room(&mut children, 1 + rest);
                children.push(node);
            }
            // Runs are the synthetic children of the one node declaring them,
            // so a merge never drops a second text's runs for the first's:
            // that text keeps its node and its runs (ADR-0214 §2).
            SemanticsFragment::Pending(pending)
                if conflicts
                    .as_ref()
                    .is_some_and(|places| places[index].forms_node())
                    || keeps_its_own_text(&mut has_text, &pending.config) =>
            {
                make_room(&mut children, 1 + rest);
                children.push((*pending).form());
            }
            SemanticsFragment::Pending(pending) => {
                fold.absorb(&pending.config);
                absorbed_inside &= pending.absorbed_inside
                    && (!pending.is_shown || is_inside(&pending.rect, host));
                follows_clips &= pending.follows_clips && is_inside(&pending.reveal_rect, unclipped)
                        // No clip narrows a rect of no area, so it does not stay inside a cut one.
                        && !is_nothing(&pending.reveal_rect);
                if children.capacity() == 0 {
                    // Nothing is listed yet, so `children` holds no memory: take this list over
                    // with room for the fragments still to come.
                    children = pending.children;
                    children.reserve_exact(rest);
                } else {
                    make_room(&mut children, pending.children.len() + rest);
                    children.extend(pending.children);
                }
            }
        }
    }
    fold.finish();
    drop(conflicts);
    drop(drained);
    MergedFragments {
        children,
        absorbed_inside,
        follows_clips,
    }
}

/// How `merge_child_fragments` absorbs its pending fragments.
enum Fold<'c> {
    /// Conflicting fragments form nodes, so each action has one supplier.
    Ordinary(&'c mut SemanticsConfiguration),
    /// `MergeSemantics`: every fragment is absorbed, by a plan.
    Forced(flui_semantics::ForcedMerge<'c>),
}

impl<'c> Fold<'c> {
    fn receiver(&self) -> &SemanticsConfiguration {
        match self {
            Self::Ordinary(config) => config,
            Self::Forced(merge) => merge.receiver(),
        }
    }

    fn absorb(&mut self, part: &SemanticsConfiguration) {
        match self {
            Self::Ordinary(config) => config.absorb(part),
            Self::Forced(merge) => merge.absorb(part),
        }
    }

    /// Ends the fold and hands the receiver back.
    fn finish(self) -> &'c mut SemanticsConfiguration {
        match self {
            Self::Ordinary(config) => config,
            Self::Forced(merge) => merge.finish(),
        }
    }
}

/// The configurations a forced fold absorbs, in fold order: every pending
/// fragment but one [`keeps_its_own_text`] sends to a node of its own.
fn forced_parts<'a>(
    receiver_has_text: bool,
    fragments: &'a [SemanticsFragment<'_>],
) -> impl Iterator<Item = &'a SemanticsConfiguration> + Clone {
    fragments
        .iter()
        .scan(receiver_has_text, |has_text, fragment| {
            Some(match fragment {
                SemanticsFragment::Formed(_) => None,
                SemanticsFragment::Pending(pending) => {
                    (!keeps_its_own_text(has_text, &pending.config)).then_some(&pending.config)
                }
            })
        })
        .flatten()
}

/// Whether `part` keeps a node of its own because the fold already holds a
/// text: runs are the synthetic children of the one node declaring them, so
/// a merge never drops a second text's runs for the first's (ADR-0214 §2).
/// Otherwise the fold absorbs it, and `has_text` notes a text it brings.
fn keeps_its_own_text(has_text: &mut bool, part: &SemanticsConfiguration) -> bool {
    let text = part.text_content().is_some();
    if text && *has_text {
        return true;
    }
    *has_text |= text;
    false
}

/// Makes room in `list` for `additional` more: exactly that much for its first allocation, which
/// is sized for every fragment still to come, and by doubling after that.
fn make_room<T>(list: &mut FrameVec<'_, T>, additional: usize) {
    if list.capacity() == 0 {
        list.reserve_exact(additional);
    } else {
        list.reserve(additional);
    }
}

/// Orders a selectable document's children as a reader takes them: by where they are laid out
/// ([`flui_semantics::reading_order`]), so the text a selection reports is
/// the text the pointer selects. The children of folded-in nodes are ordered
/// with their new siblings.
///
/// The children stay in their own list; the reordering lists into `scratch`, freed in the
/// reverse order it allocates.
fn in_reading_order(
    children: &mut FrameVec<'_, SemanticsChild<'_>>,
    direction: TextDirection,
    scratch: &FrameArena,
) {
    let mut boxes: FrameVec<'_, Rect<f64>> = Vec::with_capacity_in(children.len(), scratch);
    boxes.extend(children.iter().map(|child| *child.reveal_rect()));
    let order = flui_semantics::reading_order(&boxes, direction);
    let mut slots: FrameVec<'_, Option<SemanticsChild<'_>>> =
        Vec::with_capacity_in(children.len(), scratch);
    while !children.is_empty() {
        slots.push(children.pop());
    }
    slots.reverse();
    // Popping kept the list's capacity, so this refills it in place.
    children.extend(order.into_iter().filter_map(|index| slots[index].take()));
}

/// What the conflict marking decided for one fragment of a parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FragmentPlace {
    /// The parent absorbs it (or it is a node already and was never asked).
    Absorbed,
    /// The parent cannot take it: it is a node of its own.
    Refused,
    /// The parent could take it, but not together with a sibling.
    Displaced,
}

impl FragmentPlace {
    /// Whether a pending fragment in this place forms its own node.
    fn forms_node(self) -> bool {
        self != Self::Absorbed
    }
}

/// Which pending fragments form nodes of their own instead of being
/// absorbed by `parent`: one `parent` cannot take, and two that cannot be in
/// its node together.
///
/// A fragment `parent` refuses is a node already, so a sibling is asked
/// whether it can stay beside that node, not whether the two can share one:
/// where the fragments name a control (ADR-0332), a check box beside an
/// icon does not keep the icon from naming the button around both.
///
/// A byte per fragment, from the frame arena: this runs for every node of every assembly.
fn mark_configuration_conflicts<'f>(
    parent: &SemanticsConfiguration,
    fragments: &[SemanticsFragment<'_>],
    names_a_control: bool,
    arena: &'f FrameArena,
) -> FrameVec<'f, FragmentPlace> {
    let pending = |index: usize| match &fragments[index] {
        SemanticsFragment::Pending(pending) => Some(&pending.config),
        SemanticsFragment::Formed(_) => None,
    };
    // A label in several languages is in one other than that its parent states, and is read apart
    // from it by its parts.
    let speaks_over = |fragment: &SemanticsFragment<'_>| {
        !names_a_control
            && parent.only_states_language()
            && matches!(fragment, SemanticsFragment::Pending(pending) if !pending.label_parts.is_empty())
    };
    let refuses = |index: usize, config: &SemanticsConfiguration| {
        !parent.can_absorb(config, names_a_control) || speaks_over(&fragments[index])
    };
    let mut places: FrameVec<'f, FragmentPlace> = Vec::with_capacity_in(fragments.len(), arena);
    places.extend((0..fragments.len()).map(|index| match pending(index) {
        Some(config) if refuses(index, config) => FragmentPlace::Refused,
        _ => FragmentPlace::Absorbed,
    }));

    for index in 0..fragments.len() {
        let Some(config) = pending(index) else {
            continue;
        };
        for sibling_index in 0..index {
            let Some(sibling) = pending(sibling_index) else {
                continue;
            };
            let refused = |index: usize| places[index] == FragmentPlace::Refused;
            let compatible = match (refused(index), refused(sibling_index)) {
                (true, true) => continue,
                (true, false) => sibling.can_stay_beside(config, names_a_control),
                (false, true) => config.can_stay_beside(sibling, names_a_control),
                (false, false) => config.can_join(sibling, names_a_control),
            };
            if !compatible {
                for displaced in [index, sibling_index] {
                    if places[displaced] == FragmentPlace::Absorbed {
                        places[displaced] = FragmentPlace::Displaced;
                    }
                }
            }
        }
    }

    places
}

fn describe_semantics_configuration(
    node: &RenderNode,
    regions: &mut AssemblyRegions<'_>,
) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    match node {
        RenderNode::Box(entry) => {
            entry
                .render_object()
                .describe_semantics_configuration(&mut config);
        }
        RenderNode::Sliver(entry) => {
            entry
                .render_object()
                .describe_semantics_configuration(&mut config);
        }
    }
    if node.is_popup_boundary() {
        // No node above takes the page for its own content, so what is true of a node that holds a
        // popup reaches every node above the page.
        config.set_merge_boundary(true);
    }
    regions.callbacks.retain(&config);
    config
}

/// The regions `node` authors.
fn regions_of(node: &RenderNode) -> SemanticsRegions {
    match node {
        RenderNode::Box(entry) => entry
            .render_object()
            .semantics_regions(entry.state().geometry().unwrap_or(Size::ZERO)),
        RenderNode::Sliver(entry) => entry
            .render_object()
            .semantics_regions(entry.state().absolute_paint_size()),
    }
}

/// The configuration a fragment carries as a member of a set, formed or not: that of the first part
/// where its label is read in parts, as a reader passes over the node itself.
fn fragment_config<'a>(fragment: &'a mut SemanticsFragment<'_>) -> &'a mut SemanticsConfiguration {
    match fragment {
        SemanticsFragment::Pending(pending) => &mut pending.config,
        SemanticsFragment::Formed(SemanticsChild::Built(formed)) => {
            let formed = &mut **formed;
            match formed.children.first_mut() {
                Some(SemanticsChild::Built(first)) if formed.label_in_parts => &mut first.config,
                _ => &mut formed.config,
            }
        }
        SemanticsFragment::Formed(SemanticsChild::Kept(_) | SemanticsChild::Run(_)) => {
            unreachable!(
                "BUG: a subtree below a transparent lazy item is walked, never kept \
                 (SemanticsAssemblyContext::may_be_completed_above)"
            )
        }
    }
}

/// Whether one logical item already declares its place among the members of
/// its set, at any depth: an explicit `IndexedSemantics` absorbed into a
/// descendant boundary is that item's member as much as one folded into its
/// root. A nested set's members belong to that set, so what the nodes below
/// declare counts only where `config` declares no set of its own.
fn item_declares_position(config: &SemanticsConfiguration, child_declares_position: bool) -> bool {
    config.position_in_set().is_some()
        || (config.size_of_set().is_none() && child_declares_position)
}

/// Record the position `node`'s host stamped, as that host's member.
fn stamp_position(host: Option<RenderId>, config: &mut SemanticsConfiguration, index: usize) {
    match host {
        Some(host) => config.set_collection_index(host, index),
        None => config.set_position_in_set(index),
    }
}

/// Hand a transparent stamped node's position down to the fragments it
/// forwards, so the node that does form for this item carries it.
///
/// The stamped node forms no semantics node of its own — a `Padding` or an
/// `Align` at the item's root, which is what a builder most often returns —
/// so its position would be lost where it is. One logical item is one member:
/// a position already declared anywhere in it is that member's, and otherwise
/// only the first fragment carries it, so a row that forms two controls does
/// not announce both as "item 1".
fn offer_semantic_index_to_fragments(
    node: &RenderNode,
    host: Option<RenderId>,
    fragments: &mut [SemanticsFragment<'_>],
) {
    let Some(index) = stamped_semantic_index(node) else {
        return;
    };
    let declared = fragments.iter().any(|fragment| match fragment {
        SemanticsFragment::Pending(pending) => {
            let below = pending
                .children
                .iter()
                .any(SemanticsChild::declares_position);
            item_declares_position(&pending.config, below)
        }
        SemanticsFragment::Formed(formed) => formed.declares_position(),
    });
    if declared {
        return;
    }
    if let Some(first) = fragments.first_mut() {
        stamp_position(host, fragment_config(first), index);
    }
}

/// The position a lazy host stamped into this node's parent data.
fn stamped_slot(node: &RenderNode) -> Option<LazySlot> {
    lazy_slot_of(node.parent_data()?)
}

/// The place among the members of its set that a lazy host stamped into this
/// node's parent data.
fn stamped_semantic_index(node: &RenderNode) -> Option<usize> {
    stamped_slot(node)?.position_in_set()
}

/// Publish a lazy sliver child's position in the set, from the index its host
/// stamped rather than from a wrapper widget.
///
/// A screen reader's "item 12 of 100" needs the 12. Wrapping every
/// materialised item in an indexing render node would cost a node per item,
/// carrying an index captured when the item was built. The sliver instead
/// already stamps each child's slot into its parent data and keeps it in step
/// with the row's real position as the band moves, so reading it here costs
/// no node and cannot go stale against the row it describes.
///
/// Applied AFTER the fold, so this is a genuine fallback: an explicit
/// `IndexedSemantics` anywhere in the item, folded into the row or formed as a
/// descendant boundary, keeps its own position and the stamp is not applied.
/// Explicit numbering belongs to an authored set, not to the host's, so
/// [`reconcile_collections`] withholds the host's total rather than pairing
/// the two.
///
/// A `semantic_index` of `None` publishes nothing — the child occupies a
/// logical index without being a member of the set, which is what a separator
/// is.
fn apply_lazy_child_semantic_index(
    node: &RenderNode,
    host: Option<RenderId>,
    config: &mut SemanticsConfiguration,
    child_declares_position: impl FnOnce() -> bool,
) {
    let Some(index) = stamped_semantic_index(node) else {
        return;
    };
    if !item_declares_position(config, child_declares_position()) {
        stamp_position(host, config, index);
    }
}

fn node_semantics_rect(node: &RenderNode, transform: Matrix4) -> Option<Rect<f64>> {
    let size = match node {
        RenderNode::Box(entry) => entry.state().geometry().unwrap_or(Size::ZERO),
        RenderNode::Sliver(entry) => entry.state().absolute_paint_size(),
    };
    transformed_rect(transform, Rect::from_origin_size(Point::ZERO, size))
}

/// Compose the same committed mapping used by paint and coordinate queries; whether the parent only
/// offsets the child.
fn child_transform(
    tree: &RenderTree,
    parent: &RenderNode,
    child: (RenderId, &RenderNode),
    slot: usize,
    mut transform: Matrix4,
) -> Option<(Matrix4, bool)> {
    let step = tree.child_step(parent, slot, child, None)?;
    let offset = step.as_translation();
    match offset {
        Some((x, y)) => transform.translate_within(x, y),
        None => transform *= step,
    }
    transform
        .m
        .iter()
        .all(|value| value.is_finite())
        .then_some((transform, offset.is_some()))
}

/// The bounds of what a viewer sees of `rect` under `transform`: of a box that goes on past the camera,
/// what is in front of it. `None` for one that is all behind it, or of no finite bounds.
fn transformed_rect(transform: Matrix4, rect: Rect<f64>) -> Option<Rect<f64>> {
    /// How near the eye a box is cut, of the depth of its farthest corner.
    const CUT: f64 = 1e-6;
    // Most nodes are only moved, which two corners answer as the four below do.
    if let Some((dx, dy)) = transform.as_translation() {
        let [x0, x1] = [rect.min.x, rect.max.x].map(|x| x + dx);
        let [y0, y1] = [rect.min.y, rect.max.y].map(|y| y + dy);
        let seen = Rect::from_ltrb(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        let parts = [x0, x1, y0, y1, seen.width(), seen.height()];
        return (parts.iter().all(|part| part.is_finite())).then_some(seen);
    }
    let m = &transform.m;
    let corners = [
        rect.min,
        Point::new(rect.max.x, rect.min.y),
        rect.max,
        Point::new(rect.min.x, rect.max.y),
    ]
    .map(|point| [0, 1, 3].map(|row| m[row] * point.x + m[4 + row] * point.y + m[12 + row]));
    // Checked at each corner: a minimum of floats passes a NaN over.
    if !corners.as_flattened().iter().all(|part| part.is_finite()) {
        return None;
    }
    let deepest = corners
        .iter()
        .fold(0.0_f64, |most, corner| most.max(corner[2]));
    let (cut, mut seen) = (deepest * CUT, None::<Rect<f64>>);
    let mut add = |x: f64, y: f64| {
        let point = Rect::from_ltrb(x, y, x, y);
        seen = Some(seen.map_or(point, |seen| {
            let (min, max) = (seen.min, seen.max);
            Rect::from_ltrb(min.x.min(x), min.y.min(y), max.x.max(x), max.y.max(y))
        }));
        x.is_finite() && y.is_finite()
    };
    for (n, to) in corners.iter().enumerate() {
        let from = &corners[(n + 3) % 4];
        let (before, after) = (from[2] - cut, to[2] - cut);
        if (before > 0.0) != (after > 0.0) {
            let part = before / (before - after);
            let [x, y] = [0, 1].map(|n| (from[n] + (to[n] - from[n]) * part) / cut);
            if !add(x, y) {
                return None;
            }
        }
        if after > 0.0 && !add(to[0] / to[2], to[1] / to[2]) {
            return None;
        }
    }
    seen.filter(|seen| seen.width().is_finite() && seen.height().is_finite())
}
