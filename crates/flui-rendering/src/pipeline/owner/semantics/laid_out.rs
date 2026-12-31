//! What a layout went through and left as it was: a node that says nothing of itself and whose
//! children stand where they did stands with them (ADR-0483 §2).

use flui_foundation::RenderId;
use flui_foundation::geometry::Offset;

use crate::storage::RenderNode;

use super::kept::{ChildPlace, Shared, Surroundings, translation_of};
use super::{Inherited, LastPass, Walk, present_child};

/// How a node that says nothing of itself held its children when a pass last came to it.
///
/// It is known of the nodes a layout goes through alone, from the second time on: another layout of
/// them is likely to follow, as where a label counts. Where the node stood is not in it: a pass asks
/// for it only of a node that stands where its record was made, or under one that does.
#[derive(Debug, Default)]
pub(super) struct Arrangement {
    /// How many of its children the node presented.
    presented: usize,
    /// What its only child took from above, and where that stood: such a child has no record where
    /// it holds many nodes.
    only_child: Option<(Surroundings, Offset)>,
}

impl Arrangement {
    /// Notes a child that inherits `above`.
    pub(super) fn note(&mut self, above: &Inherited, is_only_child: bool) {
        self.presented += 1;
        if is_only_child {
            self.only_child = Some((Surroundings::of(above), translation_of(above.transform)));
        }
    }

    /// Whether `node`, which is `id`'s and stands where it did, presents the children it did, each
    /// where the last tree has it. Of a child that leads to a mark nothing is said but where it stands.
    pub(super) fn stands(
        &self,
        walk: Walk<'_>,
        last: LastPass<'_>,
        (id, node): (RenderId, &RenderNode),
        handed_down: &Inherited,
        presents: bool,
    ) -> bool {
        let children = if presents { node.children() } else { &[] };
        let mut shared: Option<Shared> = None;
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
            presented += 1;
            let above = handed_down.for_child(&child);
            let Some(record) = last.subtrees.record(child_id) else {
                let stands = last.marks.contains(child_id)
                    && self.only_child.as_ref().is_some_and(|(surroundings, at)| {
                        *at == translation_of(above.transform) && surroundings.are_of(&above)
                    });
                if stands {
                    continue;
                }
                return false;
            };
            shared = Shared::with(shared.take(), &above, child.is_only_offset, Some(record));
            let place = ChildPlace {
                id: child_id,
                node: child.node,
                parent: id,
                above: &above,
                shared: shared.as_ref(),
                record: Some(record),
            };
            if shared.is_none() || !place.is_in_its_place(last) {
                return false;
            }
        }
        presented == self.presented
    }
}
