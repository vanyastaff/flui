//! A shape thinner than one device pixel covers its area.
//!
//! Each case draws one black shape on the white a headless capture clears to,
//! in a linear 8-bit target, and reads its coverage back as one minus red.
//! The oracle is the exact area the shape covers in each pixel: the shape as a
//! polygon (its curves sampled finely), mapped by the same affine map, clipped
//! to the pixel's square. Two bounds hold every case, at four sub-pixel
//! phases, upright, turned by 17 degrees and turned with a non-uniform scale:
//!
//! - the summed coverage is the shape's area within [`SUM_TOLERANCE`] of it,
//!   plus half an 8-bit level per pixel for the readback's rounding;
//! - no pixel is further than [`PIXEL_LEVELS`] 8-bit levels from its exact
//!   area.
//!
//! The shapes:
//! - rectangles 0.02 to 0.7 wide, also on the grid at half scale, lines 0.05
//!   and 0.3 wide, a 0.3 square, rounded rectangles 0.7 and 0.6 wide with four
//!   independent circular or elliptical corners, a superellipse 0.6 wide and
//!   a round superellipse 0.8 across;
//! - strokes 0.05 to 0.7 wide of a rounded rectangle with four independent
//!   corners, and the strokes and a ring of boxes under three pixels across,
//!   on either side of the band instance's bound;
//! - boxes 20 by 14 sheared across, whose corners two sides cut unequally;
//! - circles of radius 0.1 to 0.5 and a 0.6 by 0.2 oval;
//! - shapes one to two pixels across their longer axis and under one across
//!   their shorter, where the point coverage blends into the field;
//! - a thin rounded rectangle and a thin circle filled through a linear,
//!   radial and sweep gradient, an image and a fragment program.
//!
//! On CI the GPU readback step runs this module with `FLUI_REQUIRE_GPU`, so a
//! missing adapter fails it there instead of skipping it.

use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{FragmentProgram, Image, ImageShader, Paint, Shader, TileMode},
    styling::Color,
};

/// The target's side in pixels.
const SIDE: u32 = 64;

/// The summed coverage of a shape may differ from its area by this fraction
/// of it.
const SUM_TOLERANCE: f64 = 1.0 / 16.0;

/// The most one pixel's coverage may differ from the area the shape covers in
/// it, in 8-bit levels: what the one-pixel smoothstep edge already makes of a
/// sharp corner of a shape a pixel or more across, which the ends of a thin
/// rectangle are. A pixel whose centre lies `1/2 - v` pixels inside a
/// right-angled corner on both axes reads `1 - 3v² + 2v³` over an area of
/// `(1 - v)²`; the excess `2v(1 - v)²` peaks at `v = 1/3`, 8/27 of a pixel.
const PIXEL_LEVELS: f64 = 255.0 * 8.0 / 27.0;

/// The centres the shapes are drawn at: a pixel's centre, a pixel's corner, a
/// quarter pixel off both and a phase that is none of these.
const PHASES: [(f64, f64); 4] = [(32.5, 32.5), (32.0, 32.0), (32.25, 32.75), (32.27, 31.61)];

/// The headless renderer, or `None` on a host without a usable GPU; a run
/// that sets `FLUI_REQUIRE_GPU` fails instead.
fn renderer_or_skip() -> Option<HeadlessRenderer> {
    match pollster::block_on(HeadlessRenderer::try_new()) {
        Ok(renderer) => Some(renderer),
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set and no GPU is usable: {error}"
            );
            eprintln!("skipping: no usable GPU ({error})");
            None
        }
    }
}

/// A 2D affine map, `device = (a x + c y + tx, b x + d y + ty)`.
#[derive(Clone, Copy, Debug)]
struct Affine {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

impl Affine {
    fn apply(self, [x, y]: [f64; 2]) -> [f64; 2] {
        [
            self.a * x + self.c * y + self.tx,
            self.b * x + self.d * y + self.ty,
        ]
    }

