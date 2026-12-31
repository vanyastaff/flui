//! A plane seen through a camera: the projective map a transform layer with a
//! perspective row lowers to (ADR-0437), with the bounds of a rect on either
//! side of it clipped at the camera plane, so no point at or behind the camera
//! reaches a bound, a texture size or a shader.
//!
//! Both sides are device pixels. The input is the subtree as the transform
//! outside the layer draws it; the output is where the camera shows it. A
//! point's camera depth `w` is the third coordinate of its image under
//! [`Homography::to_output`]; the third coordinate of an output point's
//! preimage under the inverse is `1 / w`.

use flui_foundation::geometry::Rect;
use glam::{DMat3, DVec2, DVec3};
use smallvec::SmallVec;

/// The least camera depth a point is shown at. A point nearer the camera plane
/// would be magnified more than a thousand times; one at or behind it has no
/// image at all.
pub(crate) const W_MIN: f64 = 1.0 / 1024.0;

/// The greatest camera depth whose content an input keeps: content shrunk more
/// than this many times covers less than a pixel per 256 of its own, and
/// without the bound the preimage of an output that holds the plane's horizon
/// is unbounded.
pub(crate) const W_MAX: f64 = 256.0;

/// A convex polygon in homogeneous coordinates: a quad, with a corner more for
/// each plane it is cut by.
type Polygon = SmallVec<[DVec3; 10]>;

/// A projective map between two planes in device pixels, and its inverse.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Homography {
    /// From an input point `(x, y, 1)` to `(X, Y, w)`: the output point is
    /// `(X, Y) / w` and `w` is the input point's camera depth.
    to_output: DMat3,
    /// From an output point `(x, y, 1)` to `(X, Y, 1 / w)`: the input point it
    /// shows is `(X, Y) · w`.
    to_input: DMat3,
}

/// The part of the input an output shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShownPart {
    /// The largest magnification at its corners: the greatest singular value of the map's Jacobian there,
    /// which over a convex region peaks at a corner, where the camera depth is least.
    pub(crate) largest_scale: f64,
    /// The corner of that magnification, in the input.
    pub(crate) nearest: DVec2,
    /// The box over it, in the input.
    pub(crate) bounds: Rect<f64>,
}

impl Homography {
    /// The map `to_output` states, or `None` when it is not finite or folds
    /// the plane onto a line (a card seen edge on), which shows nothing.
    pub(crate) fn try_new(to_output: DMat3) -> Option<Self> {
        if !to_output.is_finite() || !to_output.determinant().is_normal() {
            return None;
        }
        let to_input = to_output.inverse();
        to_input.is_finite().then_some(Self {
            to_output,
            to_input,
        })
    }

    /// From an input point to `(X, Y, w)`.
    pub(crate) fn to_output(self) -> DMat3 {
        self.to_output
    }

    /// The output point `point` of the input is shown at, `None` when it lies
    /// nearer the camera than [`W_MIN`] or behind it.
    pub(crate) fn map_to_output(self, point: DVec2) -> Option<DVec2> {
        let image = self.to_output * point.extend(1.0);
        (image.z >= W_MIN).then(|| image.truncate() / image.z)
    }

    /// The bounding box of what `input` shows: its corners carried to the
    /// output, the quad cut at [`W_MIN`] before the divide. Empty when no part
    /// of it is in front of the camera.
    pub(crate) fn output_bounds(self, input: Rect<f64>) -> Rect<f64> {
        let quad: Polygon = corners(input)
            .into_iter()
            .map(|corner| self.to_output * corner.extend(1.0))
            .collect();
        bounds(&clip(&quad, |point| point.z - W_MIN))
    }

    /// The bounding box of the input points `output` shows, those whose
    /// camera depth lies in `W_MIN..=W_MAX`. Empty when none does.
    pub(crate) fn input_bounds(self, output: Rect<f64>) -> Rect<f64> {
        bounds(&self.preimage(output))
    }

