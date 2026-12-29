//! Where a render node is drawn in the window: the mapping from its local coordinates into the
//! window and the part of the window its ancestors' clips leave it, as the paint walk composes
//! them.
//!
//! The gate ([`PipelineOwner::shows_in_picture`]) and the step from a parent to a child
//! ([`PipelineOwner::child_placement`]) follow the paint walk and the composite after it: a node the
//! paint walk skips and a follower the composite hides are not drawn, a transform step is
//! [`RenderObject::apply_paint_transform`](crate::traits::RenderObject::apply_paint_transform)
//! with the transform a sliver's layout placed the child under and the follower placement the last
//! composite resolved, and a clip is the parent's
//! [`describe_approximate_paint_clip`](crate::traits::RenderObject::describe_approximate_paint_clip),
//! which the page of a popup replaces with its own box, being shown on a surface of its own.
//! The input-region walk and the presented-node walk compose through them, and
//! [`PipelineOwner::presented_placement`] answers one node by them, so none of the three
//! disagrees on what is drawn where. The hooks they call are the render objects' own, pure in
//! `(self, size)`; one that panics unwinds out of the walk.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Point, Rect, Size};

use crate::input_regions::map_rect;
use crate::storage::RenderNode;

use super::PipelineOwner;
use super::follower_places::FollowerPlace;
use super::subtree_arena::ensure_stack;

/// Where one render node's local space is drawn in the window after the last frame
/// ([`PipelineOwner::presented_placement`]), in window-logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PresentedPlacement {
    /// The mapping from the node's local coordinates into the window, as the paint walk
    /// composes it for the node: every ancestor's paint transform, the transform a sliver placed a
    /// child under and the follower placement
    /// the last composite resolved, not the node's own drawn transform.
    pub transform: Matrix4,
    /// The part of the window every ancestor's approximate paint clip
    /// ([`describe_approximate_paint_clip`](crate::traits::RenderObject::describe_approximate_paint_clip))
    /// leaves the node; empty when none is left. Where a viewport's pinned sliver overlaps the
    /// node, it is narrower than the clip the scene cuts the node's pixels with: the viewport
    /// paints its children inside its whole rect and leaves out of this clip the extent the
    /// pinned sliver paints over, as Flutter's `RenderViewportBase.describeApproximatePaintClip`
    /// does. A `LeaderWatch` reports the paint clip. Under a popup boundary it is the popup's
    /// page, cut by the clips below it alone, and may lie past the window.
    pub clip: Rect,
}

impl PipelineOwner {
    /// Where `id`'s local space is drawn in the window after the last frame: `None` when the
    /// paint walk draws nothing of it (it or an ancestor is skipped, offstage or awaiting
    /// layout, or its parent's last paint left it out), when it is not in the tree under the
    /// root, or when its mapping into the window is not finite.
    ///
    /// Walks up the parent chain and composes on the way back down, allocating nothing; each
    /// level finds the child's slot among its parent's children, as `transform_to` does (the
    /// tree records no slot per child), so it costs the node's depth times its ancestors'
    /// child counts.
    #[must_use]
    pub fn presented_placement(&self, id: RenderId) -> Option<PresentedPlacement> {
        let root = self.root_id()?;
        let node = self.render_tree.get(id)?;
        node.laid_out_size()?;
        self.placement_under(root, id, node)
    }

    /// [`Self::presented_placement`] of `node` (`id`), composed from its parent's.
    fn placement_under(
        &self,
        root: RenderId,
        id: RenderId,
        node: &RenderNode,
    ) -> Option<PresentedPlacement> {
        ensure_stack(|| {
            if !self.shows_in_picture(id, node) {
                return None;
            }
            if id == root {
                return self.root_placement(root);
            }
            let parent_id = self.render_tree.parent(id)?;
            let parent = self.render_tree.get(parent_id)?;
            let placement = self.placement_under(root, parent_id, parent)?;
            let slot = self.render_tree.child_index(parent_id, id)?;
            if !self.last_paint_drew_slot(parent_id, slot) {
                return None;
            }
            self.child_placement((parent_id, parent), slot, (id, node), placement, None)
        })
    }

    /// The root's placement: the window, its laid-out box, under the root's follower
    /// placement. `None` before the root's first layout.
    pub(super) fn root_placement(&self, root: RenderId) -> Option<PresentedPlacement> {
        let size = self.render_tree.get(root)?.laid_out_size()?;
        let mut transform = Matrix4::IDENTITY;
        self.compose_follower_placement(root, &mut transform);
        Some(PresentedPlacement {
            transform,
            clip: Rect::from_origin_size(Point::ZERO, size),
        })
    }

