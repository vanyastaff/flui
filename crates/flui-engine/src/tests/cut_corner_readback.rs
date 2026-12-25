//! GPU readback of holes with a corner longer than a side of them, which cuts its arc:
//! the hole of a border on corners as tall as its box, and the inset shadow under it.

use flui_foundation::geometry::{Offset, RRect, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    BlurSigma, Canvas,
    paint::Paint,
    styling::{
        Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color,
        DecorationPaintOptions,
    },
};

const WIDTH: u32 = 140;
const HEIGHT: u32 = 80;
/// The box each case is a border or a shadow of.
const BOX: [f64; 4] = [20.0, 20.0, 120.0, 60.0];
/// Samples of a pixel along one axis.
const SAMPLES: u32 = 16;

/// A box cut by the ellipse of each corner, wherever its centre lies.
#[derive(Clone, Copy, Debug)]
struct Cut {
    /// `[left, top, right, bottom]`.
    edges: [f64; 4],
    /// The semi-axes `[top left, top right, bottom right, bottom left]`.
    corners: [[f64; 2]; 4],
}

impl Cut {
    /// What a band of `sides`, `[left, top, right, bottom]`, leaves of the shape.
    fn within(self, sides: [f64; 4]) -> Self {
        let [left, top, right, bottom] = sides;
        let [x0, y0, x1, y1] = self.edges;
        let [top_left, top_right, bottom_right, bottom_left] = self.corners;
        let less =
            |[x, y]: [f64; 2], across: f64, down: f64| [(x - across).max(0.0), (y - down).max(0.0)];
        Self {
            edges: [x0 + left, y0 + top, x1 - right, y1 - bottom],
            corners: [
                less(top_left, left, top),
                less(top_right, right, top),
                less(bottom_right, right, bottom),
                less(bottom_left, left, bottom),
            ],
        }
    }

    fn rrect(self) -> RRect {
        let [left, top, right, bottom] = self.edges;
        let [a, b, c, d] = self.corners.map(|[x, y]| Radius::elliptical(x, y));
        RRect::from_rect_and_corners(Rect::from_ltrb(left, top, right, bottom), a, b, c, d)
    }

    fn contains(self, x: f64, y: f64) -> bool {
        let [left, top, right, bottom] = self.edges;
        let from = [
            [x - left, y - top],
            [right - x, y - top],
            [right - x, bottom - y],
            [x - left, bottom - y],
        ];
        (left..=right).contains(&x)
            && (top..=bottom).contains(&y)
            && from
                .into_iter()
                .zip(self.corners)
                .all(|([x, y], [rx, ry])| {
                    let is_past = x >= rx || y >= ry;
                    is_past || (1.0 - x / rx).hypot(1.0 - y / ry) <= 1.0
                })
    }

    /// The part of the pixel at `(column, row)` inside, drawn as `placement` says.
    fn coverage(self, placement: Placement, column: u32, row: u32) -> f64 {
        let at = |pixel: u32, sample: u32| {
            f64::from(pixel) + (f64::from(sample) + 0.5) / f64::from(SAMPLES)
        };
        let inside = (0..SAMPLES * SAMPLES)
            .filter(|sample| {
                let (x, y) =
                    placement.local(at(column, sample % SAMPLES), at(row, sample / SAMPLES));
                self.contains(x, y)
            })
            .count();
        inside as f64 / f64::from(SAMPLES * SAMPLES)
    }
}

/// A turn and a scale of each axis about the middle of `BOX`.
#[derive(Clone, Copy, Debug)]
struct Placement {
    angle: f64,
    scale: (f64, f64),
}

const UPRIGHT: Placement = Placement {
    angle: 0.0,
    scale: (1.0, 1.0),
};

impl Placement {
    const MIDDLE: (f64, f64) = (70.0, 40.0);

    fn apply(self, canvas: &mut Canvas) {
        let (x, y) = Self::MIDDLE;
        canvas.translate(x, y);
        canvas.rotate(self.angle);
        canvas.scale(self.scale.0, self.scale.1);
        canvas.translate(-x, -y);
    }

    /// The point of the shape drawn at `(x, y)`.
    fn local(self, x: f64, y: f64) -> (f64, f64) {
        let (across, down) = (x - Self::MIDDLE.0, y - Self::MIDDLE.1);
        let (sin, cos) = self.angle.sin_cos();
        (
            (across * cos + down * sin) / self.scale.0 + Self::MIDDLE.0,
            (down * cos - across * sin) / self.scale.1 + Self::MIDDLE.1,
        )
    }
}

