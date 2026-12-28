//! The popups whose pages stand in the tree (ADR-0536 §6).

use flui_foundation::geometry::Matrix4;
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

    /// The transform from the coordinates of the surface that shows `node` to the root's: the
    /// placement of the popup page `node` stands in, or the identity in the window itself.
    ///
    /// A pointer event names a point of the surface it came to, and
    /// [`transform_to`](Self::transform_to) the root answers in the window's coordinates, so a point
    /// goes through this before the two meet. `None` for a node out of the tree under the root, and
    /// for one of a popup whose page has no committed place there.
    #[must_use]
    pub fn surface_to_root(&self, node: RenderId) -> Option<Matrix4> {
        let mut at = node;
        loop {
            if self.render_tree.get(at)?.popup().is_some() {
                return self.transform_to(at, self.root_id()?);
            }
            match self.render_tree.parent(at) {
                Some(parent) => at = parent,
                None => return (self.root_id() == Some(at)).then_some(Matrix4::IDENTITY),
            }
        }
    }

    fn is_under_the_root(&self, node: RenderId) -> bool {
        let mut top = node;
        while let Some(parent) = self.render_tree.parent(top) {
            top = parent;
        }
        self.root_id() == Some(top)
    }
}