    fn matrix(self) -> Matrix4 {
        Matrix4::new(
            self.a, self.b, 0.0, 0.0, self.c, self.d, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, self.tx,
            self.ty, 0.0, 1.0,
        )
    }
}

/// How a case places its shape, centred at the origin of its own space.
#[derive(Clone, Copy, Debug)]
enum Placement {
    /// Moved to the centre only.
    Upright,
    /// Scaled by one half on the device grid, so a fill's edges fit to the
    /// grid where it is a pixel across (ADR-0425 §4).
    Halved,
    /// Turned by 17 degrees.
    Turned,
    /// Turned by 17 degrees, then scaled by 1.5 across and 0.75 down, so its
    /// axes are no longer perpendicular on the device.
    Stretched,
    /// Sheared across by twice its height, so a pixel is wider across its upright sides than
    /// across its level ones.
    Sheared,
}

impl Placement {
    fn at(self, (cx, cy): (f64, f64)) -> Affine {
        let (sin, cos) = 17.0_f64.to_radians().sin_cos();
        let (a, b, c, d) = match self {
            Self::Upright => (1.0, 0.0, 0.0, 1.0),
            Self::Halved => (0.5, 0.0, 0.0, 0.5),
            Self::Turned => (cos, sin, -sin, cos),
            Self::Stretched => (1.5 * cos, 0.75 * sin, -1.5 * sin, 0.75 * cos),
            Self::Sheared => (1.0, 0.0, 2.0, 1.0),
        };
        Affine {
            a,
            b,
            c,
            d,
            tx: cx,
            ty: cy,
        }
    }
}

/// A shape and the exact region it covers: `(sign, polygon)` pieces, each
/// convex, whose signed areas add up to the shape's; `pieces` in the shape's
/// own space, `device_pieces` in device pixels.
struct Shape {
    name: String,
    draw: Box<dyn Fn(&mut Canvas)>,
    pieces: Vec<(f64, Vec<[f64; 2]>)>,
    device_pieces: Vec<(f64, Vec<[f64; 2]>)>,
}

/// Points of each curve the oracle samples per quarter turn.
const ARC_STEPS: usize = 64;

/// The outline of `rect` with the elliptical corners `[tl, tr, br, bl]`,
/// clockwise on a y-down device.
fn rrect_outline(rect: Rect<f64>, corners: [Radius<f64>; 4]) -> Vec<[f64; 2]> {
    let [tl, tr, br, bl] = corners;
    let arcs = [
        (rect.left() + tl.x, rect.top() + tl.y, tl, 180.0),
        (rect.right() - tr.x, rect.top() + tr.y, tr, 270.0),
        (rect.right() - br.x, rect.bottom() - br.y, br, 0.0),
        (rect.left() + bl.x, rect.bottom() - bl.y, bl, 90.0),
    ];
    let mut outline = Vec::with_capacity(4 * (ARC_STEPS + 1));
    for (cx, cy, radius, start) in arcs {
        for step in 0..=ARC_STEPS {
            let angle = (start + 90.0 * step as f64 / ARC_STEPS as f64).to_radians();
            outline.push([cx + radius.x * angle.cos(), cy + radius.y * angle.sin()]);
        }
    }
    outline
}

/// The outline of `rect` with `n = 4` superellipse corners of radius `radius`:
/// each corner is `|x|⁴ + |y|⁴ = radius⁴` about its centre.
fn rsuperellipse_outline(rect: Rect<f64>, radius: f64) -> Vec<[f64; 2]> {
    let corners = [
        (rect.left() + radius, rect.top() + radius, -1.0, -1.0),
        (rect.right() - radius, rect.top() + radius, 1.0, -1.0),
        (rect.right() - radius, rect.bottom() - radius, 1.0, 1.0),
        (rect.left() + radius, rect.bottom() - radius, -1.0, 1.0),
    ];
    let mut outline = Vec::with_capacity(4 * (ARC_STEPS + 1));
    for (index, (cx, cy, sx, sy)) in corners.into_iter().enumerate() {
        for step in 0..=ARC_STEPS {
            // Clockwise, as `rrect_outline`: the top left corner runs from its
            // left end (`t = 0`) to its top one, the top right from its top
            // end to its right one, and so on round.
            let t = step as f64 / ARC_STEPS as f64 * std::f64::consts::FRAC_PI_2;
            let t = if index % 2 == 1 {
                std::f64::consts::FRAC_PI_2 - t
            } else {
                t
            };
            outline.push([
                cx + sx * radius * t.cos().sqrt(),
                cy + sy * radius * t.sin().sqrt(),
            ]);
        }
    }
    outline
}

fn oval_outline(rx: f64, ry: f64) -> Vec<[f64; 2]> {
    (0..4 * ARC_STEPS)
        .map(|step| {
            let angle = std::f64::consts::TAU * step as f64 / (4 * ARC_STEPS) as f64;
            [rx * angle.cos(), ry * angle.sin()]
        })
        .collect()
}

/// The area of `polygon` inside the pixel whose top left corner is `(x, y)`.
fn area_in_pixel(polygon: &[[f64; 2]], x: f64, y: f64) -> f64 {
    let mut clipped = polygon.to_vec();
    // Each half plane as `inside(point)` and the crossing of the boundary
    // between two points.
    let planes: [(usize, f64, bool); 4] = [
        (0, x, true),
        (0, x + 1.0, false),
        (1, y, true),
        (1, y + 1.0, false),
    ];
    for (axis, bound, keep_above) in planes {
        let inside = |p: [f64; 2]| {
            if keep_above {
                p[axis] >= bound
            } else {
                p[axis] <= bound
            }
        };
        let mut next = Vec::with_capacity(clipped.len() + 4);
        for (i, &current) in clipped.iter().enumerate() {
            let previous = clipped[(i + clipped.len() - 1) % clipped.len()];
            let crossing = || {
                let t = (bound - previous[axis]) / (current[axis] - previous[axis]);
                [
                    previous[0] + t * (current[0] - previous[0]),
                    previous[1] + t * (current[1] - previous[1]),
                ]
            };
            match (inside(previous), inside(current)) {
                (true, true) => next.push(current),
                (true, false) => next.push(crossing()),
                (false, true) => {
                    next.push(crossing());
                    next.push(current);
                }
                (false, false) => {}
            }
        }
        clipped = next;
        if clipped.is_empty() {
            return 0.0;
        }
    }
    let twice: f64 = (0..clipped.len())
        .map(|i| {
            let [x0, y0] = clipped[i];
            let [x1, y1] = clipped[(i + 1) % clipped.len()];
            x0 * y1 - x1 * y0
        })
        .sum();
    twice.abs() * 0.5
}

/// The exact coverage of each pixel of the target by `shape` placed by
/// `affine`.
fn exact_coverage(shape: &Shape, affine: Affine) -> Vec<f64> {
    let mut coverage = vec![0.0; (SIDE * SIDE) as usize];
    let placed = shape.pieces.iter().map(|(sign, piece)| {
        let device: Vec<[f64; 2]> = piece.iter().map(|&p| affine.apply(p)).collect();
        (*sign, device)
    });
    for (sign, device) in placed.chain(shape.device_pieces.iter().cloned()) {
        let (min, max) = device.iter().fold(
            ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
            |(min, max), p| {
                (
                    [min[0].min(p[0]), min[1].min(p[1])],
                    [max[0].max(p[0]), max[1].max(p[1])],
                )
            },
        );
        let columns = (min[0].floor().max(0.0) as u32)..(max[0].ceil().min(f64::from(SIDE)) as u32);
        let rows = (min[1].floor().max(0.0) as u32)..(max[1].ceil().min(f64::from(SIDE)) as u32);
        for row in rows {
            for column in columns.clone() {
                coverage[(row * SIDE + column) as usize] +=
                    sign * area_in_pixel(&device, f64::from(column), f64::from(row));
            }
        }
    }
    coverage
}

/// Draws `shape` placed by `affine` and reads its coverage back.
fn drawn_coverage(renderer: &HeadlessRenderer, shape: &Shape, affine: Affine) -> Vec<f64> {
    let mut canvas = Canvas::new();
    canvas.transform(affine.matrix());
    (shape.draw)(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let rgba = renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("the scene renders");
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|&[red, ..]| f64::from(255 - red) / 255.0)
        .collect()
}

/// Draws each shape under each placement at each phase and returns a line
/// for every bound a draw breaks: [`SUM_TOLERANCE`] and [`PIXEL_LEVELS`].
fn failures(
    renderer: &HeadlessRenderer,
    shapes: &[Shape],
    placements: &[Placement],
) -> Vec<String> {
    failures_within(renderer, shapes, placements, SUM_TOLERANCE, PIXEL_LEVELS)
}

/// [`failures`] against the bounds `sum_tolerance`, a fraction of the area,
/// and `pixel_levels`.
fn failures_within(
    renderer: &HeadlessRenderer,
    shapes: &[Shape],
    placements: &[Placement],
    sum_tolerance: f64,
    pixel_levels: f64,
) -> Vec<String> {
    let mut failures = Vec::new();
    for shape in shapes {
        for &placement in placements {
            for phase in PHASES {
                let affine = placement.at(phase);
                let exact = exact_coverage(shape, affine);
                let drawn = drawn_coverage(renderer, shape, affine);
                let area: f64 = exact.iter().sum();
                let sum: f64 = drawn.iter().sum();
                // A shape under a pixel across spreads over up to two by two
                // pixels, each rounded, though it covers one.
                let touched = exact
                    .iter()
                    .zip(&drawn)
                    .filter(|&(&e, &d)| e > 0.0 || d > 0.0)
                    .count()
                    .max(4);
                let sum_bound = area * sum_tolerance + touched as f64 * 0.5 / 255.0;
                let (worst, worst_at) = exact
                    .iter()
                    .zip(&drawn)
                    .enumerate()
                    .map(|(i, (&e, &d))| ((d - e).abs() * 255.0, i))
                    .fold(
                        (0.0, 0),
                        |best, next| if next.0 > best.0 { next } else { best },
                    );
                eprintln!(
                    "{} {placement:?} {phase:?}: area {area:.4} drawn {sum:.4} ({:+.1}%), worst pixel {worst:.1} levels at ({}, {})",
                    shape.name,
                    (sum - area) / area * 100.0,
                    worst_at as u32 % SIDE,
                    worst_at as u32 / SIDE,
                );
                if (sum - area).abs() > sum_bound {
                    failures.push(format!(
                        "{} {placement:?} at {phase:?}: coverage sums to {sum:.4}, area {area:.4}, bound {sum_bound:.4}",
                        shape.name
                    ));
                }
                if worst > pixel_levels {
                    failures.push(format!(
                        "{} {placement:?} at {phase:?}: pixel ({}, {}) is {worst:.1} levels from its area",
                        shape.name,
                        worst_at as u32 % SIDE,
                        worst_at as u32 / SIDE,
                    ));
                }
            }
        }
    }
    failures
}

fn ink() -> Paint {
    Paint::fill(Color::BLACK)
}

/// A filled rectangle `width` across and 24 long, in its own space.
fn thin_rect(width: f64) -> Shape {
    let rect = Rect::from_ltrb(-width / 2.0, -12.0, width / 2.0, 12.0);
    Shape {
        name: format!("rect {width}"),
        draw: Box::new(move |canvas| canvas.draw_rect(rect, &ink())),
        pieces: vec![(
            1.0,
            vec![
                [rect.left(), rect.top()],
                [rect.right(), rect.top()],
                [rect.right(), rect.bottom()],
                [rect.left(), rect.bottom()],
            ],
        )],
        device_pieces: Vec::new(),
    }
}

/// A butt-capped line `width` wide and 24 long, its ink the rectangle
/// [`thin_rect`] covers.
fn thin_line(width: f64) -> Shape {
    let ink = thin_rect(width);
    Shape {
        name: format!("line {width}"),
        draw: Box::new(move |canvas| {
            canvas.draw_line(
                Point::new(0.0, -12.0),
                Point::new(0.0, 12.0),
                &Paint::stroke(Color::BLACK, width),
            );
        }),
        pieces: ink.pieces,
        device_pieces: Vec::new(),
    }
}

/// A filled rounded rectangle whose four corners differ.
fn thin_rrect(name: &str, rect: Rect<f64>, corners: [Radius<f64>; 4]) -> Shape {
    let [tl, tr, br, bl] = corners;
    let rrect = RRect::new(rect, tl, tr, br, bl);
    Shape {
        name: name.to_owned(),
        draw: Box::new(move |canvas| canvas.draw_rrect(rrect, &ink())),
        pieces: vec![(1.0, rrect_outline(rect, corners))],
        device_pieces: Vec::new(),
    }
}

#[test]
fn a_rectangle_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut shapes: Vec<Shape> = [0.02, 0.1, 0.3, 0.7].into_iter().map(thin_rect).collect();
    shapes.extend([0.05, 0.3].into_iter().map(thin_line));
    shapes.push(thin_rrect(
        "rrect with four circular corners",
        Rect::from_ltrb(-0.35, -12.0, 0.35, 12.0),
        [0.35, 0.2, 0.1, 0.3].map(Radius::circular),
    ));
    shapes.push(thin_rrect(
        "rrect with four elliptical corners",
        Rect::from_ltrb(-0.3, -12.0, 0.3, 12.0),
        [
            Radius::elliptical(0.3, 3.0),
            Radius::elliptical(0.2, 1.5),
            Radius::elliptical(0.3, 4.0),
            Radius::elliptical(0.1, 1.0),
        ],
    ));
    shapes.push(thin_rrect(
        "square 0.3",
        Rect::from_ltrb(-0.15, -0.15, 0.15, 0.15),
        [Radius::circular(0.0); 4],
    ));
    shapes.push(thin_rsuperellipse(
        "superellipse 0.6 by 24",
        Rect::from_ltrb(-0.3, -12.0, 0.3, 12.0),
        0.3,
    ));
    let mut found = failures(
        &renderer,
        &shapes,
        &[
            Placement::Upright,
            Placement::Halved,
            Placement::Turned,
            Placement::Stretched,
        ],
    );
    // A superellipse under a pixel across both axes draws its area as a
    // point, so its sum reads the area its corners leave: circular corners'
    // would cut 15% more of it.
    found.extend(failures(
        &renderer,
        &[thin_rsuperellipse(
            "superellipse 0.8 by 0.8",
            Rect::from_ltrb(-0.4, -0.4, 0.4, 0.4),
            0.4,
        )],
        &[Placement::Upright, Placement::Halved, Placement::Turned],
    ));
    assert!(found.is_empty(), "{found:#?}");
}

