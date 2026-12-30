//! A gradient over a grid of points shows, at each pixel, the colour of the curves through it: read
//! against a model of the patches in `f64`, whose place under a pixel is found by Newton's method.
//! Its patches meet without a seam, its outer sides are as smooth as a path's, and it is clipped,
//! faded and blended as a box is.

use std::{array::from_fn, iter};

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{Layer, LayerTree, OffsetLayer, PictureLayer};
use flui_painting::Canvas;
use flui_painting::paint::{BlendMode, Paint, Path, Shader};
use flui_painting::styling::{
    Color, ColorRamp, GradientColorSpace, MeshGradient, MeshHandles, MeshPoint,
};

use crate::headless::HeadlessRenderer;

const SIDE: u32 = 128;
/// How far a channel may be off: the dither moves it by up to a step, and it is rounded twice.
const DITHER: u8 = 3;

fn box_of(side: f64) -> Rect<f64> {
    Rect::from_xywh(0.0, 0.0, side, side)
}

/// The surface, white at first, after `paint`.
fn shown(renderer: &HeadlessRenderer, paint: impl FnOnce(&mut Canvas)) -> Vec<[u8; 4]> {
    let mut canvas = Canvas::new();
    paint(&mut canvas);
    let mut tree = LayerTree::new(Layer::from(OffsetLayer::zero()));
    tree.push_child(tree.root(), Layer::from(PictureLayer::new(canvas.finish())));
    let bytes = renderer
        .render_layer_tree(&tree, (SIDE, SIDE))
        .expect("the frame renders");
    bytes.as_chunks::<4>().0.to_vec()
}

fn pixel(shown: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    shown[(y * SIDE + x) as usize]
}

/// The most two pixels differ by in a channel.
fn apart(a: [u8; 4], b: [u8; 4]) -> u8 {
    from_fn::<u8, 4, _>(|n| a[n].abs_diff(b[n]))
        .into_iter()
        .fold(0, u8::max)
}

/// Colours that turn and level off, some of which show what is under them.
fn colors(count: usize) -> Vec<Color> {
    let round = [
        Color::rgba(230, 40, 20, 255),
        Color::rgba(20, 200, 90, 255),
        Color::rgba(40, 60, 240, 120),
        Color::rgba(250, 220, 30, 255),
        Color::rgba(40, 60, 240, 255),
    ];
    round.into_iter().cycle().take(count).collect()
}

/// A mesh whose inner points left their even places, with its handles given at one of them.
fn bent() -> MeshGradient {
    let even = MeshGradient::try_even(4, colors(12)).expect("a grid of 4 by 3");
    let mut points = even.points().to_vec();
    points[1].at = Point::new(0.4, 0.05);
    points[5].at = Point::new(0.45, 0.6);
    points[6].at = Point::new(0.6, 0.35);
    points[6].handles = Some(MeshHandles {
        left: Offset::new(-0.1, 0.05),
        top: Offset::new(0.05, -0.12),
        right: Offset::new(0.12, 0.08),
        bottom: Offset::new(-0.04, 0.2),
    });
    points[8].at = Point::new(0.08, 0.9);
    MeshGradient::try_new(4, points)
        .expect("a grid of 4 by 3")
        .in_color_space(GradientColorSpace::Srgb)
}

/// The patch of `mesh` under its point `(column, row)`, over a box of `side`.
struct Patch {
    /// The control points, by rows.
    net: [[[f64; 2]; 4]; 4],
    /// The colours at the corners, multiplied by their alpha, and how they change over the patch:
    /// value, change along the row, change along the column.
    corners: [[[f64; 3]; 4]; 4],
}

