//! The popups whose pages stand in the tree (ADR-0536 §6).

use flui_foundation::{PopupId, RenderId};

use super::PipelineOwner;

/// The page of a popup in a window's render tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PopupRoot {
    /// The popup on whose surface the page is shown.
    pub popup: PopupId,
    /// The node the page stands under: the popup's surface shows its subtree, in its coordinates.
    pub node: RenderId,
}

impl PipelineOwner {
    /// The pages of the popups the tree under its root holds, in the order they were inserted. Two
    /// name one popup only while one takes the place of another; the later stands for it.
    pub fn popup_roots(&self) -> impl Iterator<Item = PopupRoot> {
        self.popups.iter().filter_map(|&node| {
            let popup = self.render_tree.get(node)?.popup()?;
            self.is_under_the_root(node)
                .then_some(PopupRoot { popup, node })
        })
    }

    fn is_under_the_root(&self, node: RenderId) -> bool {
        let mut top = node;
        while let Some(parent) = self.render_tree.parent(top) {
            top = parent;
        }
        self.root_id == Some(top)
    }
}
