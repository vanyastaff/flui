//! What an agent checks before it points at an element (ADR-0238, R11): is it
//! attached, visible, stable, enabled, and does a pointer at that spot reach
//! it?
//!
//! The facts are read from one committed tree, and the hit-test is the
//! caller's. Two calls make a check: [`SemanticsOwner::actionability_point`]
//! says where the pointer would land, the caller runs the render tree's
//! hit-test there and passes the path it found to
//! [`SemanticsOwner::actionability_wire`]. The owner never calls back into
//! the render tree, so no hit-test (user code) runs under a semantics borrow.
//!
//! # Hit mapping
//!
//! A hit path is the render objects under the point, most specific first. The
//! node that receives the pointer is found from the first of them that shows
//! one: a region it authored that the point reaches (a link of a paragraph),
//! else its own node, which is addressed by the render object's id, so no
//! index from render object to node can go stale. A region is reached where
//! its hit rects lie (the glyph boxes of a link that wraps, one per line, and
//! none for a run with no glyphs), or anywhere in its bounds when it has no
//! such list; the element is visible, and is aimed at, only where the window
//! shows one of them. A region is tried before its host's own
//! node because it lies in front of the host's content. Only the regions of
//! that one render object are tried, from the tree the published read is
//! translated from. A render object with no node of its own and no region at
//! the point (a decoration, a layout wrapper) passes the pointer to the next
//! one up the path; the element receives the pointer when the node found is
//! it or lies under it.

use accesskit::{NodeId, TreeId};
use accesskit_consumer::{FilterResult, NodeRef, TreeState, common_filter};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Point, Rect as Bounds};
use flui_protocol::{
    act::Actionability, geometry::LogicalPoint, geometry::LogicalRect, tree::ElementRef,
    tree::TextLimit, tree::TreeRevision, tree::element_line,
};

use super::{Placement, WireReadError, element_id, logical_bounds, wire_node};
use crate::owner::SemanticsOwner;

/// What the actionability check read of an element: the facts `element.actionability` answers,
/// and the part of the element's bounds the window and every clipping ancestor show, which the
/// wire does not carry. An agent in the application aims a gesture's extent at the shown part,
/// where its point lies; a node under a scrollable keeps its whole bounds in `facts.rect`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ActionabilityReading {
    /// The facts, as the wire carries them.
    pub facts: Actionability,
    /// The part of the element shown, in logical pixels; `None` when it shows none.
    pub shown: Option<LogicalRect>,
}

/// Rectangles closer than this, in logical pixels, are the same bounds.
const SAME_BOUNDS: f64 = 1e-3;

impl SemanticsOwner {
    /// Where a pointer aimed at `element` lands: `point` when given, else the
    /// centre of the part the window shows of where a pointer reaches it (the
    /// first glyph box of a link that wraps, else its bounds). `None` when the
    /// element is not attached, not visible, or in another window.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly,
    /// [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn actionability_point(
        &self,
        element: ElementRef,
        point: Option<LogicalPoint>,
        placement: Placement,
    ) -> Result<Option<LogicalPoint>, WireReadError> {
        let read = self.with_published(|state, _| {
            let facts = Facts::read(self, state, element, placement);
            facts
                .visible
                .then(|| point.or(facts.default_point))
                .flatten()
        });
        read.map_err(|published| match published {
            super::Published::NoTree => WireReadError::NoTree,
            super::Published::Malformed => WireReadError::Malformed,
        })
    }

    /// Whether `element` is shown in `state`, this owner's published tree: the `visible` fact of
    /// [`Self::actionability_wire`], with no hit-test.
    pub(super) fn is_shown(
        &self,
        state: &TreeState,
        element: ElementRef,
        placement: Placement,
    ) -> bool {
        Facts::read(self, state, element, placement).visible
    }

    /// The facts about `element` that decide whether input can reach it, and
    /// the part of it the window shows, from one committed tree.
    ///
    /// `point` is where the pointer would land, as
    /// [`Self::actionability_point`] answered; `hit` the render objects the
    /// hit-test found there, most specific first. `previous` is the bounds the
    /// element had on the reading before this one: with none to compare, the
    /// element is not yet known to be stable.
    ///
    /// An element the tree does not hold is not attached, and every other
    /// fact is false. An element the filtered tree leaves out (hidden, or
    /// under a hidden node) is attached and not visible.
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly,
    /// [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn actionability_wire(
        &self,
        element: ElementRef,
        point: Option<LogicalPoint>,
        previous: Option<LogicalRect>,
        hit: &[RenderId],
        placement: Placement,
    ) -> Result<ActionabilityReading, WireReadError> {
        let revision = self.revision();
        let hit = Hit::new(self, hit);
        let read = self.with_published(|state, _| {
            let published_ratio = self.device_pixel_ratio();
            let facts = Facts::read(self, state, element, placement);
            facts.into_actionability(state, point, previous, &hit, published_ratio, revision)
        });
        read.map_err(|published| match published {
            super::Published::NoTree => WireReadError::NoTree,
            super::Published::Malformed => WireReadError::Malformed,
        })
    }
}