/// A filled rounded superellipse of `n = 4` corners of radius `radius`.
fn thin_rsuperellipse(name: &str, rect: Rect<f64>, radius: f64) -> Shape {
    let shape = RSuperellipse::from_rect_circular(rect, radius);
    Shape {
        name: name.to_owned(),
        draw: Box::new(move |canvas| canvas.draw_rsuperellipse(shape, &ink())),
        pieces: vec![(1.0, rsuperellipse_outline(rect, radius))],
        device_pieces: Vec::new(),
    }
}

/// A stroke of `width` around `rect` with the circular corners `radii`: its
/// ink is the band between the box moved out and in by half the width, the
/// radii following it.
fn stroked_rrect(name: &str, rect: Rect<f64>, radii: [f64; 4], width: f64) -> Shape {
    let half = width / 2.0;
    let rrect = RRect::new(
        rect,
        Radius::circular(radii[0]),
        Radius::circular(radii[1]),
        Radius::circular(radii[2]),
        Radius::circular(radii[3]),
    );
    let outer = rrect.inflate(half);
    let inner = rrect.inflate(-half);
    Shape {
        name: format!("{name} stroked {width}"),
        draw: Box::new(move |canvas| canvas.draw_rrect(rrect, &Paint::stroke(Color::BLACK, width))),
        pieces: vec![
            (1.0, rrect_outline(outer.rect, corners_of(&outer))),
            (-1.0, rrect_outline(inner.rect, corners_of(&inner))),
        ],
        device_pieces: Vec::new(),
    }
}

