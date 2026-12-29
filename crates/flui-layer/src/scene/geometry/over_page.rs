//! Where what is drawn over the popups lies on the page of one (ADR-0536 §5).

use flui_foundation::geometry::{Matrix4, Offset, Rect};

use super::Geometry;
use super::chain::landed;
use super::followers::product;
use super::links::{Links, Map};
use super::reach::{Reach, clipped, mapped};
use super::to_surface::ToSurface;
use crate::scene::version::Address;
use crate::track::TrackTime;

impl Geometry<'_> {
    /// The map from the space the layer at `over` holds to the device pixels of the page of the
    /// popup layer at `popup`, laid out over `page` of that layer's space, the corner of the page
    /// at the origin: `None` where nothing the layer holds meets the page. The steps above `over`
    /// place it and cut nothing, and a track among them is read at rest.
    pub(crate) fn over_page(
        self,
        over: Address,
        popup: Address,
        page: Rect<f64>,
    ) -> Option<Matrix4> {
        let rest = self.at(TrackTime::REST);
        let above = rest.entry_chain(popup.node, popup.entry)?;
        let to_window = product(&above).ok()?;
        let (left, top) = to_window.project_plane_point(page.left(), page.top())?;
        let chain = rest.entry_chain(over.node, over.entry)?;
        let to_page = Matrix4::translation(-left, -top, 0.0) * product(&chain).ok()?;
        if !to_page.m.iter().all(|value| value.is_finite()) {
            return None;
        }
        let Reach::Rect(shown) = mapped(&to_window, page) else {
            return Some(to_page);
        };
        // The page is drawn at the scale of the window alone, so where the chain holds more, its
        // size on its surface is not the one it has here.
        if !is_window_scale(&above) {
            return Some(to_page);
        }
        let page = Reach::rect(shown.translate_offset(Offset::new(-left, -top)));
        let scope = self.scope(over.node, Some(over.entry), None, ToSurface::STORED);
        (clipped(landed(&to_page, scope, 1.0), page) != Reach::Nothing).then_some(to_page)
    }
}

/// Whether one step of `links` at most does more than move, as the scale of the window does.
fn is_window_scale(links: &Links<'_>) -> bool {
    let more_than_moves = links.steps().iter().filter(|link| match links.map(link) {
        Some(Map::Matrix(matrix)) => matrix.as_translation().is_none(),
        Some(Map::Translate(_)) | None => false,
    });
    more_than_moves.count() <= 1
}
