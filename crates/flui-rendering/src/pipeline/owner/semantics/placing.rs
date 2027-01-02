//! Where each node's coordinate space lies, and the arena made over around the nodes a pass kept
//! (ADR-0483 §4).

use flui_foundation::arena::FrameVec;
use flui_foundation::geometry::{Offset, Rect};
use flui_foundation::{SemanticsId, ensure_stack};
use flui_semantics::{AccessibilityNodeId, SemanticsNode, SemanticsOwner, SemanticsTree};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::clips::NEGLIGIBLE;
use super::marks::InPlace;
use super::regions::{RegionIdentities, RegionSource, ReplacedNodes, SemanticsSource};
use super::{AssembledSemantics, AssembledTree, BuiltSemanticsNode, SemanticsChild};

/// Where an assembled node goes in the tree.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Placement {
    /// Where the node's space lies in its parent's.
    origin: Offset,
    /// Where it lies in the window.
    window: Offset,
    /// The rect and the unclipped one the node had in its space in the last tree.
    last_rects: Option<(Rect<f64>, Rect<f64>)>,
}

/// What placing found of the last tree in the new one.
#[derive(Default)]
pub(super) struct PlacementDiff {
    /// The subtrees kept in each node in place, in the same order.
    kept_in_place: SmallVec<[Vec<SemanticsId>; 1]>,
    /// The subtrees kept in a new tree.
    kept: Vec<SemanticsId>,
}

/// Decides where the space of every node of `assembled_semantics` lies, and finds the subtrees that
/// stay.
///
/// `last` is the tree of the last pass, which still holds every node it had.
pub(super) fn place(
    assembled_semantics: &mut AssembledSemantics<'_>,
    last: &SemanticsTree,
    regions: &RegionIdentities,
) -> PlacementDiff {
    let mut placed = PlacementDiff::default();
    // Where the space of each node in place lies in the window, for those placed after it: one
    // below another comes before it.
    let mut windows = FxHashMap::default();
    let mut before = None;
    for InPlace { id, node, .. } in &mut assembled_semantics.in_place {
        windows.extend(before.take());
        let above = last.parent(*id).map(|parent| last.window_origin(parent));
        let mut kept = Vec::new();
        place_under(node, above, last, regions, &windows, &mut kept);
        before = Some((*id, node.placement.window));
        placed.kept_in_place.push(kept);
    }
    if let AssembledTree::New(Some(root)) = &mut assembled_semantics.tree {
        windows.extend(before);
        place_under(root, None, last, regions, &windows, &mut placed.kept);
    }
    placed
}

/// Places `node` under a node whose space lies at `above` in the window; the root under none.
/// A kept child put in place in this pass lies where `in_place` says.
///
/// The space of a region is its host's: it has no children to ask for another, and no record that
/// would keep one. The text runs a region holds are laid out in the host's space and rest on that.
fn place_under(
    node: &mut BuiltSemanticsNode<'_>,
    above: Option<Offset>,
    last: &SemanticsTree,
    regions: &RegionIdentities,
    in_place: &FxHashMap<SemanticsId, Offset>,
    kept: &mut Vec<SemanticsId>,
) {
    ensure_stack(|| {
        let was = last
            .find_by_accessibility_id(identity_of(node.source, regions))
            .and_then(|id| Some((id, last.get(id)?)));
        let origin = match (above, was) {
            // The root's space is the window's.
            (None, _) | (_, None) => Offset::ZERO,
            (Some(above), Some((id, was))) => {
                space_its_children_ask_for(&node.children, id, last, regions)
                    .map_or(was.origin(), |space| settled(space - above, was.origin()))
            }
        };
        let window = above.unwrap_or(Offset::ZERO) + origin;
        node.placement = Placement {
            origin,
            window,
            last_rects: was.map(|(_, was)| (was.rect(), was.reveal_rect())),
        };
        for child in &mut node.children {
            match child {
                SemanticsChild::Built(built) => {
                    place_under(built, Some(window), last, regions, in_place, kept);
                }
                SemanticsChild::Kept(child) => {
                    if let Some(window) = in_place.get(&child.id) {
                        child.window = *window;
                    }
                    child.origin = settled(child.window - window, child.origin);
                    kept.push(child.id);
                }
                SemanticsChild::Run(run) => {
                    run.place_under(window, last);
                    kept.extend(run.ids());
                }
            }
        }
    });
}