/// A `draw_drrect` ring of `width` inside `rect` with circular corners of
/// `radius`.
fn thin_ring(name: &str, rect: Rect<f64>, radius: f64, width: f64) -> Shape {
    let outer = RRect::from_rect_circular(rect, radius);
    let inner = outer.inflate(-width);
    Shape {
        name: format!("{name} ring {width}"),
        draw: Box::new(move |canvas| canvas.draw_drrect(outer, inner, &ink())),
        pieces: vec![
            (1.0, rrect_outline(outer.rect, corners_of(&outer))),
            (-1.0, rrect_outline(inner.rect, corners_of(&inner))),
        ],
        device_pieces: Vec::new(),
    }
}

fn corners_of(rrect: &RRect) -> [Radius<f64>; 4] {
    [
        rrect.top_left,
        rrect.top_right,
        rrect.bottom_right,
        rrect.bottom_left,
    ]
}

#[test]
fn a_band_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // A rounded rectangle whose four corners differ, each radius within half
    // the shorter side: a band's instance takes circular corners no longer
    // than that.
    let card = Rect::from_ltrb(-15.0, -10.0, 15.0, 10.0);
    let mut shapes: Vec<Shape> = [0.05, 0.3, 0.7]
        .into_iter()
        .map(|width| stroked_rrect("card", card, [2.0, 4.0, 6.0, 8.0], width))
        .collect();
    shapes.push(stroked_rrect("box 3", tall(3.0), [0.2; 4], 0.05));
    // On the grid a ring's edges fit to whole pixels (ADR-0425 §4), so only
    // the placements off it draw a band thinner than a pixel.
    let mut found = failures(
        &renderer,
        &shapes,
        &[Placement::Turned, Placement::Stretched],
    );
    // Boxes 1.6 and 1.7 across, whose sides the stretch sets 2.25 device
    // pixels apart: the instance draws them, its sides apart.
    found.extend(failures(
        &renderer,
        &[
            stroked_rrect("box 1.6", tall(1.6), [0.2; 4], 0.1),
            thin_ring("box 1.7", tall(1.7), 0.2, 0.1),
        ],
        &[Placement::Stretched],
    ));
    assert!(found.is_empty(), "{found:#?}");
}

