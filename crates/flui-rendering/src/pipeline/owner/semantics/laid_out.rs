//! What a layout went through and left as it was: a node that says nothing of itself and whose
//! children stand where they did stands with them (ADR-0483 §2).

use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Rect};

use crate::storage::RenderNode;

use super::kept::{ChildPlace, SiblingSurroundings, Surroundings, translation_of};
use super::{
    InheritedSemantics, LastPass, LazySlot, PresentedChild, Walk, present_child, stamped_slot,
};

/// How a node that says nothing of itself held its children when a pass last came to it.
///
/// It is known of the nodes a layout goes through alone, from the second time on: another layout of
/// them is likely to follow, as where a label counts.
#[derive(Debug)]
pub(super) struct Arrangement {
    /// The node's unclipped rect in the window: once a clip hides it, the node says where it is.
    rect: Rect<f64>,
    /// The children the node presented, in their order, and where each stood in the window: the record of
    /// one that was kept while it moved has the place from before.
    presented: Vec<(RenderId, Offset)>,
    /// How its only child stood: such a child has no record where it holds many nodes.
    only_child: Option<OnlyChild>,
}

#[derive(Debug)]
struct OnlyChild {
    surroundings: Surroundings,
    lazy_slot: Option<LazySlot>,
    reading_rank: i32,
}

impl OnlyChild {
    fn of(child: &PresentedChild<'_>, above: &InheritedSemantics) -> Self {
        Self {
            surroundings: Surroundings::of(above),
            lazy_slot: stamped_slot(child.node),
            reading_rank: child.node.reading_rank(),
        }
    }

    fn stands(&self, child: &PresentedChild<'_>, above: &InheritedSemantics) -> bool {
        self.surroundings.are_of(above)
            && self.lazy_slot == stamped_slot(child.node)
            && self.reading_rank == child.node.reading_rank()
    }
}

impl Arrangement {
    /// Of a node at `rect` that presented no child yet.
    pub(super) fn at(rect: Rect<f64>) -> Self {
        Self {
            rect,
            presented: Vec::new(),
            only_child: None,
        }
    }

    /// Notes the next child the node presents, `id`'s, which inherits `above`.
    pub(super) fn note(
        &mut self,
        id: RenderId,
        child: &PresentedChild<'_>,
        above: &InheritedSemantics,
        is_only_child: bool,
    ) {
        self.presented.push((id, translation_of(above.transform)));
        if is_only_child {
            self.only_child = Some(OnlyChild::of(child, above));
        }
    }

    /// Whether `node`, which is `id`'s, lies at `rect` and presents the children it did in the order it
    /// did, each where the last tree has it. Of a child that leads to a mark nothing is said but where
    /// it stands.
    pub(super) fn stands(
        &self,
        walk: Walk<'_>,
        last: LastPass<'_>,
        (id, node): (RenderId, &RenderNode),
        rect: Rect<f64>,
        handed_down: &InheritedSemantics,
        presents: bool,
    ) -> bool {
        if self.rect != rect {
            return false;
        }
        let children = if presents { node.children() } else { &[] };
        let mut shared: Option<SiblingSurroundings> = None;
        let mut presented = 0;
        for (slot, &child_id) in children.iter().enumerate() {
            let Some(child) = present_child(
                walk.tree,
                id,
                node,
                slot,
                child_id,
                handed_down.transform,
                handed_down.clips,
            ) else {
                continue;
            };
            let above = handed_down.for_child(&child);
            let at = translation_of(above.transform);
            if self.presented.get(presented) != Some(&(child_id, at)) {
                return false;
            }
            presented += 1;
            let Some(record) = last.subtrees.record(child_id) else {
                let only_child = self.only_child.as_ref();
                if last.marks.contains(child_id)
                    && only_child.is_some_and(|only_child| only_child.stands(&child, &above))
                {
                    continue;
                }
                return false;
            };
            shared = SiblingSurroundings::with(
                shared.take(),
                &above,
                child.is_only_offset,
                Some(record),
            );
            let place = ChildPlace {
                id: child_id,
                node: child.node,
                parent: id,
                above: &above,
                shared: shared.as_ref(),
                record: Some(record),
            };
            if !place.is_as_recorded(last) {
                return false;
            }
        }
        presented == self.presented.len()
    }
}