    /// What `output` shows of `held`, a box and the map from its space to the input, or of all of the
    /// plane without one. `None` where that is nothing.
    pub(crate) fn shown_part(
        self,
        output: Rect<f64>,
        held: Option<(DMat3, Rect<f64>)>,
    ) -> Option<ShownPart> {
        let mut shown = self.preimage(output);
        if let Some((placed, held)) = held {
            // The depth of a point is above zero here, so a side of the box is a half space.
            let to_box = placed.inverse();
            let sides = [
                DVec3::new(1.0, 0.0, -held.left()),
                DVec3::new(-1.0, 0.0, held.right()),
                DVec3::new(0.0, 1.0, -held.top()),
                DVec3::new(0.0, -1.0, held.bottom()),
            ];
            for side in sides {
                shown = clip(&shown, |point| side.dot(to_box * point));
            }
        }
        let corners = shown.iter().map(|point| point.truncate() / point.z);
        let (largest_scale, nearest) = corners
            .map(|point| (self.scale_at(point), point))
            .filter(|(scale, _)| scale.is_finite())
            .max_by(|(one, _), (other, _)| one.total_cmp(other))?;
        (largest_scale > 0.0).then(|| ShownPart {
            largest_scale,
            nearest,
            bounds: bounds(&shown),
        })
    }

    /// How far the shown point moves for one pixel of the output at `point`, along the direction it
    /// moves the most and across it: the singular values of the inverse map's Jacobian. `None`
    /// where nothing in front of the camera is shown.
    pub(crate) fn footprint(self, point: DVec2) -> Option<[f64; 2]> {
        let shown = self.to_input * point.extend(1.0);
        if shown.z <= 0.0 || shown.z * W_MIN > 1.0 {
            return None;
        }
        Some(singular_values(self.to_input, shown))
    }

    /// The map in texels: from a texel of a target whose first texel lies at
    /// `target_origin` to the texel of a source whose first texel lies at
    /// `source_origin`, in homogeneous coordinates.
    pub(crate) fn texel_map(self, source_origin: DVec2, target_origin: DVec2) -> DMat3 {
        DMat3::from_translation(-source_origin)
            * self.to_input
            * DMat3::from_translation(target_origin)
    }

    /// The preimage of `output` in homogeneous coordinates, cut to the camera
    /// depths an input keeps: `1 / w` between `1 / W_MAX` and `1 / W_MIN`.
    fn preimage(self, output: Rect<f64>) -> Polygon {
        let quad: Polygon = corners(output)
            .into_iter()
            .map(|corner| self.to_input * corner.extend(1.0))
            .collect();
        let near = clip(&quad, |point| 1.0 / W_MIN - point.z);
        clip(&near, |point| point.z - 1.0 / W_MAX)
    }

    /// The greatest singular value of the Jacobian at input point `point`.
    fn scale_at(self, point: DVec2) -> f64 {
        let image = self.to_output * point.extend(1.0);
        if image.z < W_MIN {
            return f64::INFINITY;
        }
        singular_values(self.to_output, image)[0]
    }
}

/// The singular values of the Jacobian of projective `map` at the point whose image in homogeneous
/// coordinates is `image`, the greater one first.
fn singular_values(map: DMat3, image: DVec3) -> [f64; 2] {
    let shown = image.truncate() / image.z;
    // d(X / w) = (dX - (X / w) dw) / w, per axis.
    let column = |axis: DVec3| (axis.truncate() - shown * axis.z) / image.z;
    let (dx, dy) = (column(map.x_axis), column(map.y_axis));
    let sum = dx.length_squared() + dy.length_squared();
    let determinant = dx.perp_dot(dy).abs();
    let discriminant = (sum * sum - 4.0 * determinant * determinant).max(0.0);
    let greatest = f64::midpoint(sum, discriminant.sqrt()).sqrt();
    [greatest, determinant / greatest.max(f64::MIN_POSITIVE)]
}

/// The corners of `rect`, in winding order.
fn corners(rect: Rect<f64>) -> [DVec2; 4] {
    [
        DVec2::new(rect.left(), rect.top()),
        DVec2::new(rect.right(), rect.top()),
        DVec2::new(rect.right(), rect.bottom()),
        DVec2::new(rect.left(), rect.bottom()),
    ]
}

/// The part of convex `polygon` where `distance` is at least zero
/// (Sutherland-Hodgman against one plane). A homogeneous edge is linear in its
/// parameter, so the crossing is interpolated before any divide.
fn clip(polygon: &[DVec3], distance: impl Fn(DVec3) -> f64) -> Polygon {
    let mut kept = Polygon::new();
    for (index, &current) in polygon.iter().enumerate() {
        let next = polygon[(index + 1) % polygon.len()];
        let (here, there) = (distance(current), distance(next));
        if here >= 0.0 {
            kept.push(current);
        }
        if (here >= 0.0) != (there >= 0.0) {
            let t = here / (here - there);
            kept.push(current + (next - current) * t);
        }
    }
    kept
}