/// A box `across` wide and 20 tall.
fn tall(across: f64) -> Rect<f64> {
    Rect::from_ltrb(-across / 2.0, -10.0, across / 2.0, 10.0)
}

/// The band instance draws a side thinner than a pixel over a pixel and scales it,
/// and in a box this narrow the two sides so drawn would meet: the band is the
/// tiles of its contour there (ADR-0520), each pixel its share.
#[test]
fn a_band_whose_sides_meet_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut found = failures(
        &renderer,
        &[
            stroked_rrect("box 0.6", tall(0.6), [0.2; 4], 0.1),
            stroked_rrect("box 0.6", tall(0.6), [0.2; 4], 0.3),
            thin_ring("box 0.7", tall(0.7), 0.2, 0.1),
        ],
        &[Placement::Turned, Placement::Stretched],
    );
    // Turned, unscaled, the sides of boxes 1.6 and 1.7 across lie 1.5 and 1.6
    // device pixels apart, under the instance's two.
    found.extend(failures(
        &renderer,
        &[
            stroked_rrect("box 1.6", tall(1.6), [0.2; 4], 0.1),
            thin_ring("box 1.7", tall(1.7), 0.2, 0.1),
        ],
        &[Placement::Turned],
    ));
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn a_circle_or_oval_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    const SQUARES: [f64; 3] = [2.0, 8.0, 14.0];
    let circle = |radius: f64| Shape {
        name: format!("circle {radius}"),
        draw: Box::new(move |canvas| canvas.draw_circle(Point::new(0.0, 0.0), radius, &ink())),
        pieces: vec![(1.0, oval_outline(radius, radius))],
        device_pieces: Vec::new(),
    };
    // Each shape is under one device pixel across both axes as it is placed:
    // the stretch scales by 1.5 across.
    let mut upright_or_turned: Vec<Shape> = [0.1, 0.25, 0.5].into_iter().map(circle).collect();
    let mut any_placement = vec![circle(0.1), circle(0.25)];
    any_placement.push(Shape {
        name: "oval 0.6 by 0.2".to_owned(),
        draw: Box::new(|canvas| canvas.draw_oval(Rect::from_ltrb(-0.3, -0.1, 0.3, 0.1), &ink())),
        pieces: vec![(1.0, oval_outline(0.3, 0.1))],
        device_pieces: Vec::new(),
    });
    // A circle beside three opaque squares on whole device pixels: four boxes take
    // the painter's-order early-Z path, whose compact rounded shader draws an
    // upright circle (the route
    // `a_thin_circle_beside_squares_takes_the_compact_rounded_shader` holds).
    upright_or_turned.push(Shape {
        name: "circle 0.25 beside squares".to_owned(),
        draw: Box::new(|canvas| {
            canvas.draw_circle(Point::new(0.0, 0.0), 0.25, &ink());
            canvas.save();
            canvas.set_transform(Matrix4::identity());
            for left in SQUARES {
                canvas.draw_rect(Rect::from_xywh(left, 2.0, 4.0, 4.0), &ink());
            }
            canvas.restore();
        }),
        pieces: vec![(1.0, oval_outline(0.25, 0.25))],
        device_pieces: SQUARES
            .map(|x| {
                (
                    1.0,
                    vec![[x, 2.0], [x + 4.0, 2.0], [x + 4.0, 6.0], [x, 6.0]],
                )
            })
            .to_vec(),
    });
    let mut found = failures(
        &renderer,
        &upright_or_turned,
        &[Placement::Upright, Placement::Turned],
    );
    found.extend(failures(
        &renderer,
        &any_placement,
        &[Placement::Upright, Placement::Turned, Placement::Stretched],
    ));
    assert!(found.is_empty(), "{found:#?}");
}

