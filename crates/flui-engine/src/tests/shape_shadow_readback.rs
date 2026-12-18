//! GPU readback of the blur `shadow.wgsl` draws for rectangles, rounded
//! rectangles with equal or unequal corners, rounded superellipses and ovals
//! (ADR-0479), and of an inset shadow's hole, against the convolution of each
//! shape with a Gaussian computed here; and of a shape's and a path's mask
//! blur drawn through a gradient (ADR-0455 §2), against the gradient times
//! that convolution.

use std::f64::consts::{FRAC_PI_2, PI, SQRT_2};

use flui_foundation::geometry::{Offset, RRect, RSuperellipse, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    BlurSigma, Canvas,
    paint::{BlurStyle, MaskFilter, Paint},
    styling::Color,
};

const SIDE: u32 = 128;
/// The centre of every shape: on a pixel corner, so a quarter turn about it
/// maps pixel centres onto pixel centres.
const CENTRE: f64 = 64.0;
/// Levels of 255 a pixel may differ from the convolution. The eight rows of
/// ADR-0479 §2 are within 4.7 levels of it on the shapes drawn here (the
/// 100 by 60 oval is the farthest), and the output rounds once to 8 bits.
const TOLERANCE: f64 = 6.0;
/// Levels of 255 a pixel may differ from the convolution under a shear of
/// 0.25: the frame of ADR-0479 §3 turns the shear's acute and obtuse corners
/// into right angles, by the figure that section gives for this shape and
/// shear, and the output rounds once to 8 bits.
const SHEAR_TOLERANCE: f64 = 12.0;
/// Levels of 255 a quarter turn may move a pixel: the turned shape reaches
/// the same rows through a rotated frame, which rounds differently in `f32`.
const TURN_TOLERANCE: i32 = 1;
/// Steps of the oracle's Simpson rule across a shape's height; doubling them
/// moves no pixel by a thousandth of a level.
const ORACLE_STEPS: u32 = 256;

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

/// A corner's semi-axes along x and y; zero on either is a sharp corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Corner {
    rx: f64,
    ry: f64,
}

const SHARP: Corner = Corner { rx: 0.0, ry: 0.0 };

const fn circular(radius: f64) -> Corner {
    Corner {
        rx: radius,
        ry: radius,
    }
}

const fn elliptical(rx: f64, ry: f64) -> Corner {
    Corner { rx, ry }
}

/// A box centred on the origin with its four corners `[tl, tr, br, bl]`;
/// `quartic` corners are the rounded superellipse's arc of ADR-0231.
#[derive(Clone, Copy, Debug)]
struct Shape {
    width: f64,
    height: f64,
    corners: [Corner; 4],
    quartic: bool,
}

impl Shape {
    const fn new(width: f64, height: f64, corner: Corner) -> Self {
        Self::corners(width, height, [corner; 4])
    }

    const fn corners(width: f64, height: f64, corners: [Corner; 4]) -> Self {
        Self {
            width,
            height,
            corners,
            quartic: false,
        }
    }

    const fn superellipse(width: f64, height: f64, radius: f64) -> Self {
        Self {
            quartic: true,
            ..Self::new(width, height, circular(radius))
        }
    }

    /// The shape a quarter turn draws as this one: a point `(x, y)` of it is
    /// `(y, -x)` of the result, so each corner moves one place round and
    /// exchanges its semi-axes.
    fn quarter_turned_back(self) -> Self {
        let [tl, tr, br, bl] = self.corners.map(|arc| elliptical(arc.ry, arc.rx));
        Self {
            width: self.height,
            height: self.width,
            corners: [tr, br, bl, tl],
            quartic: self.quartic,
        }
    }

    /// The shape under a per-axis scale.
    fn scaled(self, sx: f64, sy: f64) -> Self {
        Self {
            width: self.width * sx,
            height: self.height * sy,
            corners: self.corners.map(|arc| elliptical(arc.rx * sx, arc.ry * sy)),
            ..self
        }
    }