    /// Whether `node` (`id`) and its subtree are in the picture: the paint walk draws it
    /// ([`paint_enters`](Self::paint_enters)), and it is no follower the last composite resolved
    /// to hidden.
    pub(super) fn shows_in_picture(&self, id: RenderId, node: &RenderNode) -> bool {
        !self.follower_places.is_hidden(id) && self.paint_enters(id, node)
    }

    /// Whether the paint walk goes into `node`: not skipped, laid out, and not a sliver its
    /// geometry hides. It goes into a hidden follower, which the composite leaves out.
    pub(super) fn paint_enters(&self, id: RenderId, node: &RenderNode) -> bool {
        !(node.needs_layout()
            || node
                .geometry_sliver()
                .is_some_and(|geometry| !geometry.visible)
            // Last, as in the walk: it is asked at the size of a layout.
            || self.skips_paint(id, node))
    }

    /// Whether `node` (`id`) says that it and its subtree are not painted. A node whose paint
    /// panicked is a filled box, and is not asked again what panicked (ADR-0478 §1).
    pub(super) fn skips_paint(&self, id: RenderId, node: &RenderNode) -> bool {
        !self.paint_poison.contains(id) && node.skip_paint()
    }

    /// Whether `parent_id`'s last paint drew the child in `slot`. A parent that recorded no
    /// order painted every child; one that did lists the slots it drew, and leaves out a
    /// child it does not show (an `Offstage` child, an overlay entry an opaque one covers). Before a
    /// parent's first paint, every slot counts as drawn.
    pub(crate) fn last_paint_drew_slot(&self, parent_id: RenderId, slot: usize) -> bool {
        self.last_child_paint_orders
            .get(&parent_id)
            .is_none_or(|order| order.iter().any(|entry| entry.slot == slot))
    }

    /// Whether the last paint drew `a`'s branch before `b`'s at their nearest common
    /// ancestor: that ancestor recorded the child towards `a` earlier in its paint order than
    /// the child towards `b`, so whatever `b`'s branch drew lies over `a`'s.
    ///
    /// `false` when one of the two is an ancestor of the other (or the same node), when
    /// either is not in the tree, when they share no ancestor, and when that ancestor's last
    /// paint left out either branch. A parent that recorded no order painted its children
    /// first to last. Reads only the last frame's records; the gesture binding reads it for
    /// whether a tap region scope hides a region (ADR-0424 §3). O(the two depths plus the
    /// ancestor's child count), allocating nothing.
    #[must_use]
    pub fn painted_before(&self, a: RenderId, b: RenderId) -> bool {
        let depth = |id: RenderId| {
            let mut depth = 0_usize;
            let mut at = id;
            while let Some(parent) = self.render_tree.parent(at) {
                depth += 1;
                at = parent;
            }
            depth
        };
        if self.render_tree.get(a).is_none() || self.render_tree.get(b).is_none() {
            return false;
        }
        let (mut a_at, mut b_at) = (a, b);
        let (mut a_depth, mut b_depth) = (depth(a), depth(b));
        // The child of the common ancestor on each branch, once a walk has stepped up.
        let (mut a_branch, mut b_branch) = (None, None);
        while a_depth > b_depth {
            let Some(parent) = self.render_tree.parent(a_at) else {
                return false;
            };
            a_branch = Some(a_at);
            a_at = parent;
            a_depth -= 1;
        }
        while b_depth > a_depth {
            let Some(parent) = self.render_tree.parent(b_at) else {
                return false;
            };
            b_branch = Some(b_at);
            b_at = parent;
            b_depth -= 1;
        }
        while a_at != b_at {
            let (Some(a_parent), Some(b_parent)) =
                (self.render_tree.parent(a_at), self.render_tree.parent(b_at))
            else {
                return false;
            };
            a_branch = Some(a_at);
            b_branch = Some(b_at);
            a_at = a_parent;
            b_at = b_parent;
        }
        let (Some(a_branch), Some(b_branch)) = (a_branch, b_branch) else {
            // One of the two is the other's ancestor.
            return false;
        };
        let slot_of = |child: RenderId| self.render_tree.child_index(a_at, child);
        let (Some(a_slot), Some(b_slot)) = (slot_of(a_branch), slot_of(b_branch)) else {
            return false;
        };
        match self.last_child_paint_orders.get(&a_at) {
            None => a_slot < b_slot,
            Some(order) => {
                let painted_at = |slot: usize| order.iter().position(|entry| entry.slot == slot);
                match (painted_at(a_slot), painted_at(b_slot)) {
                    (Some(a_order), Some(b_order)) => a_order < b_order,
                    _ => false,
                }
            }
        }
    }

