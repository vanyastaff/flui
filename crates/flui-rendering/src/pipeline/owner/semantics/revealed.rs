//! How much of an element a pointer reaches once every scrollable above it has shown what it can
//! of it: what the target-size rule of the screen audit judges.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Axis, Matrix4, Rect, Size};

use crate::storage::RenderNode;
use crate::traits::SemanticsClip;

use super::super::PipelineOwner;
use super::clips::SemanticsClips;
use super::{node_semantics_rect, present_child};

/// One edge between an element and its window, in the window's coordinates.
enum Edge {
    /// A clip that stays where it is: what it cuts is never shown.
    Fixed(Rect<f64>),
    /// The part of itself a sliver shows. Along the axis its viewport scrolls the edge goes with
    /// the scroll position (it is a pinned header's, or the viewport's own).
    Scrolled { clip: Rect<f64>, along: Axis },
    /// A viewport, which brings what is past its edge along `along` into `shows`.
    Viewport {
        shows: Rect<f64>,
        clip: Option<Rect<f64>>,
        along: Axis,
        /// The share of its length, from 0, that stays covered by what is pinned before the target.
        covered: f64,
    },
}

impl PipelineOwner {
    /// The size of what a pointer reaches of `rect`, which `id` or a semantics region of it takes
    /// up in the window's logical coordinates, once every scrollable above has revealed as much of
    /// it as it can.
    ///
    /// Followed from `id` up. A clip that does not scroll cuts, and so does the window's edge, or
    /// nothing where `id` is on a popup, which has a surface of its own. A viewport cuts across the
    /// axis it scrolls alone: along it `rect` is held to what it is so far, and from there the
    /// viewport's own extent is followed, since a target shows at most as much as its viewport does.
    /// The clip a sliver puts on its children hides along that axis what the scroll position hides.
    ///
    /// A viewport is taken to bring any part of what it holds into its length, less what the headers
    /// pinned before it keep covered. Content no scroll position reaches is not taken off: there the
    /// answer is more than a pointer reaches. A box that moves its children without declaring a
    /// [`SemanticsClip::ScrollCache`], as a text field does, cuts like any other clip.
    ///
    /// `None` where `id` is not presented in this tree, or `rect` or an edge above has no finite place.
    #[must_use]
    pub fn revealed_size(&self, id: RenderId, rect: Rect<f64>) -> Option<Size> {
        if !rect.is_finite() {
            return None;
        }
        let edges = self.edges_above(id)?;
        let mut across = Extent::new(rect.left(), rect.right());
        let mut down = Extent::new(rect.top(), rect.bottom());
        for edge in edges.iter().rev() {
            for (axis, extent) in [(Axis::Horizontal, &mut across), (Axis::Vertical, &mut down)] {
                match *edge {
                    Edge::Fixed(clip) => extent.cut(span(clip, axis)),
                    Edge::Scrolled { clip, along } if along != axis => {
                        extent.cut(span(clip, axis));
                    }
                    Edge::Scrolled { .. } => {}
                    Edge::Viewport {
                        shows,
                        along,
                        covered,
                        ..
                    } if along == axis => {
                        extent.reveal(span(shows, axis), 1.0 - covered.min(1.0));
                    }
                    Edge::Viewport { clip, .. } => {
                        if let Some(clip) = clip {
                            extent.cut(span(clip, axis));
                        }
                    }
                }
            }
        }
        Some(Size::new(across.shown(), down.shown()))
    }

    /// The edges between `id` and the surface it is drawn on, that surface's first.
    fn edges_above(&self, id: RenderId) -> Option<Vec<Edge>> {
        let tree = self.render_tree();
        let mut path: Vec<RenderId> =
            std::iter::successors(Some(id), |&id| tree.parent(id)).collect();
        path.reverse();
        // A detached subtree is on no surface.
        if path.first().copied() != self.root_id.map(crate::storage::ResolvedId::id) {
            return None;
        }
        let mut transform = Matrix4::IDENTITY;
        let window = node_semantics_rect(tree.get(*path.first()?)?, transform)?;
        let mut edges = vec![Edge::Fixed(window)];
        // The axis the viewport around the slivers followed now scrolls.
        let mut scrolls = None;
        for step in path.windows(2) {
            let &[parent_id, child_id] = step else {
                continue;
            };
            let parent = tree.get(parent_id)?;
            let slot = parent
                .children()
                .iter()
                .position(|&child| child == child_id)?;
            let child = present_child(
                tree,
                parent_id,
                parent,
                slot,
                child_id,
                transform,
                SemanticsClips::default(),
            )?;
            if child.node.is_popup_boundary() {
                edges.clear();
                scrolls = None;
            }
            if let Some(SemanticsClip::ScrollCache { along, .. }) = child.slot_semantics {
                scrolls = Some(along);
                edges.push(Edge::Viewport {
                    shows: node_semantics_rect(parent, transform)?,
                    clip: child.slot_paint,
                    along,
                    covered: 0.0,
                });
            } else if let Some(clip) = child.slot_paint {
                edges.push(match (parent, scrolls) {
                    (RenderNode::Sliver(_), Some(along)) => Edge::Scrolled { clip, along },
                    _ => Edge::Fixed(clip),
                });
            }
            if let Some(Edge::Viewport { covered, .. }) = edges
                .iter_mut()
                .rfind(|edge| matches!(edge, Edge::Viewport { .. }))
            {
                *covered += self.pinned_share(parent_id, child_id);
            }
            transform = child.transform;
        }
        Some(edges)
    }

    /// The share of the viewport's length that `parent_id` keeps covered before `child_id`
    /// ([`PipelineOwner::pinned_before`]): a share, since the walk measures the viewport in the
    /// window's coordinates and the slivers in their own.
    fn pinned_share(&self, parent_id: RenderId, child_id: RenderId) -> f64 {
        let pinned = self.pinned_before(child_id);
        if pinned <= 0.0 {
            return 0.0;
        }
        // The child is a sliver, or a box in one.
        self.sliver_layout(child_id)
            .or_else(|| self.sliver_layout(parent_id))
            .map(|(constraints, _)| pinned / constraints.viewport_main_axis_extent)
            .filter(|share| share.is_finite())
            .unwrap_or(0.0)
    }
}

/// Where `rect` begins and ends along `axis`.
fn span(rect: Rect<f64>, axis: Axis) -> (f64, f64) {
    match axis {
        Axis::Horizontal => (rect.left(), rect.right()),
        Axis::Vertical => (rect.top(), rect.bottom()),
    }
}

/// One axis of [`PipelineOwner::revealed_size`]'s walk.
struct Extent {
    /// The most the target can show, set by the viewports passed; infinite before the first.
    most: f64,
    /// The span followed now, the target's or a viewport's, as the clips passed since leave it.
    start: f64,
    end: f64,
}

impl Extent {
    fn new(start: f64, end: f64) -> Self {
        Self {
            most: f64::INFINITY,
            start,
            end,
        }
    }

    /// Passes a clip that stays where it is.
    fn cut(&mut self, (start, end): (f64, f64)) {
        (self.start, self.end) = (self.start.max(start), self.end.min(end));
    }

    /// Passes a viewport, which can bring any part of what was followed into the `free` share of its
    /// own span.
    fn reveal(&mut self, (start, end): (f64, f64), free: f64) {
        self.most = self.shown().min((end - start).max(0.0) * free);
        (self.start, self.end) = (start, end);
    }

    fn shown(&self) -> f64 {
        self.most.min((self.end - self.start).max(0.0))
    }
}