    /// How far a corner's arc lies inside its side on the row `from_edge` in
    /// from the corner's top or bottom edge.
    fn arc_inset(self, arc: Corner, from_edge: f64) -> f64 {
        if arc.rx <= 0.0 || arc.ry <= 0.0 || from_edge >= arc.ry {
            return 0.0;
        }
        let into_band = 1.0 - from_edge / arc.ry;
        let reach = if self.quartic {
            (1.0 - into_band.powi(4)).max(0.0).powf(0.25)
        } else {
            (1.0 - into_band * into_band).max(0.0).sqrt()
        };
        arc.rx * (1.0 - reach)
    }

    /// The right and the left half extent of the row at height `y`.
    fn row_extents(self, y: f64) -> (f64, f64) {
        let half_w = self.width * 0.5;
        let from_top = y + self.height * 0.5;
        let from_bottom = self.height * 0.5 - y;
        let [tl, tr, br, bl] = self.corners;
        let right = half_w
            - self
                .arc_inset(tr, from_top)
                .max(self.arc_inset(br, from_bottom));
        let left = half_w
            - self
                .arc_inset(tl, from_top)
                .max(self.arc_inset(bl, from_bottom));
        (right, left)
    }

    /// The convolution of the shape, each of whose rows at height `y` moves
    /// right by `shear * y`, with a Gaussian of `sigma`, at `(x, y)`. Each row
    /// is exact along x; the rows integrate by Simpson's rule under
    /// `y = -h + 2h (u - sin(2 pi u) / 2 pi)`, flat at both ends, which
    /// smooths an arc's vertical slope where it meets the top and the bottom.
    fn blurred_coverage(self, sigma: f64, shear: f64, x: f64, y: f64) -> f64 {
        let half_h = self.height * 0.5;
        let reach = self.width * 0.5 + shear.abs() * half_h + 6.0 * sigma;
        if (y.abs() > half_h + 6.0 * sigma) || x.abs() > reach {
            return 0.0;
        }
        let step = 1.0 / f64::from(ORACLE_STEPS);
        let mut sum = 0.0;
        for index in 0..=ORACLE_STEPS {
            let u = f64::from(index) * step;
            let row_y = -half_h + 2.0 * half_h * (u - (2.0 * PI * u).sin() / (2.0 * PI));
            let jacobian = 2.0 * half_h * (1.0 - (2.0 * PI * u).cos());
            let (right, left) = self.row_extents(row_y);
            let moved = shear * row_y;
            let row =
                normal_cdf((right + moved - x) / sigma) - normal_cdf((-left + moved - x) / sigma);
            let gaussian =
                (-0.5 * ((row_y - y) / sigma).powi(2)).exp() / (sigma * (2.0 * PI).sqrt());
            let weight = match index {
                0 | ORACLE_STEPS => 1.0,
                odd if odd % 2 == 1 => 4.0,
                _ => 2.0,
            };
            sum += weight * gaussian * row * jacobian;
        }
        sum * step / 3.0
    }

    /// Whether `(x, y)` lies inside the shape by at least `margin`.
    fn contains_by(self, margin: f64, x: f64, y: f64) -> bool {
        let inner = Self {
            width: self.width - 2.0 * margin,
            height: self.height - 2.0 * margin,
            corners: self.corners.map(|arc| {
                if arc.rx <= 0.0 || arc.ry <= 0.0 {
                    SHARP
                } else {
                    elliptical((arc.rx - margin).max(0.0), (arc.ry - margin).max(0.0))
                }
            }),
            ..self
        };
        if y.abs() > inner.height * 0.5 {
            return false;
        }
        let (right, left) = inner.row_extents(y);
        -left <= x && x <= right
    }

    fn rect(self) -> Rect {
        Rect::from_xywh(
            -self.width * 0.5,
            -self.height * 0.5,
            self.width,
            self.height,
        )
    }

    fn rrect(self) -> RRect {
        let [tl, tr, br, bl] = self.corners.map(|arc| Radius::elliptical(arc.rx, arc.ry));
        RRect::from_rect_and_corners(self.rect(), tl, tr, br, bl)
    }