    /// The placement of `child` (`child_id`), which `parent` (`parent_id`) draws in `slot`,
    /// from `parent`'s own `placement`: the parent's clip for the slot mapped through the
    /// parent's transform (an unmappable clip hides the child rather than lifting the
    /// limit), then the parent's paint transform for the slot, the transform the parent's layout
    /// placed the child under and the child's follower
    /// placement. `tracked` stands in for the parent's paint transform where a motion track
    /// moves its content and the caller reads it at a time of its own; without it a track is
    /// read at rest. A popup is shown whole on its own surface: it keeps the place of its corner
    /// alone and takes its page for its clip.
    /// `None` when the parent has no laid-out size, did not place the child in
    /// its current layout, or the mapping is not finite.
    pub(super) fn child_placement(
        &self,
        (parent_id, parent): (RenderId, &RenderNode),
        slot: usize,
        (child_id, child): (RenderId, &RenderNode),
        placement: PresentedPlacement,
        tracked: Option<Matrix4>,
    ) -> Option<PresentedPlacement> {
        let size = parent.laid_out_size()?;
        if !child.was_placed_by(parent_id, parent.layout_generation()) {
            return None;
        }
        let mut clip = placement.clip;
        if let Some(local) = approximate_paint_clip(parent, slot, size) {
            let mapped = map_rect(&placement.transform, local).unwrap_or(Rect::ZERO);
            clip = clip.intersect(&mapped).unwrap_or(Rect::ZERO);
        }
        let mut transform = placement.transform;
        transform *= self
            .render_tree
            .child_step(parent, slot, (child_id, child), tracked)?;
        self.compose_follower_placement(child_id, &mut transform);
        if transform
            .to_col_major_array()
            .iter()
            .any(|value| !value.is_finite())
        {
            return None;
        }
        if child.is_popup_boundary() {
            transform = popup_placement(&transform)?;
            let page = Rect::from_origin_size(Point::ZERO, child.laid_out_size()?);
            clip = map_rect(&transform, page).unwrap_or(Rect::ZERO);
        }
        Some(PresentedPlacement { transform, clip })
    }

    /// The box `parent_id` clips its child in `slot` to, in the window, its ancestors' clips aside.
    /// `None` where it clips nothing.
    pub(crate) fn clip_on_child(&self, parent_id: RenderId, slot: usize) -> Option<Rect> {
        let parent = self.render_tree.get(parent_id)?;
        let local = approximate_paint_clip(parent, slot, parent.laid_out_size()?)?;
        let placement = self.presented_placement(parent_id)?;
        Some(map_rect(&placement.transform, local).unwrap_or(Rect::ZERO))
    }

    /// Composes the transform the last composite resolved for follower `id` (a
    /// `CompositedTransformFollower` placed against its leader), the same placement the
    /// engine paints its subtree with and hit-testing applies.
    pub(super) fn compose_follower_placement(&self, id: RenderId, transform: &mut Matrix4) {
        if let Some(FollowerPlace::At(follower)) = self.follower_places.get(id) {
            *transform *= follower;
        }
    }
}

fn approximate_paint_clip(node: &RenderNode, slot: usize, size: Size) -> Option<Rect> {
    match node {
        RenderNode::Box(entry) => entry
            .render_object()
            .describe_approximate_paint_clip(slot, size),
        RenderNode::Sliver(entry) => entry
            .render_object()
            .describe_approximate_paint_clip(slot, size),
    }
}

/// Where the page of a popup laid out at `transform` stands: its corner where that puts it, and
/// no scale or turn, since the ancestors' transforms are not drawn on the popup's surface
/// (ADR-0536 §5). `None` where the corner has no finite place.
pub(crate) fn popup_placement(transform: &Matrix4) -> Option<Matrix4> {
    let (x, y) = transform.project_plane_point(0.0, 0.0)?;
    (x.is_finite() && y.is_finite()).then(|| Matrix4::translation(x, y, 0.0))
}
