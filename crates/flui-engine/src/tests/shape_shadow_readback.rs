//! GPU readback of the blur `shadow.wgsl` draws for a rectangle, a rounded
//! rectangle, a rounded superellipse and an oval (ADR-0427 §5), against the
//! convolution of each shape with a Gaussian computed here.

use std::f64::consts::{FRAC_PI_2, PI, SQRT_2};

use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlurStyle, MaskFilter, Paint},
    styling::Color,
};

const SIDE: u32 = 128;
/// The centre of every shape: on a pixel corner, so a quarter turn about it
/// maps pixel centres onto pixel centres.
const CENTRE: f64 = 64.0;
/// Levels of 255 a pixel may differ from the convolution. ADR-0427 §5's
/// approximation is within 7.3 levels of it on these shapes (the card's
/// rounded corner is the farthest), and the output rounds once to 8 bits.
const TOLERANCE: f64 = 9.0;
/// Levels of 255 a quarter turn may move a pixel: the turned shape reaches
/// the same formula through a rotated frame, which rounds differently in
/// `f32`.
const TURN_TOLERANCE: i32 = 1;

/// `erf` to 1.2e-7 (Numerical Recipes' `erfcc`), far below one level of 255.
fn erf(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let tail = t
        * (-z * z - 1.265_512_23
            + t * (1.000_023_68
                + t * (0.374_091_96
                    + t * (0.096_784_18
                        + t * (-0.186_288_06
                            + t * (0.278_868_07
                                + t * (-1.135_203_98
                                    + t * (1.488_515_87
                                        + t * (-0.822_152_23 + t * 0.170_872_77)))))))))
            .exp();
    if x >= 0.0 { 1.0 - tail } else { tail - 1.0 }
}

/// The standard normal distribution function.
fn normal_cdf(z: f64) -> f64 {
    f64::midpoint(1.0, erf(z / SQRT_2))
}

/// The corner every corner of a shape drawn here has.
#[derive(Clone, Copy, Debug)]
enum Corner {
    Sharp,
    Circular(f64),
    /// Semi-axes along x and y; half the sides make an oval.
    Elliptical(f64, f64),
    /// A rounded superellipse corner: the quartic arc of ADR-0231.
    Superellipse(f64),
}

#[derive(Clone, Copy, Debug)]
struct Shape {
    width: f64,
    height: f64,
    corner: Corner,
}

impl Shape {
    const fn new(width: f64, height: f64, corner: Corner) -> Self {
        Self {
            width,
            height,
            corner,
        }
    }

    /// The same shape with its sides exchanged, which a quarter turn draws
    /// upright again.
    const fn transposed(self) -> Self {
        let corner = match self.corner {
            Corner::Elliptical(rx, ry) => Corner::Elliptical(ry, rx),
            other => other,
        };
        Self::new(self.height, self.width, corner)
    }

    /// The corner's semi-axes and whether its arc is quartic.
    const fn arc(self) -> (f64, f64, bool) {
        match self.corner {
            Corner::Sharp => (0.0, 0.0, false),
            Corner::Circular(r) => (r, r, false),
            Corner::Elliptical(rx, ry) => (rx, ry, false),
            Corner::Superellipse(r) => (r, r, true),
        }
    }

