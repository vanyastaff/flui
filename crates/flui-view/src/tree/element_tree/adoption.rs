//! Adopting the elements an earlier image built into the image the build owner keeps
//! (ADR-0394 §2): every element in a reassemble, and after it each element an update or a mount
//! finds behind.

use flui_foundation::{ElementId, RenderId};

use super::{ElementNode, ElementTree};
use crate::dev_reload::{Adoptions, ImageCode};
use crate::reload::Adoption;
use crate::view::View;

/// What [`adopt_node`] did with the element of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeAdoption {
    /// Its code is the image's, or nothing adopted it: it is as it was.
    Unchanged,
    /// It runs the image's code now.
    Adopted,
    /// Its adopt was refused: it is as it was, and is not to be updated.
    Refused,
}

impl ElementTree {
    /// Adopt into `image` every element whose code is not `image`'s, through the adopter `image`
    /// exports for its view type, and say which stay behind.
    pub(crate) fn adopt_behind(&mut self, image: &dyn ImageCode, adoptions: &mut Adoptions) {
        let behind: Vec<ElementId> = self
            .iter_nodes()
            .filter_map(|(id, node)| {
                let element = node.element_opt()?;
                (!image.is_current(element.code_address())).then_some(id)
            })
            .collect();
        for id in behind {
            let Some(node) = self.get_mut(id) else {
                continue;
            };
            if adopt_node(node, image, None, adoptions) == NodeAdoption::Adopted {
                // One that does not fit is refused, which raises this reassemble to a restart.
                let _fits = self.rebox_parent_data_below(id, adoptions);
            }
        }
    }

    /// The view types of the elements whose code is not `image`'s, each named once in the order
    /// the walk meets them: what is still behind once the frame after a reassemble rebuilt the
    /// tree and adopted each element its parent's view could.
    pub(crate) fn behind(&self, image: &dyn ImageCode) -> Adoptions {
        let mut adoptions = Adoptions::default();
        for (_, node) in self.iter_nodes() {
            if let Some(element) = node.element_opt()
                && !image.is_current(element.code_address())
            {
                adoptions.left_behind(element.view_type_name());
            }
        }
        adoptions
    }

    /// After the element at `id` was adopted: when it is a parent-data view's, move the parent
    /// data it wrote on each render child it provides for behind its new image's vtable too
    /// (`ElementBase::rebox_child_parent_data`). Those children are the nearest render
    /// descendants with no nearer parent-data view between, the ones
    /// `apply_ancestor_parent_data` writes it on. `adopt` compared their layout before it moved
    /// the element, so each fits; `false` when one does not all the same, which refuses the
    /// element: an update leaves it as it was, and the reassemble is raised to a restart.
    pub(super) fn rebox_parent_data_below(&self, id: ElementId, adoptions: &mut Adoptions) -> bool {
        let Some(element) = self.get(id).and_then(ElementNode::element_opt) else {
            return true;
        };
        if element.parent_data_type_id().is_none() {
            return true;
        }
        let Some(pipeline) = element.pipeline_owner() else {
            return true;
        };
        let children = self.provided_render_children(id);
        if children.is_empty() {
            return true;
        }
        // Every child is moved, whether or not one before it fitted.
        let moved = pipeline.with_mut(|pipeline| {
            let mut moved = true;
            for &child in &children {
                moved &= element.rebox_child_parent_data(pipeline, child);
            }
            moved
        });
        if !moved {
            adoptions.refuse(element.view_type_name());
        }
        moved
    }

    /// The render children a parent-data view at `id` writes its parent data on.
    fn provided_render_children(&self, id: ElementId) -> Vec<RenderId> {
        let mut children = Vec::new();
        let mut stack: Vec<ElementId> = self
            .get(id)
            .map_or_else(Vec::new, |node| node.child_ids().to_vec());
        while let Some(child) = stack.pop() {
            let Some(node) = self.get(child) else {
                continue;
            };
            let Some(element) = node.element_opt() else {
                continue;
            };
            if let Some(render_id) = element.render_id() {
                children.push(render_id);
            } else if element.parent_data_type_id().is_none() {
                stack.extend(node.child_ids().iter().copied());
            }
        }
        children
    }
}

/// Adopt the element of `node` into `image` when its code is an earlier image's: by `view`, a
/// view of the current image that updates it, when it is one, else by the adopter `image`
/// exports for its view type. An element neither adopts stays behind and is named in
/// `adoptions`.
///
/// The view type and the adopter are read while the element is in its node, so a panic of the
/// loader's `ImageCode` leaves the node whole. The element is out of its node only across the
/// adopt, which is [`adopt`](crate::reload::adopt) as an image compiled it and runs no user
/// code, and it is put back whatever the adopt answered. A refused element is not to be
/// updated, so until the restart it runs code that matches its memory.
pub(crate) fn adopt_node(
    node: &mut ElementNode,
    image: &dyn ImageCode,
    view: Option<&dyn View>,
    adoptions: &mut Adoptions,
) -> NodeAdoption {
    let Some(element) = node.element_opt() else {
        return NodeAdoption::Unchanged;
    };
    if image.is_current(element.code_address()) {
        return NodeAdoption::Unchanged;
    }
    let name = element.view_type_name();
    // A view a retained closure of an earlier image built is that image's code too: only a view of
    // the current image adopts by view.
    let view = view.filter(|view| image.is_current(view.code_address()));
    let by_type = image.adopter(name);
    if view.is_none() && by_type.is_none() {
        adoptions.left_behind(name);
        return NodeAdoption::Unchanged;
    }
    let Some(element) = node.kind.take() else {
        return NodeAdoption::Unchanged;
    };
    let answer = match view {
        Some(view) => match view.adopt_element(element) {
            Adoption::NotThis(element) => adopt_by_type(element, by_type),
            answer => answer,
        },
        None => adopt_by_type(element, by_type),
    };
    let (element, outcome) = match answer {
        Adoption::Adopted(element) => (element, NodeAdoption::Adopted),
        Adoption::NotThis(element) => {
            adoptions.left_behind(name);
            (element, NodeAdoption::Unchanged)
        }
        Adoption::Refused(element) => {
            adoptions.refuse(name);
            (element, NodeAdoption::Refused)
        }
    };
    node.kind = Some(element);
    outcome
}

fn adopt_by_type(
    element: crate::element::ElementKind,
    adopter: Option<crate::dev_reload::Adopter>,
) -> Adoption {
    match adopter {
        Some(adopter) => adopter.adopt(element),
        None => Adoption::NotThis(element),
    }
}
