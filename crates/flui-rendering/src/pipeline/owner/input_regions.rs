//! Collecting a window's input regions from the laid-out tree (see
//! [`crate::input_regions`] for the mapping rules).
//!
//! The walk starts from the nodes that add regions (`RenderObject::reports_input_regions`,
//! registered by the render tree as nodes enter and leave it): it follows the paths from
//! the root to them and walks their subtrees, so a tree with none costs nothing and a tree
//! with a few costs their paths and subtrees, whatever its size. It visits nodes without
//! composing matrices: a node's transform and clip are composed along its path from the root
//! only when it reported a region, `depth` steps per reporter.

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_foundation::{RenderId, SlotSet, ensure_stack};

use crate::input_regions::{
    InputRegion, InputRegionKind, InputRegionSink, Presses, UnmappableRegion, map_rect,
};
use crate::storage::RenderNode;

use super::PipelineOwner;
use super::native_view_parts::ViewsPlace;

const TARGET: &str = "flui_rendering::input_regions";

/// Retained buffers [`PipelineOwner::input_regions_into`] reuses across frames.
#[derive(Default)]
pub(super) struct InputRegionScratch {
    toward_sources: SlotSet<RenderId>,
    path: Vec<(RenderId, usize)>,
    sink: InputRegionSink,
}

impl PipelineOwner {
    /// Monotonic count of writes to this pipeline's render tree.
    #[inline]
    #[must_use]
    pub fn tree_revision(&self) -> u64 {
        self.render_tree.revision()
    }

    /// This window's input regions in window-logical coordinates, as the laid-out tree
    /// reports them now: what a presentation hands
    /// `PlatformWindow::set_input_regions` on every composited frame. They come in paint
    /// order, a node before its descendants and siblings in the order their parent last
    /// painted them (a viewport whose first sliver is on top, last to first), so a later region
    /// lies over an earlier one (`flui_platform::input::regions::chrome_hit`).
    ///
    /// The window is the root's laid-out box; nothing outside it is reported. Empty
    /// before the root's first layout.
    #[must_use]
    pub fn input_regions(&self) -> Vec<InputRegion> {
        let mut regions = Vec::new();
        self.input_regions_into(&mut regions);
        regions
    }

    /// Writes [`Self::input_regions`] into `regions`, clearing it first and reusing
    /// this owner's scratch buffers so steady-state composited frames allocate nothing.
    pub fn input_regions_into(&self, regions: &mut Vec<InputRegion>) {
        regions.clear();
        let Some(root) = self.root_id() else {
            return;
        };
        let Some(window) = self
            .render_tree
            .get(root)
            .and_then(RenderNode::laid_out_size)
            .map(|size| Rect::from_origin_size(Point::ZERO, size))
        else {
            return;
        };
        // Only a node that adds regions, or a node in the subtree of one, can contribute:
        // anything else only claims or passes presses, which matters inside a move area
        // alone. The walk follows the paths from the root to those nodes and their
        // subtrees, so a tree with none costs nothing here.
        let sources = self.render_tree.input_region_sources();
        if sources.is_empty() {
            return;
        }
        let mut scratch = self.input_region_scratch.try_borrow_mut().ok();
        let mut fallback = InputRegionScratch::default();
        let InputRegionScratch {
            toward_sources,
            path,
            sink,
        } = match scratch.as_deref_mut() {
            Some(scratch) => scratch,
            None => &mut fallback,
        };
        toward_sources.clear();
        path.clear();
        let _ = sink.take_presses();
        let _ = sink.take_claimed_parts();
        for _ in sink.drain() {}
        for &source in sources {
            let mut current = Some(source);
            while let Some(id) = current {
                if !toward_sources.insert(id) {
                    break;
                }
                current = self.render_tree.parent(id);
            }
        }
        let mut walk = RegionWalk {
            path,
            sink,
            window,
            regions,
            scope: MoveScope::Outside,
            toward_sources,
            in_source: false,
        };
        self.collect_input_regions(root, &mut walk);
    }

    fn collect_input_regions(&self, id: RenderId, walk: &mut RegionWalk<'_>) {
        ensure_stack(|| self.collect_input_regions_impl(id, walk));
    }