    /// Draws the shape centred on the canvas origin.
    fn draw(self, canvas: &mut Canvas, paint: &Paint) {
        let rect = self.rect();
        let oval = elliptical(self.width * 0.5, self.height * 0.5);
        if self.quartic {
            let [arc, ..] = self.corners;
            canvas.draw_rsuperellipse(
                RSuperellipse::from_rect_and_radius(rect, Radius::elliptical(arc.rx, arc.ry)),
                paint,
            );
        } else if self.corners == [SHARP; 4] {
            canvas.draw_rect(rect, paint);
        } else if self.corners == [oval; 4] {
            canvas.draw_oval(rect, paint);
        } else {
            canvas.draw_rrect(self.rrect(), paint);
        }
    }
}

/// Where a shape is drawn: about the centre, turned by `turn` radians, its
/// own axes scaled by `scale` and sheared by `shear` (`x + shear * y`).
#[derive(Clone, Copy, Debug)]
struct Placement {
    turn: f64,
    scale: (f64, f64),
    shear: f64,
}

const UPRIGHT: Placement = Placement {
    turn: 0.0,
    scale: (1.0, 1.0),
    shear: 0.0,
};

const QUARTER_TURN: Placement = Placement {
    turn: FRAC_PI_2,
    ..UPRIGHT
};

impl Placement {
    fn apply(self, canvas: &mut Canvas) {
        canvas.translate(CENTRE, CENTRE);
        canvas.rotate(self.turn);
        canvas.scale(self.scale.0, self.scale.1);
        canvas.skew(self.shear, 0.0);
    }

    /// Device pixels per local unit of a blur's sigma: the longest column of
    /// the map, as the engine takes it.
    fn sigma_scale(self) -> f64 {
        let (sx, sy) = self.scale;
        sx.max((sx * self.shear).hypot(sy))
    }

    /// The device pixel centre `(x, y)` in the frame the placement turned,
    /// where the shape is `shape.scaled(scale)` and its rows are sheared by
    /// `shear * sx / sy`.
    fn unturned(self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x + 0.5 - CENTRE, y + 0.5 - CENTRE);
        let (sin, cos) = self.turn.sin_cos();
        (cos * dx + sin * dy, -sin * dx + cos * dy)
    }

    /// The convolution of `shape` drawn here with a Gaussian of `sigma`
    /// local units, at the centre of device pixel `(x, y)`.
    fn blurred_coverage(self, shape: Shape, sigma: f64, x: usize, y: usize) -> f64 {
        let (sx, sy) = self.scale;
        let (qx, qy) = self.unturned(x as f64, y as f64);
        shape.scaled(sx, sy).blurred_coverage(
            sigma * self.sigma_scale(),
            self.shear * sx / sy,
            qx,
            qy,
        )
    }
}

fn red_channel(canvas: Canvas) -> Vec<u8> {
    let renderer = crate::tests::support::renderer_or_skip().expect("checked by the caller");
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("render the blurred shape")
        .as_chunks::<4>()
        .0
        .iter()
        .map(|pixel| pixel[0])
        .collect::<Vec<u8>>()
}

fn white_canvas() -> Canvas {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::WHITE),
    );
    canvas
}

/// The red channel of the shape in black, blurred by `sigma` through
/// `MaskFilter::blur(Normal)`, over white.
fn render(shape: Shape, sigma: f64, placement: Placement) -> Vec<u8> {
    let mut canvas = white_canvas();
    placement.apply(&mut canvas);
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
    shape.draw(
        &mut canvas,
        &Paint::fill(Color::BLACK).with_mask_filter(filter),
    );
    red_channel(canvas)
}

/// Every pixel of `red` farther than `tolerance` from `expected` of it, as
/// `(x, y, drawn, expected)`.
fn departures(
    red: &[u8],
    tolerance: f64,
    expected: impl Fn(usize, usize) -> Option<f64>,
) -> Vec<(usize, usize, u8, f64)> {
    let side = SIDE as usize;
    let mut far = Vec::new();
    for (index, &drawn) in red.iter().enumerate() {
        let (x, y) = (index % side, index / side);
        let Some(expected) = expected(x, y) else {
            continue;
        };
        if (f64::from(drawn) - expected).abs() > tolerance {
            far.push((x, y, drawn, expected));
        }
    }
    far
}

