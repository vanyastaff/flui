//! Elements a unit test mounts and builds one by one, for a tree no build pass would leave behind.

use super::BuildOwner;
use super::build_pass::BuildPlace;
use crate::tree::ElementTree;
use crate::view::BoxedView;
use flui_foundation::ElementId;

impl BuildOwner {
    /// Mounts `view` under `parent` and builds that element alone ([`Self::build_alone`]).
    pub(crate) fn insert_built(
        &mut self,
        tree: &mut ElementTree,
        view: &BoxedView,
        parent: ElementId,
        slot: usize,
    ) -> ElementId {
        let id = tree.insert(view, parent, slot, &mut self.element_owner_mut());
        self.build_alone(tree, id);
        id
    }

    /// Runs the build half of `id`, which creates the render object of a render element, and drops
    /// the views it returns: no child mounts and no pass ends, so the marks a pass settles stay.
    pub(crate) fn build_alone(&mut self, tree: &mut ElementTree, id: ElementId) {
        let node = tree.get(id).expect("the element is live");
        let place = BuildPlace {
            location: node.parent().map(|parent| (parent, node.slot())),
            attaches_in_order: false,
        };
        let built = self.run_build_half(tree, id, place, false, &mut false, &mut vec![]);
        let _views = built.unwrap_or_else(|caught| super::raise(caught));
    }
}
