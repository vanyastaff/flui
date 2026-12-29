//! The debug check that the published semantics, the subtrees a pass kept included, are what a walk
//! of the whole tree gives.

use accesskit::{Affine, Node, NodeId, TreeUpdate};
use flui_foundation::arena::FrameArena;
use flui_foundation::geometry::Rect;
use flui_foundation::{RenderId, SlotSet};
use flui_semantics::{AccessibilityNodeId, SemanticsOwner, Urgency};
use rustc_hash::FxHashMap;

use crate::storage::RenderTree;

use super::super::PipelineOwner;
use super::super::paint_poison::PaintPoison;
use super::placing::{place, replace_tree};
use super::regions::{AssemblyCallbacks, AssemblyRegions, RegionIdentities};
use super::{Walk, assemble_semantics_tree, reconcile_collections};

/// How far apart, in logical pixels, the two trees may put an edge: rounding, which each node above
/// it adds to.
const TOLERANCE: f64 = 1.0 / 4096.0;

impl PipelineOwner {
    /// Checks the semantics tree the last frame published against a walk of the render tree as it
    /// stands. They part where something the tree is built from changed and marked nothing, which no
    /// pass can find: the pass that would compare the two never runs.
    ///
    /// Nothing is compared while semantics are off, while a mark waits for its pass, or where the
    /// full-walk check is off ([`Self::set_semantics_full_walk_check`]).
    ///
    /// # Panics
    ///
    /// Panics naming the first node the two publish differently.
    pub fn check_published_semantics(&mut self) {
        let waits =
            self.semantics_root_vacated || !self.scheduler.nodes_needing_semantics().is_empty();
        if !self.semantics_enabled || waits || !self.semantics_regions.checks_full_walk() {
            return;
        }
        if let Some(owner) = self.semantics_owner.as_ref()
            && !owner.tree().is_empty()
        {
            drop(check_against_a_full_walk(
                &self.render_tree,
                self.root_id,
                owner,
                &mut self.semantics_regions,
                &self.paint_poison,
            ));
        }
    }
}

/// Assembles the whole tree beside `owner`'s and compares what the two publish, in window
/// coordinates: a difference is a condition under which a subtree must not be kept, and is not
/// checked.
///
/// Returns the handlers the walk met, for the pass to retire with its own.
pub(super) fn check_against_a_full_walk(
    tree: &RenderTree,
    root: Option<RenderId>,
    owner: &SemanticsOwner,
    identities: &mut RegionIdentities,
    paint_poison: &PaintPoison,
) -> AssemblyCallbacks {
    let arena = FrameArena::new();
    let built_arena = FrameArena::new();
    let mut regions = AssemblyRegions::reusing(&arena, &built_arena, SlotSet::new(), paint_poison);
    let Ok(mut assembled) = assemble_semantics_tree(Walk { tree, last: None }, root, &mut regions)
    else {
        return std::mem::take(&mut regions.callbacks);
    };
    reconcile_collections(&mut assembled, &mut FxHashMap::default())
        .expect("BUG: a walk that kept nothing has no scope to compare");
    if identities.prepare(&regions, tree).is_err() {
        return std::mem::take(&mut regions.callbacks);
    }
    identities.assign_text_runs(assembled.roots_mut(), tree, &arena);
    let mut full = SemanticsOwner::new_without_callback();
    full.set_device_pixel_ratio(owner.device_pixel_ratio());
    let placed = place(&mut assembled, full.tree(), identities);
    replace_tree(
        &mut full,
        assembled,
        placed,
        identities,
        &mut regions.hit_rects,
    );

    let announcers: Vec<NodeId> =
        identities
            .existing_announcements()
            .map_or_default(|announcements| {
                [Urgency::Polite, Urgency::Assertive]
                    .map(|urgency| NodeId(announcements.node_id(urgency).as_u64()))
                    .to_vec()
            });
    let published = |owner: &SemanticsOwner| {
        owner
            .to_accesskit_tree_update(None)
            .map_or_default(|update| in_window_coordinates(update, &announcers))
    };
    let (kept, walked) = (published(owner), published(&full));
    let tolerance = TOLERANCE * owner.device_pixel_ratio();
    if let Some((id, kept, walked)) = kept
        .iter()
        .zip(&walked)
        .find(|((id, kept), (walked_id, walked))| {
            id != walked_id || !publishes_the_same(kept, walked, tolerance)
        })
        .map(|((id, kept), (_, walked))| (id, kept, walked))
    {
        panic!(
            "BUG: the published semantics are not what a walk of the whole tree gives (a subtree \
             kept, or a change that marked nothing), at {id:?}\n\
             published {kept:?}\nwalked     {walked:?}"
        );
    }
    assert_eq!(
        kept.len(),
        walked.len(),
        "BUG: the published semantics hold another number of nodes than a walk of the \
         whole tree would"
    );
    for (_, node) in full.tree().iter() {
        let Some(id) = node.accessibility_id() else {
            continue;
        };
        let reveal = |owner: &SemanticsOwner| reveal_rect(owner, id);
        let (kept, walked) = (reveal(owner), reveal(&full));
        assert!(
            kept.zip(walked)
                .is_none_or(|(kept, walked)| rects_meet(&kept, &walked, TOLERANCE)),
            "BUG: a reveal of {id:?} in a kept subtree aims at {kept:?}, not {walked:?}"
        );
    }
    std::mem::take(&mut regions.callbacks)
}