/// What the tree shows of one element, before any hit-test.
struct Facts<'s> {
    /// The element is in the tree.
    node: Option<NodeRef<'s>>,
    /// Its bounds in logical pixels, as published.
    rect: Option<Bounds<f64>>,
    visible: bool,
    default_point: Option<LogicalPoint>,
    /// The part of its bounds shown, in logical pixels.
    shown: Option<Bounds<f64>>,
    enabled: bool,
}

impl<'s> Facts<'s> {
    fn read(
        owner: &SemanticsOwner,
        state: &'s TreeState,
        element: ElementRef,
        placement: Placement,
    ) -> Self {
        let absent = Self {
            node: None,
            rect: None,
            visible: false,
            default_point: None,
            shown: None,
            enabled: false,
        };
        if element.window != placement.window {
            return absent;
        }
        let Some(node) =
            state.node_by_tree_local_id(NodeId(element.element.as_u64()), TreeId::ROOT)
        else {
            return absent;
        };
        let rect = logical_bounds(&node, owner.device_pixel_ratio());
        let shown = shown_bounds(owner, state, &node);
        let hit_rects = hit_rects_of(owner, element);
        let included = common_filter(&node) == FilterResult::Include;
        // Where a pointer can reach the element: the first of its hit rects
        // the window shows, else what it shows. An element shown only between
        // its hit rects, or with none, is not visible: no pointer reaches it.
        let reachable = shown.and_then(|shown| match &hit_rects {
            Some(rects) => rects
                .iter()
                .filter_map(|rect| rect.intersect(&shown))
                .find(|part| !part.is_empty()),
            None => Some(shown),
        });
        let visible = included && reachable.is_some();
        // A pointer aimed at the element lands at the centre of that part.
        let default_point = reachable.map(|aimed| {
            let centre = aimed.center();
            LogicalPoint::new(centre.x, centre.y)
        });
        Self {
            enabled: !disabled_through_ancestors(&node),
            node: Some(node),
            rect,
            visible,
            default_point,
            shown,
        }
    }

    fn into_actionability(
        self,
        state: &TreeState,
        point: Option<LogicalPoint>,
        previous: Option<LogicalRect>,
        hit: &Hit<'_>,
        published_ratio: f64,
        revision: TreeRevision,
    ) -> ActionabilityReading {
        let rect = self
            .rect
            .map(|rect| LogicalRect::new(rect.left(), rect.top(), rect.width(), rect.height()));
        let mut out = Actionability::new(self.node.is_some(), revision);
        out.rect = rect;
        out.visible = self.visible;
        out.stable = match (previous, rect) {
            (Some(previous), Some(current)) => same_bounds(previous, current),
            _ => false,
        };
        out.enabled = self.enabled;
        out.point = if self.visible {
            point.or(self.default_point)
        } else {
            None
        };
        if let (Some(target), true) = (&self.node, self.visible) {
            let reached = reached_node(state, hit, out.point, published_ratio);
            out.receives = reached
                .as_ref()
                .is_some_and(|reached| is_self_or_under(reached, target));
            if !out.receives {
                out.covered_by = reached.and_then(|reached| {
                    let id = element_id(&reached)?;
                    let wire = wire_node(&reached, id, false);
                    Some(
                        element_line(&wire, None, TextLimit::LEAST)
                            .trim_end()
                            .to_owned(),
                    )
                });
            }
        }
        ActionabilityReading {
            facts: out,
            shown: self.shown.map(|shown| {
                LogicalRect::new(shown.left(), shown.top(), shown.width(), shown.height())
            }),
        }
    }
}