/// An oval long one way and under a pixel the other is drawn chord by chord, and so covers its
/// area within a fiftieth at every phase.
///
/// Red-check: leave the circle to the box's field in `roundedBoxCoverage`, and every placement
/// covers an eighth to a half more.
/// ```diff
/// src/shaders/include/sdf.wgsl
/// -    if (all(r >= vec4<f32>(max(half.x, half.y)))) {
/// +    if (false) {
/// ```
#[test]
fn a_long_oval_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let ovals = [0.1, 0.2, 0.3].map(|ry| oval(12.0, ry));
    let placements = [Placement::Upright, Placement::Turned, Placement::Stretched];
    let found = failures_within(&renderer, &ovals, &placements, 0.02, 25.0);
    assert!(found.is_empty(), "{found:#?}");
}

/// An oval of a few pixels along and under one across has most of its ink near its tips, which
/// lie between pixel centres at some phases: they are counted at each.
///
/// Red-check: read the chord at the pixel centre alone in `discCoverage`, and the oval 2 pixels
/// long and half a pixel thick loses a third of its area.
/// ```diff
/// src/shaders/include/sdf.wgsl
///          select(place.y, place.x, is_flat) / long_half,
/// -        0.5 / long_half,
/// +        0.0,
/// ```
#[test]
fn a_short_oval_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let ovals = [
        oval(1.0, 0.25),
        oval(1.0, 0.6),
        oval(1.5, 0.3),
        oval(2.0, 0.2),
        oval(3.0, 0.3),
        oval(5.0, 0.3),
    ];
    let placements = [Placement::Upright, Placement::Turned, Placement::Stretched];
    let found = failures_within(&renderer, &ovals, &placements, 0.05, 28.0);
    assert!(found.is_empty(), "{found:#?}");
}

/// The radius is no smaller than what the map makes of it: a circle of 2e-8 at a scale of 1e8
/// is two pixels in radius.
#[test]
fn a_circle_of_a_tiny_radius_under_a_large_scale_keeps_its_size() {
    const SCALE: f64 = 1e8;
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let circle = Shape {
        name: "circle 2e-8 at 1e8".to_owned(),
        draw: Box::new(|canvas| {
            canvas.save();
            canvas.scale(SCALE, SCALE);
            canvas.draw_circle(Point::new(0.0, 0.0), 2.0 / SCALE, &ink());
            canvas.restore();
        }),
        pieces: vec![(1.0, oval_outline(2.0, 2.0))],
        device_pieces: Vec::new(),
    };
    let placements = [Placement::Upright, Placement::Turned, Placement::Stretched];
    let found = failures_within(&renderer, &[circle], &placements, 0.05, 45.0);
    assert!(found.is_empty(), "{found:#?}");
}

/// Circles and ovals of a few pixels and more lie where their contour does, turned and
/// stretched as well. The one-pixel smoothstep edge is off a straight edge's area by up to a
/// tenth of a pixel, which a curve and a slant add to.
#[test]
fn a_circle_or_oval_covers_its_area_at_any_size_and_map() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    const SUM: f64 = 0.02;
    const LEVELS: f64 = 255.0 / 6.0;
    let shapes = [
        oval(9.0, 9.0),
        oval(19.0, 19.0),
        oval(12.0, 5.0),
        oval(18.0, 9.0),
    ];
    let placements = [
        Placement::Upright,
        Placement::Halved,
        Placement::Turned,
        Placement::Stretched,
    ];
    let found = failures_within(&renderer, &shapes, &placements, SUM, LEVELS);
    assert!(found.is_empty(), "{found:#?}");
}

