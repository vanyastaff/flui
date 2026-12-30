//! The step out of a layer whose map has a perspective row: the renderer draws what is under it
//! flat, in the pixels of the space around the layer, and shows that picture through the camera
//! (ADR-0437 §2). So every step under the camera is read flat too, and only the camera projects.

use flui_foundation::geometry::{Matrix4, Rect};

use super::reach::Reach;

/// How far the grid the picture is drawn on can stand from the one of the pixels around the layer,
/// in those pixels: it is as fine or finer, and begins elsewhere. What lands in the picture, and
/// where a clip there cuts, is known to this alone, as under a carried translation.
pub(super) const FLAT_GRID: f64 = 1.0;

/// How far past what is drawn flat a bilinear sample of the picture shows some of it.
const SAMPLE_REACH: f64 = 1.0;

/// How far past a projected point a pixel of the surface shows it: the samples a pixel averages
/// stand up to a quarter of one outside it.
const SHOWN_REACH: f64 = 1.0;

/// The step out of one such layer.
#[derive(Debug, Clone, Copy)]
pub(super) struct Camera {
    /// From the pixels the subtree is drawn flat in to the ones it is shown at; `None` where the
    /// space around the layer has no area, or the map is past the range of an `f64`.
    shown: Option<Matrix4>,
    /// The device pixels the moving translations around the layer carry the picture as a whole.
    carried: f64,
}

impl Camera {
    /// The camera of a layer mapped by `layer` in the space `outside` maps to the surface.
    pub(super) fn of(outside: &Matrix4, layer: &Matrix4, carried: f64) -> Self {
        Self {
            shown: outside
                .try_inverse()
                .map(|back| *outside * *layer * back)
                .filter(|shown| shown.m.iter().all(|cell| cell.is_finite())),
            carried,
        }
    }

    /// Where the surface shows `out`, what is drawn flat: the box over its projected corners. What
    /// lies behind the camera is not shown, and what crosses its plane has no bound.
    pub(super) fn shows(self, out: Reach) -> Reach {
        let flat = match out.spread(SAMPLE_REACH) {
            Reach::Rect(flat) => flat,
            other => return other,
        };
        let Some(shown) = self.shown else {
            return Reach::Unbounded;
        };
        if corners(flat)
            .iter()
            .all(|&(x, y)| depth(&shown, x, y) <= 0.0)
        {
            return Reach::Nothing;
        }
        projected(&shown, flat).map_or(Reach::Unbounded, |rect| {
            Reach::rect(rect).spread(SHOWN_REACH + self.carried)
        })
    }
}

/// The rect over the corners of `rect` as `matrix` projects them. A rect wholly in front of the
/// camera is mapped to the convex quad between them, which it covers. `None` where one lies at
/// the camera's plane or behind it, or is projected past the range of an `f64`.
pub(super) fn projected(matrix: &Matrix4, rect: Rect<f64>) -> Option<Rect<f64>> {
    let m = &matrix.m;
    let mut covering: Option<Rect<f64>> = None;
    for (x, y) in corners(rect) {
        let w = depth(matrix, x, y);
        if !(w.is_finite() && w > 0.0) {
            return None;
        }
        let (px, py) = (
            (m[0] * x + m[4] * y + m[12]) / w,
            (m[1] * x + m[5] * y + m[13]) / w,
        );
        if !(px.is_finite() && py.is_finite()) {
            return None;
        }
        let corner = Rect::from_ltrb(px, py, px, py);
        covering = Some(covering.map_or(corner, |covering| covering.union(&corner)));
    }
    covering
}

/// How far in front of the camera of `matrix` the point stands, in units that divide what is
/// projected.
fn depth(matrix: &Matrix4, x: f64, y: f64) -> f64 {
    let m = &matrix.m;
    m[3] * x + m[7] * y + m[15]
}

fn corners(rect: Rect<f64>) -> [(f64, f64); 4] {
    [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A layer that divides the plane by the constant `w` alone, `1 / w` times as large.
    fn dividing_by(w: f64) -> Matrix4 {
        let mut layer = Matrix4::IDENTITY;
        layer.m[15] = w;
        layer
    }

    #[test]
    fn a_camera_shows_a_flat_pixel_at_its_own_size() {
        let out = Reach::Rect(Rect::from_ltrb(10.0, 10.0, 20.0, 30.0));
        let half = Matrix4::scaling(0.5, 0.5, 1.0);
        for (name, outside, layer, carried, expected) in [
            // The flat pixel a sample reaches is two twice as large, and one is of the surface.
            (
                "twice as large",
                Matrix4::IDENTITY,
                dividing_by(0.5),
                0.0,
                Reach::Rect(Rect::from_ltrb(17.0, 17.0, 43.0, 63.0)),
            ),
            // Half as large it is half of one, and what is carried is carried whole.
            (
                "half as large, carried",
                Matrix4::IDENTITY,
                dividing_by(2.0),
                1.0,
                Reach::Rect(Rect::from_ltrb(2.5, 2.5, 12.5, 17.5)),
            ),
            // The flat pixel is one of those around the layer, whatever maps it there.
            (
                "under a scale",
                half,
                dividing_by(0.5),
                0.0,
                Reach::Rect(Rect::from_ltrb(17.0, 17.0, 43.0, 63.0)),
            ),
            (
                "behind it",
                Matrix4::IDENTITY,
                dividing_by(-1.0),
                0.0,
                Reach::Nothing,
            ),
            (
                "in a space with no area",
                Matrix4::scaling(0.0, 1.0, 1.0),
                dividing_by(0.5),
                0.0,
                Reach::Unbounded,
            ),
        ] {
            assert_eq!(
                Camera::of(&outside, &layer, carried).shows(out),
                expected,
                "{name}"
            );
        }
        let any = Camera::of(&half, &dividing_by(0.5), 0.0);
        assert_eq!(any.shows(Reach::Nothing), Reach::Nothing);
        assert_eq!(any.shows(Reach::Unbounded), Reach::Unbounded);
    }

    /// What crosses the camera's plane within the reach of a sample has no bound: it is not
    /// behind the camera while a corner of it is in front.
    #[test]
    fn what_crosses_the_cameras_plane_has_no_bound() {
        for (cell, out) in [
            (3, Rect::from_ltrb(20.5, 0.0, 30.0, 10.0)),
            (7, Rect::from_ltrb(0.0, 20.5, 10.0, 30.0)),
        ] {
            let mut layer = Matrix4::IDENTITY;
            // The plane stands at 20 along the axis of `cell`, half a pixel short of `out`.
            layer.m[cell] = -0.05;
            let camera = Camera::of(&Matrix4::IDENTITY, &layer, 0.0);
            assert_eq!(camera.shows(Reach::Rect(out)), Reach::Unbounded, "{out:?}");
        }
    }
}