fn blur_departures(
    red: &[u8],
    shape: Shape,
    sigma: f64,
    placement: Placement,
    tolerance: f64,
) -> Vec<(usize, usize, u8, f64)> {
    departures(red, tolerance, |x, y| {
        Some(255.0 * (1.0 - placement.blurred_coverage(shape, sigma, x, y)))
    })
}

/// A card with four different corners: a circular one, a sharp one, an
/// elliptical one wider than tall and a small circular one.
const MIXED_CORNERS: [Corner; 4] = [circular(12.0), SHARP, elliptical(16.0, 6.0), circular(4.0)];

/// A shape's blur is its coverage convolved with an isotropic Gaussian, at
/// every pixel within [`TOLERANCE`]: a 40 by 40 card at sigma 12 and a 10 by
/// 10 chip at sigma 8 as a rectangle, a rounded rectangle and a rounded
/// superellipse; a box whose sharp corners sit far apart (a corner is the
/// product of its two edges, a quarter); an oval; a pill, a circle and a
/// radius of 0.4 of the side; a superellipse whose quartic arc a circular one
/// would miss by 130 levels; a card with four different corners upright,
/// turned a quarter and turned 30 degrees under a scale of 1.5 by 0.75; a
/// rounded rectangle at a scale of 2 (a display of two pixels a point); an
/// oval turned 30 degrees.
///
/// Red-check: the frame forced to `(1, 1)` fails the scaled cases; the
/// quartic arc drawn circular fails the superellipse at sigma 2; the
/// top-right and bottom-right corners exchanged at the rows' ends in
/// `rowIntegratedCoverage` fails the four-corner cards.
#[test]
fn shape_blurs_match_the_convolution_of_each_shape() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let turned_scaled = Placement {
        turn: 30.0_f64.to_radians(),
        scale: (1.5, 0.75),
        shear: 0.0,
    };
    let doubled = Placement {
        scale: (2.0, 2.0),
        ..UPRIGHT
    };
    let turned_30 = Placement {
        turn: 30.0_f64.to_radians(),
        ..UPRIGHT
    };
    let cases = [
        (
            "card rectangle",
            Shape::new(40.0, 40.0, SHARP),
            12.0,
            UPRIGHT,
        ),
        (
            "card rounded rectangle",
            Shape::new(40.0, 40.0, circular(8.0)),
            12.0,
            UPRIGHT,
        ),
        (
            "card superellipse",
            Shape::superellipse(40.0, 40.0, 8.0),
            12.0,
            UPRIGHT,
        ),
        (
            "chip rectangle",
            Shape::new(10.0, 10.0, SHARP),
            8.0,
            UPRIGHT,
        ),
        (
            "chip rounded rectangle",
            Shape::new(10.0, 10.0, circular(3.0)),
            8.0,
            UPRIGHT,
        ),
        (
            "chip superellipse",
            Shape::superellipse(10.0, 10.0, 3.0),
            8.0,
            UPRIGHT,
        ),
        ("sharp corners", Shape::new(60.0, 60.0, SHARP), 4.0, UPRIGHT),
        (
            "oval",
            Shape::new(48.0, 20.0, elliptical(24.0, 10.0)),
            6.0,
            UPRIGHT,
        ),
        ("pill", Shape::new(48.0, 20.0, circular(10.0)), 6.0, UPRIGHT),
        (
            "circle at sigma 4",
            Shape::new(40.0, 40.0, circular(20.0)),
            4.0,
            UPRIGHT,
        ),
        (
            "circle at sigma 12",
            Shape::new(40.0, 40.0, circular(20.0)),
            12.0,
            UPRIGHT,
        ),
        (
            "radius 0.4 of the side",
            Shape::new(40.0, 40.0, circular(16.0)),
            12.0,
            UPRIGHT,
        ),
        (
            "superellipse at sigma 2",
            Shape::superellipse(40.0, 40.0, 16.0),
            2.0,
            UPRIGHT,
        ),
        (
            "four corners",
            Shape::corners(56.0, 36.0, MIXED_CORNERS),
            4.0,
            UPRIGHT,
        ),
        (
            "four corners turned a quarter",
            Shape::corners(56.0, 36.0, MIXED_CORNERS),
            4.0,
            QUARTER_TURN,
        ),
        (
            "four corners turned 30 degrees and scaled 1.5 by 0.75",
            Shape::corners(
                40.0,
                32.0,
                [circular(10.0), SHARP, elliptical(8.0, 4.0), circular(3.0)],
            ),
            3.0,
            turned_scaled,
        ),
        (
            "rounded rectangle at a scale of 2",
            Shape::new(30.0, 20.0, circular(6.0)),
            3.0,
            doubled,
        ),
        (
            "oval turned 30 degrees",
            Shape::new(48.0, 20.0, elliptical(24.0, 10.0)),
            6.0,
            turned_30,
        ),
    ];
    let mut failures = Vec::new();
    for (name, shape, sigma, placement) in cases {
        let red = render(shape, sigma, placement);
        let far = blur_departures(&red, shape, sigma, placement, TOLERANCE);
        if !far.is_empty() {
            failures.push((name, far.len(), far[..far.len().min(4)].to_vec()));
        }
    }
    assert!(
        failures.is_empty(),
        "(shape, pixels past the tolerance, first (x, y, drawn, convolution)): {failures:?}"
    );

    let corner = Shape::new(60.0, 60.0, SHARP).blurred_coverage(4.0, 0.0, 30.0, 30.0);
    assert!(
        (corner - 0.25).abs() < 1e-6,
        "precondition: the convolution gives a sharp corner the product of its two edges, {corner}"
    );
    let quartic = Shape::superellipse(40.0, 40.0, 16.0).blurred_coverage(2.0, 0.0, 15.0, 15.0);
    let round = Shape::new(40.0, 40.0, circular(16.0)).blurred_coverage(2.0, 0.0, 15.0, 15.0);
    assert!(
        255.0 * (quartic - round) > 4.0 * TOLERANCE,
        "precondition: the quartic corner covers {quartic} where a circular one covers {round}"
    );
}

