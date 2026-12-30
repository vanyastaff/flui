//! A path without anti-aliasing drawn as tiles (ADR-0512 §4): each pixel is whole or empty, as the
//! point at its centre lies in the path or not, whatever else its frame draws.

use flui_foundation::geometry::{Offset, Point};
use flui_painting::{
    paint::{Paint, Path, PathFillType, Shader, TileMode},
    styling::Color,
};

use crate::{
    painter::FramePainter,
    record::batches::FillRoute,
    tests::path_tiles_readback::{Bench, SIZE, pentagram, polygon, winding},
};

const TURN: f64 = 0.4;

/// Draws `path` turned about the middle of the target.
fn turned(painter: &mut FramePainter, path: &Path, paint: &Paint) {
    painter.save();
    painter.translate(Offset::new(64.0, 64.0));
    painter.rotate(TURN as f32);
    painter.draw_path(path, paint);
    painter.restore();
}

/// The pixel at `(x, y)` is in the star, or not, wherever near its centre one looks; `None`
/// where the contour passes within a thirty-second of a pixel of it.
fn holds_centre(star: &[(f64, f64)], even_odd: bool, x: u32, y: u32) -> Option<bool> {
    let (sin, cos) = TURN.sin_cos();
    let at = |dx: f64, dy: f64| {
        let (x, y) = (
            f64::from(x) + 0.5 + dx - 64.0,
            f64::from(y) + 0.5 + dy - 64.0,
        );
        let winding = winding(star, x * cos + y * sin, y * cos - x * sin);
        if even_odd {
            winding % 2 != 0
        } else {
            winding != 0
        }
    };
    let near = 1.0 / 32.0;
    let held = at(-near, -near);
    [(near, -near), (-near, near), (near, near)]
        .iter()
        .all(|&(dx, dy)| at(dx, dy) == held)
        .then_some(held)
}

/// A star without anti-aliasing, in a colour and in a gradient, under both fill rules, has the
/// pixels whose centres it holds, whole, and asks for no four-sample pass. The same pixels are its
/// in a pass at four samples, and in a frame that draws its smooth neighbour, recorded right after
/// it, from triangles.
///
/// Red-check: leave `TileVertex::pieces` without `HARD`, and the first frame has soft edges; have
/// `clamp` answer for the point in `pathCoverage`, and the frame at four samples does; let
/// `record_measured_run` join the two runs of tiles, and the neighbour gets no four-sample pass.
/// ```diff
/// src/record/path_tiles.rs
/// -            vertex.pieces |= HARD;
/// ```
/// ```diff
/// src/shaders/include/path_coverage.wgsl
/// -    let point = in_reach + PATH_TIE * half_box;
/// +    let point = nearest + PATH_TIE * half_box;
/// ```
/// ```diff
/// src/record/command_ir.rs
/// -                && self.path_geometry(&previous.kind) == self.path_geometry(&run)
/// ```
#[test]
fn a_path_without_anti_aliasing_is_whole_pixels_whatever_its_frame_draws() {
    let Some(mut bench) = Bench::new("hard tiles") else {
        return;
    };
    let corners = pentagram(0.0, 0.0, 40.0);
    let gradient = Shader::linear_gradient(
        Offset::new(-40.0, 0.0),
        Offset::new(40.0, 0.0),
        [Color::WHITE, Color::WHITE],
        TileMode::Clamp,
    );
    // A neighbour with no red in it, away from the star.
    let neighbour = polygon(
        &[(-60.0, 50.0), (-50.0, 50.3), (-55.0, 60.0)],
        PathFillType::NonZero,
    );
    let green = Paint::fill(Color::rgb(0, 255, 0));
    for fill_type in [PathFillType::NonZero, PathFillType::EvenOdd] {
        let star = polygon(&corners, fill_type);
        for paint in [
            Paint::fill(Color::WHITE),
            Paint::fill(Color::WHITE).with_shared_edges(true),
            Paint::fill(Color::WHITE).with_shader(gradient.clone()),
        ] {
            let paint = paint.with_anti_alias(false);
            for (name, beside, route, passes) in [
                ("alone", None, FillRoute::Tiles, 0),
                (
                    "at four samples",
                    Some(green.clone().with_shared_edges(true)),
                    FillRoute::Tiles,
                    1,
                ),
                (
                    "beside triangles",
                    Some(green.clone()),
                    FillRoute::Triangles,
                    1,
                ),
            ] {
                let what = format!(
                    "{fill_type:?}, {name}, gradient {}, shares edges {}",
                    paint.shader.is_some(),
                    paint.shares_edges
                );
                bench.painter.follow_fills(Some(route));
                *bench.painter.edge_policy_mut() = crate::replay::edge_rects::EdgePolicy {
                    shape: crate::replay::edge_rects::EdgeShape::Whole,
                    cost: crate::replay::edge_rects::RectCost::SHARED_MEMORY,
                };
                let (work, pixels) = bench.frame(|painter| {
                    turned(painter, &star, &paint);
                    if let Some(beside) = &beside {
                        turned(painter, &neighbour, beside);
                    }
                });
                assert_eq!(work.multisample_passes, passes, "{what}: {work:?}");
                let mut near_a_centre = 0;
                for y in 0..SIZE {
                    for x in 0..SIZE {
                        let red = pixels[(y * SIZE + x) as usize][0];
                        assert!(matches!(red, 0 | 255), "{what}: ({x}, {y}) reads {red}");
                        let even_odd = fill_type == PathFillType::EvenOdd;
                        match holds_centre(&corners, even_odd, x, y) {
                            Some(held) => {
                                assert_eq!(red == 255, held, "{what}: ({x}, {y})");
                            }
                            None => near_a_centre += 1,
                        }
                    }
                }
                assert!(near_a_centre < 40, "{what}: {near_a_centre} pixels skipped");
            }
        }
    }
}