/// The bounding box of homogeneous `polygon` after the divide, or
/// [`Rect::ZERO`] when it is empty or a point is not finite.
fn bounds(polygon: &[DVec3]) -> Rect<f64> {
    let mut low = DVec2::INFINITY;
    let mut high = DVec2::NEG_INFINITY;
    for point in polygon {
        let flat = point.truncate() / point.z;
        if !flat.is_finite() {
            return Rect::ZERO;
        }
        low = low.min(flat);
        high = high.max(flat);
    }
    if polygon.is_empty() {
        Rect::ZERO
    } else {
        Rect::from_ltrb(low.x, low.y, high.x, high.y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card of the layer's own space turned `degrees` about Y under a
    /// camera `distance` away, as `Transform3d` composes it about the origin.
    fn turned(degrees: f64, distance: f64) -> Homography {
        let (sin, cos) = degrees.to_radians().sin_cos();
        // x' = x cos, z = -x sin (the right edge turns away), w = 1 - z / d.
        Homography::try_new(DMat3::from_cols(
            DVec3::new(cos, 0.0, sin / distance),
            DVec3::new(0.0, 1.0, 0.0),
            DVec3::new(0.0, 0.0, 1.0),
        ))
        .expect("a turn under a camera is a homography")
    }

    #[test]
    fn a_turned_card_shows_its_far_edge_shorter() {
        let map = turned(55.0, 800.0);
        let near = map
            .map_to_output(DVec2::new(-100.0, 50.0))
            .expect("in front");
        let far = map
            .map_to_output(DVec2::new(100.0, 50.0))
            .expect("in front");
        assert!(near.y > far.y, "near {near:?}, far {far:?}");
        let bounds = map.output_bounds(Rect::from_ltrb(-100.0, -50.0, 100.0, 50.0));
        assert!((bounds.left() - near.x).abs() < 1e-9);
        assert!((bounds.right() - far.x).abs() < 1e-9);
        assert!((bounds.bottom() - near.y).abs() < 1e-9);
    }

    #[test]
    fn a_rect_crossing_the_camera_plane_is_cut_there() {
        // The card's left part lies at x < -d / sin, behind the camera.
        let map = turned(80.0, 100.0);
        let behind = 100.0 / 80.0_f64.to_radians().sin();
        let bounds = map.output_bounds(Rect::from_ltrb(-2.0 * behind, -50.0, 50.0, 50.0));
        assert!(bounds.is_finite());
        assert!(!bounds.is_empty());
        let input = map.input_bounds(Rect::from_ltrb(-400.0, -300.0, 400.0, 300.0));
        assert!(input.is_finite());
        assert!(
            input.left() > -behind,
            "{input:?} reaches behind the camera"
        );
    }

    #[test]
    fn a_rect_wholly_behind_the_camera_shows_nothing() {
        let map = turned(80.0, 100.0);
        let behind = 100.0 / 80.0_f64.to_radians().sin();
        let bounds = map.output_bounds(Rect::from_ltrb(-behind - 90.0, -50.0, -behind - 1.0, 50.0));
        assert!(bounds.is_empty());
    }

    #[test]
    fn the_largest_scale_is_where_the_card_nears_the_camera() {
        let map = turned(55.0, 800.0);
        let near_corner = map
            .map_to_output(DVec2::new(-100.0, -50.0))
            .expect("in front");
        let far_corner = map
            .map_to_output(DVec2::new(100.0, -50.0))
            .expect("in front");
        let at = Rect::from_ltrb(near_corner.x, -1.0, near_corner.x + 1.0, 1.0);
        let near = map.shown_part(at, None).expect("shown").largest_scale;
        let at = Rect::from_ltrb(far_corner.x - 1.0, -1.0, far_corner.x, 1.0);
        let far = map.shown_part(at, None).expect("shown").largest_scale;
        assert!(near > 1.0 && near > far, "near {near}, far {far}");
    }

    #[test]
    fn a_plane_folded_onto_a_line_is_no_homography() {
        // A card seen exactly edge on: every x lands on one vertical line.
        let folded = DMat3::from_cols(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(0.0, 1.0, 0.0),
            DVec3::new(0.0, 0.0, 1.0),
        );
        assert!(Homography::try_new(folded).is_none());
    }
}
