//! What each render node shows in the window now: its box mapped into window coordinates, the
//! part of it its ancestors' clips leave, and the opacity it is drawn at (ADR-0321 §1).
//!
//! The walk applies the paint walk's gate and composition step (the `placement` module, which
//! the input-region walk and [`PipelineOwner::presented_placement`] share): a node the paint
//! walk skips, and a child its parent left out of the last paint, are not reported. Opacity is
//! the product of the shown alpha ([`GroupComposite::shown_alpha`](flui_layer::GroupComposite::shown_alpha))
//! of the scopes a parent painted the child in and of the
//! [`PaintEffects::opacity`](crate::traits::PaintEffects::opacity) of the node and its ancestors: 0 under a
//! mode that shows no colour of its group. The page of a popup is on a surface of its own, so clips,
//! alphas and scales above it say nothing of it (ADR-0536 §5). A motion track of a node, of its
//! transform or its alpha, is read at the time the walk is asked about (ADR-0439 §2).
//! The hooks it calls are the render objects' own and answer from `(self, size)` as it is now, so
//! a property that changed since the paint is already the new one, and one that panics unwinds out
//! of the walk. A node whose paint panicked is asked for no effect, transform or clip: it is the
//! filled box the frame shows (ADR-0478).

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_foundation::{RenderId, ensure_stack};
use flui_layer::TrackTime;

use crate::input_regions::map_rect;
use crate::storage::RenderNode;
use crate::traits::with_move;

use super::PipelineOwner;
use super::paint::painted_box;
use super::placement::PresentedPlacement;

/// The protocol a [`PresentedNode`] lays out under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PresentedKind {
    /// A box render object.
    Box,
    /// A sliver render object.
    Sliver,
}

/// One render node as the window shows it after the last frame.
///
/// Geometry is in window-logical coordinates, the space the root lays out in; multiply by the
/// window's scale factor for device pixels (ADR-0098 keeps the two apart).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct PresentedNode {
    /// The node.
    pub id: RenderId,
    /// The node's parent, `None` for the root.
    pub parent: Option<RenderId>,
    /// The child slot the node occupies under its parent, `0` for the root.
    pub slot: usize,
    /// The render object's type name, without its module path.
    pub name: &'static str,
    /// The node's protocol.
    pub kind: PresentedKind,
    /// The node's laid-out box as drawn, under the transform its own drawing is placed under
    /// (`RenderObject::drawn_transform`), mapped into the window: the bounding box of its four
    /// corners.
    pub rect: Rect,
    /// The part of [`Self::rect`] inside every ancestor's clip and the window, or under a popup
    /// inside its page and the clips below that, past the window too. `None` when it
    /// covers no area.
    pub visible: Option<Rect>,
    /// The opacity the node is drawn at, `0.0..=1.0`: the shown alpha of its own group
    /// times every ancestor's, up to the popup it is on, 0 under a mode that shows no colour of its
    /// group.
    pub opacity: f64,
}

/// The state the walk threads from a node to its children.
#[derive(Clone, Copy)]
struct InheritedState {
    parent: Option<RenderId>,
    slot: usize,
    placement: PresentedPlacement,
    opacity: f64,
    /// The time the walk reads tracks at.
    at: TrackTime,
}

impl PipelineOwner {
    /// Every node the last paint drew, in paint order (a node before its descendants), with
    /// the geometry and opacity the window shows it at (ADR-0321 §1), its motion tracks where
    /// they stand at `at`: the tick the raster side shows, or [`TrackTime::REST`] for the place
    /// everything comes to. Empty before the root's first layout.
    ///
    /// A node whose transform to the window is not finite, or whose corners reach the
    /// perspective horizon, is left out with its subtree: no non-finite geometry is published.
    ///
    /// # Panics
    ///
    /// When a render object does as it is asked what it is (`kind`) or how it paints
    /// (`skip_paint`, `paint_effects`, `drawn_transform`, `apply_paint_transform`,
    /// `describe_approximate_paint_clip`). Of these a node whose paint panicked is asked only
    /// the first.
    #[must_use]
    pub fn presented_nodes(&self, at: TrackTime) -> Vec<PresentedNode> {
        let mut nodes = Vec::new();
        let Some(root) = self.root_id() else {
            return nodes;
        };
        let Some(placement) = self.root_placement(root) else {
            return nodes;
        };
        let inherited_state = InheritedState {
            parent: None,
            slot: 0,
            placement,
            opacity: 1.0,
            at,
        };
        self.collect_presented(root, inherited_state, &mut nodes);
        nodes
    }