    /// The convolution of the shape, centred on the origin, with a Gaussian
    /// of `sigma`, at `(x, y)`: each row is exact along x, the rows of the
    /// straight part integrate in closed form and each corner band by
    /// Simpson's rule over `1 - along^4`, which leaves no singular slope where
    /// the arc meets the side.
    fn blurred_coverage(self, sigma: f64, x: f64, y: f64) -> f64 {
        let (half_w, half_h) = (self.width * 0.5, self.height * 0.5);
        let (rx, ry, quartic) = self.arc();
        let row = |half_extent: f64| {
            normal_cdf((half_extent - x) / sigma) - normal_cdf((-half_extent - x) / sigma)
        };
        let straight = half_h - ry;
        let mut coverage = row(half_w)
            * (normal_cdf((straight - y) / sigma) - normal_cdf((-straight - y) / sigma));
        if ry <= 0.0 {
            return coverage;
        }
        const STEPS: u32 = 64;
        let step = 1.0 / f64::from(STEPS);
        for side in [-1.0, 1.0] {
            let mut band = 0.0;
            for index in 0..=STEPS {
                let along = f64::from(index) * step;
                let into_band = 1.0 - along.powi(4);
                let reach = if quartic {
                    (1.0 - into_band.powi(4)).max(0.0).powf(0.25)
                } else {
                    (1.0 - into_band * into_band).max(0.0).sqrt()
                };
                let row_y = side * (straight + ry * into_band);
                let gaussian =
                    (-0.5 * ((row_y - y) / sigma).powi(2)).exp() / (sigma * (2.0 * PI).sqrt());
                let weight = match index {
                    0 | STEPS => 1.0,
                    odd if odd % 2 == 1 => 4.0,
                    _ => 2.0,
                };
                band +=
                    weight * gaussian * row(half_w - rx + rx * reach) * ry * 4.0 * along.powi(3);
            }
            coverage += band * step / 3.0;
        }
        coverage
    }

    /// Draws the shape centred on the canvas origin.
    fn draw(self, canvas: &mut Canvas, paint: &Paint) {
        let rect = Rect::from_xywh(
            -self.width * 0.5,
            -self.height * 0.5,
            self.width,
            self.height,
        );
        match self.corner {
            Corner::Sharp => canvas.draw_rect(rect, paint),
            Corner::Circular(r) => canvas.draw_rrect(RRect::from_rect_circular(rect, r), paint),
            Corner::Elliptical(rx, ry) if rx * 2.0 == self.width && ry * 2.0 == self.height => {
                canvas.draw_oval(rect, paint);
            }
            Corner::Elliptical(rx, ry) => {
                canvas.draw_rrect(RRect::from_rect_elliptical(rect, rx, ry), paint);
            }
            Corner::Superellipse(r) => canvas.draw_rsuperellipse(
                RSuperellipse::from_rect_and_radius(rect, Radius::circular(r)),
                paint,
            ),
        }
    }
}

/// The red channel of the shape in black, blurred by `sigma` through
/// `MaskFilter::blur(Normal)`, over white; `quarter_turns` of a quarter turn
/// about the centre.
fn render(shape: Shape, sigma: f64, quarter_turns: f64) -> Vec<u8> {
    let renderer = crate::tests::support::renderer_or_skip().expect("checked by the caller");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::WHITE),
    );
    canvas.translate(CENTRE, CENTRE);
    canvas.rotate(quarter_turns * FRAC_PI_2);
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
    shape.draw(
        &mut canvas,
        &Paint::fill(Color::BLACK).with_mask_filter(filter),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("render the blurred shape")
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect()
}

/// Every pixel of `red` farther than [`TOLERANCE`] from the convolution, as
/// `(x, y, drawn, convolution)`.
fn departures(red: &[u8], shape: Shape, sigma: f64) -> Vec<(usize, usize, u8, f64)> {
    let side = SIDE as usize;
    let mut far = Vec::new();
    for (index, &drawn) in red.iter().enumerate() {
        let (x, y) = (index % side, index / side);
        let (px, py) = (x as f64 + 0.5 - CENTRE, y as f64 + 0.5 - CENTRE);
        let expected = 255.0 * (1.0 - shape.blurred_coverage(sigma, px, py));
        if (f64::from(drawn) - expected).abs() > TOLERANCE {
            far.push((x, y, drawn, expected));
        }
    }
    far
}

