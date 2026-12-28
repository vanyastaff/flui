//! The popups whose pages stand in the tree (ADR-0536 §6).

use flui_foundation::geometry::{Matrix4, Offset};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, RenderId};
use flui_interaction::pointer::HitTestResult;

use super::{HitQuery, PipelineOwner};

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
                return self.transform_to(at, self.root_id?);
            }
            match self.render_tree.parent(at) {
                Some(parent) => at = parent,
                None => return (self.root_id == Some(at)).then_some(Matrix4::IDENTITY),
            }
        }
    }

    /// Hit-tests what a point of the window's content shows, `position` in the root's coordinates:
    /// the pages of the popups over the window, the newest first, and the window's own tree where
    /// none of them is hit. A drag is told of there (ADR-0536 §6): it is the window's wherever the
    /// pointer is, past the window's edge too, while a pointer event names a point of one surface
    /// and takes [`hit_test`](Self::hit_test) or [`hit_test_from`](Self::hit_test_from).
    ///
    /// A target of a page keeps the transform from the root's coordinates to its own. Returns
    /// whether anything was hit.
    ///
    /// # Panics
    ///
    /// As [`hit_test`](Self::hit_test): the first render-object panic, once `result` holds every
    /// other hit.
    pub fn hit_test_with_popups(
        &self,
        position: Offset,
        query: impl Into<HitQuery>,
        result: &mut HitTestResult,
    ) -> bool {
        let query: HitQuery = query.into();
        let mut first = FirstPanic::new();
        let before = result.len();
        let mut hit = false;
        for &page in self.popups.iter().rev() {
            hit = first
                .contain(|| self.hit_test_page(page, position, query, result))
                .unwrap_or_else(|| result.len() > before);
            if hit {
                break;
            }
        }
        if !hit {
            hit = first
                .contain(|| self.hit_test(position, query, result))
                .unwrap_or_else(|| result.len() > before);
        }
        first.resume();
        hit
    }

    /// [`hit_test_from`](Self::hit_test_from) the popup's `page`, at a point of the root's.
    fn hit_test_page(
        &self,
        page: RenderId,
        position: Offset,
        query: HitQuery,
        result: &mut HitTestResult,
    ) -> bool {
        let placed = self.root_id.and_then(|root| self.transform_to(page, root));
        let Some(to_page) = placed.and_then(|to_root| to_root.try_inverse()) else {
            return false;
        };
        let (x, y) = to_page.transform_point(position.dx, position.dy);
        result.with_inverse_transform(to_page, |result| {
            self.hit_test_from(page, Offset::new(x, y), query, result)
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