/// Where the space of the node that was `was` in the last tree would have to lie for most of the
/// children it still has to have stayed where they were in it.
///
/// Rows that scroll together all give one answer, and a child that moved otherwise has the
/// difference for its own origin. Without a majority the candidate the count leaves standing is as
/// good as any: each child's origin is taken against the space chosen. `None` when no child was the
/// node's before.
fn space_its_children_ask_for(
    children: &[SemanticsChild<'_>],
    was: SemanticsId,
    last: &SemanticsTree,
    regions: &RegionIdentities,
) -> Option<Offset> {
    let answers = children.iter().filter_map(|child| {
        let was_child = match child {
            SemanticsChild::Run(run) => return Some((run.space_asked_for(was, last)?, run.len())),
            SemanticsChild::Kept(kept) => kept.id,
            SemanticsChild::Built(built) => {
                last.find_by_accessibility_id(identity_of(built.source, regions))?
            }
        };
        let was_child = last
            .get(was_child)
            .filter(|child| child.parent() == Some(was))?;
        let answer = match child {
            SemanticsChild::Run(_) => return None,
            SemanticsChild::Kept(kept) => kept.window - was_child.origin(),
            // A walked child has no space yet, so its unclipped corner stands for it.
            SemanticsChild::Built(built) => {
                let (now, then) = (built.reveal_rect.min, was_child.reveal_rect().min);
                Offset::new(now.x - then.x, now.y - then.y) - was_child.origin()
            }
        };
        Some((answer, 1))
    });
    // The majority, in one pass (Boyer and Moore, 1981), a run with a vote for each of its nodes.
    let mut standing = None;
    let mut lead = 0_usize;
    for (answer, votes) in answers {
        match standing {
            Some(candidate) if meets(answer, candidate) => lead += votes,
            Some(_) if lead >= votes => lead -= votes,
            _ => {
                standing = Some(answer);
                lead = votes - lead;
            }
        }
    }
    standing
}

/// Whether two offsets are the same but for rounding.
pub(super) fn meets(a: Offset, b: Offset) -> bool {
    (a.dx - b.dx).abs() <= NEGLIGIBLE && (a.dy - b.dy).abs() <= NEGLIGIBLE
}

/// `now`, or `last` where they differ by rounding alone, so a node that stayed is published as it
/// was.
pub(super) fn settled(now: Offset, last: Offset) -> Offset {
    if meets(now, last) { last } else { now }
}

fn settled_rect(now: Rect<f64>, last: Rect<f64>) -> Rect<f64> {
    let corner = |a: Offset, b: Offset| meets(a, b);
    let offset = |point: flui_foundation::geometry::Point<f64>| Offset::new(point.x, point.y);
    if corner(offset(now.min), offset(last.min)) && corner(offset(now.max), offset(last.max)) {
        last
    } else {
        now
    }
}

/// The identity `source` publishes under.
fn identity_of(source: SemanticsSource, regions: &RegionIdentities) -> AccessibilityNodeId {
    match source {
        SemanticsSource::Render(id) => AccessibilityNodeId::from(id),
        SemanticsSource::Region(source) => regions
            .retained
            .get(&source)
            .expect("BUG: region identities are reserved before the tree is placed")
            .accessibility_id(),
    }
}

/// Makes `assembled_semantics` the owner's tree, around the subtrees of the last one that [`place`]
/// found in it. Returns the nodes that left, whose handlers are the caller's to drop.
pub(super) fn replace_tree(
    owner: &mut SemanticsOwner,
    assembled_semantics: AssembledSemantics<'_>,
    placed: PlacementDiff,
    regions: &RegionIdentities,
    hit_rects: &mut FxHashMap<RegionSource, Vec<Rect<f64>>>,
) -> ReplacedNodes {
    let tree = owner.tree_mut();
    let mut left = ReplacedNodes::new();
    for (InPlace { id, node, .. }, kept) in assembled_semantics
        .in_place
        .into_iter()
        .zip(placed.kept_in_place)
    {
        left.extend(tree.take_below(id, &kept));
        let (node, children) = insert_below(tree, *node, regions, hit_rects);
        left.extend(tree.replace_over(id, node, &children));
    }
    if let AssembledTree::New(root) = assembled_semantics.tree {
        let others = tree.take_all_but(&placed.kept);
        if left.is_empty() {
            left = others.into();
        } else {
            left.extend(others);
        }
        if let Some(root) = root {
            let root = insert_built_node(tree, *root, regions, hit_rects);
            tree.set_root(Some(root));
        }
    }
    left
}

fn insert_built_node(
    tree: &mut SemanticsTree,
    built: BuiltSemanticsNode<'_>,
    regions: &RegionIdentities,
    hit_rects: &mut FxHashMap<RegionSource, Vec<Rect<f64>>>,
) -> SemanticsId {
    ensure_stack(|| {
        let (node, children) = insert_below(tree, built, regions, hit_rects);
        tree.insert_over(node, &children)
    })
}

/// Puts everything below `built` in the arena; its own node is the caller's to put over that.
fn insert_below(
    tree: &mut SemanticsTree,
    built: BuiltSemanticsNode<'_>,
    regions: &RegionIdentities,
    hit_rects: &mut FxHashMap<RegionSource, Vec<Rect<f64>>>,
) -> (SemanticsNode, SmallVec<[SemanticsId; 8]>) {
    let (node, children) = semantics_node_parts(built, regions, hit_rects);
    let mut ids = SmallVec::with_capacity(children.len());
    for child in children {
        ids.push(match child {
            SemanticsChild::Built(built) => insert_built_node(tree, *built, regions, hit_rects),
            SemanticsChild::Run(run) => {
                run.settle_in(tree);
                ids.extend(run.ids());
                continue;
            }
            SemanticsChild::Kept(kept) => {
                tree.set_origin(kept.id, kept.origin);
                if kept.is_cut_anew
                    && let Some(last) = tree.get(kept.id).map(SemanticsNode::rect)
                {
                    let left = kept.rect.translate_offset(-kept.window);
                    tree.set_shown_rect(kept.id, settled_rect(left, last));
                }
                kept.id
            }
        });
    }
    (node, ids)
}

/// Splits an assembled node into its arena representation, in its own space, and its children; a
/// region's node takes its hit rects from `hit_rects`.
fn semantics_node_parts<'f>(
    built: BuiltSemanticsNode<'f>,
    regions: &RegionIdentities,
    hit_rects: &mut FxHashMap<RegionSource, Vec<Rect<f64>>>,
) -> (SemanticsNode, FrameVec<'f, SemanticsChild<'f>>) {
    let mut node = match built.source {
        SemanticsSource::Render(id) => SemanticsNode::new().with_source_render_id(id),
        SemanticsSource::Region(source) => SemanticsNode::new().with_region(
            *regions
                .retained
                .get(&source)
                .expect("BUG: region identities are reserved before tree mutation"),
            source.host,
            hit_rects.remove(&source),
        ),
    }
    .with_config(built.config);
    node.set_rect(built.rect);
    node.set_reveal_rect(built.reveal_rect);
    node.set_clips_children(built.clips_children);
    node.set_popup_page(built.is_popup);
    let Placement {
        origin,
        window,
        last_rects,
    } = built.placement;
    node.set_origin(origin);
    node.enter_space(window);
    if let Some((rect, reveal_rect)) = last_rects {
        let (rect, reveal_rect) = (
            settled_rect(node.rect(), rect),
            settled_rect(node.reveal_rect(), reveal_rect),
        );
        node.set_rect(rect);
        node.set_reveal_rect(reveal_rect);
    }
    (node, built.children)
}
