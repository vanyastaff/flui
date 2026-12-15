//! A rounded rectangle's elliptical corners are drawn as ellipse quarters by
//! the instanced route, under any affine.

use super::*;
use flui_foundation::geometry::{Offset, Point, RRect, Radius};
use flui_painting::{
    paint::{Paint, Path},
    styling::Color,
};

/// The side of the square target every row draws into.
const SIZE: u32 = 200;

/// The box every row rounds, in its local units.
const BOX: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 88.0, 64.0);

/// Where a row stands its box: `device = T(before) * R(angle) * S(scale) * T(after) * local`,
/// the painter's operations in that order.
struct Placement {
    before: (f64, f64),
    angle: f32,
    scale: (f32, f32),
    after: (f64, f64),
}

impl Placement {
    fn apply(&self, painter: &mut FramePainter) {
        painter.translate(Offset::new(self.before.0, self.before.1));
        painter.rotate(self.angle);
        painter.scale(self.scale.0, self.scale.1);
        painter.translate(Offset::new(self.after.0, self.after.1));
    }

    fn to_device(&self) -> glam::DAffine2 {
        glam::DAffine2::from_translation(glam::dvec2(self.before.0, self.before.1))
            * glam::DAffine2::from_angle(f64::from(self.angle))
            * glam::DAffine2::from_scale(glam::dvec2(
                f64::from(self.scale.0),
                f64::from(self.scale.1),
            ))
            * glam::DAffine2::from_translation(glam::dvec2(self.after.0, self.after.1))
    }
}

/// Whether the rounded rectangle covers every point within `radius` device
/// pixels of `center` (`Some(true)`), none of them (`Some(false)`), or some.
fn firm(shape: &RRect, to_local: glam::DAffine2, center: glam::DVec2, radius: f64) -> Option<bool> {
    let mut seen = None;
    for step in 0..=16 {
        let offset = if step == 16 {
            glam::DVec2::ZERO
        } else {
            let theta = f64::from(step) * std::f64::consts::TAU / 16.0;
            glam::dvec2(theta.cos(), theta.sin()) * radius
        };
        let local = to_local.transform_point2(center + offset);
        let inside = shape.contains(Point::new(local.x, local.y));
        match seen {
            None => seen = Some(inside),
            Some(previous) if previous != inside => return None,
            Some(_) => {}
        }
    }
    seen
}

/// Whether `local` lies in the radius box of a corner of `shape` that is an
/// ellipse with two different semi-axes.
fn in_elliptical_corner(shape: &RRect, local: glam::DVec2) -> bool {
    let shape = shape.normalized();
    let (left, top, right, bottom) = (shape.left(), shape.top(), shape.right(), shape.bottom());
    [
        (
            shape.top_left,
            local.x < left + shape.top_left.x,
            local.y < top + shape.top_left.y,
        ),
        (
            shape.top_right,
            local.x > right - shape.top_right.x,
            local.y < top + shape.top_right.y,
        ),
        (
            shape.bottom_right,
            local.x > right - shape.bottom_right.x,
            local.y > bottom - shape.bottom_right.y,
        ),
        (
            shape.bottom_left,
            local.x < left + shape.bottom_left.x,
            local.y > bottom - shape.bottom_left.y,
        ),
    ]
    .into_iter()
    .any(|(radius, in_x, in_y)| {
        in_x && in_y && radius.x > 0.0 && radius.y > 0.0 && radius.x != radius.y
    })
}

