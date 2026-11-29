//! Adopting the elements an earlier image built into the image the build owner keeps
//! (ADR-0394 §2): every element in a reassemble, and after it each element an update or a mount
//! finds behind.

use flui_foundation::ElementId;

use super::{ElementNode, ElementTree};
use crate::dev_reload::{Adoptions, ImageCode};
use crate::reload::Adoption;
use crate::view::View;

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
            if let Some(node) = self.get_mut(id) {
                let _refused = adopt_node(node, image, None, adoptions);
            }
        }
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
/// code, and it is put back whatever the adopt answered. Returns whether its adopt was refused:
/// such an element is not updated, so until the restart it runs code that matches its memory.
pub(crate) fn adopt_node(
    node: &mut ElementNode,
    image: &dyn ImageCode,
    view: Option<&dyn View>,
    adoptions: &mut Adoptions,
) -> bool {
    let Some(element) = node.element_opt() else {
        return false;
    };
    if image.is_current(element.code_address()) {
        return false;
    }
    let name = element.view_type_name();
    // A view a retained closure of an earlier image built is that image's code too: only a view of
    // the current image adopts by view.
    let view = view.filter(|view| image.is_current(view.code_address()));
    let by_type = image.adopter(name);
    if view.is_none() && by_type.is_none() {
        adoptions.left_behind(name);
        return false;
    }
    let Some(element) = node.kind.take() else {
        return false;
    };
    let answer = match view {
        Some(view) => match view.adopt_element(element) {
            Adoption::NotThis(element) => adopt_by_type(element, by_type),
            answer => answer,
        },
        None => adopt_by_type(element, by_type),
    };
    let refused = matches!(answer, Adoption::Refused(_));
    node.kind = Some(match answer {
        Adoption::Adopted(element) => element,
        Adoption::NotThis(element) => {
            adoptions.left_behind(name);
            element
        }
        Adoption::Refused(element) => {
            adoptions.refuse(name);
            element
        }
    });
    refused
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