impl Patch {
    fn of(mesh: &MeshGradient, column: usize, row: usize, side: f64) -> Self {
        let columns = mesh.columns();
        let at = |c: usize, r: usize| {
            let at = mesh.points()[r * columns + c].at;
            [at.x * side, at.y * side]
        };
        let ends = |c: usize, r: usize| {
            let handles = mesh.handles(c, r);
            [handles.left, handles.top, handles.right, handles.bottom]
                .map(|handle| [handle.dx * side, handle.dy * side])
        };
        let mut net = [[[0.0; 2]; 4]; 4];
        for (i, line) in net.iter_mut().enumerate() {
            for (j, control) in line.iter_mut().enumerate() {
                let (c, r) = (column + j / 2, row + i / 2);
                let [left, top, right, bottom] = ends(c, r);
                let across = if j / 2 == 0 { right } else { left };
                let down = if i / 2 == 0 { bottom } else { top };
                let (along, below) = (
                    f64::from(u8::from(j == 1 || j == 2)),
                    f64::from(u8::from(i == 1 || i == 2)),
                );
                *control = from_fn(|n| at(c, r)[n] + along * across[n] + below * down[n]);
            }
        }

        let color = |c: usize, r: usize| -> [f64; 4] {
            let color = mesh.points()[r * columns + c].color.to_rgba_f32_array();
            from_fn(|n| f64::from(color[n]) * if n < 3 { f64::from(color[3]) } else { 1.0 })
        };
        let way = |from: [f64; 2], to: [f64; 2]| (to[0] - from[0]).hypot(to[1] - from[1]);
        // The slope at the point `index` of a line of `count`, times the way of the side of this
        // patch, which starts at `first`.
        let slope =
            |line: &dyn Fn(usize) -> ([f64; 2], f64), count: usize, first: usize, index: usize| {
                let step = |i: usize| {
                    let ((from, a), (to, b)) = (line(i), line(i + 1));
                    (way(from, to), (b - a) / way(from, to))
                };
                let inner = |i: usize| {
                    let ((back, before), (ahead, after)) = (step(i - 1), step(i));
                    if before * after <= 0.0 {
                        return 0.0;
                    }
                    let whole = 3.0 * (back + ahead);
                    whole / ((2.0 * ahead + back) / before + (ahead + 2.0 * back) / after)
                };
                let slope = if count == 2 {
                    step(0).1
                } else if index == 0 {
                    (3.0 * step(0).1 - inner(1)) / 2.0
                } else if index == count - 1 {
                    (3.0 * step(count - 2).1 - inner(count - 2)) / 2.0
                } else {
                    inner(index)
                };
                slope * step(first).0
            };
        let corners = from_fn(|corner| {
            let (c, r) = (column + corner % 2, row + corner / 2);
            from_fn(|n| {
                let across = slope(&|i| (at(i, r), color(i, r)[n]), columns, column, c);
                let down = slope(&|i| (at(c, i), color(c, i)[n]), mesh.rows(), row, r);
                [color(c, r)[n], across, down]
            })
        });
        Self { net, corners }
    }

    fn place(&self, u: f64, v: f64) -> [f64; 2] {
        let basis = |t: f64| {
            let s = 1.0 - t;
            [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t]
        };
        let (across, down) = (basis(u), basis(v));
        from_fn(|n| {
            (0..16)
                .map(|at| down[at / 4] * across[at % 4] * self.net[at / 4][at % 4][n])
                .sum()
        })
    }

    /// The part of the patch at the place `(x, y)`, if it holds it.
    fn under(&self, x: f64, y: f64) -> Option<(f64, f64)> {
        let (mut u, mut v) = (0.5, 0.5);
        for _ in 0..40 {
            const STEP: f64 = 1e-5;
            let here = self.place(u, v);
            let across = self.place(u + STEP, v);
            let down = self.place(u, v + STEP);
            let [along, below] =
                [across, down].map(|to| -> [f64; 2] { from_fn(|n| (to[n] - here[n]) / STEP) });
            let [dx, dy] = [x - here[0], y - here[1]];
            let area = along[0] * below[1] - below[0] * along[1];
            u = (u + (below[1] * dx - below[0] * dy) / area).clamp(-0.5, 1.5);
            v = (v + (along[0] * dy - along[1] * dx) / area).clamp(-0.5, 1.5);
        }
        let [at_x, at_y] = self.place(u, v);
        let inside = (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v);
        (inside && (at_x - x).hypot(at_y - y) < 1e-6).then_some((u, v))
    }

