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
    BlurSigma, BoxShadowSide, Canvas,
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

/// How far a shape's blur may lie from that of the same outline drawn as a path, in levels.
const ROUTES_APART: u8 = 8;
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

    /// The convolution of the shape with a Gaussian of `sigma`, at `(x, y)`. Each row
    /// is exact along x; the rows integrate by Simpson's rule under
    /// `y = -h + 2h (u - sin(2 pi u) / 2 pi)`, flat at both ends, which
    /// smooths an arc's vertical slope where it meets the top and the bottom.
    fn blurred_coverage(self, sigma: f64, x: f64, y: f64) -> f64 {
        let half_h = self.height * 0.5;
        let reach = self.width * 0.5 + 6.0 * sigma;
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
            let row = normal_cdf((right - x) / sigma) - normal_cdf((-left - x) / sigma);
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

    /// The hinted `Path` of this shape for `Canvas::draw_shadow`, which takes
    /// `shadow.wgsl` under every invertible affine transform.
    fn shadow_path(self) -> flui_painting::paint::Path {
        use flui_painting::paint::Path;

        let rect = self.rect();
        let oval = elliptical(self.width * 0.5, self.height * 0.5);
        if self.quartic {
            let [arc, ..] = self.corners;
            Path::from_rsuperellipse(RSuperellipse::from_rect_and_radius(
                rect,
                Radius::elliptical(arc.rx, arc.ry),
            ))
        } else if self.corners == [SHARP; 4] {
            Path::rectangle(rect)
        } else if self.corners == [oval; 4] {
            Path::oval(rect)
        } else {
            Path::from_rrect(self.rrect())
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

    /// The local direction, of length one, the map takes lowest on the device: along the second
    /// row of the map.
    fn lowest(self) -> (f64, f64) {
        let (sin, cos) = self.turn.sin_cos();
        let (sx, sy) = self.scale;
        let (x, y) = (sin * sx, sin * sx * self.shear + cos * sy);
        (x / x.hypot(y), y / x.hypot(y))
    }

    /// The device pixel centre `(x, y)` in the frame the placement turned,
    /// before the scale and the shear.
    fn unturned(self, x: f64, y: f64) -> (f64, f64) {
        let (dx, dy) = (x + 0.5 - CENTRE, y + 0.5 - CENTRE);
        let (sin, cos) = self.turn.sin_cos();
        (cos * dx + sin * dy, -sin * dx + cos * dy)
    }

    /// The centre of device pixel `(x, y)` in the space the shape is drawn in.
    fn local(self, x: f64, y: f64) -> (f64, f64) {
        let (qx, qy) = self.unturned(x, y);
        let v = qy / self.scale.1;
        (qx / self.scale.0 - self.shear * v, v)
    }

    /// The convolution of `shape` drawn here with a Gaussian of `sigma` local units, moved by `by`
    /// local units, at the centre of device pixel `(x, y)`: the map carries the
    /// shape and the Gaussian alike, so it is the convolution at that pixel's place among them.
    fn blurred_coverage_shifted(
        self,
        shape: Shape,
        sigma: f64,
        x: usize,
        y: usize,
        by: (f64, f64),
    ) -> f64 {
        let (u, v) = self.local(x as f64, y as f64);
        shape.blurred_coverage(sigma, u - by.0, v - by.1)
    }

    /// The convolution of `shape` drawn here with a Gaussian of `sigma`
    /// local units, at the centre of device pixel `(x, y)`.
    fn blurred_coverage(self, shape: Shape, sigma: f64, x: usize, y: usize) -> f64 {
        self.blurred_coverage_shifted(shape, sigma, x, y, (0.0, 0.0))
    }
}

fn red_channel(renderer: &crate::HeadlessRenderer, canvas: Canvas) -> Vec<u8> {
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

/// The red channel of `shadow.wgsl` on `shape` at `sigma` over white: through
/// `MaskFilter::blur(Normal)`.
fn render(
    renderer: &crate::HeadlessRenderer,
    shape: Shape,
    sigma: f64,
    placement: Placement,
) -> Vec<u8> {
    let mut canvas = white_canvas();
    placement.apply(&mut canvas);
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
    shape.draw(
        &mut canvas,
        &Paint::fill(Color::BLACK).with_mask_filter(filter),
    );
    red_channel(renderer, canvas)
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
/// Red-check: the inverse map's columns taken at unit length fails the scaled cases.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -    let inv_m = mat2x2<f32>(in.inv_linear.xy, in.inv_linear.zw);
/// +    let inv_m = mat2x2<f32>(normalize(in.inv_linear.xy), normalize(in.inv_linear.zw));
/// ```
/// Red-check: the quartic arc drawn circular fails the superellipse at sigma 2.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -        k = sqrt(sqrt(max(1.0 - t * t * t * t, 0.0)));
/// +        k = sqrt(max(1.0 - t * t, 0.0));
/// ```
/// Red-check: the top-right and bottom-right corners exchanged at the rows' right ends fails the
/// four-corner cards.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -            cornerArcInset(from_top, rx.y, ry.y, is_superellipse),
/// -            cornerArcInset(from_bottom, rx.z, ry.z, is_superellipse),
/// +            cornerArcInset(from_top, rx.z, ry.z, is_superellipse),
/// +            cornerArcInset(from_bottom, rx.y, ry.y, is_superellipse),
/// ```
#[test]
fn shape_blurs_match_the_convolution_of_each_shape() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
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
        let red = render(&renderer, shape, sigma, placement);
        let far = blur_departures(&red, shape, sigma, placement, TOLERANCE);
        if !far.is_empty() {
            failures.push((name, far.len(), far[..far.len().min(4)].to_vec()));
        }
    }
    assert!(
        failures.is_empty(),
        "(shape, pixels past the tolerance, first (x, y, drawn, convolution)): {failures:?}"
    );

    let corner = Shape::new(60.0, 60.0, SHARP).blurred_coverage(4.0, 30.0, 30.0);
    assert!(
        (corner - 0.25).abs() < 1e-6,
        "precondition: the convolution gives a sharp corner the product of its two edges, {corner}"
    );
    let quartic = Shape::superellipse(40.0, 40.0, 16.0).blurred_coverage(2.0, 15.0, 15.0);
    let round = Shape::new(40.0, 40.0, circular(16.0)).blurred_coverage(2.0, 15.0, 15.0);
    assert!(
        255.0 * (quartic - round) > 4.0 * TOLERANCE,
        "precondition: the quartic corner covers {quartic} where a circular one covers {round}"
    );
}

/// A shape's blur is carried by the map that draws the shape: under a stretch, a shear, a turn of
/// a stretch and a mirrored shear, what is drawn is the convolution in the shape's own space,
/// within [`TOLERANCE`] of 255 levels at every pixel for a mask blur and of the shadow's own 82
/// for an elevation, whose shadow lands half an elevation towards what is lowest on the device.
///
/// Red-check: the longer of the blur's two device deviations taken as the instance's deviation in the
/// shape's own units fails at the first row.
/// ```diff
/// src/record/batches/shadows.rs
/// -        sigma
/// +        across.max(down) as f32
/// ```
#[test]
fn a_shapes_blur_is_carried_by_its_map() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let placements = [
        Placement {
            scale: (2.0, 0.5),
            ..UPRIGHT
        },
        Placement {
            shear: 1.0,
            ..UPRIGHT
        },
        Placement {
            turn: 0.6,
            scale: (1.8, 0.6),
            ..UPRIGHT
        },
        Placement {
            turn: -0.4,
            scale: (-1.0, 1.5),
            shear: 0.5,
        },
    ];
    let shapes = [
        Shape::new(40.0, 24.0, SHARP),
        Shape::corners(36.0, 28.0, MIXED_CORNERS),
        Shape::superellipse(32.0, 32.0, 12.0),
    ];
    let sigma = 4.0;
    for placement in placements {
        for shape in shapes {
            let blurred = render(&renderer, shape, sigma, placement);
            let far = blur_departures(&blurred, shape, sigma, placement, TOLERANCE);
            assert!(
                far.is_empty(),
                "a mask blur of {shape:?}, {placement:?}: {} pixels past the bound, first (x, y, \
                 drawn, convolution): {:?}",
                far.len(),
                &far[..far.len().min(4)]
            );

            let mut canvas = white_canvas();
            placement.apply(&mut canvas);
            canvas.draw_shadow(&shape.shadow_path(), Color::BLACK, sigma);
            let shadow = red_channel(&renderer, canvas);
            let (along_x, along_y) = placement.lowest();
            let by = (0.5 * sigma * along_x, 0.5 * sigma * along_y);
            let far = departures(&shadow, 0.32 * TOLERANCE + 0.5, |x, y| {
                let covered = placement.blurred_coverage_shifted(shape, sigma, x, y, by);
                Some(255.0 * (1.0 - 0.32 * covered))
            });
            assert!(
                far.is_empty(),
                "an elevation of {shape:?}, {placement:?}: {} pixels past the bound, first (x, y, \
                 drawn, convolution): {:?}",
                far.len(),
                &far[..far.len().min(4)]
            );
        }
    }
}

/// A point of a blurred rounded shape farther than five sigma inside its edge
/// is covered fully, on the integral's route and the product's alike: a 100
/// by 60 oval and rounded rectangle at sigma 4 are black there.
///
/// Red-check: the rows' sum without its scaling to the extent's mass lights the inside 0.27 percent,
/// a level of 255.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -    return lit / weight * extent;
/// +    return lit * step / (sigma * 2.50662827);
/// ```
#[test]
fn a_point_deep_inside_a_blurred_shape_is_covered_fully() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 4.0;
    for shape in [
        Shape::new(100.0, 60.0, elliptical(50.0, 30.0)),
        Shape::new(100.0, 60.0, circular(20.0)),
        Shape::new(100.0, 60.0, SHARP),
    ] {
        let red = render(&renderer, shape, sigma, UPRIGHT);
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

/// Four sigma from every corner along one axis a rounded shape blurs as the box of its size,
/// within a level of 255, and nearer a corner its arc still shows, within the levels each case
/// states of the convolution: a shape with one large corner at each of the four places, a rounded
/// rectangle and a superellipse at sigma 8, a card turned a quarter at a scale of 2, and corners
/// narrow along the longer side and long across it, upright and turned, whose shallow arcs the
/// box misses the most.
///
/// Red-check: the box drawn from one sigma of the corners on is off the narrow corners.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -    if (any(abs(p) + vec2<f32>(4.0 * sigma) <= square)) {
/// +    if (any(abs(p) + vec2<f32>(sigma) <= square)) {
/// ```
/// Red-check: the bottom-left corner left out of the largest radius fails the shape with its corner
/// there.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -        max(max(rx.x, rx.y), max(rx.z, rx.w)),
/// -        max(max(ry.x, ry.y), max(ry.z, ry.w)),
/// +        max(max(rx.x, rx.y), rx.z),
/// +        max(max(ry.x, ry.y), ry.z),
/// ```
/// Rows drawn at every pixel pass: they differ from the box by a quarter of a level, and only the time
/// of `shadow_fill/list_row` in `benches/render_throughput.rs` shows them.
#[test]
fn a_rounded_shape_blurs_as_its_box_away_from_its_corners() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The last of each case: the levels its eight rows are from the convolution near a corner,
    // rounded up with the output's rounding.
    let one_corner = |place: usize| {
        let mut corners = [SHARP; 4];
        corners[place] = elliptical(30.0, 24.0);
        (Shape::corners(120.0, 100.0, corners), 4.0, UPRIGHT, 4.0)
    };
    let turned_doubled = Placement {
        scale: (2.0, 2.0),
        ..QUARTER_TURN
    };
    let round = Shape::new(116.0, 100.0, circular(12.0));
    let quartic = Shape::superellipse(116.0, 100.0, 12.0);
    let card = Shape::new(58.0, 50.0, circular(6.0));
    let narrow = Shape::new(120.0, 100.0, elliptical(6.0, 45.0));
    let cases = [
        one_corner(0),
        one_corner(1),
        one_corner(2),
        one_corner(3),
        (round, 8.0, UPRIGHT, 2.0),
        (quartic, 8.0, UPRIGHT, 2.0),
        (card, 3.0, turned_doubled, 2.0),
        (narrow, 4.0, UPRIGHT, 2.0),
        (narrow.quarter_turned_back(), 4.0, UPRIGHT, 2.0),
    ];
    for (shape, sigma, placement, rows_tolerance) in cases {
        // Every placement here scales both axes alike.
        let device_sigma = sigma * placement.scale.0;
        let drawn_shape = shape.scaled(placement.scale.0, placement.scale.1);
        let widest = |radius: fn(Corner) -> f64| {
            drawn_shape
                .corners
                .map(radius)
                .into_iter()
                .fold(0.0, f64::max)
        };
        let reach_x = drawn_shape.width * 0.5 - widest(|arc| arc.rx) - 4.0 * device_sigma;
        let reach_y = drawn_shape.height * 0.5 - widest(|arc| arc.ry) - 4.0 * device_sigma;
        assert!(
            reach_x > 1.0 || reach_y > 1.0,
            "precondition: {shape:?} has pixels away from its corners"
        );
        let past_reach = |x: usize, y: usize| {
            let (qx, qy) = placement.unturned(x as f64, y as f64);
            qx.abs() > reach_x && qy.abs() > reach_y
        };
        let red = render(&renderer, shape, sigma, placement);
        let unlike_box = departures(&red, 1.0, |x, y| {
            let (half_w, half_h) = (shape.width * 0.5, shape.height * 0.5);
            let lit = box_coverage(placement, half_w, half_h, sigma, x, y);
            (!past_reach(x, y)).then_some(255.0 * (1.0 - lit))
        });
        assert!(
            unlike_box.is_empty(),
            "{shape:?}: {} pixels away from the corners are not the box's, first (x, y, drawn, \
             box): {:?}",
            unlike_box.len(),
            &unlike_box[..unlike_box.len().min(4)]
        );
        // Every other pixel of every other row: an arc drawn wrong spans several of each.
        let far = departures(&red, rows_tolerance, |x, y| {
            (past_reach(x, y) && x % 2 == 0 && y % 2 == 0)
                .then(|| 255.0 * (1.0 - placement.blurred_coverage(shape, sigma, x, y)))
        });
        assert!(
            far.is_empty(),
            "{shape:?}: {} pixels near a corner past the tolerance, first (x, y, drawn, \
             convolution): {:?}",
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
/// upright, turned 30 degrees, and turned under a stretch.
///
/// Red-check: the hole's radii not shrunk by the spread fails the upright card.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -                max(in.outer_radii_x - vec4<f32>(spread_local), vec4<f32>(0.0)),
/// +                in.outer_radii_x,
/// @@
/// -                max(in.outer_radii_y - vec4<f32>(spread_local), vec4<f32>(0.0)),
/// +                in.outer_radii_y,
/// ```
/// Red-check: the hole's offset dropped fails it too.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -            let hole_p = inv_m * (in.d_dev - offset_dev);
/// +            let hole_p = inv_m * in.d_dev;
/// ```
#[test]
fn an_inset_shadow_lights_its_hole_by_its_convolution() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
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
    let stretched = Placement {
        scale: (1.4, 0.6),
        ..turned_30
    };
    for placement in [UPRIGHT, turned_30, stretched] {
        let mut canvas = white_canvas();
        placement.apply(&mut canvas);
        canvas.draw_rrect(card.rrect(), &Paint::fill(Color::WHITE));
        canvas.draw_box_shadow(
            card.rrect(),
            BoxShadowSide::inset(spread),
            Offset::new(offset.0, offset.1),
            BlurSigma::try_new(sigma).expect("a finite positive sigma"),
            Color::BLACK,
        );
        let red = red_channel(&renderer, canvas);
        let far = departures(&red, TOLERANCE, |x, y| {
            let (qx, qy) = placement.local(x as f64, y as f64);
            card.contains_by(1.5, qx, qy)
                .then(|| 255.0 * hole.blurred_coverage(sigma, qx - offset.0, qy - offset.1))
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

/// Paints `decoration` over `rect` on `canvas`, one device pixel to the unit.
fn decorate(
    canvas: &mut Canvas,
    rect: Rect<f64>,
    decoration: &flui_painting::styling::BoxDecoration,
) {
    decoration.paint(
        canvas,
        rect,
        flui_foundation::geometry::DevicePixelRatio::ONE,
        flui_painting::styling::DecorationPaintOptions::default(),
    );
}

/// A box's outer shadow is its silhouette at the authored offset, blurred by
/// 0.57735 times its blur radius plus a half (Flutter's and Skia's sigma) at
/// the authored alpha, within [`TOLERANCE`] of the convolution at every
/// pixel: a square box across its straight edges and its corners, and one
/// with four different corners, unmoved and moved, upright, turned 30 degrees
/// and turned under a scale of 1.5 by 0.75.
///
/// Red-check: the shadow lowered by half its blur radius and kept at 0.32 of its alpha, as an
/// elevation's is, fails every row.
/// ```diff
/// src/record/batches/shadows.rs
/// -        let params = crate::record::effects::ShadowParams::new(dev_offset, sigma, color);
/// +        let params = crate::record::effects::ShadowParams::new(
/// +            dev_offset + glam::Vec2::new(0.0, 4.5),
/// +            sigma,
/// +            color.with_opacity(0.32),
/// +        );
/// ```
#[test]
fn a_box_shadow_is_the_convolution_of_its_silhouette() {
    use flui_painting::styling::{BorderRadius, BoxDecoration, BoxShadow};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let blur_radius = 9.0;
    let sigma = 0.577_35 * blur_radius + 0.5;
    let turned = Placement {
        turn: 30.0_f64.to_radians(),
        ..UPRIGHT
    };
    let stretched = Placement {
        scale: (1.5, 0.75),
        ..turned
    };
    for shape in [
        Shape::new(48.0, 40.0, SHARP),
        Shape::corners(48.0, 40.0, MIXED_CORNERS),
    ] {
        let [tl, tr, br, bl] = shape.corners.map(|arc| Radius::elliptical(arc.rx, arc.ry));
        for offset in [Offset::ZERO, Offset::new(6.0, -4.0)] {
            let decoration = BoxDecoration::new()
                .set_border_radius(Some(BorderRadius::new(tl, tr, br, bl)))
                .set_box_shadow(Some(vec![BoxShadow::new(
                    Color::BLACK,
                    offset,
                    blur_radius,
                    0.0,
                )]));
            for placement in [UPRIGHT, turned, stretched] {
                let mut canvas = white_canvas();
                placement.apply(&mut canvas);
                decorate(&mut canvas, shape.rect(), &decoration);
                let red = red_channel(&renderer, canvas);
                let far = departures(&red, TOLERANCE, |x, y| {
                    let (u, v) = placement.local(x as f64, y as f64);
                    let covered = shape.blurred_coverage(sigma, u - offset.dx, v - offset.dy);
                    Some(255.0 * (1.0 - covered))
                });
                assert!(
                    far.is_empty(),
                    "{shape:?} at {offset:?}, {placement:?}: {} pixels past the tolerance, first \
                     (x, y, drawn, convolution): {:?}",
                    far.len(),
                    &far[..far.len().min(4)]
                );
                let darkest = red.iter().min().copied().unwrap_or(255);
                assert!(
                    darkest < 64,
                    "precondition: the shadow keeps its alpha, {darkest}"
                );
            }
        }
    }
}

/// A box's shadow without a blur is a solid shape: its colour in full on
/// every pixel of the silhouette and nothing on any other, moved by the
/// offset (the part under the box drawn too) or, by a spread, a ring around
/// the box whose outer corners are as square as the box's. A box between two
/// pixels casts a shadow with whole edges, as its own are.
///
/// Red-check: a shadow without a blur dropped draws nothing.
/// ```diff
/// src/record/batches/shadows.rs
/// -            self.draw_rrect(
/// -                target,
/// -                state,
/// -                silhouette.translate_offset(offset),
/// -                &Paint::fill(color),
/// -            );
/// ```
/// Red-check: with a square corner grown by the spread the ring's four corner pixels stay white.
/// ```diff
/// /crates/flui-painting/src/styling/box_shadow_paint.rs
/// -        if radius <= 0.0 {
/// -            0.0
/// +        if radius <= 0.0 {
/// +            spread.max(0.0)
/// ```
#[test]
fn a_box_shadow_without_blur_is_a_solid_shape() {
    use flui_painting::styling::{BoxDecoration, BoxShadow};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let side = SIDE as usize;
    let (cast, fill) = (Color::rgb(200, 0, 0), Color::rgb(0, 0, 200));
    let rect = Rect::from_xywh(30.0, 40.0, 48.0, 32.0);
    let shadow =
        |offset: Offset<f64>, spread: f64| Some(vec![BoxShadow::new(cast, offset, 0.0, spread)]);
    let away = Offset::new(8.0, 6.0);
    for (what, decoration, silhouette) in [
        (
            "an offset shadow of a box without a fill",
            BoxDecoration::new().set_box_shadow(shadow(away, 0.0)),
            rect.translate_offset(away),
        ),
        (
            "an offset shadow",
            BoxDecoration::with_color(fill).set_box_shadow(shadow(away, 0.0)),
            rect.translate_offset(away),
        ),
        (
            "a ring",
            BoxDecoration::with_color(fill).set_box_shadow(shadow(Offset::ZERO, 4.0)),
            rect.inflate(4.0, 4.0),
        ),
    ] {
        let mut canvas = white_canvas();
        decorate(&mut canvas, rect, &decoration);
        let drawn = rgba(&renderer, canvas);
        let expected: Vec<[u8; 4]> = (0..side * side)
            .map(|index| {
                let centre = flui_foundation::geometry::Point::new(
                    (index % side) as f64 + 0.5,
                    (index / side) as f64 + 0.5,
                );
                if decoration.color.is_some() && rect.contains(centre) {
                    [0, 0, 200, 255]
                } else if silhouette.contains(centre) {
                    [200, 0, 0, 255]
                } else {
                    [255; 4]
                }
            })
            .collect();
        let far = rgba_departures(&drawn, &expected, 0);
        assert!(
            far.is_empty(),
            "{what}: {} pixels differ, first (x, y, drawn, expected): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
    }

    let mut canvas = white_canvas();
    decorate(
        &mut canvas,
        Rect::from_xywh(30.4, 40.3, 48.0, 32.0),
        &BoxDecoration::new().set_box_shadow(shadow(Offset::ZERO, 4.0)),
    );
    let drawn = rgba(&renderer, canvas);
    let blended = drawn
        .iter()
        .filter(|pixel| ![[200, 0, 0, 255], [255; 4]].contains(pixel))
        .count();
    assert_eq!(blended, 0, "a shadow between pixels has whole edges");
    assert!(
        drawn[side * 56 + 54] == [200, 0, 0, 255],
        "precondition: the shadow is drawn"
    );
}

/// A circle between two pixels keeps one centre with what surrounds it: the
/// ring of its unblurred shadow, by the spread, and its border of uneven
/// widths. Each edge covers the pixels it crosses as the circle about that
/// centre does, which no fit to the device grid moves (ADR-0425 §4).
///
/// Red-check: recorded as a box shadow, the ring's edge is fitted to the grid and stands half a pixel
/// to one side.
/// ```diff
/// /crates/flui-painting/src/styling/box_shadow_paint.rs
/// -        && sigma == BlurSigma::ZERO
/// +        && sigma != BlurSigma::ZERO
/// ```
/// Red-check: recorded as a `draw_drrect`, the border's edge does.
/// ```diff
/// /crates/flui-painting/src/styling/box_decoration_paint.rs
/// -    let mut band = border.band(&circle_rrect(circle));
/// -    band.edges = edges;
/// -    canvas.draw_border(band);
/// +    let _ = edges;
/// +    let shape = circle_rrect(circle);
/// +    canvas.draw_drrect(
/// +        border.outer_edge(&shape),
/// +        border.inner_edge(&shape),
/// +        &Paint::fill(border.sides()[0].color),
/// +    );
/// ```
#[test]
fn a_circle_keeps_one_centre_with_its_ring() {
    use flui_painting::BoxShape;
    use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, BoxShadow};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let (red, blue) = (Color::rgb(200, 0, 0), Color::rgb(0, 0, 200));
    let rect = Rect::from_xywh(30.5, 37.5, 48.0, 48.0);
    let side = |width| Some(BorderSide::new(red, width, BorderStyle::Solid));
    let circle = |fill: BoxDecoration| fill.set_shape(BoxShape::Circle);
    let shadow = BoxShadow::new(red, Offset::ZERO, 0.0, 4.0);
    let ringed = circle(BoxDecoration::with_color(blue)).set_box_shadow(Some(vec![shadow]));
    let bordered = circle(BoxDecoration::new()).set_border(Some(Border {
        left: side(3.0),
        top: side(5.0),
        right: side(8.0),
        bottom: side(4.0),
    }));
    // The green channel is dark under either colour. An instance's edge is a ramp one pixel
    // wide, a path's four samples a pixel.
    for (what, decoration, radius, tolerance) in [
        ("the shadow's ring", ringed, 28.0, 26.0),
        ("the uneven border", bordered, 24.0, 96.0),
    ] {
        let mut canvas = white_canvas();
        decorate(&mut canvas, rect, &decoration);
        let green: Vec<u8> = rgba(&renderer, canvas)
            .iter()
            .map(|pixel| pixel[1])
            .collect();
        let far = departures(&green, tolerance, |x, y| {
            let from_centre = (x as f64 + 0.5 - 54.5).hypot(y as f64 + 0.5 - 61.5);
            let covered = (radius - from_centre + 0.5).clamp(0.0, 1.0);
            (from_centre > radius - 2.0).then_some(255.0 * (1.0 - covered))
        });
        assert!(
            far.is_empty(),
            "{what}: {} pixels differ, first (x, y, drawn, expected): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
    }
}

/// A quarter turn of a shape turns its shadow: a 48 by 20 rounded
/// rectangle, rounded superellipse, oval and card with four different
/// corners drawn upright match the shapes a quarter turn draws as them,
/// within [`TURN_TOLERANCE`], and both match the convolution.
///
/// Red-check: the corners left in place when the rows are transposed fails the four-corner card.
/// ```diff
/// src/shaders/effects/shadow.wgsl
/// -        rx = vec4<f32>(ry_in.x, ry_in.w, ry_in.z, ry_in.y);
/// -        ry = vec4<f32>(rx_in.x, rx_in.w, rx_in.z, rx_in.y);
/// +        rx = ry_in;
/// +        ry = rx_in;
/// ```
#[test]
fn a_quarter_turn_turns_the_shadow() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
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
        let upright = render(&renderer, shape, sigma, UPRIGHT);
        let turned = render(&renderer, shape.quarter_turned_back(), sigma, QUARTER_TURN);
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

/// The convolution of a box of half sides `half_width` and `half_height`,
/// centred on the origin and drawn under `placement` (no shear), with a
/// Gaussian of `sigma` local units on each local axis, at the centre of
/// device pixel `(x, y)`: the blur a path or a line takes, its device sigma
/// per axis.
fn box_coverage(
    placement: Placement,
    half_width: f64,
    half_height: f64,
    sigma: f64,
    x: usize,
    y: usize,
) -> f64 {
    let (qx, qy) = placement.unturned(x as f64, y as f64);
    let (u, v) = (qx / placement.scale.0, qy / placement.scale.1);
    let across = normal_cdf((u + half_width) / sigma) - normal_cdf((u - half_width) / sigma);
    let down = normal_cdf((v + half_height) / sigma) - normal_cdf((v - half_height) / sigma);
    across * down
}

/// The pixels where `drawn` departs from `expected` by more than `tolerance`
/// levels on a channel, as (x, y, drawn, expected).
fn rgba_departures(
    drawn: &[[u8; 4]],
    expected: &[[u8; 4]],
    tolerance: u8,
) -> Vec<(usize, usize, [u8; 4], [u8; 4])> {
    let side = SIDE as usize;
    drawn
        .iter()
        .zip(expected)
        .enumerate()
        .filter(|(_, (drawn, expected))| {
            drawn
                .iter()
                .zip(expected.iter())
                .any(|(a, b)| a.abs_diff(*b) > tolerance)
        })
        .map(|(index, (drawn, expected))| (index % side, index / side, *drawn, *expected))
        .collect()
}

/// A shader that paints `color` everywhere: a gradient whose stops are both
/// `color`.
fn flat_shader(color: Color) -> flui_painting::paint::Shader {
    flui_painting::paint::Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(1.0, 0.0),
        [color, color],
    )
}

/// A blur of `sigma` local units.
fn blur(sigma: f64) -> MaskFilter {
    MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma")
}

/// A black canvas under `placement`.
fn black_canvas(placement: Placement) -> Canvas {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
        &Paint::fill(Color::BLACK),
    );
    placement.apply(&mut canvas);
    canvas
}

/// The RGBA pixels of `canvas`'s frame.
fn rgba(renderer: &crate::HeadlessRenderer, canvas: Canvas) -> Vec<[u8; 4]> {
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
/// middle, half blue. The rectangle is drawn upright, under a scale of 2 by
/// 0.5 (which blurs 12 device pixels across and 3 down), and turned 45 degrees under 2 by 0.5.
///
/// Red-check: with `FramePainter::draw_mask_blurred_shader` drawing nothing, each shape's shader fill
/// has a hard edge, past the tolerance on its fringe.
/// ```diff
/// src/painter/mask_blur.rs
/// -        let Some(filter) = paint.mask_filter else {
/// +        let Some(filter) = paint.mask_filter.filter(|_| false) else {
/// ```
#[test]
fn a_shaded_shape_keeps_its_mask_blur() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 6.0;
    let gradient = flui_painting::paint::Shader::simple_linear(
        Offset::new(-20.0, 0.0),
        Offset::new(20.0, 0.0),
        crate::tests::support::straight_srgb([Color::BLACK, Color::BLUE]),
    );
    let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
    // The paint's own colour is red: the shader supplies the colour.
    let paint = Paint::fill(Color::RED)
        .with_shader(gradient)
        .with_mask_filter(filter);
    let rect = Shape::new(40.0, 40.0, SHARP);
    let rounded = Shape::new(40.0, 40.0, circular(10.0));
    let circle = Shape::new(40.0, 40.0, circular(20.0));
    // Under `scale(2, 0.5)` the per-axis blur is 12 device pixels across and 3
    // down (`box_coverage`), matching an unhinted rectangle path.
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
        let pixels = rgba(&renderer, canvas);
        let red = pixels.iter().map(|pixel| pixel[0]).collect::<Vec<u8>>();
        let coverage_at = |x: usize, y: usize| placement.blurred_coverage(shape, sigma, x, y);
        let far = departures(&red, TOLERANCE, |x, y| {
            Some(255.0 * (1.0 - coverage_at(x, y)))
        });
        assert!(
            far.is_empty(),
            "{name}: {} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
        // The gradient's middle is half blue, under the shape's coverage.
        let middle = pixels[side * 64 + 64];
        let blue = 255.0 * (1.0 - 0.5 * coverage_at(64, 64));
        assert!(
            (f64::from(middle[2]) - blue).abs() <= TOLERANCE,
            "{name}: the middle is the gradient's middle, {middle:?}, blue {blue}"
        );
    }

    // Turned 45 degrees under `scale(2, 0.5)` the blur leans across the device's axes.
    let turned_squashed = Placement {
        turn: std::f64::consts::FRAC_PI_4,
        scale: (2.0, 0.5),
        shear: 0.0,
    };
    let mut shaded_canvas = black_canvas(turned_squashed);
    shaded_canvas.draw_rect(
        rect.rect(),
        &Paint::fill(Color::RED)
            .with_shader(flat_shader(Color::BLUE))
            .with_mask_filter(filter),
    );
    let mut plain_canvas = black_canvas(turned_squashed);
    plain_canvas.draw_rect(
        rect.rect(),
        &Paint::fill(Color::BLUE).with_mask_filter(filter),
    );
    let far = rgba_departures(
        &rgba(&renderer, shaded_canvas),
        &rgba(&renderer, plain_canvas),
        TOLERANCE as u8,
    );
    assert!(
        far.is_empty(),
        "turned squashed rectangle: {} pixels depart from plain blur, first: {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
}

/// A path filled by a gradient through `MaskFilter::blur(Normal)` is the
/// gradient times the path's convolution with a Gaussian of `sigma` local
/// units, at every pixel within [`TOLERANCE`] on red and on blue: a 32 by 96
/// box under a scale of 2 by 0.5, which blurs 8 device pixels across and 2
/// down, and a 48 by 32 box turned 30 degrees. The box is drawn edge by edge,
/// so it takes the path's coverage blur, not a shape's.
///
/// Red-check: the device sigma taken as `sigma * max_scale` on both axes blurs the scaled box 8
/// pixels down.
/// ```diff
/// src/record/state_stack.rs
/// -        let sigma = flui_painting::paint::FilterLength::try_new(sigma).ok()?;
/// +        let widest = sigma * f64::from(self.max_scale());
/// +        let sigma = flui_painting::paint::FilterLength::try_new(widest).ok()?;
/// @@
/// -            &self.current_transform_matrix(),
/// -        );
/// -        blur.lengths()
/// +            &flui_foundation::geometry::Matrix4::IDENTITY,
/// +        );
/// +        blur.lengths()
/// ```
/// Red-check: with the shader's fill left out the blurred coverage stays white.
/// ```diff
/// src/painter/mask_blur.rs
/// -        if !box_drawn {
/// +        if !box_drawn && extent.width() < 0.0 {
/// ```
#[test]
fn a_shaded_path_is_its_gradient_times_its_blurred_coverage() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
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
            crate::tests::support::straight_srgb([Color::RED, Color::BLUE]),
        );
        let filter = MaskFilter::blur(BlurStyle::Normal, sigma).expect("a finite positive sigma");
        canvas.draw_path(
            &path,
            &Paint::fill(Color::WHITE)
                .with_shader(gradient)
                .with_mask_filter(filter),
        );
        let pixels = rgba(&renderer, canvas);

        // The gradient's position at the device pixel centre, and what lands
        // there.
        let expected = |x: usize, y: usize| {
            let coverage = box_coverage(placement, half_width, half_height, sigma, x, y);
            let (qx, _) = placement.unturned(x as f64, y as f64);
            let t = ((qx / placement.scale.0 + half_width) / (2.0 * half_width)).clamp(0.0, 1.0);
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

/// Draws `shaded` with a red paint that holds a flat blue shader and draws
/// `plain` with a blue paint, each built by `paint` with a mask filter, and
/// asserts both draw the same pixels within [`TOLERANCE`]: a shader through
/// the blurred coverage is the plain blurred draw of its colour.
fn assert_shaded_as_plain(
    renderer: &crate::HeadlessRenderer,
    name: &str,
    paint: impl Fn(Color) -> Paint,
    shaded: impl Fn(&mut Canvas, &Paint),
    plain: impl Fn(&mut Canvas, &Paint),
) {
    let mut shaded_canvas = black_canvas(UPRIGHT);
    shaded(
        &mut shaded_canvas,
        &paint(Color::RED).with_shader(flat_shader(Color::BLUE)),
    );
    let mut plain_canvas = black_canvas(UPRIGHT);
    plain(&mut plain_canvas, &paint(Color::BLUE));
    let (shaded, plain) = (rgba(renderer, shaded_canvas), rgba(renderer, plain_canvas));
    let far = rgba_departures(&shaded, &plain, TOLERANCE as u8);
    assert!(
        far.is_empty(),
        "{name}: {} pixels depart from the plain blur, first (x, y, shaded, plain): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
    let fringe = plain
        .iter()
        .filter(|pixel| (32..224).contains(&pixel[2]))
        .count();
    assert!(
        fringe > 50,
        "{name}: precondition: the plain draw is blurred, {fringe} fringe pixels"
    );
}

/// A rectangle stroked 24 wide under a miter limit of 4, and an acute path
/// stroked 12 wide under a limit of 8, whose miter reaches 33 units past its
/// corner, keep their blur through a shader: each draws as its plain blurred
/// stroke, miter tips and the blur past them included.
///
/// Red-check: without the stroke's term in `blurred_extent` the layer cuts the blur past the miters.
/// ```diff
/// src/painter/mask_blur.rs
/// -    let reach = stroke + 3.0 * sigma + 2.0 * local_per_device;
/// +    let reach = 3.0 * sigma + 2.0 * local_per_device;
/// ```
/// Red-check: with the fill left a stroke the shader draws the extent's outline, leaving the stroke's
/// inside dark.
/// ```diff
/// src/painter/mask_blur.rs
/// -        fill.style = PaintStyle::Fill;
/// ```
#[test]
fn a_shaded_stroke_keeps_its_blur_past_its_miters() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{Path, StrokeJoin};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mitred = |width: f64, limit: f64| {
        move |color: Color| {
            Paint::stroke(color, width)
                .with_stroke_join(StrokeJoin::Miter)
                .with_stroke_miter_limit(limit)
                .with_mask_filter(blur(4.0))
        }
    };
    let rect = Rect::from_ltrb(-24.0, -24.0, 24.0, 24.0);
    assert_shaded_as_plain(
        &renderer,
        "rectangle",
        mitred(24.0, 4.0),
        |canvas, paint| canvas.draw_rect(rect, paint),
        |canvas, paint| canvas.draw_path(&Path::rectangle(rect), paint),
    );
    let mut vee = Path::new();
    vee.move_to(Point::new(-44.0, -8.0));
    vee.line_to(Point::new(0.0, 0.0));
    vee.line_to(Point::new(-44.0, 8.0));
    let draw_vee = |canvas: &mut Canvas, paint: &Paint| canvas.draw_path(&vee, paint);
    assert_shaded_as_plain(
        &renderer,
        "acute path",
        mitred(12.0, 8.0),
        draw_vee,
        draw_vee,
    );
}

/// An oval, a rounded superellipse, a stroked oval and a line drawn through
/// a shader with a mask filter each keep the blur: each draws as the plain
/// blurred draw of the same outline.
///
/// Red-check: without the `draw_mask_blurred_shader` call in `draw_oval`, `draw_rsuperellipse` or
/// `draw_line`, that draw is no longer the plain blurred one.
/// ```diff
/// src/painter/draw.rs
/// -        if self.draw_mask_blurred_shader(rect, is_stroke(paint), paint, |painter, mask| {
/// -            painter.draw_path(&flui_painting::paint::Path::oval(rect), mask);
/// +        if paint.mask_filter.is_none() && self.draw_mask_blurred_shader(rect, is_stroke(paint), paint, |painter, mask| {
/// +            painter.draw_path(&flui_painting::paint::Path::oval(rect), mask);
/// ```
/// ```diff
/// src/painter/draw.rs
/// -        if self.draw_mask_blurred_shader(
/// -            rsuperellipse.outer_rect(),
/// +        if paint.mask_filter.is_none() && self.draw_mask_blurred_shader(
/// +            rsuperellipse.outer_rect(),
/// ```
/// ```diff
/// src/painter/draw.rs
/// -        if self.draw_mask_blurred_shader(
/// -            flui_foundation::geometry::Rect::from_ltrb(p1.x, p1.y, p2.x, p2.y),
/// +        if paint.mask_filter.is_none() && self.draw_mask_blurred_shader(
/// +            flui_foundation::geometry::Rect::from_ltrb(p1.x, p1.y, p2.x, p2.y),
/// ```
#[test]
fn a_shaded_oval_superellipse_and_line_keep_their_blur() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::Path;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let fill = |color: Color| Paint::fill(color).with_mask_filter(blur(4.0));
    let stroke =
        |width: f64| move |color: Color| Paint::stroke(color, width).with_mask_filter(blur(4.0));
    let oval = Rect::from_ltrb(-30.0, -18.0, 30.0, 18.0);
    let superellipse =
        RSuperellipse::from_rect_circular(Rect::from_ltrb(-30.0, -20.0, 30.0, 20.0), 12.0);
    assert_shaded_as_plain(
        &renderer,
        "oval",
        fill,
        |canvas, paint| canvas.draw_oval(oval, paint),
        |canvas, paint| canvas.draw_path(&Path::oval(oval), paint),
    );
    assert_shaded_as_plain(
        &renderer,
        "stroked oval",
        stroke(8.0),
        |canvas, paint| canvas.draw_oval(oval, paint),
        |canvas, paint| canvas.draw_path(&Path::oval(oval), paint),
    );
    assert_shaded_as_plain(
        &renderer,
        "rounded superellipse",
        fill,
        |canvas, paint| canvas.draw_rsuperellipse(superellipse, paint),
        |canvas, paint| canvas.draw_path(&Path::from_rsuperellipse(superellipse), paint),
    );
    let draw_line = |canvas: &mut Canvas, paint: &Paint| {
        canvas.draw_line(Point::new(-30.0, 0.0), Point::new(30.0, 0.0), paint);
    };
    assert_shaded_as_plain(&renderer, "line", stroke(10.0), draw_line, draw_line);
}

/// A circle of radius zero, filled or stroked, through a shader and a mask
/// filter, draws as the same paint without the mask filter: the renderer's
/// own rule for a circle with no radius holds. A negative radius, which the
/// same guard leaves to that rule, stops a debug canvas before it records.
/// The outline of such a circle is empty too, so the guard of `draw_circle`
/// saves a layer and no pixel of this test tells it from its absence.
#[test]
fn a_shaded_circle_of_no_radius_draws_as_without_its_blur() {
    use flui_foundation::geometry::Point;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let shaded = |paint: Paint| paint.with_shader(flat_shader(Color::BLUE));
    for (name, paint) in [
        ("filled", shaded(Paint::fill(Color::RED))),
        ("stroked", shaded(Paint::stroke(Color::RED, 8.0))),
    ] {
        let draw = |paint: &Paint| {
            let mut canvas = black_canvas(UPRIGHT);
            canvas.draw_circle(Point::new(0.0, 0.0), 0.0, paint);
            rgba(&renderer, canvas)
        };
        let blurred = draw(&paint.clone().with_mask_filter(blur(4.0)));
        let far = rgba_departures(&blurred, &draw(&paint), 0);
        assert!(
            far.is_empty(),
            "{name}: {} pixels differ, first (x, y, blurred, unblurred): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
    }
}

/// A line 40 by 16 under a scale of 2 by 0.5, blurred by a sigma of 3, is
/// the convolution of its box with a Gaussian of 3 local units on each local
/// axis: 6 device pixels across and 1.5 down.
///
/// Red-check: with the line's device sigma taken as `sigma * max_scale` on both axes it blurs 6
/// pixels down.
/// ```diff
/// src/record/state_stack.rs
/// -        let sigma = flui_painting::paint::FilterLength::try_new(sigma).ok()?;
/// +        let widest = sigma * f64::from(self.max_scale());
/// +        let sigma = flui_painting::paint::FilterLength::try_new(widest).ok()?;
/// @@
/// -            &self.current_transform_matrix(),
/// -        );
/// -        blur.lengths()
/// +            &flui_foundation::geometry::Matrix4::IDENTITY,
/// +        );
/// +        blur.lengths()
/// ```
#[test]
fn a_blurred_line_takes_its_sigma_per_axis() {
    use flui_foundation::geometry::Point;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 3.0;
    let placement = Placement {
        scale: (2.0, 0.5),
        ..UPRIGHT
    };
    let mut canvas = black_canvas(placement);
    canvas.draw_line(
        Point::new(-20.0, 0.0),
        Point::new(20.0, 0.0),
        &Paint::stroke(Color::RED, 16.0).with_mask_filter(blur(sigma)),
    );
    let pixels = rgba(&renderer, canvas);
    let red = pixels.iter().map(|pixel| pixel[0]).collect::<Vec<u8>>();
    let far = departures(&red, TOLERANCE, |x, y| {
        Some(255.0 * box_coverage(placement, 20.0, 8.0, sigma, x, y))
    });
    assert!(
        far.is_empty(),
        "{} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
}

/// A path box under a scale of 4 by 0.5, blurred by a sigma of 4, takes 16
/// device pixels across, past the eight a texel's pass holds, and 2 down: the
/// tile runs at two pixels a texel across and one down, and the result is
/// still the box's convolution with a Gaussian of 4 local units each way: a
/// texel an edge crosses holds the share of it the box covers.
///
/// Red-check: with the axes of the texel swapped where a silhouette is placed in its mask, the blur is
/// wrong across.
/// ```diff
/// src/replay/path_shadow.rs
/// -        let [across, down] = texel;
/// +        let [down, across] = texel;
/// ```
/// Red-check: each axis blurred with the other's sigma is wrong too.
/// ```diff
/// src/record/stage_geometry.rs
/// -            passes: BlurPass::pair(sigma_texels, blur.correlation()),
/// +            passes: BlurPass::pair([sigma_texels[1], sigma_texels[0]], blur.correlation()),
/// ```
#[test]
fn a_wide_path_blur_samples_each_axis_at_its_own_texel() {
    use flui_foundation::geometry::Point;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 4.0;
    let placement = Placement {
        scale: (4.0, 0.5),
        ..UPRIGHT
    };
    let (half_width, half_height) = (8.0, 48.0);
    let mut path = flui_painting::paint::Path::new();
    path.move_to(Point::new(-half_width, -half_height));
    path.line_to(Point::new(half_width, -half_height));
    path.line_to(Point::new(half_width, half_height));
    path.line_to(Point::new(-half_width, half_height));
    path.close();
    let mut canvas = black_canvas(placement);
    canvas.draw_path(
        &path,
        &Paint::fill(Color::RED).with_mask_filter(blur(sigma)),
    );
    let red = rgba(&renderer, canvas)
        .iter()
        .map(|pixel| pixel[0])
        .collect::<Vec<u8>>();
    let far = departures(&red, TOLERANCE, |x, y| {
        Some(255.0 * box_coverage(placement, half_width, half_height, sigma, x, y))
    });
    assert!(
        far.is_empty(),
        "{} pixels past the tolerance, first (x, y, drawn, convolution): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
}

/// A blurred rectangle through a flat blue shader keeps its paint's alpha
/// and blend mode: each pixel is the background moved toward what the same
/// paint draws without the blur, by the blurred coverage, at half alpha over
/// black, opaque `Multiply` over green, and both. A separable blend of a
/// premultiplied source is linear in it, so a coverage `c` scales the
/// source and moves each channel `c` of the way.
///
/// Red-check: with the layer composited `SrcOver` instead of by the paint's blend mode the multiplied
/// rows turn blue.
/// ```diff
/// src/painter/mask_blur.rs
/// -        if !self.save_isolated_layer(extent, paint.blend_mode) {
/// +        if !self.save_isolated_layer(extent, BlendMode::SrcOver) {
/// ```
/// Red-check: with the coverage drawn in the paint's own colour, its half alpha halves the blur.
/// ```diff
/// src/painter/mask_blur.rs
/// -        mask.color = Color::WHITE;
/// ```
#[test]
fn a_shaded_blur_keeps_its_paint_alpha_and_blend() {
    use flui_painting::paint::BlendMode;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 6.0;
    let shape = Shape::new(40.0, 40.0, SHARP);
    let cases = [
        (
            "half alpha over black",
            Color::BLACK,
            128,
            BlendMode::SrcOver,
        ),
        (
            "multiply over green",
            Color::GREEN,
            255,
            BlendMode::Multiply,
        ),
        (
            "half alpha multiply over green",
            Color::GREEN,
            128,
            BlendMode::Multiply,
        ),
    ];
    let side = SIDE as usize;
    for (name, background, alpha, blend) in cases {
        let draw = |paint: &Paint| {
            let mut canvas = Canvas::new();
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIDE), f64::from(SIDE)),
                &Paint::fill(background),
            );
            UPRIGHT.apply(&mut canvas);
            canvas.draw_rect(shape.rect(), paint);
            rgba(&renderer, canvas)
        };
        let paint = Paint::fill(Color::RED.with_alpha(alpha))
            .with_blend_mode(blend)
            .with_shader(flat_shader(Color::BLUE));
        let pixels = draw(&paint.clone().with_mask_filter(blur(sigma)));
        let under = draw(&paint)[side * 64 + 64];
        let [red, green, blue, _] = background.to_rgba8();
        let ground = [red, green, blue].map(f64::from);
        if blend == BlendMode::Multiply {
            assert_eq!(
                under[2], 0,
                "{name}: precondition: blue times green is black"
            );
        }
        let far = (0..side * side)
            .filter_map(|index| {
                let (x, y) = (index % side, index / side);
                let coverage = UPRIGHT.blurred_coverage(shape, sigma, x, y);
                let want: [f64; 3] = std::array::from_fn(|channel| {
                    ground[channel] + coverage * (f64::from(under[channel]) - ground[channel])
                });
                let drawn = pixels[index];
                (0..3)
                    .any(|channel| (f64::from(drawn[channel]) - want[channel]).abs() > TOLERANCE)
                    .then_some((x, y, drawn, want.map(f64::round)))
            })
            .collect::<Vec<(usize, usize, [u8; 4], [f64; 3])>>();
        assert!(
            far.is_empty(),
            "{name}: {} pixels past the tolerance, first (x, y, drawn, expected): {:?}",
            far.len(),
            &far[..far.len().min(4)]
        );
    }
}

/// A fragment program through a mask filter sees the `uv` it sees without
/// one: 0 to 1 across the rectangle it fills, not across the blur's wider
/// extent. On the rectangle's middle row, three sigma and more inside its
/// edges, the program's red is `255 * uv.x`.
///
/// Red-check: with the extent filled by `draw_rect` for a fragment program too, `uv` spans the
/// extent.
/// ```diff
/// src/record/batches/shader_fills.rs
/// -        if uv_box.width() <= 0.0 || uv_box.height() <= 0.0 {
/// +        if cover.width() >= 0.0 {
/// ```
#[test]
fn a_blurred_fragment_program_keeps_its_uv_on_its_box() {
    use flui_painting::paint::{FragmentProgram, Shader};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let program = FragmentProgram::try_new(
        "uv_ramp",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, 0.0, 1.0 - uv.x, 1.0);
        }",
        0,
    )
    .expect("a valid fragment program");
    let sigma = 3.0;
    let (left, width) = (-40.0, 80.0);
    let mut canvas = black_canvas(UPRIGHT);
    canvas.draw_rect(
        Rect::from_xywh(left, -20.0, width, 40.0),
        &Paint::fill(Color::WHITE)
            .with_shader(Shader::fragment(program.shader()))
            .with_mask_filter(blur(sigma)),
    );
    let pixels = rgba(&renderer, canvas);
    let side = SIDE as usize;
    let box_left = CENTRE + left;
    let far = (34..=94_usize)
        .filter_map(|x| {
            let uv = (x as f64 + 0.5 - box_left) / width;
            let drawn = pixels[side * 64 + x];
            ((f64::from(drawn[0]) - 255.0 * uv).abs() > TOLERANCE).then_some((
                x,
                drawn,
                (255.0 * uv).round(),
            ))
        })
        .collect::<Vec<(usize, [u8; 4], f64)>>();
    assert!(
        far.is_empty(),
        "{} pixels off the box's uv, first (x, drawn, expected red): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
}

/// Under a scale of 1 by 1e-5 a blur's extent reaches millions of local
/// units down, past what a clip packs; the shaded blur draws and the frame
/// renders, its other draws intact.
///
/// The shaded blur opens its layer by its own bounds (`save_isolated_layer`) and draws no more than the
/// clip shows (`clipped_extent`).
#[test]
fn a_shaded_blur_under_a_nearly_singular_transform_renders() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::GREEN),
    );
    canvas.save();
    canvas.translate(CENTRE, CENTRE);
    canvas.scale(1.0, 1e-5);
    canvas.draw_rect(
        Rect::from_xywh(-20.0, -20.0, 40.0, 40.0),
        &Paint::fill(Color::RED)
            .with_shader(flat_shader(Color::BLUE))
            .with_mask_filter(blur(8.0)),
    );
    canvas.restore();
    let pixels = rgba(&renderer, canvas);
    assert_eq!(pixels[SIDE as usize * 8 + 8], [0, 255, 0, 255]);
}

/// A blur narrower than any pixel shows leaves a shape its own sharp edge: a rounded rectangle
/// and a circle through a mask filter are filled within a pixel of their outline, and a card with
/// an inset shadow neither moved nor spread is lit, at a sigma that adds nothing to a coordinate
/// of the shape and at one the least the shape's instance blurs by.
///
/// Red-check: with the stated sigma handed to the instance the rounded rectangle loses its corners.
/// ```diff
/// src/record/batches/shadows.rs
/// -    if across.max(down) < LEAST_SHAPE_BLUR {
/// +    if across.max(down) < 0.0 {
/// ```
#[test]
fn the_least_blur_leaves_a_shape_its_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let card = Rect::from_ltrb(-40.0, -48.0, 40.0, 48.0);
    let rounded = Shape::corners(80.0, 96.0, [circular(12.0); 4]);
    let circle = Shape::corners(80.0, 80.0, [circular(40.0); 4]);
    for sigma in [1.0e-7, 1.0 / 64.0] {
        for (name, shape) in [("rounded", rounded), ("circle", circle)] {
            let mut canvas = black_canvas(UPRIGHT);
            canvas.draw_rrect(
                shape.rrect(),
                &Paint::fill(Color::WHITE).with_mask_filter(blur(sigma)),
            );
            let far = departures(&red_channel(&renderer, canvas), 1.0, |x, y| {
                let (x, y) = UPRIGHT.unturned(x as f64, y as f64);
                shape.contains_by(1.0, x, y).then_some(255.0)
            });
            assert!(
                far.is_empty(),
                "{name} at {sigma}: {} dark, {:?}",
                far.len(),
                far[0]
            );
        }
        let mut canvas = white_canvas();
        UPRIGHT.apply(&mut canvas);
        canvas.draw_box_shadow(
            RRect::from_rect_circular(card, 12.0),
            BoxShadowSide::inset(0.0),
            Offset::ZERO,
            BlurSigma::try_new(sigma).expect("a finite positive sigma"),
            Color::BLACK,
        );
        let far = departures(&red_channel(&renderer, canvas), 1.0, |x, y| {
            let (x, y) = UPRIGHT.unturned(x as f64, y as f64);
            rounded.contains_by(1.0, x, y).then_some(255.0)
        });
        assert!(
            far.is_empty(),
            "inset at {sigma}: {} dark, {:?}",
            far.len(),
            far[0]
        );
    }
}

/// A stroke of negative width is a hairline, for the blur's extent as for
/// its outline: a shaded, blurred rectangle stroked -10 wide draws as one
/// stroked 0 wide.
///
/// Red-check: with the extent grown by the signed width the layer cuts the hairline's blur.
/// ```diff
/// src/painter/mask_blur.rs
/// -        0.5 * paint.stroke_width.max(0.0) * paint.stroke_miter_limit.max(std::f64::consts::SQRT_2)
/// +        0.5 * paint.stroke_width * paint.stroke_miter_limit.max(std::f64::consts::SQRT_2)
/// ```
#[test]
fn a_shaded_blur_of_a_negative_stroke_is_a_hairline() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let draw = |width: f64| {
        let mut paint = Paint::stroke(Color::RED, 1.0)
            .with_shader(flat_shader(Color::BLUE))
            .with_mask_filter(blur(4.0));
        paint.stroke_width = width;
        let mut canvas = black_canvas(UPRIGHT);
        canvas.draw_rect(Rect::from_ltrb(-24.0, -24.0, 24.0, 24.0), &paint);
        rgba(&renderer, canvas)
    };
    let hairline = draw(0.0);
    let far = rgba_departures(&draw(-10.0), &hairline, 0);
    assert!(
        far.is_empty(),
        "{} pixels differ, first (x, y, negative, hairline): {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );
    assert!(
        hairline.iter().any(|pixel| pixel[2] > 8),
        "precondition: the hairline draws"
    );
}

/// Every shape draw (`draw_rect`, `draw_rrect`, `draw_rsuperellipse`, `draw_circle`, `draw_oval`,
/// and a hinted `Path::rectangle`) blurs through `MaskFilter::blur(Normal, sigma)` as the same
/// outline drawn as a path of segments does, whose coverage two passes blur: under a stretch of
/// 2 by 0.5, a shear of 0.35, a stretch turned under another, where the blur leans across the
/// device's axes, and a wide blur squeezed thin and turned. The shape integrates eight rows and the
/// path blurs a mask of whole pixels in two passes, each with its own error, so the two are held to
/// [`ROUTES_APART`]; the oval under the turned stretch comes nearest to it.
///
/// Red-check: the path's second pass kept on its axis is past the bar under the shear and the turned
/// stretch.
/// ```diff
/// src/record/stage_geometry.rs
/// -        line[beside] = correlation * sigma[beside] / sigma[along];
/// ```
/// Red-check: its texel taken from the deviations of the axes is past the bar for the thin blur.
/// ```diff
/// src/record/stage_geometry.rs
/// -        let alone = beside_the_line(blur.correlation());
/// +        let alone = 1.0;
/// ```
#[test]
fn shapes_and_paths_blur_alike_under_any_map() {
    use flui_foundation::geometry::Point;
    use flui_painting::paint::{Path, PathCommand};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let sigma = 4.0;
    let paint = |sigma| Paint::fill(Color::RED).with_mask_filter(blur(sigma));
    let squashed = Placement {
        scale: (2.0, 0.5),
        ..UPRIGHT
    };
    let sheared = Placement {
        shear: 0.35,
        ..UPRIGHT
    };

    // Strip any `ShapeHint` by copying commands into a fresh `Path::new()`.
    let unhinted = |source: Path| {
        let mut out = Path::new();
        for cmd in source.commands() {
            match cmd {
                PathCommand::MoveTo(p) => out.move_to(p),
                PathCommand::LineTo(p) => out.line_to(p),
                PathCommand::QuadraticTo(c, p) => out.quadratic_bezier_to(c, p),
                PathCommand::CubicTo(c1, c2, p) => out.cubic_to(c1, c2, p),
                PathCommand::Close => out.close(),
            }
        }
        assert!(
            out.rect_hint().is_none()
                && out.rrect_hint().is_none()
                && out.oval_hint().is_none()
                && out.rsuperellipse_hint().is_none(),
            "precondition: unhinted path carries no shape hint"
        );
        out
    };

    let box_rect = Rect::from_ltrb(-16.0, -40.0, 16.0, 40.0);
    let rrect = RRect::from_rect_circular(box_rect, 8.0);
    let rse = RSuperellipse::from_rect_circular(box_rect, 8.0);
    let oval_rect = Rect::from_ltrb(-20.0, -32.0, 20.0, 32.0);
    let circle_r = 18.0_f64;

    // 1. Exact oracle check for `draw_rect` at `scale(2.0, 0.5)`: 8 device px
    //    across and 2 down (`box_coverage`).
    let mut rect_canvas = black_canvas(squashed);
    rect_canvas.draw_rect(box_rect, &paint(sigma));
    let rect_red = rgba(&renderer, rect_canvas)
        .iter()
        .map(|pixel| pixel[0])
        .collect::<Vec<u8>>();
    let far = departures(&rect_red, TOLERANCE, |x, y| {
        Some(255.0 * box_coverage(squashed, 16.0, 40.0, sigma, x, y))
    });
    assert!(
        far.is_empty(),
        "draw_rect at 2 by 0.5: {} pixels past box_coverage, first: {:?}",
        far.len(),
        &far[..far.len().min(4)]
    );

    // 2. Shape-vs-unhinted-path parity across all 5 shapes + hinted Path under
    //    the stretch, the shear and the turned stretch.
    type DrawShape<'a> = &'a dyn Fn(&mut Canvas, &Paint);
    let unhinted_rect = unhinted(Path::rectangle(box_rect));
    let unhinted_rrect = unhinted(Path::from_rrect(rrect));
    let unhinted_rse = unhinted(Path::from_rsuperellipse(rse));
    let unhinted_circle = unhinted(Path::circle(Point::ZERO, circle_r));
    let unhinted_oval = unhinted(Path::oval(oval_rect));
    let shapes: [(&str, DrawShape<'_>, &Path); 6] = [
        ("rect", &|c, p| c.draw_rect(box_rect, p), &unhinted_rect),
        ("rrect", &|c, p| c.draw_rrect(rrect, p), &unhinted_rrect),
        (
            "rsuperellipse",
            &|c, p| c.draw_rsuperellipse(rse, p),
            &unhinted_rse,
        ),
        (
            "circle",
            &|c, p| c.draw_circle(Point::ZERO, circle_r, p),
            &unhinted_circle,
        ),
        ("oval", &|c, p| c.draw_oval(oval_rect, p), &unhinted_oval),
        (
            "hinted rect path",
            &|c, p| c.draw_path(&Path::rectangle(box_rect), p),
            &unhinted_rect,
        ),
    ];
    let turned = Placement {
        turn: 0.5,
        scale: (1.4, 0.5),
        shear: 0.0,
    };
    let thin = Placement {
        turn: 0.6,
        scale: (4.0, 0.25),
        shear: 0.0,
    };
    for (placement_name, placement, sigma) in [
        ("2 by 0.5", squashed, sigma),
        ("shear 0.35", sheared, sigma),
        ("a turned stretch", turned, sigma),
        ("a turned thin stretch", thin, 8.0),
    ] {
        let paint = paint(sigma);
        for (shape_name, draw_shape, path) in shapes {
            let mut shape_canvas = black_canvas(placement);
            draw_shape(&mut shape_canvas, &paint);
            let mut path_canvas = black_canvas(placement);
            path_canvas.draw_path(path, &paint);
            let diff = rgba_departures(
                &rgba(&renderer, shape_canvas),
                &rgba(&renderer, path_canvas),
                ROUTES_APART,
            );
            assert!(
                diff.is_empty(),
                "{shape_name} under {placement_name}: {} pixels differ from unhinted path, first: {:?}",
                diff.len(),
                &diff[..diff.len().min(4)]
            );
        }
    }
}