/// Two paths without anti-aliasing that meet along a line through the centres of pixels have each
/// pixel of it once: half transparent, they leave neither a gap nor a darker line.
///
/// Red-check: put the point at the centre in `pathCoverage`, and both have the line.
/// ```diff
/// src/shaders/include/path_coverage.wgsl
/// -    let point = in_reach + PATH_TIE * half_box;
/// +    let point = in_reach;
/// ```
#[test]
fn of_two_hard_paths_that_meet_through_centres_one_has_the_pixel() {
    let Some(mut bench) = Bench::new("hard tiles that meet") else {
        return;
    };
    let paint = Paint::fill(Color::rgba(255, 255, 255, 128)).with_anti_alias(false);
    let level = [(20.0, 50.5), (100.0, 50.5)];
    let upright = [(50.5, 20.0), (50.5, 100.0)];
    let slanted = [(20.0, 20.0), (100.0, 100.0)];
    for (name, line) in [("level", level), ("upright", upright), ("slanted", slanted)] {
        let [from, to] = line;
        let corners = [(100.0, 20.0), (20.0, 100.0)];
        let (_, pixels) = bench.frame(|painter| {
            for corner in corners {
                let half = polygon(&[from, to, corner], PathFillType::NonZero);
                painter.draw_path(&half, &paint);
            }
        });
        for at in 45..58 {
            for across in 45..58 {
                let [red, ..] = pixels[(at * SIZE + across) as usize];
                assert!(
                    red.abs_diff(128) <= 1,
                    "{name}: ({across}, {at}) reads {red}"
                );
            }
        }
    }
}

/// A stroke without anti-aliasing thinner than a pixel is a line without gaps, a pixel wide and
/// as much fainter as it is thinner.
///
/// Red-check: draw the tiles of the stroke at its own width in `DrawBatcher::draw_path`, and it
/// misses columns.
/// ```diff
/// src/record/batches/paths.rs
/// -        let whole_pixels = (!paint.anti_alias).then(|| effective_stroke_paint(paint, state));
/// +        let whole_pixels = false.then(|| effective_stroke_paint(paint, state));
/// ```
#[test]
fn a_hard_stroke_thinner_than_a_pixel_has_no_gaps() {
    let Some(mut bench) = Bench::new("thin hard stroke") else {
        return;
    };
    let mut line = Path::new();
    line.move_to(Point::new(10.0, 20.0));
    line.line_to(Point::new(60.0, 41.0));
    line.line_to(Point::new(110.0, 107.0));
    let paint = Paint::stroke(Color::WHITE, 0.25).with_anti_alias(false);
    let (work, pixels) = bench.frame(|painter| painter.draw_path(&line, &paint));
    assert_eq!(work.multisample_passes, 0, "{work:?}");
    for x in 11..109 {
        let column = (0..SIZE).map(|y| pixels[(y * SIZE + x) as usize][0]);
        let drawn: Vec<u8> = column.filter(|&red| red != 0).collect();
        assert!(!drawn.is_empty(), "column {x} is empty");
        assert!(
            drawn.iter().all(|red| red.abs_diff(64) <= 1),
            "column {x} reads {drawn:?}"
        );
    }
}