    /// The colour at `(u, v)`, multiplied by its alpha, by Hermite's form.
    fn color(&self, u: f64, v: f64) -> [f64; 4] {
        // The value and the slope at the start, and those at the end.
        let hermite = |t: f64| {
            let (tt, ttt) = (t * t, t * t * t);
            [
                [2.0 * ttt - 3.0 * tt + 1.0, ttt - 2.0 * tt + t],
                [3.0 * tt - 2.0 * ttt, ttt - tt],
            ]
        };
        let (across, down) = (hermite(u), hermite(v));
        from_fn(|n| {
            (0..4)
                .map(|corner| {
                    let [value, along, below] = self.corners[corner][n];
                    let ([pu, mu], [pv, mv]) = (across[corner % 2], down[corner / 2]);
                    pu * pv * value + mu * pv * along + pu * mv * below
                })
                .sum()
        })
    }
}

/// `mesh`, blended in sRGB, over white as the model has it at the centre of a pixel.
fn modelled(mesh: &MeshGradient, side: f64, x: u32, y: u32) -> Option<[u8; 4]> {
    let mut color = None;
    for row in 0..mesh.rows() - 1 {
        for column in 0..mesh.columns() - 1 {
            let patch = Patch::of(mesh, column, row, side);
            if let Some((u, v)) = patch.under(f64::from(x) + 0.5, f64::from(y) + 0.5) {
                color = Some(patch.color(u, v));
            }
        }
    }
    color.map(|[red, green, blue, alpha]| {
        let [red, green, blue] = [red, green, blue]
            .map(|channel| ((channel + 1.0 - alpha).clamp(0.0, 1.0) * 255.0).round() as u8);
        [red, green, blue, 255]
    })
}

/// A pixel in from each side of what a model covers, so that no smoothed side is read.
fn is_inner(mesh: &MeshGradient, side: f64, x: u32, y: u32) -> bool {
    x > 0
        && y > 0
        && [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
            .into_iter()
            .all(|(x, y)| modelled(mesh, side, x, y).is_some())
}

#[test]
fn a_mesh_gradient_follows_its_points() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let even = MeshGradient::try_even(4, colors(12))
        .expect("a grid of 4 by 3")
        .in_color_space(GradientColorSpace::Srgb);
    let bent = bent();
    let side = 120.0;
    for (name, mesh, other) in [("even", &even, &bent), ("bent", &bent, &even)] {
        let shown = shown(&renderer, |canvas| {
            // Stops before those of the points, so the points do not start the table.
            let shader = Shader::simple_linear(
                Offset::ZERO,
                Offset::new(side, 0.0),
                ColorRamp::from([Color::rgb(0, 0, 0), Color::rgb(9, 9, 9)]),
            );
            let corner = Rect::from_xywh(124.0, 124.0, 4.0, 4.0);
            canvas.draw_rect(corner, &Paint::fill(Color::WHITE).with_shader(shader));
            canvas.draw_mesh_gradient(mesh, box_of(side), &Paint::fill(Color::WHITE));
        });
        let (mut read, mut told) = (0, 0);
        for (x, y) in (0..14 * 14).map(|at| (3 + 8 * (at % 14), 3 + 8 * (at / 14))) {
            if !is_inner(mesh, side, x, y) {
                continue;
            }
            let Some(expected) = modelled(mesh, side, x, y) else {
                continue;
            };
            let shown = pixel(&shown, x, y);
            assert!(
                apart(shown, expected) <= DITHER,
                "{name}: pixel {x}, {y} is {shown:?}, not {expected:?}"
            );
            read += 1;
            let elsewhere = modelled(other, side, x, y);
            told += u32::from(elsewhere.is_some_and(|other| apart(other, expected) > 3 * DITHER));
        }
        assert!(read > 150, "{name}: {read} pixels were read");
        assert!(
            told > 50,
            "{name}: the two meshes look alike at all but {told} pixels"
        );
    }
}

