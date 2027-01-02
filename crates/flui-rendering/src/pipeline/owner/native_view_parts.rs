//! The parts of a native view's place that are the view's own to press (ADR-0577 §6).
//!
//! What lies over the view and takes a press there is FLUI's: a menu, the barrier of a dialog. What
//! takes one is asked of the hit test, by the points of each box painted over the place, so that
//! no second rule says it.

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_foundation::{RenderId, ensure_stack};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;

use super::PipelineOwner;
use super::placement::PresentedPlacement;
use crate::input_regions::map_rect;

/// How many boxes over one view are asked about. A box past them is FLUI's as a whole.
const ASKED: u32 = 512;

/// How many parts are the view's. Past them a part a box reaches into is FLUI's as a whole: boxes
/// that cross one another would leave a part for each place between them.
const PARTS: usize = 512;

/// How far inside a box, in logical pixels, its corners and edges are asked about.
const INSIDE: f64 = 0.5;

/// The place of a native view the walk found, before it is cut.
pub(super) struct ViewsPlace {
    pub(super) node: RenderId,
    /// `(ancestor, child slot)` from the root down to it.
    pub(super) path: Vec<(RenderId, usize)>,
    /// What of its box the clips and the window leave, in window coordinates.
    pub(super) rect: Rect,
}

impl PipelineOwner {
    /// The parts of `place` on which a press is the view's: disjoint, and the whole of it with
    /// nothing over it. None where an ancestor keeps presses from the view.
    ///
    /// A box over the view is taken as a whole where the hit test does not find the view at its
    /// centre and the middles of its edges, so a round button is its rectangle: the press beside
    /// its curve is FLUI's, which finds nothing there, and never the other way round.
    pub(super) fn native_view_parts(&self, place: &ViewsPlace) -> Vec<Rect> {
        let mut cut = NativeViewClip {
            view: place.node,
            parts: vec![place.rect],
            asked: 0,
        };
        self.cut_what_lies_over(place, &mut cut);
        // What nothing over the view explains is the view's own ancestors': one that lets no press
        // in keeps the whole place. A clip rounder than its rectangle keeps the corners alone.
        let left = Points::of(place.rect)
            .into_iter()
            .filter(|point| cut.is_left(*point));
        let mut left = left.peekable();
        let is_kept_out = left.peek().is_some() && !left.any(|point| self.finds(cut.view, point));
        if is_kept_out {
            cut.parts.clear();
        }
        cut.parts
    }

    /// Cuts out of the place what is painted after the view: at each ancestor, the children painted
    /// after the one the view is in.
    fn cut_what_lies_over(&self, place: &ViewsPlace, clip: &mut NativeViewClip) -> Option<()> {
        let &(root, _) = place.path.first()?;
        let mut placement = self.root_placement(root)?;
        let below = place.path.iter().skip(1).map(|&(ancestor, _)| ancestor);
        for (&(ancestor, slot), on_path) in place.path.iter().zip(below.chain([place.node])) {
            for over in self
                .painted_slots(ancestor)
                .skip_while(|&at| at != slot)
                .skip(1)
            {
                self.cut_child(ancestor, over, placement, None, clip);
            }
            let parent = self.render_tree.get(ancestor)?;
            let child = self.render_tree.get(on_path)?;
            placement =
                self.child_placement((ancestor, parent), slot, (on_path, child), placement, None)?;
        }
        Some(())
    }