/// What the caller's hit-test found: the render objects under the point, and
/// the region nodes those render objects authored.
struct Hit<'h> {
    /// The render objects under the point, most specific first.
    path: &'h [RenderId],
    /// Each region node a render object of `path` authored.
    regions: Vec<HitRegion>,
}

/// A region node that a render object of the hit path authored.
struct HitRegion {
    /// The render object that authored it.
    host: RenderId,
    node: NodeId,
    /// Where a pointer reaches it, when that is less than its bounds.
    hit_rects: Option<Vec<Bounds<f64>>>,
}

impl<'h> Hit<'h> {
    /// `path` with the regions `owner`'s tree holds for its render objects:
    /// the tree the published read is translated from, so a region found here
    /// is a node of that read.
    fn new(owner: &SemanticsOwner, path: &'h [RenderId]) -> Self {
        let regions = owner
            .tree()
            .iter()
            .filter_map(|(sid, node)| {
                let (host, id) = node
                    .hosted_region()
                    .filter(|(host, _)| path.contains(host))?;
                Some(HitRegion {
                    host,
                    node: NodeId(id.as_u64()),
                    hit_rects: owner.tree().window_hit_rects(sid),
                })
            })
            .collect::<Vec<HitRegion>>();
        Self { path, regions }
    }
}

/// Where a pointer reaches `element`, when the owner's tree holds less than
/// its bounds for it (the glyph boxes of a region that wraps), in logical
/// pixels.
fn hit_rects_of(owner: &SemanticsOwner, element: ElementRef) -> Option<Vec<Bounds<f64>>> {
    let id = crate::AccessibilityNodeId::from_u64(element.element.as_u64())?;
    let sid = owner.tree().find_by_accessibility_id(id)?;
    owner.tree().window_hit_rects(sid)
}

/// The node a pointer at `point` reaches: for the first render object of the
/// hit path that shows one, a region it authored that `point` reaches, else
/// its own node in the filtered tree.
fn reached_node<'s>(
    state: &'s TreeState,
    hit: &Hit<'_>,
    point: Option<LogicalPoint>,
    published_ratio: f64,
) -> Option<NodeRef<'s>> {
    let shown = |id: NodeId| {
        state
            .node_by_tree_local_id(id, TreeId::ROOT)
            .filter(|node| common_filter(node) == FilterResult::Include)
    };
    hit.path.iter().find_map(|render| {
        let region = point.and_then(|point| {
            let point = Point::new(point.x, point.y);
            hit.regions
                .iter()
                .filter(|region| region.host == *render)
                .find_map(|region| {
                    let node = shown(region.node)?;
                    let reached = match &region.hit_rects {
                        Some(rects) => rects.iter().any(|rect| rect.contains(point)),
                        None => logical_bounds(&node, published_ratio)
                            .is_some_and(|bounds| bounds.contains(point)),
                    };
                    reached.then_some(node)
                })
        });
        region.or_else(|| shown(NodeId(render.as_u64())))
    })
}