/// Four independent elliptical corners, a square one among them, are drawn
/// as ellipse quarters by `EllipticalRectInstance` under the grid, a
/// rotation, a non-uniform scale and a uniform one, and a degenerate corner
/// (`ry = 0`) and radii longer than the sides are drawn as `RRect::contains`
/// reads them: the corner square, the radii fitted. Every pixel at least
/// 1.5 device pixels from the true outline has the true coverage, enough of
/// them lie between the true ellipse and the circle of the corner's longer
/// radius that the old route fails, and a pixel whose centre is within 0.1
/// pixel of an elliptical arc is half covered.
///
/// Red-check: with each corner drawn as the circle of its longer radius, the
/// pixels between that circle and the ellipse take the circle's coverage; with
/// `draw_path` sending elliptical corners to the path route, its row records
/// no `EllipticalRectInstance`.
#[test]
fn elliptical_corners_are_ellipse_quarters_under_any_affine() {
    let four = [
        Radius::elliptical(30.0, 10.0),
        Radius::elliptical(8.0, 24.0),
        Radius::circular(16.0),
        Radius::ZERO,
    ];
    // Fitted by 0.8 (the top and right sides), the top left is `(56, 0)`,
    // a square corner.
    let degenerate = [
        Radius::elliptical(70.0, 0.0),
        Radius::elliptical(40.0, 50.0),
        Radius::circular(30.0),
        Radius::elliptical(10.0, 20.0),
    ];
    let on_grid = Placement {
        before: (20.0, 32.0),
        angle: 0.0,
        scale: (1.0, 1.0),
        after: (0.0, 0.0),
    };
    let rows = [
        ("axis-aligned", four, on_grid, false),
        (
            "axis-aligned, through its path",
            four,
            Placement {
                before: (20.0, 32.0),
                angle: 0.0,
                scale: (1.0, 1.0),
                after: (0.0, 0.0),
            },
            true,
        ),
        (
            "rotated by 30 degrees",
            four,
            Placement {
                before: (100.0, 100.0),
                angle: 30.0_f32.to_radians(),
                scale: (1.0, 1.0),
                after: (-44.0, -32.0),
            },
            false,
        ),
        (
            "scaled by (2, 0.5)",
            four,
            Placement {
                before: (12.0, 48.0),
                angle: 0.0,
                scale: (2.0, 0.5),
                after: (0.0, 0.0),
            },
            false,
        ),
        (
            "degenerate and too long, scaled by 1.5",
            degenerate,
            Placement {
                before: (16.0, 40.0),
                angle: 0.0,
                scale: (1.5, 1.5),
                after: (0.0, 0.0),
            },
            false,
        ),
    ];
    let (device, queue) = test_device_and_queue();
    for (row, corners, placement, through_path) in rows {
        let [top_left, top_right, bottom_right, bottom_left] = corners;
        let rrect =
            RRect::from_rect_and_corners(BOX, top_left, top_right, bottom_right, bottom_left);
        // The old route: each corner the circle of its longer radius, no
        // longer than half the shorter side.
        let half = BOX.width().min(BOX.height()) * 0.5;
        let fitted = rrect.normalized();
        let circle = |radius: Radius<f64>| Radius::circular(radius.x.max(radius.y).min(half));
        let old = RRect::from_rect_and_corners(
            BOX,
            circle(fitted.top_left),
            circle(fitted.top_right),
            circle(fitted.bottom_right),
            circle(fitted.bottom_left),
        );

        let mut counts = None;
        let pixels = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            placement.apply(painter);
            let paint = Paint::fill(Color::WHITE);
            if through_path {
                painter.draw_path(&Path::from_rrect(rrect), &paint);
            } else {
                painter.draw_rrect(rrect, &paint);
            }
            counts = Some(painter.current_rounded_box_counts());
        });
        assert_eq!(
            counts,
            Some((0, 1, 0)),
            "{row}: one EllipticalRectInstance, no RectInstance and no tessellated vertex"
        );

        let to_local = placement.to_device().inverse();
        let (mut decided, mut edge) = (0, 0);
        for y in 0..SIZE {
            for x in 0..SIZE {
                let center = glam::dvec2(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let coverage = pixel_at(&pixels, SIZE, x, y)[0];
                match firm(&rrect, to_local, center, 1.5) {
                    Some(inside) => {
                        assert!(
                            if inside {
                                coverage >= 240
                            } else {
                                coverage <= 15
                            },
                            "{row}: pixel ({x}, {y}) is {} the outline by 1.5 px, coverage {coverage}",
                            if inside { "inside" } else { "outside" },
                        );
                        if firm(&old, to_local, center, 2.0) == Some(!inside)
                            && firm(&rrect, to_local, center, 2.0) == Some(inside)
                        {
                            decided += 1;
                        }
                    }
                    None => {
                        if firm(&rrect, to_local, center, 0.1).is_none()
                            && in_elliptical_corner(&rrect, to_local.transform_point2(center))
                        {
                            edge += 1;
                            assert!(
                                (77..=178).contains(&coverage),
                                "{row}: pixel ({x}, {y}) on an elliptical arc, coverage {coverage}"
                            );
                        }
                    }
                }
            }
        }
        assert!(
            decided >= 8,
            "{row}: {decided} pixels lie 2 px inside one of the ellipse and the circle and 2 px outside the other"
        );
        assert!(
            edge >= 1,
            "{row}: no pixel centre within 0.1 px of an elliptical arc"
        );
    }
}
