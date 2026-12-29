//! The popups whose pages stand in the tree (ADR-0536 §6).

use flui_foundation::geometry::{Matrix4, Offset};
use flui_foundation::{PopupId, RenderId};
use flui_interaction::pointer::HitTestResult;

use super::{HitQuery, PipelineOwner, placement::popup_placement};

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

    /// Where the corner of the surface that shows `node` is in the window: the corner of the popup
    /// page `node` stands in, or the origin in the window itself.
    ///
    /// A popup's surface is drawn at the window's scale whatever scale its page is laid out under
    /// (ADR-0536 §5), so a point of the surface is shown at the corner plus that point, while
    /// [`surface_to_root`](Self::surface_to_root) says where the layout has it. `None` as there.
    #[must_use]
    pub fn surface_corner(&self, node: RenderId) -> Option<Offset> {
        corner_of(&self.surface_to_root(node)?)
    }

    /// Whether a page of a popup is shown at `position`, a point of the window's content or past
    /// its edge.
    #[must_use]
    pub fn shows_popup_at(&self, position: Offset) -> bool {
        self.page_at(position).is_some()
    }

    /// The newest popup whose page is shown at `position`, a point of the window's content or past its
    /// edge.
    #[must_use]
    pub fn popup_at(&self, position: Offset) -> Option<PopupId> {
        let (page, _) = self.page_at(position)?;
        self.render_tree.get(page)?.popup()
    }

    /// Where the corner of the page of `popup` is in the window now; `None` while it has no page there.
    #[must_use]
    pub fn popup_corner(&self, popup: PopupId) -> Option<Offset> {
        let pages = self.popup_roots().filter(|page| page.popup == popup);
        self.surface_corner(pages.last()?.node)
    }

    /// Hit-tests what is shown at `position`, a point of the window's content or past its edge: the
    /// newest page of a popup there, and the window's own tree where there is none. A page hides
    /// what is under it, where it holds nothing to hit as well.
    ///
    /// A drag is told of so (ADR-0536 §6): it is the window's wherever the pointer is, while a
    /// pointer event names a point of one surface and takes [`hit_test`](Self::hit_test) or
    /// [`hit_test_from`](Self::hit_test_from). A target of a page keeps the transform from the
    /// window to its own coordinates. Returns whether anything was hit.
    ///
    /// # Panics
    ///
    /// As [`hit_test`](Self::hit_test).
    pub fn hit_test_with_popups(
        &self,
        position: Offset,
        query: impl Into<HitQuery>,
        result: &mut HitTestResult,
    ) -> bool {
        let Some((page, corner)) = self.page_at(position) else {
            return self.hit_test(position, query, result);
        };
        let on_page = result.with_paint_offset(corner, |result| {
            self.hit_test_from(page, position - corner, query, result)
        });
        on_page.unwrap_or(false)
    }

    /// The newest popup page shown at `position`, and its corner in the window.
    fn page_at(&self, position: Offset) -> Option<(RenderId, Offset)> {
        let root = self.root_id?.id();
        self.popups.iter().rev().find_map(|&page| {
            let node = self.render_tree.get(page)?;
            let size = node.laid_out_size()?;
            // A page not placed yet is laid out and not painted.
            if self.skips_paint(page, node) || !self.shows(page) {
                return None;
            }
            let corner = corner_of(&self.transform_to(page, root)?)?;
            let at = position - corner;
            let inside = (0.0..size.width).contains(&at.dx) && (0.0..size.height).contains(&at.dy);
            inside.then_some((page, corner))
        })
    }

    fn is_under_the_root(&self, node: RenderId) -> bool {
        let mut top = node;
        while let Some(parent) = self.render_tree.parent(top) {
            top = parent;
        }
        self.root_id() == Some(top)
    }
}

/// The corner of a popup's page laid out at `transform`, as [`popup_placement`] keeps it.
fn corner_of(transform: &Matrix4) -> Option<Offset> {
    let (x, y) = popup_placement(transform)?.transform_point(0.0, 0.0);
    Some(Offset::new(x, y))
}