/// Patches of hundreds of pixels, cut as finely as their colours need, show the colours of the curves
/// everywhere, not only at the corners of the cells.
#[test]
fn a_mesh_over_a_page_follows_its_points() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Beside black the encoding is steepest, and each colour levels off at a point where it turns.
    let dark = [Color::BLACK, Color::rgb(48, 48, 48)];
    let dark = MeshGradient::try_even(3, (0..9).map(|n| dark[n % 2]))
        .expect("a grid of 3 by 3")
        .in_color_space(GradientColorSpace::Srgb);
    follows_over_a_page(&renderer, &bent());
    follows_over_a_page(&renderer, &dark);
}

fn follows_over_a_page(renderer: &HeadlessRenderer, mesh: &MeshGradient) {
    let side = 1600.0;
    let mut read = 0;
    for (left, top) in (0..9).map(|at| (150 + 550 * (at % 3), 150 + 550 * (at / 3))) {
        let shown = shown(renderer, |canvas| {
            let over = Rect::from_xywh(-f64::from(left), -f64::from(top), side, side);
            canvas.draw_mesh_gradient(mesh, over, &Paint::fill(Color::WHITE));
        });
        for (x, y) in (0..12 * 12).map(|at| (3 + 11 * (at % 12), 3 + 11 * (at / 12))) {
            if !is_inner(mesh, side, left + x, top + y) {
                continue;
            }
            let Some(expected) = modelled(mesh, side, left + x, top + y) else {
                continue;
            };
            let shown = pixel(&shown, x, y);
            assert!(
                apart(shown, expected) <= DITHER,
                "pixel {x}, {y} from {left}, {top} is {shown:?}, not {expected:?}"
            );
            read += 1;
        }
    }
    assert!(read > 600, "{read} pixels were read");
}

#[test]
fn a_mesh_gradient_blends_in_its_space() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // The second pair passes through colours sRGB has none of: a channel stops at zero on the way.
    for ends in [
        [Color::rgba(224, 32, 0, 255), Color::rgba(128, 255, 192, 48)],
        [Color::BLUE, Color::rgb(255, 255, 0)],
    ] {
        blends_in_its_space(&renderer, ends);
    }
}

fn blends_in_its_space(renderer: &HeadlessRenderer, ends: [Color; 2]) {
    let spaces = [
        GradientColorSpace::Oklab,
        GradientColorSpace::LinearSrgb,
        GradientColorSpace::Srgb,
    ];
    let ramps = spaces.map(|space| ColorRamp::from(ends).in_color_space(space));
    let expected = |ramp: &ColorRamp, x: u32| {
        let color = ramp.color_at((f64::from(x) + 0.5) / f64::from(SIDE));
        let [red, green, blue, alpha] = color.to_rgba_f32_array();
        let [red, green, blue] = [red, green, blue]
            .map(|channel| ((channel * alpha + 1.0 - alpha) * 255.0).round() as u8);
        [red, green, blue, 255]
    };
    for (at, space) in spaces.into_iter().enumerate() {
        let mesh = MeshGradient::try_even(2, [ends[0], ends[1], ends[0], ends[1]])
            .expect("a grid of 2 by 2")
            .in_color_space(space);
        let shown = shown(renderer, |canvas| {
            let whole = box_of(f64::from(SIDE));
            canvas.draw_mesh_gradient(&mesh, whole, &Paint::fill(Color::WHITE));
        });
        let mut told = 0;
        for x in 0..SIDE {
            let expected_here = expected(&ramps[at], x);
            let shown = pixel(&shown, x, 77);
            assert!(
                apart(shown, expected_here) <= DITHER,
                "{space:?}: column {x} is {shown:?}, not {expected_here:?}"
            );
            let other = expected(&ramps[(at + 1) % 3], x);
            told += u32::from(apart(other, expected_here) > 2 * DITHER);
        }
        assert!(
            told > 32,
            "{space:?} is told from the next by {told} pixels"
        );
    }
}

/// `mesh` in one colour, which shows what is drawn twice or left out.
fn in_one_color(mesh: &MeshGradient, color: Color) -> MeshGradient {
    let points = mesh.points().iter();
    let points = points.map(|point| MeshPoint { color, ..*point });
    MeshGradient::try_new(mesh.columns(), points).expect("the same grid")
}