    fn collect_input_regions_impl(&self, id: RenderId, walk: &mut RegionWalk<'_>) {
        let Some(node) = self.render_tree.get(id) else {
            return;
        };
        // The paint walk's own gates: nothing of this subtree is drawn. A
        // follower the last composite resolved to hidden draws nothing either.
        // A popup draws on a surface of its own, whose presses are not the window's.
        if !self.shows_in_picture(id, node) || node.is_popup_boundary() {
            return;
        }
        let Some(size) = node.laid_out_size() else {
            return;
        };
        match node {
            RenderNode::Box(entry) => entry
                .render_object()
                .describe_input_regions(size, walk.sink),
            RenderNode::Sliver(entry) => entry
                .render_object()
                .describe_input_regions(size, walk.sink),
        }
        let is_source = node.reports_input_regions();
        debug_assert!(
            is_source || walk.sink.is_empty(),
            "BUG: {} adds input regions but does not declare REPORTS_INPUT_REGIONS, so \
             they are collected only when the walk happens to pass it",
            node.kind(),
        );
        // A move area starts cutting out below it. A caption button or a resize border is
        // chrome of its own: the button that draws it takes its presses through the system,
        // so nothing below it is cut out of the move area it lies in. Read before this
        // node's cut-out or move region joins its own.
        let starts_move = walk
            .sink
            .reports(|kind| kind == InputRegionKind::WindowMove);
        let ends_move = walk.sink.reports(|kind| {
            matches!(
                kind,
                InputRegionKind::CaptionButton(_) | InputRegionKind::WindowResize(_)
            )
        });
        // A node is inside the move area of the nearest ancestor that reported one, unless
        // a nearer one passed presses through: a press-claiming node there is cut out, and a
        // node passing presses through inside a cut-out moves the window again.
        let scope = walk.scope;
        let own_box = Rect::from_origin_size(Point::ZERO, size);
        let claimed_parts = walk.sink.take_claimed_parts();
        let child_scope = match (walk.sink.take_presses(), scope) {
            (Presses::Claimed, MoveScope::InMove) => {
                walk.sink.add(InputRegionKind::WindowContent, own_box);
                MoveScope::CutOut
            }
            (Presses::Unclaimed, MoveScope::InMove) => {
                for part in claimed_parts {
                    walk.sink.add(InputRegionKind::WindowContent, part);
                }
                scope
            }
            (Presses::PassedThrough, MoveScope::CutOut) => {
                walk.sink.add(InputRegionKind::WindowMove, own_box);
                MoveScope::PassedThrough
            }
            (Presses::PassedThrough, MoveScope::InMove | MoveScope::PassedThrough) => {
                MoveScope::PassedThrough
            }
            (Presses::PassedThrough, MoveScope::Outside)
            | (Presses::Claimed | Presses::Unclaimed, _) => scope,
        };
        let child_scope = if starts_move {
            MoveScope::InMove
        } else if ends_move {
            MoveScope::Outside
        } else {
            child_scope
        };
        if !walk.sink.is_empty() {
            self.map_reported_regions(id, walk);
        }

        walk.scope = child_scope;
        let in_source = walk.in_source;
        walk.in_source = in_source || is_source;
        let generation = node.layout_generation();
        // Children in the order the last paint put them down, so a child painted over a
        // sibling reports its regions after it.
        let children = node.children();
        let painted = self.last_child_paint_orders.get(&id);
        let count = painted.map_or(children.len(), smallvec::SmallVec::len);
        for position in 0..count {
            let slot = painted.map_or(position, |order| order[position].slot);
            let Some(&child_id) = children.get(slot) else {
                continue;
            };
            let Some(child) = self.render_tree.get(child_id) else {
                continue;
            };
            // Outside every source's subtree, only a child on a path to one can contribute.
            if !walk.in_source && !walk.toward_sources.contains(child_id) {
                continue;
            }
            if !child.was_placed_by(id, generation) || !visits_child(node, slot, size) {
                continue;
            }
            walk.path.push((id, slot));
            self.collect_input_regions(child_id, walk);
            walk.path.pop();
        }
        walk.scope = scope;
        walk.in_source = in_source;
    }

