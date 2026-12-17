//! A shape thinner than one device pixel covers its area.
//!
//! Each case draws one black shape on the white a headless capture clears to,
//! in a linear 8-bit target, and reads its coverage back as one minus red.
//! The oracle is the exact area the shape covers in each pixel: the shape as a
//! polygon (its curves sampled finely), mapped by the same affine map, clipped
//! to the pixel's square. Two bounds hold every case, at three sub-pixel
//! phases, upright, turned by 17 degrees and turned with a non-uniform scale:
//!
//! - the summed coverage is the shape's area within [`SUM_TOLERANCE`] of it,
//!   plus half an 8-bit level per pixel for the readback's rounding;
//! - no pixel is further than [`PIXEL_LEVELS`] 8-bit levels from its exact
//!   area.
//!
//! The shapes: rectangles 0.02 to 0.7 wide, lines 0.05 and 0.3 wide, a
//! 0.3 square, rounded rectangles 0.7 and 0.6 wide with four independent
//! circular or elliptical corners, strokes 0.05 to 0.7 wide of a rounded
//! rectangle with four independent corners, circles of radius 0.1 to 0.5 and
//! a 0.6 by 0.2 oval.

use flui_engine::HeadlessRenderer;
use flui_foundation::geometry::{Matrix4, Point, RRect, Radius, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{Canvas, paint::Paint, styling::Color};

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

/// The centres the shapes are drawn at: a pixel's centre, a pixel's corner and
/// a phase that is neither.
const PHASES: [(f64, f64); 3] = [(32.5, 32.5), (32.0, 32.0), (32.27, 31.61)];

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
    /// Turned by 17 degrees.
    Turned,
    /// Turned by 17 degrees, then scaled by 1.5 across and 0.75 down, so its
    /// axes are no longer perpendicular on the device.
    Stretched,
}

impl Placement {
    fn at(self, (cx, cy): (f64, f64)) -> Affine {
        let (sin, cos) = 17.0_f64.to_radians().sin_cos();
        let (a, b, c, d) = match self {
            Self::Upright => (1.0, 0.0, 0.0, 1.0),
            Self::Turned => (cos, sin, -sin, cos),
            Self::Stretched => (1.5 * cos, 0.75 * sin, -1.5 * sin, 0.75 * cos),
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
/// for every bound a draw breaks.
fn failures(
    renderer: &HeadlessRenderer,
    shapes: &[Shape],
    placements: &[Placement],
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
                let touched = exact
                    .iter()
                    .zip(&drawn)
                    .filter(|&(&e, &d)| e > 0.0 || d > 0.0)
                    .count();
                let sum_bound = area * SUM_TOLERANCE + touched as f64 * 0.5 / 255.0;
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
                if worst > PIXEL_LEVELS {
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
    let failures = failures(
        &renderer,
        &shapes,
        &[Placement::Upright, Placement::Turned, Placement::Stretched],
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_band_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // A rounded rectangle whose four corners differ, stroked: its ink is the
    // band between the box moved out and in by half the width, the radii
    // following it.
    let shapes: Vec<Shape> = [0.05, 0.3, 0.7]
        .into_iter()
        .map(|width: f64| {
            // Each radius within half the shorter side: a band's instance
            // takes circular corners no longer than that.
            let rect = Rect::from_ltrb(-15.0, -10.0, 15.0, 10.0);
            let radii = [2.0, 4.0, 6.0, 8.0];
            let half = width / 2.0;
            let rrect = RRect::new(
                rect,
                Radius::circular(radii[0]),
                Radius::circular(radii[1]),
                Radius::circular(radii[2]),
                Radius::circular(radii[3]),
            );
            let outer = Rect::from_ltrb(
                rect.left() - half,
                rect.top() - half,
                rect.right() + half,
                rect.bottom() + half,
            );
            let inner = Rect::from_ltrb(
                rect.left() + half,
                rect.top() + half,
                rect.right() - half,
                rect.bottom() - half,
            );
            Shape {
                name: format!("rrect stroke {width}"),
                draw: Box::new(move |canvas| {
                    canvas.draw_rrect(rrect, &Paint::stroke(Color::BLACK, width));
                }),
                pieces: vec![
                    (
                        1.0,
                        rrect_outline(outer, radii.map(|r| Radius::circular(r + half))),
                    ),
                    (
                        -1.0,
                        rrect_outline(inner, radii.map(|r| Radius::circular(r - half))),
                    ),
                ],
                device_pieces: Vec::new(),
            }
        })
        .collect();
    // On the grid a band's edges snap to whole pixels (ADR-0425 §4), so only
    // the placements off it draw a band thinner than a pixel.
    let failures = failures(
        &renderer,
        &shapes,
        &[Placement::Turned, Placement::Stretched],
    );
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn a_circle_or_oval_thinner_than_a_pixel_covers_its_area() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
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
    // A circle beside an opaque square on whole device pixels: two runs take
    // the painter's-order early-Z path, whose compact circle shader draws an
    // upright circle.
    upright_or_turned.push(Shape {
        name: "circle 0.25 beside a square".to_owned(),
        draw: Box::new(|canvas| {
            canvas.draw_circle(Point::new(0.0, 0.0), 0.25, &ink());
            canvas.save();
            canvas.set_transform(Matrix4::identity());
            canvas.draw_rect(Rect::from_ltrb(2.0, 2.0, 6.0, 6.0), &ink());
            canvas.restore();
        }),
        pieces: vec![(1.0, oval_outline(0.25, 0.25))],
        device_pieces: vec![(1.0, vec![[2.0, 2.0], [6.0, 2.0], [6.0, 6.0], [2.0, 6.0]])],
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