#[test]
fn patches_meet_without_a_seam() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Every inner point off its place, each by its own way.
    let even = MeshGradient::try_even(6, vec![Color::WHITE; 36]).expect("a grid of 6 by 6");
    let points = even.points().iter().enumerate().map(|(index, point)| {
        let inner = |place: usize| (1..5).contains(&place);
        let mut point = *point;
        if inner(index % 6) && inner(index / 6) {
            let turn = index as f64 * 2.4;
            point.at += Offset::new(0.05 * turn.cos(), 0.05 * turn.sin());
        }
        point
    });
    let mesh = MeshGradient::try_new(6, points).expect("a grid of 6 by 6");
    let mesh = in_one_color(&mesh, Color::rgba(0, 0, 0, 128));
    let shown = shown(&renderer, |canvas| {
        canvas.draw_mesh_gradient(&mesh, box_of(f64::from(SIDE)), &Paint::fill(Color::WHITE));
    });
    for (index, shown) in shown.iter().enumerate() {
        assert!(
            apart(*shown, [127, 127, 127, 255]) <= 1,
            "pixel {}, {} is {shown:?}",
            index as u32 % SIDE,
            index as u32 / SIDE
        );
    }
}

#[test]
fn the_sides_of_a_mesh_are_as_smooth_as_a_path() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // A turned square whose left side is a curve, and the same outline as a path; and mirrored,
    // which winds its patches the other way.
    let mut points = MeshGradient::try_even(3, vec![Color::rgb(0, 0, 0); 9])
        .expect("a grid of 3 by 3")
        .points()
        .to_vec();
    points[3].at = Point::new(0.12, 0.5);
    let mesh = MeshGradient::try_new(3, points).expect("a grid of 3 by 3");
    let mut outline = Path::new();
    let end = |column: usize, row: usize, handle: Offset<f64>| {
        mesh.points()[row * 3 + column].at + handle
    };
    outline.move_to(Point::new(0.0, 0.0));
    outline.line_to(Point::new(1.0, 0.0));
    outline.line_to(Point::new(1.0, 1.0));
    outline.line_to(Point::new(0.0, 1.0));
    outline.cubic_to(
        end(0, 2, mesh.handles(0, 2).top),
        end(0, 1, mesh.handles(0, 1).bottom),
        mesh.points()[3].at,
    );
    outline.cubic_to(
        end(0, 1, mesh.handles(0, 1).top),
        end(0, 0, mesh.handles(0, 0).bottom),
        Point::new(0.0, 0.0),
    );
    outline.close();
    for mirror in [1.0, -1.0] {
        let placed = |canvas: &mut Canvas, paint: &dyn Fn(&mut Canvas)| {
            canvas.translate(64.3, 63.8);
            canvas.rotate(0.35);
            canvas.scale(80.0 * mirror, 80.0);
            canvas.translate(-0.5, -0.5);
            paint(canvas);
        };
        let black = Paint::fill(Color::rgb(0, 0, 0));
        let by_mesh = shown(&renderer, |canvas| {
            placed(canvas, &|canvas| {
                canvas.draw_mesh_gradient(&mesh, box_of(1.0), &black);
            });
        });
        let by_path = shown(&renderer, |canvas| {
            placed(canvas, &|canvas| canvas.draw_path(&outline, &black));
        });
        let mut smooth = 0;
        let (mut mesh_ink, mut path_ink) = (0_i64, 0_i64);
        for (index, (mesh, path)) in std::iter::zip(&by_mesh, &by_path).enumerate() {
            // The coverage by the distance to a side is that by area within a tenth.
            assert!(
                mesh[0].abs_diff(path[0]) < 40,
                "mirror {mirror}: pixel {}, {} is {mesh:?}, and {path:?} of a path",
                index as u32 % SIDE,
                index as u32 / SIDE
            );
            smooth += u32::from((8..248).contains(&mesh[0]));
            mesh_ink += i64::from(255 - mesh[0]);
            path_ink += i64::from(255 - path[0]);
        }
        assert!(
            smooth > 200,
            "mirror {mirror}: {smooth} pixels lie on a side"
        );
        assert!(
            (mesh_ink - path_ink).abs() < 255 * 20,
            "mirror {mirror}: the ink of {} pixels against {}",
            mesh_ink / 255,
            path_ink / 255
        );
    }
}