/// A sheared box is cut by both sides that meet at a corner, by the one that cuts deeper as well
/// where the other is nearer in the box's own units: no pixel has more coverage than a slab
/// between two opposite sides leaves it, and a hole takes no more than its own two slabs do.
#[test]
fn a_sheared_corner_is_cut_by_both_its_sides() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    const LEVEL: f64 = 1.0 / 255.0;
    let rect = Rect::from_ltrb(-10.0, -7.0, 10.0, 7.0);
    let square = [Radius::circular(0.0); 4];
    let round = [Radius::circular(4.0); 4];
    let elliptical = [Radius::elliptical(5.0, 3.0); 4];
    let cases = [
        (thin_rrect("rect", rect, square), rect, None),
        (thin_rrect("rrect", rect, round), rect, None),
        (thin_rrect("elliptical", rect, elliptical), rect, None),
        (thin_rsuperellipse("superellipse", rect, 4.0), rect, None),
        (
            thin_ring("rect", rect, 0.0, 4.0),
            rect,
            Some(rect.inflate(-4.0, -4.0)),
        ),
        (
            stroked_rrect("rrect", rect, [2.0; 4], 6.0),
            rect.inflate(3.0, 3.0),
            Some(rect.inflate(-3.0, -3.0)),
        ),
        (
            Shape {
                name: "elliptical stroked 6".to_owned(),
                draw: Box::new(|canvas| {
                    let corner = Radius::elliptical(5.0, 4.0);
                    let round = RRect::new(
                        Rect::from_ltrb(-10.0, -7.0, 10.0, 7.0),
                        corner,
                        corner,
                        corner,
                        corner,
                    );
                    canvas.draw_rrect(round, &Paint::stroke(Color::BLACK, 6.0));
                }),
                pieces: Vec::new(),
                device_pieces: Vec::new(),
            },
            rect.inflate(3.0, 3.0),
            Some(rect.inflate(-3.0, -3.0)),
        ),
    ];
    let mut failures = Vec::new();
    for phase in PHASES {
        let affine = Placement::Sheared.at(phase);
        let sides_of = |rect: Rect<f64>| -> Vec<f64> {
            let far = 200.0;
            let level = Rect::from_ltrb(-far, rect.top(), far, rect.bottom());
            let upright = Rect::from_ltrb(rect.left(), -far, rect.right(), far);
            let [level, upright] = [level, upright]
                .map(|slab| drawn_coverage(&renderer, &thin_rrect("slab", slab, square), affine));
            level.iter().zip(upright).map(|(&a, b)| a.min(b)).collect()
        };
        for (shape, outer, hole) in &cases {
            let drawn = drawn_coverage(&renderer, shape, affine);
            // A pixel and a half within the lower side, midway between the corners.
            let down = outer.bottom() - 1.5;
            let inked = ((phase.1 + down) as usize, (phase.0 + 2.0 * down) as usize);
            let whole = drawn[inked.0 * SIDE as usize + inked.1];
            if whole < 1.0 - 1.5 * LEVEL {
                failures.push(format!(
                    "{} at {phase:?}: the ink beside its lower side has {whole:.3}",
                    shape.name
                ));
            }
            let outer = sides_of(*outer);
            let hole = hole.map(sides_of);
            for (at, &coverage) in drawn.iter().enumerate() {
                let pixel = (at as u32 % SIDE, at as u32 / SIDE);
                if coverage > outer[at] + 1.5 * LEVEL {
                    failures.push(format!(
                        "{} at {phase:?}: pixel {pixel:?} has {coverage:.3}, its sides leave {:.3}",
                        shape.name, outer[at]
                    ));
                }
                let taken = hole.as_ref().map_or(0.0, |hole| hole[at]);
                if taken > 0.0 && coverage < 1.0 - taken - 1.5 * LEVEL {
                    failures.push(format!(
                        "{} at {phase:?}: pixel {pixel:?} has {coverage:.3}, its hole takes {taken:.3}",
                        shape.name
                    ));
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A filled oval of the semi-axes `rx` and `ry`; one of equal ones is drawn as a circle.
fn oval(rx: f64, ry: f64) -> Shape {
    Shape {
        name: format!("oval {rx} by {ry}"),
        draw: Box::new(move |canvas| {
            if rx == ry {
                canvas.draw_circle(Point::new(0.0, 0.0), rx, &ink());
            } else {
                canvas.draw_oval(Rect::from_ltrb(-rx, -ry, rx, ry), &ink());
            }
        }),
        pieces: vec![(1.0, oval_outline(rx, ry))],
        device_pieces: Vec::new(),
    }
}

#[test]
fn a_shape_one_to_two_pixels_across_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // Longer than one device pixel and under two, shorter than one: the
    // point coverage and the field are blended. Under the stretch, which
    // scales by 1.5 across, the longer axes reach past two pixels, where the
    // field alone draws.
    let mut shapes: Vec<Shape> = [0.6, 0.75]
        .into_iter()
        .map(|radius: f64| Shape {
            name: format!("circle {radius}"),
            draw: Box::new(move |canvas| canvas.draw_circle(Point::new(0.0, 0.0), radius, &ink())),
            pieces: vec![(1.0, oval_outline(radius, radius))],
            device_pieces: Vec::new(),
        })
        .collect();
    shapes.push(Shape {
        name: "oval 1.4 by 0.4".to_owned(),
        draw: Box::new(|canvas| canvas.draw_oval(Rect::from_ltrb(-0.7, -0.2, 0.7, 0.2), &ink())),
        pieces: vec![(1.0, oval_outline(0.7, 0.2))],
        device_pieces: Vec::new(),
    });
    shapes.push(thin_rrect(
        "rect 1.5 by 0.3",
        Rect::from_ltrb(-0.75, -0.15, 0.75, 0.15),
        [Radius::circular(0.0); 4],
    ));
    shapes.push(thin_rrect(
        "rrect 1.6 by 0.6 with four circular corners",
        Rect::from_ltrb(-0.8, -0.3, 0.8, 0.3),
        [0.3, 0.2, 0.1, 0.25].map(Radius::circular),
    ));
    shapes.push(thin_rsuperellipse(
        "superellipse 1.6 by 0.6",
        Rect::from_ltrb(-0.8, -0.3, 0.8, 0.3),
        0.3,
    ));
    let failures = failures_within(
        &renderer,
        &shapes,
        &[Placement::Upright, Placement::Turned, Placement::Stretched],
        BLEND_SUM_TOLERANCE,
        PIXEL_LEVELS,
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The fraction of its area the sum of a shape one to three device pixels
/// across its longer axis may miss by. The field's one-pixel smoothstep edge,
/// sampled at pixel centres, is off a straight edge's exact coverage by up to
/// a tenth of a pixel in each row the edge crosses (a quarter pixel inside the
/// edge it reads 0.84 for 0.75), as for a shape of any size; a shape this
/// small crosses few rows, so its sum moves with the phase. Where the field
/// draws alone, past two pixels across, it reads up to 28% over; at 1.5 pixels
/// across the blend toward the point coverage halves the field's error.
/// Thinner shapes draw their point coverage, exact at every phase.
const BLEND_SUM_TOLERANCE: f64 = 1.0 / 3.0;

#[test]
fn a_shaded_fill_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // Each shader paints black or within two levels of it, so one minus red
    // reads its coverage to within 1%.
    let ink_stops = || [Color::BLACK, Color::rgb(2, 2, 2)];
    let program = FragmentProgram::try_new(
        "ink",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.0, 0.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("the program is valid");
    let image = ImageShader::from_image(
        Image::from_rgba8(2, 2, [0, 0, 0, 255].repeat(4)),
        TileMode::Repeat,
        TileMode::Repeat,
    );
    let paints = [
        (
            "a linear gradient",
            Shader::linear_gradient(
                Offset::new(-1.0, -1.0),
                Offset::new(1.0, 1.0),
                ink_stops(),
                TileMode::Clamp,
            ),
        ),
        (
            "a radial gradient",
            Shader::radial_gradient(
                Offset::new(0.0, 0.0),
                1.0,
                ink_stops(),
                TileMode::Clamp,
                None,
                None,
            ),
        ),
        (
            "a sweep gradient",
            Shader::sweep_gradient(
                Offset::new(0.0, 0.0),
                ink_stops(),
                TileMode::Clamp,
                0.0,
                std::f64::consts::TAU,
            ),
        ),
        ("an image", Shader::image(image)),
        ("a fragment program", Shader::fragment(program.shader())),
    ]
    .map(|(name, shader)| (name, ink().with_shader(shader)));
    let rrect = RRect::new(
        Rect::from_ltrb(-0.3, -12.0, 0.3, 12.0),
        Radius::circular(0.3),
        Radius::circular(0.2),
        Radius::circular(0.1),
        Radius::circular(0.25),
    );
    let mut shapes = Vec::new();
    for (name, paint) in paints {
        let fill = paint.clone();
        shapes.push(Shape {
            name: format!("rrect 0.6 by 24 with {name}"),
            draw: Box::new(move |canvas| canvas.draw_rrect(rrect, &fill)),
            pieces: vec![(1.0, rrect_outline(rrect.rect, corners_of(&rrect)))],
            device_pieces: Vec::new(),
        });
        shapes.push(Shape {
            name: format!("circle 0.25 with {name}"),
            draw: Box::new(move |canvas| canvas.draw_circle(Point::new(0.0, 0.0), 0.25, &paint)),
            pieces: vec![(1.0, oval_outline(0.25, 0.25))],
            device_pieces: Vec::new(),
        });
    }
    let failures = failures(
        &renderer,
        &shapes,
        &[Placement::Upright, Placement::Turned, Placement::Stretched],
    );
    assert!(failures.is_empty(), "{failures:#?}");
}
