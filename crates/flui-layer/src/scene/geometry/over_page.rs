//! Where what is drawn over the popups lies on the page of one (ADR-0536 §5).

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};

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
        let shown = match mapped(&to_window, page) {
            Reach::Rect(shown) => shown,
            // The page has no area, so it shows nothing.
            Reach::Nothing => return None,
            Reach::Unbounded | Reach::NonFinite => return Some(to_page),
        };
        // The surface draws the page at the scale of the window alone. A chain with one step that
        // scales holds that scale or, in a window of scale 1, that of an ancestor of the page:
        // the larger of the two sizes bounds the page either way. Any other chain bounds nothing.
        if !scales_once(&above) {
            return Some(to_page);
        }
        let size = Size::new(
            shown.width().max(page.width()),
            shown.height().max(page.height()),
        );
        let page = Reach::rect(Rect::from_origin_size(Point::ZERO, size));
        let scope = self.scope(over.node, Some(over.entry), None, ToSurface::STORED);
        (clipped(landed(&to_page, scope, 1.0), page) != Reach::Nothing).then_some(to_page)
    }
}

/// Whether `links` do no more than move, but for one step at most that scales by a positive factor.
fn scales_once(links: &Links<'_>) -> bool {
    let mut scales = 0;
    links.steps().iter().all(|link| match links.map(link) {
        Some(Map::Matrix(matrix)) if matrix.as_translation().is_some() => true,
        Some(Map::Matrix(matrix)) => {
            scales += 1;
            scales == 1 && only_scales(&matrix)
        }
        Some(Map::Translate(_)) | None => true,
    })
}

/// Whether `matrix` keeps the axes and their directions.
fn only_scales(matrix: &Matrix4) -> bool {
    let (x, y, _) = matrix.translation_component();
    let (sx, sy) = (matrix.m[0], matrix.m[5]);
    let scaled = Matrix4::translation(x, y, 0.0) * Matrix4::scaling(sx, sy, matrix.m[10]);
    sx > 0.0 && sy > 0.0 && *matrix == scaled
}