    /// The slots of the children `id` painted last, in the order it put them down.
    fn painted_slots(&self, id: RenderId) -> impl Iterator<Item = usize> + '_ {
        let order = self.last_child_paint_orders.get(&id);
        let children = self
            .render_tree
            .get(id)
            .map_or(0, |node| node.children().len());
        let count = order.map_or(children, smallvec::SmallVec::len);
        (0..count).map(move |at| order.map_or(at, |order| order[at].slot))
    }

    /// Cuts out what the child of `parent` in `slot` takes of the view's presses. `within` is the
    /// box around it, and whether each of its points was taken.
    fn cut_child(
        &self,
        parent: RenderId,
        slot: usize,
        placement: PresentedPlacement,
        within: Option<&BoxHit>,
        clip: &mut NativeViewClip,
    ) {
        ensure_stack(|| {
            let _ = self.cut_child_impl(parent, slot, placement, within, clip);
        });
    }

    /// Cuts out what the children of `id`, which stands at `placed`, take of the view's presses.
    fn cut_children(
        &self,
        id: RenderId,
        placed: PresentedPlacement,
        within: Option<&BoxHit>,
        clip: &mut NativeViewClip,
    ) {
        for inner in self.painted_slots(id) {
            self.cut_child(id, inner, placed, within, clip);
        }
    }

    fn cut_child_impl(
        &self,
        parent_id: RenderId,
        slot: usize,
        placement: PresentedPlacement,
        within: Option<&BoxHit>,
        clip: &mut NativeViewClip,
    ) -> Option<()> {
        let parent = self.render_tree.get(parent_id)?;
        let id = *parent.children().get(slot)?;
        let node = self.render_tree.get(id)?;
        // A popup is on a surface of its own, and what is not drawn is not hit.
        if !self.shows_in_picture(id, node) || node.is_popup_boundary() {
            return None;
        }
        let placed =
            self.child_placement((parent_id, parent), slot, (id, node), placement, None)?;
        let reaches =
            |clip: &NativeViewClip, seen: &Rect| clip.parts.iter().any(|part| overlaps(part, seen));
        if !reaches(clip, &placed.clip) {
            return None;
        }
        // Where the hit test asks the children outside the node's box too, as a transform has it,
        // the box says nothing of them.
        let stays_in_size = node.hit_test_stays_in_size();
        let own_box = Rect::from_origin_size(Point::ZERO, node.laid_out_size()?);
        // One that reaches the horizon of a perspective may be anywhere in its clip.
        let bounds = map_rect(&placed.transform, own_box).unwrap_or(placed.clip);
        let seen = bounds.intersect(&placed.clip);
        let Some(seen) = seen.filter(|seen| !seen.is_empty() && reaches(clip, seen)) else {
            if !stays_in_size {
                self.cut_children(id, placed, None, clip);
            }
            return None;
        };
        let box_hit = match within {
            Some(within) if within.of == seen => within.clone(),
            _ => {
                clip.asked += 1;
                if clip.asked > ASKED {
                    // Nothing more is asked, so what may reach past the box takes its clip.
                    clip.subtract(if stays_in_size { &seen } else { &placed.clip });
                    return None;
                }
                BoxHit {
                    of: seen,
                    is_taken: Points::of(seen).map(|point| !self.finds(clip.view, point)),
                }
            }
        };
        let [center, top, right, bottom, left, ..] = box_hit.is_taken;
        if center && top && right && bottom && left {
            clip.subtract(&seen);
            if stays_in_size {
                return None;
            }
        }
        self.cut_children(id, placed, Some(&box_hit), clip);
        // A point none of its children explains is its own.
        let points = Points::of(seen).into_iter().zip(box_hit.is_taken);
        let mut unexplained = points.filter(|(point, is_taken)| *is_taken && clip.is_left(*point));
        if unexplained.next().is_some() {
            clip.subtract(&seen);
        }
        None
    }

    /// Whether a press at `point` of the window reaches `view`.
    fn finds(&self, view: RenderId, point: Point) -> bool {
        let mut hit = HitTestResult::new();
        self.hit_test(Offset::new(point.x, point.y), PointerKind::Mouse, &mut hit);
        hit.path().iter().any(|entry| entry.target == view)
    }
}

/// The points a box is asked about: its centre, the middles of its edges, its corners.
struct Points;

impl Points {
    fn of(rect: Rect) -> [Point; 9] {
        let inside = |length: f64| INSIDE.min(length / 4.0);
        let (dx, dy) = (inside(rect.width()), inside(rect.height()));
        let (left, right) = (rect.left() + dx, rect.right() - dx);
        let (top, bottom) = (rect.top() + dy, rect.bottom() - dy);
        let x = f64::midpoint(rect.left(), rect.right());
        let y = f64::midpoint(rect.top(), rect.bottom());
        [
            Point::new(x, y),
            Point::new(x, top),
            Point::new(right, y),
            Point::new(x, bottom),
            Point::new(left, y),
            Point::new(left, top),
            Point::new(right, top),
            Point::new(right, bottom),
            Point::new(left, bottom),
        ]
    }
}

/// What the hit test said of a box.
#[derive(Clone)]
struct BoxHit {
    of: Rect,
    /// Of each of its [`Points`], whether something other than the view takes a press there.
    is_taken: [bool; 9],
}

/// A view's place as it is cut.
struct NativeViewClip {
    view: RenderId,
    /// What is left of it. No two overlap.
    parts: Vec<Rect>,
    asked: u32,
}

impl NativeViewClip {
    fn is_left(&self, point: Point) -> bool {
        self.parts.iter().any(|part| part.contains(point))
    }

    /// Takes `rect` out of every part, which leaves up to four around it while there is room.
    fn subtract(&mut self, rect: &Rect) {
        let mut left = Vec::with_capacity(self.parts.len() + 3);
        for (at, part) in self.parts.iter().enumerate() {
            let Some(inner) = part.intersect(rect).filter(|inner| !inner.is_empty()) else {
                left.push(*part);
                continue;
            };
            let around = [
                Rect::from_ltrb(part.left(), part.top(), part.right(), inner.top()),
                Rect::from_ltrb(part.left(), inner.top(), inner.left(), inner.bottom()),
                Rect::from_ltrb(inner.right(), inner.top(), part.right(), inner.bottom()),
                Rect::from_ltrb(part.left(), inner.bottom(), part.right(), part.bottom()),
            ];
            let parts_to_go = self.parts.len() - at - 1;
            if left.len() + around.len() + parts_to_go <= PARTS {
                left.extend(around.into_iter().filter(|rest| !rest.is_empty()));
            }
        }
        self.parts = left;
    }
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).is_some_and(|both| !both.is_empty())
}
