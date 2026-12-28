//! How a [`BoxShadow`] records itself: the silhouette it casts outside its box, and the band it
//! casts inside a padding box. Each is one [`DrawOp::BoxShadow`](crate::DrawOp::BoxShadow) at the
//! authored offset and colour, blurred by [`BlurSigma::from_blur_radius`], or the plain circle a
//! circle's shadow is without a blur.

use flui_foundation::geometry::{Circle, RRect, Radius, Rect};

use crate::canvas::Canvas;
use crate::display_list::{BlurSigma, BoxShadowSide, EdgePlacement};
use crate::paint::Paint;
use crate::styling::BoxShadow;

/// The shape a shadow is cast from.
#[derive(Clone, Copy)]
pub(super) enum CastShape {
    /// A box, square or rounded.
    RRect(RRect),
    /// A [`BoxShape::Circle`](crate::BoxShape::Circle).
    Circle(Circle<f64>),
}

impl CastShape {
    fn rrect(self) -> RRect {
        match self {
            Self::RRect(rrect) => rrect,
            Self::Circle(circle) => circle_rrect(circle),
        }
    }
}

/// Records the shadow a box casts outside itself from `shape`, the box's shape with the
/// shadow's spread already applied.
///
/// The whole silhouette is drawn, the part under the box included, so a translucent fill shows
/// it: Flutter's rule, where CSS cuts the shadow out of the border box.
pub(super) fn paint_outer_shadow(canvas: &mut Canvas, shape: CastShape, shadow: &BoxShadow) {
    cast(canvas, shape, BoxShadowSide::Outer, shadow);
}

/// Records the shadow cast inside `padding_box`, the box's shape inside its border
/// (CSS Backgrounds 3 §7.1.1).
///
/// `cut` is where the fill of the box has its edge, so that the shadow ends with it.
pub(super) fn paint_inset_shadow(
    canvas: &mut Canvas,
    padding_box: RRect,
    cut: EdgePlacement,
    shadow: &BoxShadow,
) {
    let side = BoxShadowSide::Inset {
        spread: shadow.spread_radius,
        cut,
    };
    cast(canvas, CastShape::RRect(padding_box), side, shadow);
}

/// Records `shadow` on `side` of `shape`. A finite shadow of a shape without area casts nothing;
/// one with a value that is not finite reaches the canvas, which refuses and counts it.
///
/// The outer shadow of a circle without a blur is recorded as the circle it is. A renderer fits
/// the edges of a box to the device grid, a sharp shadow's with it, and draws a circle where it
/// stands (ADR-0425 §4): the shadow of a circle keeps the centre of the circle over it.
fn cast(canvas: &mut Canvas, shape: CastShape, side: BoxShadowSide, shadow: &BoxShadow) {
    let Some(sigma) = BlurSigma::from_blur_radius(shadow.blur_radius) else {
        canvas.refuse_non_finite_draw();
        return;
    };
    let silhouette = shape.rrect();
    let bounds = silhouette.rect;
    let finite =
        bounds.is_finite() && shadow.offset.is_finite() && shadow.spread_radius.is_finite();
    if finite && !(bounds.width() > 0.0 && bounds.height() > 0.0) {
        return;
    }
    if finite
        && let CastShape::Circle(circle) = shape
        && side == BoxShadowSide::Outer
        && sigma == BlurSigma::ZERO
    {
        canvas.draw_circle(
            circle.center + shadow.offset,
            circle.radius,
            &Paint::fill(shadow.color),
        );
        return;
    }
    canvas.draw_shadow_of(silhouette, side, shadow.offset, sigma, shadow.color);
}

/// `circle` as the rounded square of its bounds.
pub(super) fn circle_rrect(circle: Circle<f64>) -> RRect {
    let diameter = circle.radius * 2.0;
    let bounds = Rect::from_xywh(
        circle.center.x - circle.radius,
        circle.center.y - circle.radius,
        diameter,
        diameter,
    );
    RRect::from_rect_circular(bounds, circle.radius)
}

/// `shape`, its radii already fitted to it, moved outward by `spread`, each corner the
/// outset-adjusted border radius of CSS Backgrounds 3
/// (`w3c/csswg-drafts@59cadb25386f css-backgrounds-3/Overview.bs:2510-2518`, for a shadow
/// `:3618`). A negative spread moves the edges and the radii inward, a radius to zero at least.
///
/// Unlike [`RRect::inflate`], whose square corner becomes one of radius `spread`: a border's ring
/// needs edges a constant distance apart, a shadow the shape of its box.
pub(super) fn shadow_outset(shape: &RRect, spread: f64) -> RRect {
    // An inverted rect (its min past its max) casts the shadow of the box it spans.
    let bounds = if shape.rect.is_finite() {
        Rect::from_points(shape.rect.min, shape.rect.max)
    } else {
        shape.rect
    };
    let corner = |radius: Radius<f64>| outset_radius(radius, bounds, spread);
    RRect::from_rect_and_corners(
        bounds.inflate(spread, spread),
        corner(shape.top_left),
        corner(shape.top_right),
        corner(shape.bottom_right),
        corner(shape.bottom_left),
    )
}

/// The corner `radius` of `edge` once the edge is moved out by `spread`.
///
/// A corner wider than the spread grows by the spread, and so does one that reaches the middle of
/// both its sides, so a round box casts a round shadow. A smaller one grows by less the smaller it
/// is against the spread and against its box, and a square corner stays square.
fn outset_radius(radius: Radius<f64>, edge: Rect<f64>, spread: f64) -> Radius<f64> {
    // The share of its half side the corner takes, on the axis it takes less of.
    let coverage = 2.0 * (radius.x / edge.width()).min(radius.y / edge.height());
    let grown = |radius: f64| {
        if radius <= 0.0 {
            0.0
        } else if spread <= 0.0 {
            let moved = radius + spread;
            // `f64::max` would hide a radius or a spread that is not a number from the canvas.
            if moved < 0.0 { 0.0 } else { moved }
        } else if radius > spread || coverage > 1.0 {
            radius + spread
        } else {
            let short = (1.0 - radius / spread).powi(3) * (1.0 - coverage.powi(3));
            radius + spread * (1.0 - short)
        }
    };
    Radius::new(grown(radius.x), grown(radius.y))
}