    /// Maps the regions `id` just reported into window coordinates.
    fn map_reported_regions(&self, id: RenderId, walk: &mut RegionWalk<'_>) {
        let reporter = self.render_tree.get(id).map_or("?", RenderNode::kind);
        let Some((transform, clip)) = self.transform_and_clip_to_root(id, walk) else {
            for (kind, rect) in walk.sink.drain() {
                tracing::warn!(
                    target: TARGET,
                    render_object = reporter,
                    ?kind,
                    ?rect,
                    "input region dropped: the transform to the window is not finite"
                );
            }
            return;
        };
        for (kind, rect) in walk.sink.drain() {
            let finite = [rect.left(), rect.top(), rect.right(), rect.bottom()]
                .iter()
                .all(|edge| edge.is_finite());
            if finite && rect.is_empty() {
                continue;
            }
            match map_rect(&transform, rect) {
                Ok(mapped) => {
                    let kept = clip.intersect(&mapped).filter(|kept| !kept.is_empty());
                    let Some(kept) = kept else { continue };
                    if matches!(kind, InputRegionKind::NativeView(_)) {
                        let place = ViewsPlace {
                            node: id,
                            path: walk.path.clone(),
                            rect: kept,
                        };
                        let parts = self.native_view_parts(&place).into_iter();
                        (walk.regions).extend(parts.map(|part| InputRegion::new(kind, part)));
                    } else {
                        walk.regions.push(InputRegion::new(kind, kept));
                    }
                }
                Err(UnmappableRegion::NonFinite) => tracing::warn!(
                    target: TARGET,
                    render_object = reporter,
                    ?kind,
                    ?rect,
                    "input region dropped: its corners in window coordinates are not finite"
                ),
                Err(UnmappableRegion::BeyondHorizon) => tracing::warn!(
                    target: TARGET,
                    render_object = reporter,
                    ?kind,
                    ?rect,
                    "input region dropped: it reaches the perspective horizon"
                ),
            }
        }
    }

    /// The mapping from `id`'s local coordinates into the window, and the clip every
    /// ancestor (and the window) imposes on it, in window coordinates, composed along the
    /// walk's path by the step the presented-node walk takes (`child_placement`, with the
    /// follower placement the last composite resolved; an unmappable clip refuses coverage
    /// rather than lifting the limit). `None` when the mapping is not finite.
    fn transform_and_clip_to_root(
        &self,
        id: RenderId,
        walk: &RegionWalk<'_>,
    ) -> Option<(Matrix4, Rect)> {
        let root = walk.path.first().map_or(id, |&(root, _)| root);
        let mut placement = self.root_placement(root)?;
        placement.clip = walk.window;
        let children = walk
            .path
            .iter()
            .skip(1)
            .map(|&(ancestor, _)| ancestor)
            .chain(std::iter::once(id));
        for (&(ancestor_id, slot), child_id) in walk.path.iter().zip(children) {
            let ancestor = self.render_tree.get(ancestor_id)?;
            let child = self.render_tree.get(child_id)?;
            placement = self.child_placement(
                (ancestor_id, ancestor),
                slot,
                (child_id, child),
                placement,
                None,
            )?;
        }
        Some((placement.transform, placement.clip))
    }
}

/// The state one collection threads through the walk.
struct RegionWalk<'a> {
    /// `(ancestor, child slot)` from the root down to the node being visited.
    path: &'a mut Vec<(RenderId, usize)>,
    sink: &'a mut InputRegionSink,
    /// The root's box: the window in window-logical coordinates.
    window: Rect,
    regions: &'a mut Vec<InputRegion>,
    /// Whether the node being visited lies in a move area.
    scope: MoveScope,
    /// The nodes that add regions and every ancestor of one: outside a source's subtree,
    /// the walk enters only these.
    toward_sources: &'a SlotSet<RenderId>,
    /// Whether the node being visited lies in the subtree of a node that adds regions.
    in_source: bool,
}

/// `size` is the node's laid-out size, the committed box size or the sliver's
/// absolute paint size the semantics walk passes too.
fn visits_child(node: &RenderNode, slot: usize, size: Size) -> bool {
    match node {
        RenderNode::Box(entry) => entry.render_object().visits_child_for_semantics(slot, size),
        RenderNode::Sliver(entry) => entry.render_object().visits_child_for_semantics(slot, size),
    }
}

/// Whether the node being visited lies in a move area an ancestor reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveScope {
    /// No ancestor reported a move area, or a caption button or resize border lies nearer.
    Outside,
    /// The nearest ancestor that said anything reported a move area: press-claiming nodes
    /// are cut out of it.
    InMove,
    /// Below a press-claiming node cut out of a move area: the cut-out covers its
    /// descendants, and a node passing presses through moves the window again.
    CutOut,
    /// The nearest ancestor that said anything passed presses through to the move area.
    PassedThrough,
}
