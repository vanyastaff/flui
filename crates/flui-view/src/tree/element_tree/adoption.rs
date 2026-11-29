//! A reassemble adopts each element that is behind by its type (ADR-0394 §2).

use flui_foundation::ElementId;

use super::ElementTree;
use crate::dev_reload::{Adoptions, ImageCode};
use crate::reload::Adoption;
use crate::view::ElementBase;

impl ElementTree {
    /// Adopt into `image` every element whose code is not `image`'s, through the adopter `image`
    /// exports for its view type, and say which stay behind. An element is put back in its node
    /// whatever its adopter answered, so the tree keeps every element.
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
            let Some(element) = node.kind.take() else {
                continue;
            };
            let view = element.view_type_name();
            let element = match image.adopter(view) {
                None => {
                    adoptions.left_behind(view);
                    element
                }
                Some(adopter) => match adopter.adopt(element) {
                    Adoption::Adopted(element) => element,
                    Adoption::NotThis(element) => {
                        adoptions.left_behind(view);
                        element
                    }
                    Adoption::Refused(element) => {
                        adoptions.refuse(view);
                        element
                    }
                },
            };
            node.kind = Some(element);
        }
    }
}