/// Under a shear the blur stays within [`SHEAR_TOLERANCE`] of the
/// convolution of the sheared shape: a 40 by 24 rounded rectangle at sigma 4
/// sheared by 0.25.
///
/// It holds the figure ADR-0479 §3 measures; the frame forced to `(1, 1)`
/// moves this shear's frame by 3 percent and still passes.
#[test]
fn a_sheared_shape_blurs_within_its_bound() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let shape = Shape::new(40.0, 24.0, circular(6.0));
    let sheared = Placement {
        shear: 0.25,
        ..UPRIGHT
    };
    let red = render(shape, 4.0, sheared);
    let far = blur_departures(&red, shape, 4.0, sheared, SHEAR_TOLERANCE);
    assert!(
        far.is_empty(),
        "{} pixels past the bound, first (x, y, drawn, convolution): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
}

/// A point of a blurred rounded shape farther than five sigma inside its edge
/// is covered fully, on the integral's route and the product's alike: a 100
/// by 60 oval and rounded rectangle at sigma 4 are black there.
///
/// Red-check: the rows' sum without its scaling to the extent's mass lights
/// the inside 0.27 percent, a level of 255.
#[test]
fn a_point_deep_inside_a_blurred_shape_is_covered_fully() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let sigma = 4.0;
    for shape in [
        Shape::new(100.0, 60.0, elliptical(50.0, 30.0)),
        Shape::new(100.0, 60.0, circular(20.0)),
        Shape::new(100.0, 60.0, SHARP),
    ] {
        let red = render(shape, sigma, UPRIGHT);
        let inside = departures(&red, 0.0, |x, y| {
            let (qx, qy) = UPRIGHT.unturned(x as f64, y as f64);
            shape.contains_by(5.0 * sigma, qx, qy).then_some(0.0)
        });
        assert!(
            inside.is_empty(),
            "{shape:?}: {} pixels deep inside are lit, first (x, y, drawn, 0): {:?}",
            inside.len(),
            &inside[..inside.len().min(4)]
        );
        let far = blur_departures(&red, shape, sigma, UPRIGHT, TOLERANCE);
        assert!(
            far.is_empty(),
            "{shape:?}: {} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
    }
}