/// A shape's blur is its coverage convolved with an isotropic Gaussian: a
/// 40 by 40 card at sigma 12 and a 10 by 10 chip at sigma 8, each as a
/// rectangle, a rounded rectangle and a rounded superellipse, a rectangle
/// whose sharp corners sit far apart (the corner is the product of its two
/// edges, a quarter), and an oval, are each within [`TOLERANCE`] of the
/// convolution at every pixel.
///
/// Red-check: the blur by the distance to the shape this replaced gives the
/// sharp corner half where the convolution gives a quarter (64 levels), the
/// chip's centre 0.73 where the convolution gives 0.22 (130 levels), and the
/// card's centre 0.95 against 0.82.
#[test]
fn shape_blurs_match_the_convolution_of_each_shape() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let cases = [
        (
            "card rectangle",
            Shape::new(40.0, 40.0, Corner::Sharp),
            12.0,
        ),
        (
            "card rounded rectangle",
            Shape::new(40.0, 40.0, Corner::Circular(8.0)),
            12.0,
        ),
        (
            "card superellipse",
            Shape::new(40.0, 40.0, Corner::Superellipse(8.0)),
            12.0,
        ),
        ("chip rectangle", Shape::new(10.0, 10.0, Corner::Sharp), 8.0),
        (
            "chip rounded rectangle",
            Shape::new(10.0, 10.0, Corner::Circular(3.0)),
            8.0,
        ),
        (
            "chip superellipse",
            Shape::new(10.0, 10.0, Corner::Superellipse(3.0)),
            8.0,
        ),
        ("sharp corners", Shape::new(60.0, 60.0, Corner::Sharp), 4.0),
        (
            "oval",
            Shape::new(48.0, 20.0, Corner::Elliptical(24.0, 10.0)),
            6.0,
        ),
    ];
    let mut failures = Vec::new();
    for (name, shape, sigma) in cases {
        let red = render(shape, sigma, 0.0);
        let far = departures(&red, shape, sigma);
        if !far.is_empty() {
            failures.push((name, far.len(), far[..far.len().min(4)].to_vec()));
        }
    }
    assert!(
        failures.is_empty(),
        "(shape, pixels past the tolerance, first (x, y, drawn, convolution)): {failures:?}"
    );

    let corner = Shape::new(60.0, 60.0, Corner::Sharp).blurred_coverage(4.0, 30.0, 30.0);
    assert!(
        (corner - 0.25).abs() < 1e-6,
        "precondition: the convolution gives a sharp corner the product of its two edges, {corner}"
    );
}

/// A quarter turn of a shape turns its shadow: a 48 by 20 rounded rectangle,
/// rounded superellipse and oval drawn upright match the same shapes drawn
/// 20 by 48 and turned, within [`TURN_TOLERANCE`], and both match the
/// convolution (flutter#192189, where Impeller's formula treats a box's width
/// and height apart).
///
/// Red-check: scale Levien's formula by the box's width instead of its long
/// side and the turned rounded rectangle moves; integrate the oval's rows
/// across its local y whatever its sides and the turned oval moves.
#[test]
fn a_quarter_turn_turns_the_shadow() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let sigma = 6.0;
    let side = SIDE as usize;
    for shape in [
        Shape::new(48.0, 20.0, Corner::Circular(6.0)),
        Shape::new(48.0, 20.0, Corner::Superellipse(6.0)),
        Shape::new(48.0, 20.0, Corner::Elliptical(24.0, 10.0)),
    ] {
        let upright = render(shape, sigma, 0.0);
        let turned = render(shape.transposed(), sigma, 1.0);
        let moved: Vec<(usize, usize, u8, u8)> = (0..side * side)
            .filter(|&index| {
                (i32::from(upright[index]) - i32::from(turned[index])).abs() > TURN_TOLERANCE
            })
            .map(|index| (index % side, index / side, upright[index], turned[index]))
            .collect();
        assert!(
            moved.is_empty(),
            "{shape:?}: {} pixels move under a quarter turn, first (x, y, upright, turned): {:?}",
            moved.len(),
            &moved[..moved.len().min(6)]
        );
        let far = departures(&upright, shape, sigma);
        assert!(
            far.is_empty(),
            "{shape:?}: {} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
        assert!(
            upright[side * 64 + 64] < 128,
            "precondition: the shape is drawn under its blur"
        );
    }
}