    fn collect_presented(
        &self,
        id: RenderId,
        inherited_state: InheritedState,
        out: &mut Vec<PresentedNode>,
    ) {
        ensure_stack(|| self.collect_presented_impl(id, inherited_state, out));
    }

    fn collect_presented_impl(
        &self,
        id: RenderId,
        inherited_state: InheritedState,
        out: &mut Vec<PresentedNode>,
    ) {
        let Some(node) = self.render_tree.get(id) else {
            return;
        };
        if !self.shows_in_picture(id, node) {
            return;
        }
        let Some(size) = node.laid_out_size() else {
            return;
        };
        // A node whose paint panicked is a filled box in the frame, without its effects and
        // without its children (ADR-0478 §1). What it would answer is what panicked.
        let hole = self.paint_poison.contains(id);
        // The node's own drawing is placed under its drawn transform (its effect layer, or an
        // offset its paint applies itself); its children reach theirs through the step to each
        // below. Its depth goes with the placement, which takes none.
        let mut content = inherited_state.placement.transform;
        let effects = if hole { None } else { node.paint_effects() };
        let tracked = (effects.as_ref())
            .and_then(|effects| effects.tracked_matrix(inherited_state.at))
            .and_then(|matrix| with_move(Some(matrix), node.own_move()));
        if !hole && let Some(own) = tracked.or_else(|| drawn_transform(node, size)) {
            content *= own;
        }
        let own_box = painted_box(node).unwrap_or(Rect::from_origin_size(Point::ZERO, size));
        let Ok(rect) = map_rect(&content, own_box) else {
            return;
        };
        let opacity = inherited_state.opacity
            * (effects.as_ref()).map_or(1.0, |effects| effects.shown_alpha(inherited_state.at));
        let visible = inherited_state
            .placement
            .clip
            .intersect(&rect)
            .filter(|kept| !kept.is_empty());
        let kind = match node {
            RenderNode::Box(_) => PresentedKind::Box,
            RenderNode::Sliver(_) => PresentedKind::Sliver,
        };
        out.push(PresentedNode {
            id,
            parent: inherited_state.parent,
            slot: inherited_state.slot,
            name: node.kind(),
            kind,
            rect,
            visible,
            opacity,
        });
        if hole {
            return;
        }

        let children = node.children();
        let painted = self.last_child_paint_orders.get(&id);
        let count = painted.map_or(children.len(), smallvec::SmallVec::len);
        for position in 0..count {
            let (slot, scope_opacity) = painted.map_or((position, 1.0), |order| {
                (order[position].slot, order[position].opacity)
            });
            let Some(&child_id) = children.get(slot) else {
                continue;
            };
            let Some(child) = self.render_tree.get(child_id) else {
                continue;
            };
            let Some(placement) = self.child_placement(
                (id, node),
                slot,
                (child_id, child),
                inherited_state.placement,
                tracked,
            ) else {
                continue;
            };
            self.collect_presented(
                child_id,
                InheritedState {
                    parent: Some(id),
                    slot,
                    placement,
                    // The ancestors of a popup fade nothing on its surface.
                    opacity: if child.is_popup_boundary() {
                        1.0
                    } else {
                        opacity * scope_opacity
                    },
                    at: inherited_state.at,
                },
                out,
            );
        }
    }
}

fn drawn_transform(node: &RenderNode, size: flui_foundation::geometry::Size) -> Option<Matrix4> {
    match node {
        RenderNode::Box(entry) => entry.render_object().drawn_transform(size),
        RenderNode::Sliver(entry) => entry.render_object().drawn_transform(size),
    }
}