/// The boxes and the sides of their borders. A radius of each takes a whole side of its box
/// beside a square corner.
fn cases() -> [(&'static str, Cut, [f64; 4]); 6] {
    let shape = |corners| Cut {
        edges: BOX,
        corners,
    };
    let (round, square) = ([40.0, 40.0], [0.0, 0.0]);
    let tab = shape([round, round, square, square]);
    [
        ("a tab", tab, [2.0; 4]),
        ("a tab, thick below", tab, [2.0, 2.0, 2.0, 20.0]),
        ("a leaf", shape([round, square, round, square]), [3.0; 4]),
        (
            "an elliptical corner",
            shape([[70.0, 40.0], square, square, square]),
            [4.0, 2.0, 4.0, 12.0],
        ),
        (
            "a small corner across the box",
            shape([round, square, [20.0, 12.0], square]),
            [2.0, 2.0, 2.0, 8.0],
        ),
        // The arc is longer than the hole in both directions, and leaves some rows of it empty.
        (
            "a corner of the whole box",
            shape([[100.0, 40.0], square, square, square]),
            [2.0, 2.0, 60.0, 20.0],
        ),
    ]
}

/// The red of each pixel of what `draw` paints over black, 0 to 1.
fn render(
    renderer: &crate::headless::HeadlessRenderer,
    draw: impl FnOnce(&mut Canvas),
) -> Vec<f64> {
    let mut canvas = Canvas::new();
    let whole = Rect::from_ltrb(0.0, 0.0, f64::from(WIDTH), f64::from(HEIGHT));
    canvas.draw_rect(whole, &Paint::fill(Color::BLACK));
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (WIDTH, HEIGHT))
        .expect("render")
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| f64::from(pixel[0]) / 255.0)
        .collect()
}

/// Asserts that no pixel of `drawn` is further than `most` from `expected`.
fn assert_near(label: &str, drawn: &[f64], most: f64, expected: impl Fn(u32, u32) -> Option<f64>) {
    let mut worst = (0.0, 0, 0, 0.0, 0.0);
    for row in 0..HEIGHT {
        for column in 0..WIDTH {
            let got = drawn[(row * WIDTH + column) as usize];
            let Some(want) = expected(column, row) else {
                continue;
            };
            if (got - want).abs() > worst.0 {
                worst = ((got - want).abs(), column, row, got, want);
            }
        }
    }
    let (off, column, row, got, want) = worst;
    assert!(
        off <= most,
        "{label}: pixel ({column}, {row}) is {got:.3}, not {want:.3}"
    );
}

/// A border is the box less the hole its sides leave, whose arcs keep the outer radii less the
/// border though the hole is not as tall as they are.
#[test]
fn a_border_keeps_its_width_in_a_corner_as_tall_as_its_box() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let turned = Placement {
        angle: 0.2,
        scale: (1.0, 1.0),
    };
    let stretched = Placement {
        angle: 0.1,
        scale: (1.2, 0.8),
    };
    // Off the grid the pixel at a square corner, or where a side cuts an arc, is covered as by the
    // nearest edge alone: half where a quarter of it is inside.
    for (placement, most) in [(UPRIGHT, 0.2), (turned, 0.3), (stretched, 0.3)] {
        for (label, outer, sides) in cases() {
            let hole = outer.within(sides);
            let drawn = render(&renderer, |canvas| {
                placement.apply(canvas);
                canvas.draw_drrect(outer.rrect(), hole.rrect(), &Paint::fill(Color::WHITE));
            });
            assert_near(
                &format!("{label}, {placement:?}"),
                &drawn,
                most,
                |column, row| {
                    let covered = |shape: Cut| shape.coverage(placement, column, row);
                    Some(covered(outer) - covered(hole))
                },
            );
        }
    }
}

/// A hole a pixel long whose corner cuts most of it takes no more than itself from the box: the
/// box is as opaque there as beside it.
#[test]
fn a_hole_of_a_pixel_that_its_corner_cuts_leaves_the_colour_of_its_box() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let square = [0.0, 0.0];
    let [left, top, right, bottom] = BOX;
    // The second is the same box, drawn a third as tall and stretched back.
    for down in [1.0, 3.0] {
        let outer = Cut {
            edges: [left, top / down, right, bottom / down],
            corners: [[100.0, 40.0 / down], square, square, square],
        };
        let hole = outer.within([97.0, 37.0 / down, 2.0, 2.0 / down]);
        let drawn = render(&renderer, |canvas| {
            canvas.scale(1.0, down);
            let paint = Paint::fill(Color::rgba(255, 255, 255, 128));
            canvas.draw_drrect(outer.rrect(), hole.rrect(), &paint);
        });
        let at = |column: u32, row: u32| drawn[(row * WIDTH + column) as usize];
        let (in_hole, beside) = (at(117, 57), at(112, 50));
        assert!(
            (0.4..0.6).contains(&beside) && in_hole <= beside + 0.01 && in_hole > 0.35,
            "stretched {down} times, the hole is {in_hole}, the box beside it {beside}"
        );
    }
}