/// An inset shadow lights its hole by the hole's convolution: inside a white
/// card with four different corners, a black inset shadow offset by (4, 3)
/// with a spread of 3 and sigma 4 is the convolution of the hole (the card
/// shrunk by the spread, its radii by the spread, moved by the offset) at
/// every pixel more than 1.5 pixels inside the card, within [`TOLERANCE`],
/// upright and turned 30 degrees.
///
/// Red-check: the hole's radii not shrunk by the spread, or its offset
/// dropped, fails the upright card.
#[test]
fn an_inset_shadow_lights_its_hole_by_its_convolution() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let (spread, sigma, offset) = (3.0, 4.0, (4.0, 3.0));
    let card = Shape::corners(
        72.0,
        56.0,
        [circular(14.0), SHARP, elliptical(18.0, 10.0), circular(6.0)],
    );
    let hole = Shape {
        width: card.width - 2.0 * spread,
        height: card.height - 2.0 * spread,
        corners: card.corners.map(|arc| {
            if arc.rx <= 0.0 || arc.ry <= 0.0 {
                SHARP
            } else {
                elliptical((arc.rx - spread).max(0.0), (arc.ry - spread).max(0.0))
            }
        }),
        ..card
    };
    let turned_30 = Placement {
        turn: 30.0_f64.to_radians(),
        ..UPRIGHT
    };
    for placement in [UPRIGHT, turned_30] {
        let mut canvas = white_canvas();
        placement.apply(&mut canvas);
        canvas.draw_rrect(card.rrect(), &Paint::fill(Color::WHITE));
        canvas.draw_inset_shadow(
            card.rrect(),
            Offset::new(offset.0, offset.1),
            BlurSigma::try_new(sigma).expect("a finite positive sigma"),
            spread,
            Color::BLACK,
        );
        let red = red_channel(canvas);
        let far = departures(&red, TOLERANCE, |x, y| {
            let (qx, qy) = placement.unturned(x as f64, y as f64);
            card.contains_by(1.5, qx, qy)
                .then(|| 255.0 * hole.blurred_coverage(sigma, 0.0, qx - offset.0, qy - offset.1))
        });
        assert!(
            far.is_empty(),
            "{placement:?}: {} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
        let centre = (SIDE as usize / 2) * SIDE as usize + SIDE as usize / 2;
        assert!(
            red[centre] > 200,
            "precondition: the hole's middle is lit, {}",
            red[centre]
        );
    }
}