#[test]
fn a_mesh_is_clipped_faded_and_blended_as_a_box() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let color = Color::rgba(200, 80, 20, 220);
    let even = MeshGradient::try_even(3, vec![color; 9]).expect("a grid of 3 by 3");
    let over = Rect::from_xywh(16.0, 24.0, 80.0, 64.0);
    let rounded = RRect::from_rect_circular(Rect::from_xywh(24.0, 20.0, 60.0, 60.0), 18.0);
    let modes = [
        BlendMode::SrcOver,
        BlendMode::Plus,
        BlendMode::Multiply,
        BlendMode::Src,
        BlendMode::DstIn,
        BlendMode::Luminosity,
    ];
    for mode in modes {
        let drawn = |mesh: bool| {
            shown(&renderer, |canvas| {
                let under = Paint::fill(Color::rgb(60, 120, 200));
                canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 128.0, 60.0), &under);
                canvas.clip_rrect(rounded);
                let faded = Color::WHITE.with_opacity(0.6);
                if mesh {
                    let paint = Paint::fill(faded).with_blend_mode(mode);
                    canvas.draw_mesh_gradient(&even, over, &paint);
                } else {
                    let shader = Shader::simple_linear(
                        Offset::ZERO,
                        Offset::new(80.0, 0.0),
                        ColorRamp::from([color, color]),
                    );
                    let paint = Paint::fill(faded).with_blend_mode(mode).with_shader(shader);
                    canvas.draw_rect(over, &paint);
                }
            })
        };
        let (mesh, boxed) = (drawn(true), drawn(false));
        for (index, (mesh, boxed)) in std::iter::zip(&mesh, &boxed).enumerate() {
            assert!(
                apart(*mesh, *boxed) <= DITHER,
                "{mode:?}: pixel {}, {} is {mesh:?}, and {boxed:?} of a box",
                index as u32 % SIDE,
                index as u32 / SIDE
            );
        }
        let untouched = pixel(&mesh, 5, 5);
        assert_ne!(pixel(&mesh, 50, 50), untouched, "{mode:?} shows nothing");
    }
}

/// The surface under a mesh in black over the corners `points`, by rows of `columns`, whose curves are
/// the lines between them.
fn straight(renderer: &HeadlessRenderer, columns: usize, points: &[(f64, f64)]) -> Vec<[u8; 4]> {
    let points = points.iter().map(|&(x, y)| MeshPoint {
        handles: Some(MeshHandles::default()),
        ..MeshPoint::new(Point::new(x, y), Color::rgba(0, 0, 0, 128))
    });
    let mesh = MeshGradient::try_new(columns, points).expect("a grid");
    shown(renderer, |canvas| {
        canvas.draw_mesh_gradient(&mesh, box_of(1.0), &Paint::fill(Color::WHITE));
    })
}

/// The surface under a path in the same black through `corners`.
fn polygon(renderer: &HeadlessRenderer, corners: &[(f64, f64)]) -> Vec<[u8; 4]> {
    let corners: Vec<_> = corners.iter().map(|&(x, y)| Point::new(x, y)).collect();
    shown(renderer, |canvas| {
        canvas.draw_path(
            &Path::polygon(&corners),
            &Paint::fill(Color::rgba(0, 0, 0, 128)),
        );
    })
}