/// A box the grid shortens has its corner shortened with it, and the corner of its hole as much:
/// a side without a border has none in the corner either.
#[test]
fn a_corner_the_grid_shortens_has_no_border_a_side_does_not_have() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let square = [0.0, 0.0];
    let outer = Cut {
        edges: [20.0, 20.0, 120.0, 60.4],
        corners: [[40.4, 40.4], square, square, square],
    };
    let hole = outer.within([0.0, 0.0, 0.0, 4.4]);
    let drawn = render(&renderer, |canvas| {
        canvas.draw_drrect(outer.rrect(), hole.rrect(), &Paint::fill(Color::WHITE));
    });
    let row_of = |at: usize| at / WIDTH as usize;
    let above = drawn.iter().enumerate().filter(|&(at, _)| row_of(at) < 55);
    let most = above.fold(0.0_f64, |most, (_, &red)| most.max(red));
    assert!(most < 0.05, "{most} above the border");
    let below = drawn[(58 * WIDTH + 100) as usize];
    assert!(below > 0.95, "the border itself is {below}");
}

/// A shadow inside a border is cast by the hole of the border: sharp, it is that hole less the
/// one the spread leaves of it; blurred, what the blurred hole does not light.
#[test]
fn an_inset_shadow_follows_a_corner_longer_than_its_side() {
    const SIGMA: f64 = 3.0;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for (label, outer, sides) in cases() {
        let silhouette = outer.within(sides);
        for spread in [-1.0, 1.0, 4.0] {
            let hole = silhouette.within([spread; 4]);
            let cast = |blur_radius: f64| {
                render(&renderer, |canvas| {
                    decoration(outer, sides, spread, blur_radius).paint(
                        canvas,
                        Rect::from_ltrb(BOX[0], BOX[1], BOX[2], BOX[3]),
                        flui_foundation::geometry::DevicePixelRatio::ONE,
                        DecorationPaintOptions::default(),
                    );
                })
            };
            // One pixel past the silhouette the hole of a negative spread is not seen.
            let covered = |shape: Cut, column, row| shape.coverage(UPRIGHT, column, row);
            assert_near(
                &format!("{label}, sharp, spread {spread}"),
                &cast(0.0),
                0.2,
                |column, row| {
                    let left = covered(silhouette, column, row) - covered(hole, column, row);
                    Some(left.max(0.0))
                },
            );

            let lit: Vec<f64> = (0..HEIGHT * WIDTH)
                .map(|at| covered(hole, at % WIDTH, at / WIDTH))
                .collect();
            let blurred = blur(&lit, SIGMA);
            assert_near(
                &format!("{label}, blurred, spread {spread}"),
                &cast(radius_of(SIGMA)),
                0.05,
                |column, row| {
                    (covered(silhouette, column, row) >= 1.0)
                        .then(|| 1.0 - blurred[(row * WIDTH + column) as usize])
                },
            );
        }
    }
}

/// `outer` with a border of `sides` no one sees over a white inset shadow.
fn decoration(outer: Cut, sides: [f64; 4], spread: f64, blur_radius: f64) -> BoxDecoration {
    let side = |width: f64| BorderSide::new(Color::TRANSPARENT, width, BorderStyle::Solid);
    let [left, top, right, bottom] = sides.map(|width| Some(side(width)));
    let [a, b, c, d] = outer.corners.map(|[x, y]| Radius::elliptical(x, y));
    BoxDecoration::default()
        .set_border(Some(Border {
            top,
            right,
            bottom,
            left,
        }))
        .set_border_radius(Some(BorderRadius {
            top_left: a,
            top_right: b,
            bottom_right: c,
            bottom_left: d,
        }))
        .set_box_shadow(Some(vec![BoxShadow {
            color: Color::WHITE,
            offset: Offset::ZERO,
            blur_radius,
            spread_radius: spread,
            inset: true,
        }]))
}

/// The blur radius whose sigma is `sigma`.
fn radius_of(sigma: f64) -> f64 {
    let at = |radius: f64| {
        let blur = BlurSigma::from_blur_radius(radius).expect("a finite radius");
        f64::from(blur.get())
    };
    // From two radii, since the sigma of a radius is a line.
    let (one, two) = (at(10.0), at(20.0));
    10.0 + (sigma - one) * 10.0 / (two - one)
}

/// `image` under a Gaussian of `sigma`, one axis at a time.
fn blur(image: &[f64], sigma: f64) -> Vec<f64> {
    let reach = (sigma * 5.0).ceil() as i64;
    let weights: Vec<f64> = (-reach..=reach)
        .map(|at| (-0.5 * (at as f64 / sigma).powi(2)).exp())
        .collect();
    let total: f64 = weights.iter().sum();
    let along = |image: &[f64], across: bool| -> Vec<f64> {
        (0..i64::from(HEIGHT))
            .flat_map(|row| (0..i64::from(WIDTH)).map(move |column| (column, row)))
            .map(|(column, row)| {
                (-reach..=reach)
                    .zip(&weights)
                    .map(|(by, weight)| {
                        let (x, y) = if across {
                            (column + by, row)
                        } else {
                            (column, row + by)
                        };
                        let is_in = (0..i64::from(WIDTH)).contains(&x)
                            && (0..i64::from(HEIGHT)).contains(&y);
                        if is_in {
                            weight * image[(y * i64::from(WIDTH) + x) as usize]
                        } else {
                            0.0
                        }
                    })
                    .sum::<f64>()
                    / total
            })
            .collect()
    };
    along(&along(image, true), false)
}