/// A quarter turn of a shape turns its shadow: a 48 by 20 rounded
/// rectangle, rounded superellipse, oval and card with four different
/// corners drawn upright match the shapes a quarter turn draws as them,
/// within [`TURN_TOLERANCE`], and both match the convolution.
///
/// Red-check: the corners left in place when the rows are transposed fails
/// the four-corner card.
#[test]
fn a_quarter_turn_turns_the_shadow() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let sigma = 6.0;
    let side = SIDE as usize;
    for shape in [
        Shape::new(48.0, 20.0, circular(6.0)),
        Shape::superellipse(48.0, 20.0, 6.0),
        Shape::new(48.0, 20.0, elliptical(24.0, 10.0)),
        Shape::corners(
            48.0,
            20.0,
            [circular(8.0), SHARP, elliptical(14.0, 5.0), circular(3.0)],
        ),
    ] {
        let upright = render(shape, sigma, UPRIGHT);
        let turned = render(shape.quarter_turned_back(), sigma, QUARTER_TURN);
        let moved: Vec<(usize, usize, u8, u8)> = (0..side * side)
            .filter(|&index| {
                (i32::from(upright[index]) - i32::from(turned[index])).abs() > TURN_TOLERANCE
            })
            .map(|index| (index % side, index / side, upright[index], turned[index]))
            .collect::<Vec<(usize, usize, u8, u8)>>();
        assert!(
            moved.is_empty(),
            "{shape:?}: {} pixels move under a quarter turn, first (x, y, upright, turned): {:?}",
            moved.len(),
            &moved[..moved.len().min(6)]
        );
        let far = blur_departures(&upright, shape, sigma, UPRIGHT, TOLERANCE);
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

/// The RGBA pixels of `canvas`'s frame.
fn rgba(canvas: Canvas) -> Vec<[u8; 4]> {
    let renderer = crate::tests::support::renderer_or_skip().expect("checked by the caller");
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("render the blurred shape")
        .as_chunks::<4>()
        .0
        .to_vec()
}

/// A rectangle, a rounded rectangle and a circle filled by a gradient,
/// through `MaskFilter::blur(Normal)`, keep the blur: over white, a gradient
/// from black to blue (whose red is zero everywhere) leaves a red channel of
/// `255 * (1 - convolution)` at every pixel within [`TOLERANCE`], as the
/// plain black shape's, and the middle of each shape is the gradient's
/// middle, half blue. The rectangle is drawn upright and under a scale of 2
/// by 0.5, whose blur reaches farther down than three local sigma.
///
/// Red-check: return `false` from `FramePainter::draw_mask_blurred_shader`
/// and each shape's shader fill draws with a hard edge, past the tolerance
/// on its fringe; the layer's extent grown by three local sigma alone cuts
/// the squashed rectangle's blur.
#[test]
fn a_shaded_shape_keeps_its_mask_blur() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let sigma = 6.0;
    let gradient = flui_painting::paint::Shader::simple_linear(
        Offset::new(-20.0, 0.0),
        Offset::new(20.0, 0.0),
        vec![Color::BLACK, Color::BLUE],
    );
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
    // The paint's own colour is red: the shader supplies the colour.
    let paint = Paint::fill(Color::RED)
        .with_shader(gradient)
        .with_mask_filter(filter);
    let rect = Shape::new(40.0, 40.0, SHARP);
    let rounded = Shape::new(40.0, 40.0, circular(10.0));
    let circle = Shape::new(40.0, 40.0, circular(20.0));
    // A blur of 12 device pixels each way over a box 20 pixels tall: it
    // reaches 72 local units down, past three local sigma.
    let squashed = Placement {
        scale: (2.0, 0.5),
        ..UPRIGHT
    };
    type Draw<'a> = &'a dyn Fn(&mut Canvas);
    let draw_rect = |canvas: &mut Canvas| canvas.draw_rect(rect.rect(), &paint);
    let cases: [(&str, Shape, Placement, Draw<'_>); 4] = [
        ("rectangle", rect, UPRIGHT, &draw_rect),
        ("rectangle at 2 by 0.5", rect, squashed, &draw_rect),
        ("rounded rectangle", rounded, UPRIGHT, &|canvas| {
            canvas.draw_rrect(rounded.rrect(), &paint);
        }),
        ("circle", circle, UPRIGHT, &|canvas| {
            canvas.draw_circle(
                flui_foundation::geometry::Point::new(0.0, 0.0),
                20.0,
                &paint,
            );
        }),
    ];
    let side = SIDE as usize;
    for (name, shape, placement, draw) in cases {
        let mut canvas = white_canvas();
        placement.apply(&mut canvas);
        draw(&mut canvas);
        let pixels = rgba(canvas);
        let red = pixels.iter().map(|pixel| pixel[0]).collect::<Vec<u8>>();
        let far = blur_departures(&red, shape, sigma, placement, TOLERANCE);
        assert!(
            far.is_empty(),
            "{name}: {} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
        // The gradient's middle is half blue, under the shape's coverage.
        let middle = pixels[side * 64 + 64];
        let blue = 255.0 * (1.0 - 0.5 * placement.blurred_coverage(shape, sigma, 64, 64));
        assert!(
            (f64::from(middle[2]) - blue).abs() <= TOLERANCE,
            "{name}: the middle is the gradient's middle, {middle:?}, blue {blue}"
        );
    }
}

/// A path filled by a gradient through `MaskFilter::blur(Normal)` is the
/// gradient times the path's convolution with a Gaussian of `sigma` local
/// units, at every pixel within [`TOLERANCE`] on red and on blue: a 32 by 96
/// box under a scale of 2 by 0.5, which blurs 8 device pixels across and 2
/// down, and a 48 by 32 box turned 30 degrees. The box is drawn edge by edge,
/// so it takes the path's coverage blur, not a shape's.
///
/// Red-check: the device sigma taken as `sigma * max_scale` on both axes
/// blurs the scaled box 8 pixels down, and the blur composed with
/// `paint.color` instead of the shader paints it white: each fails.
#[test]
fn a_shaded_path_is_its_gradient_times_its_blurred_coverage() {
    if crate::tests::support::renderer_or_skip().is_none() {
        return;
    }
    let sigma = 4.0;
    let scaled = Placement {
        scale: (2.0, 0.5),
        ..UPRIGHT
    };
    let turned = Placement {
        turn: 30.0_f64.to_radians(),
        ..UPRIGHT
    };
    for (placement, half_width, half_height) in [(scaled, 16.0, 48.0), (turned, 24.0, 16.0)] {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
            &Paint::fill(Color::BLACK),
        );
        placement.apply(&mut canvas);
        let mut path = flui_painting::paint::Path::new();
        let corner = |x: f64, y: f64| flui_foundation::geometry::Point::new(x, y);
        path.move_to(corner(-half_width, -half_height));
        path.line_to(corner(half_width, -half_height));
        path.line_to(corner(half_width, half_height));
        path.line_to(corner(-half_width, half_height));
        path.close();
        let gradient = flui_painting::paint::Shader::simple_linear(
            Offset::new(-half_width, 0.0),
            Offset::new(half_width, 0.0),
            vec![Color::RED, Color::BLUE],
        );
        let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
        canvas.draw_path(
            &path,
            &Paint::fill(Color::WHITE)
                .with_shader(gradient)
                .with_mask_filter(filter),
        );
        let pixels = rgba(canvas);

        // The device pixel centre in the box's own units, and what lands there.
        let (sx, sy) = placement.scale;
        let expected = |x: usize, y: usize| {
            let (qx, qy) = placement.unturned(x as f64, y as f64);
            let (u, v) = (qx / sx, qy / sy);
            let across =
                normal_cdf((u + half_width) / sigma) - normal_cdf((u - half_width) / sigma);
            let down =
                normal_cdf((v + half_height) / sigma) - normal_cdf((v - half_height) / sigma);
            let coverage = across * down;
            let t = ((u + half_width) / (2.0 * half_width)).clamp(0.0, 1.0);
            (255.0 * (1.0 - t) * coverage, 255.0 * t * coverage)
        };
        let side = SIDE as usize;
        let far = (0..side * side)
            .filter_map(|index| {
                let (x, y) = (index % side, index / side);
                let (red, blue) = expected(x, y);
                let [drawn_red, drawn_green, drawn_blue, _] = pixels[index];
                ((f64::from(drawn_red) - red).abs() > TOLERANCE
                    || (f64::from(drawn_blue) - blue).abs() > TOLERANCE
                    || f64::from(drawn_green) > TOLERANCE)
                    .then_some((
                        x,
                        y,
                        [drawn_red, drawn_green, drawn_blue],
                        [red.round(), blue.round()],
                    ))
            })
            .collect::<Vec<(usize, usize, [u8; 3], [f64; 2])>>();
        assert!(
            far.is_empty(),
            "{placement:?}: {} pixels past the tolerance, first (x, y, drawn rgb, expected red and blue): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
        let middle = pixels[side * 64 + 64];
        assert!(
            middle[0].abs_diff(128) <= 4 && middle[2].abs_diff(128) <= 4,
            "{placement:?}: precondition: the middle is covered, {middle:?}"
        );
    }
}