/// The part of `node`'s bounds, in logical pixels, that the surface it is on and every clipping
/// ancestor there show: where a pointer can reach it. The surface is the window, or the page of
/// the popup `node` stands in, which `owner`'s tree tells. `None` when that part is empty or the
/// node has no bounds.
///
/// The semantics assembly narrows a node to the paint clips above it, except
/// under a scrollable: there a node keeps its whole bounds so a reader can
/// reveal it, and the scrollable publishes that it clips.
pub(crate) fn shown_bounds(
    owner: &SemanticsOwner,
    state: &TreeState,
    node: &NodeRef<'_>,
) -> Option<Bounds<f64>> {
<<<<<<< HEAD
    let ratio = owner.device_pixel_ratio();
    let mut shown = logical_bounds(node, ratio)?;
    let mut surface = state.root();
    let mut at = Some(*node);
    while let Some(above) = at {
        if is_popup_page(owner, &above) {
            surface = above;
            break;
        }
        at = above.parent();
        if let Some(clip) = at.filter(NodeRef::clips_children)
            && let Some(clip) = logical_bounds(&clip, ratio)
        {
            shown = shown.intersect(&clip)?;
        }
    }
    if let Some(surface) = logical_bounds(&surface, ratio) {
        shown = shown.intersect(&surface)?;
    }
    (!shown.is_empty()).then_some(shown)
=======
    let rect = logical_bounds(node, published_ratio);
    let window = logical_bounds(&state.root(), published_ratio);
    let shown = rect.and_then(|rect| match window {
        Some(window) => rect.intersect(&window),
        None => Some(rect),
    });
    clipped(shown, clipping_ancestors(node), published_ratio)
}

/// The part of `node`'s bounds, in logical pixels, that the clipping ancestors `counts` admits
/// show, whatever the window shows: what a node on a popup shows on it. `None` as
/// [`shown_bounds`] answers it.
pub(crate) fn shown_by_clips(
    node: &NodeRef<'_>,
    published_ratio: f64,
    counts: impl Fn(&NodeRef<'_>) -> bool,
) -> Option<Bounds<f64>> {
    clipped(
        logical_bounds(node, published_ratio),
        clipping_ancestors(node).filter(counts),
        published_ratio,
    )
}

/// What `clips` leave of `shown`; `None` when that is empty.
fn clipped<'s>(
    shown: Option<Bounds<f64>>,
    clips: impl Iterator<Item = NodeRef<'s>>,
    published_ratio: f64,
) -> Option<Bounds<f64>> {
    clips
        .fold(shown, |shown, clip| {
            match logical_bounds(&clip, published_ratio) {
                Some(clip) => shown.and_then(|shown| shown.intersect(&clip)),
                None => shown,
            }
        })
        .filter(|shown| !shown.is_empty())
>>>>>>> origin/main
}

/// Whether `node` is the page of a popup or stands in one.
pub(crate) fn is_on_popup(owner: &SemanticsOwner, node: &NodeRef<'_>) -> bool {
    std::iter::successors(Some(*node), NodeRef::parent).any(|above| is_popup_page(owner, &above))
}

fn is_popup_page(owner: &SemanticsOwner, node: &NodeRef<'_>) -> bool {
    let tree = owner.tree();
    element_id(node)
        .and_then(|id| crate::AccessibilityNodeId::from_u64(id.as_u64()))
        .and_then(|id| tree.find_by_accessibility_id(id))
        .and_then(|id| tree.get(id))
        .is_some_and(crate::SemanticsNode::is_popup_page)
}

/// Whether `node` is `ancestor` or lies below it.
fn is_self_or_under(node: &NodeRef<'_>, ancestor: &NodeRef<'_>) -> bool {
    let target = ancestor.locate();
    let mut current = Some(*node);
    while let Some(candidate) = current {
        if candidate.locate() == target {
            return true;
        }
        current = candidate.parent();
    }
    false
}

/// Whether the node or any ancestor refuses interaction.
pub(super) fn disabled_through_ancestors(node: &NodeRef<'_>) -> bool {
    let mut current = Some(*node);
    while let Some(candidate) = current {
        if candidate.is_disabled() {
            return true;
        }
        current = candidate.parent();
    }
    false
}

fn same_bounds(a: LogicalRect, b: LogicalRect) -> bool {
    [
        (a.x, b.x),
        (a.y, b.y),
        (a.width, b.width),
        (a.height, b.height),
    ]
    .into_iter()
    .all(|(a, b)| (a - b).abs() < SAME_BOUNDS)
}