/// The outer side turns at a point of the grid, outwards and inwards, and runs into a point; the
/// patches beside it leave no gap, draw no pixel twice, and end where a path does.
#[test]
fn an_outer_side_that_turns_has_no_gap() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    type Corners<'a> = &'a [(f64, f64)];
    let cases: [(&str, usize, Corners<'_>, Corners<'_>); 4] = [
        (
            "outwards",
            3,
            &[
                (10.0, 60.0),
                (60.0, 20.0),
                (110.0, 60.0),
                (10.0, 110.0),
                (60.0, 110.0),
                (110.0, 110.0),
            ],
            &[
                (10.0, 60.0),
                (60.0, 20.0),
                (110.0, 60.0),
                (110.0, 110.0),
                (10.0, 110.0),
            ],
        ),
        (
            "inwards",
            3,
            &[
                (10.0, 20.0),
                (60.0, 60.0),
                (110.0, 20.0),
                (10.0, 110.0),
                (60.0, 110.0),
                (110.0, 110.0),
            ],
            &[
                (10.0, 20.0),
                (60.0, 60.0),
                (110.0, 20.0),
                (110.0, 110.0),
                (10.0, 110.0),
            ],
        ),
        (
            "a side that is a point",
            2,
            &[(60.0, 15.0), (60.0, 15.0), (15.0, 105.0), (105.0, 105.0)],
            &[(60.0, 15.0), (105.0, 105.0), (15.0, 105.0)],
        ),
        (
            "a sharp corner",
            2,
            &[(60.0, 10.0), (72.0, 60.0), (48.0, 60.0), (60.0, 110.0)],
            &[(60.0, 10.0), (72.0, 60.0), (60.0, 110.0), (48.0, 60.0)],
        ),
    ];
    for (name, columns, points, outline) in cases {
        let by_mesh = straight(&renderer, columns, points);
        let by_path = polygon(&renderer, outline);
        let mut inked = 0;
        for (index, (mesh, path)) in std::iter::zip(&by_mesh, &by_path).enumerate() {
            // Half a black: a share of the pixel off by a fifth is 25 steps.
            assert!(
                mesh[0].abs_diff(path[0]) <= 26,
                "{name}: pixel {}, {} is {mesh:?}, and {path:?} of a path",
                index as u32 % SIDE,
                index as u32 / SIDE
            );
            inked += u32::from(mesh[0] < 200);
        }
        assert!(inked > 1000, "{name}: {inked} pixels are drawn");
    }
}

/// Nothing is drawn further than a pixel past the points, which is what the draw says it reaches: a
/// sharp corner is not drawn out, and a box between pixels moves no point by more than it moves a side.
#[test]
fn a_mesh_stays_within_its_reach() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let reaches = |shown: &[[u8; 4]]| {
        let inked = (shown.iter().enumerate()).filter(|(_, pixel)| pixel[0] < 255);
        inked.fold([SIDE, SIDE, 0, 0], |[left, top, right, bottom], (at, _)| {
            let (x, y) = (at as u32 % SIDE, at as u32 / SIDE);
            [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
        })
    };
    let black = |x: f64, y: f64| MeshPoint {
        handles: Some(MeshHandles::default()),
        ..MeshPoint::new(Point::new(x, y), Color::rgb(0, 0, 0))
    };
    let drawn = |points: [MeshPoint; 4], over: Rect<f64>| {
        let mesh = MeshGradient::try_new(2, points).expect("a grid of 2 by 2");
        shown(&renderer, |canvas| {
            canvas.draw_mesh_gradient(&mesh, over, &Paint::fill(Color::WHITE));
        })
    };
    let spike = [
        black(60.0, 10.0),
        black(66.0, 60.0),
        black(54.0, 60.0),
        black(60.0, 110.0),
    ];
    let [_, top, _, bottom] = reaches(&drawn(spike, box_of(1.0)));
    assert!(
        top >= 9 && bottom <= 111,
        "a corner reaches from {top} to {bottom}"
    );

    // Sixty boxes of 1.5 pixels to the right of 10.4.
    let far = [
        black(0.0, 0.0),
        black(60.0, 0.0),
        black(0.0, 20.0),
        black(60.0, 20.0),
    ];
    let shown = drawn(far, Rect::from_xywh(10.4, 10.4, 1.5, 1.5));
    let [left, top, right, bottom] = reaches(&shown);
    assert_eq!([left, top], [10, 10]);
    assert!(
        (100..=102).contains(&right) && (40..=42).contains(&bottom),
        "{right}, {bottom}"
    );
}