fn reveal_rect(owner: &SemanticsOwner, id: AccessibilityNodeId) -> Option<Rect<f64>> {
    let tree = owner.tree();
    tree.window_reveal_rect(tree.find_by_accessibility_id(id)?)
}

/// The nodes of `update` by their ids, each with its bounds in the window and no transform, and
/// without what only the owner that publishes has: its announcers, and the flag of a node its adapter
/// was told of anew (ADR-0483 §7).
fn in_window_coordinates(update: TreeUpdate, announcers: &[NodeId]) -> Vec<(NodeId, Node)> {
    let root = update.tree.as_ref().map(|tree| tree.root);
    let mut nodes: FxHashMap<NodeId, Node> = update.nodes.into_iter().collect();
    let mut composed = Vec::with_capacity(nodes.len());
    let mut pending: Vec<(NodeId, Affine)> = root
        .map(|root| (root, Affine::IDENTITY))
        .into_iter()
        .collect();
    while let Some((id, above)) = pending.pop() {
        let Some(mut node) = nodes.remove(&id) else {
            continue;
        };
        let space = above * node.transform().copied().unwrap_or(Affine::IDENTITY);
        if let Some(bounds) = node.bounds() {
            node.set_bounds(space.transform_rect_bbox(bounds));
        }
        node.clear_transform();
        node.clear_is_page_breaking_object();
        let children: Vec<NodeId> = node
            .children()
            .iter()
            .copied()
            .filter(|child| !announcers.contains(child))
            .collect();
        pending.extend(children.iter().map(|&child| (child, space)));
        node.set_children(children);
        composed.push((id, node));
    }
    composed.sort_by_key(|(id, _)| *id);
    composed
}

/// Whether two nodes publish the same but for `tolerance` between their edges.
fn publishes_the_same(kept: &Node, walked: &Node, tolerance: f64) -> bool {
    let meet = match (kept.bounds(), walked.bounds()) {
        (Some(kept), Some(walked)) => [
            kept.x0 - walked.x0,
            kept.y0 - walked.y0,
            kept.x1 - walked.x1,
            kept.y1 - walked.y1,
        ]
        .iter()
        .all(|apart| apart.abs() <= tolerance),
        (None, None) => true,
        _ => false,
    };
    let without_bounds = |node: &Node| {
        let mut node = node.clone();
        node.clear_bounds();
        node
    };
    meet && without_bounds(kept) == without_bounds(walked)
}

fn rects_meet(a: &Rect<f64>, b: &Rect<f64>, tolerance: f64) -> bool {
    [
        a.left() - b.left(),
        a.top() - b.top(),
        a.right() - b.right(),
        a.bottom() - b.bottom(),
    ]
    .iter()
    .all(|apart| apart.abs() <= tolerance)
}
