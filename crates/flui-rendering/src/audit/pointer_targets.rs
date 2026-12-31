//! The pointer targets a window shows, as the audit of its gestures reads them (ADR-0596 §1).
//!
//! What a target takes is its handler's to say, and a recognizer is code of the application. So the audit asks in
//! two turns: here for the targets, then with no borrow of the pipeline for their gestures, then here again
//! for the elements of those that matter.

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::{HitTestResult, PointerTarget};
use flui_layer::TrackTime;

use crate::pipeline::PipelineOwner;

/// A pointer target of the last painted frame.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ShownTarget {
    /// The render object that carries it.
    pub node: RenderId,
    /// The target.
    pub target: PointerTarget,
    /// What the window shows of the render object, in the window's logical pixels, a popup's page past its
    /// edge included.
    pub shown: Rect,
}

/// The element a pointer target is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TargetElement {
    /// Its render object.
    pub node: RenderId,
    /// Whether the target holds the element, and is not in it or on it.
    pub is_held: bool,
}

impl PipelineOwner {
    /// The pointer targets the last frame shows some of, in paint order; `None` before the first one is painted.
    ///
    /// # Panics
    ///
    /// When a render object does as it is asked how it paints or what it carries.
    #[must_use]
    pub fn shown_pointer_targets(&self) -> Option<Vec<ShownTarget>> {
        let shown = self.presented_nodes(TrackTime::REST);
        if shown.is_empty() {
            return None;
        }
        let targets = shown.iter().filter(|node| node.opacity > 0.0);
        Some(
            targets
                .filter_map(|node| {
                    let targets = self.render_tree().get(node.id)?.targets();
                    Some(ShownTarget {
                        node: node.id,
                        target: targets.pointer?,
                        shown: node.visible?,
                    })
                })
                .collect(),
        )
    }

    /// The element each of `nodes` is on: the one it holds where it holds nothing beside it, else the nearest
    /// around it. `None` where no element is.
    #[must_use]
    pub fn elements_at(&self, nodes: &[RenderId]) -> Vec<Option<TargetElement>> {
        if nodes.is_empty() {
            return Vec::new();
        }
        let with_nodes = self.nodes_with_semantics();
        let only_child = |id: &RenderId| match self.render_tree().get(*id)?.children() {
            [only] => Some(*only),
            _ => None,
        };
        nodes
            .iter()
            .map(|&node| {
                let held = std::iter::successors(Some(node), only_child)
                    .find(|&held| with_nodes.contains(held));
                let (element, is_held) = match held {
                    Some(held) => (held, held != node),
                    None => (self.element_of(node, &with_nodes)?, false),
                };
                Some(TargetElement {
                    node: element,
                    is_held,
                })
            })
            .collect()
    }

    /// Whether a pointer of `kind` comes to `of` at the centre of what is shown of it, or halfway from there to a
    /// corner: not where something else covers it, or an ancestor lets no pointer through.
    ///
    /// # Panics
    ///
    /// As [`Self::hit_test`].
    #[must_use]
    pub fn is_reached(&self, of: &ShownTarget, kind: PointerKind) -> bool {
        const TRIED: [(f64, f64); 5] = [
            (0.5, 0.5),
            (0.25, 0.25),
            (0.75, 0.25),
            (0.25, 0.75),
            (0.75, 0.75),
        ];
        TRIED.iter().any(|&(x, y)| {
            let at = Offset::new(
                of.shown.left() + of.shown.width() * x,
                of.shown.top() + of.shown.height() * y,
            );
            let mut hits = HitTestResult::new();
            self.hit_test_with_popups(at, kind, &mut hits);
            hits.path()
                .iter()
                .any(|hit| hit.pointer_target.as_ref() == Some(&of.target))
        })
    }

    /// The whole box of `id` in the window, past every clip. `None` for one that is no laid-out box, and for one
    /// shown turned, slanted or in perspective, which has corners there it does not reach.
    #[must_use]
    pub fn level_box(&self, id: RenderId) -> Option<Rect> {
        let size = self.box_size(id)?;
        let shown = self.shown_in_window(id)?;
        // Down from across, across from down, and what either adds to the distance to the eye.
        let is_level = [1, 4, 3, 7].iter().all(|&at| shown.m[at].abs() < 1e-6);
        is_level.then(|| shown.transform_rect(&Rect::from_origin_size(Point::ZERO, size)))
    }

    /// How many of the window's logical pixels one of `id`'s own is wide.
    pub(crate) fn shown_scale(&self, id: RenderId) -> Option<f64> {
        let shown = self.shown_in_window(id)?;
        Some(shown.m[0].hypot(shown.m[1])).filter(|scale| scale.is_normal())
    }

    /// What takes `id`'s own coordinates to the window's.
    fn shown_in_window(&self, id: RenderId) -> Option<Matrix4> {
        let window = std::iter::successors(Some(id), |&at| self.render_tree().parent(at)).last();
        self.transform_to(id, window?)
    }
}