/// A colour is read where it stands also where a side of the grid is one point.
#[test]
fn the_tip_of_a_mesh_has_the_color_of_its_point() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Red is the same all over, so it says how much of a pixel is covered, and green goes evenly from
    // the point down.
    let (dark, light) = (Color::rgb(200, 20, 0), Color::rgb(200, 240, 0));
    let points = [
        (64.5, 4.0, dark),
        (64.5, 4.0, dark),
        (52.5, 124.0, light),
        (76.5, 124.0, light),
    ];
    let points = points.map(|(x, y, color)| MeshPoint::new(Point::new(x, y), color));
    let mesh = MeshGradient::try_new(2, points)
        .expect("a grid of 2 by 2")
        .in_color_space(GradientColorSpace::Srgb);
    let shown = shown(&renderer, |canvas| {
        let black = Paint::fill(Color::rgb(0, 0, 0));
        canvas.draw_rect(box_of(f64::from(SIDE)), &black);
        canvas.draw_mesh_gradient(&mesh, box_of(1.0), &black);
    });
    for y in 7..100 {
        let [red, green, ..] = pixel(&shown, 64, y).map(f64::from);
        assert!(red > 70.0, "row {y} is covered by {red} of 200");
        let expected = (20.0 + 220.0 * (f64::from(y) + 0.5 - 4.0) / 120.0) / 200.0;
        assert!(
            (green / red - expected).abs() < 0.02,
            "row {y}: {green} of green to {red} of red, not {expected}"
        );
    }
}

/// Between a colour and one that is half clear, alpha and colour go by curves of their own: what is
/// shown is no brighter than its alpha allows.
#[test]
fn a_mesh_shows_no_more_color_than_its_alpha() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let row = [
        Color::rgba(255, 0, 0, 255),
        Color::rgba(255, 0, 0, 128),
        Color::rgba(0, 0, 0, 255),
    ];
    for space in [GradientColorSpace::Srgb, GradientColorSpace::LinearSrgb] {
        let mesh = MeshGradient::try_even(3, [row; 2].as_flattened().to_vec())
            .expect("a grid of 3 by 2")
            .in_color_space(space);
        let over = |under: Color| {
            shown(&renderer, |canvas| {
                let whole = box_of(f64::from(SIDE));
                canvas.draw_rect(whole, &Paint::fill(under));
                canvas.draw_mesh_gradient(&mesh, whole, &Paint::fill(Color::WHITE));
            })
        };
        // Green is nowhere in the mesh, so over white it is what the alpha leaves.
        let (white, black) = (over(Color::rgb(255, 255, 255)), over(Color::rgb(0, 0, 0)));
        let mut mixed = 0;
        for x in 0..SIDE {
            let alpha = 255 - pixel(&white, x, 64)[1];
            let red = pixel(&black, x, 64)[0];
            assert!(
                red <= alpha.saturating_add(DITHER),
                "{space:?}: column {x} shows {red} of red under an alpha of {alpha}"
            );
            mixed += u32::from((8..248).contains(&red));
        }
        assert!(mixed > 32, "{space:?}: {mixed} columns are mixed");
    }
}

/// A mesh over a box between pixels ends on the pixels a rectangle ends on, to the level its dither
/// adds to black where a card rounds it up, as Metal does.
#[test]
fn a_mesh_lands_on_the_pixels_of_a_box() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let black = Color::rgb(0, 0, 0);
    let mesh = MeshGradient::try_even(2, [black; 4]).expect("a grid of 2 by 2");
    let over = Rect::from_xywh(10.4, 20.3, 50.3, 40.45);
    let by_mesh = shown(&renderer, |canvas| {
        canvas.draw_mesh_gradient(&mesh, over, &Paint::fill(Color::WHITE));
    });
    let by_box = shown(&renderer, |canvas| {
        canvas.draw_rect(over, &Paint::fill(black));
    });
    let farthest = iter::zip(by_mesh, by_box).map(|(mesh, solid)| apart(mesh, solid));
    assert!(
        farthest.max() <= Some(1),
        "a pixel is more than the dither away"
    );
}
