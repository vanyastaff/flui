//! A solid stroke drawn as the tiles of its outline at one sample (ADR-0520):
//! the area each pixel holds against a supersampled oracle for paths and for
//! the shapes that have no instance of their own, a stroke that crosses
//! itself, strokes thinner than a pixel, dashes, and the triangles of the
//! same outline.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_painting::{
    paint::{BlendMode, Paint, Path, PathFillType, StrokeCap, StrokeJoin},
    styling::Color,
};

use super::path_tiles_readback::{Bench, EXACT, SIZE, edge_error, polygon};
use crate::{painter::FramePainter, record::batches::FillRoute};

fn open(points: &[(f64, f64)]) -> Path {
    let mut path = Path::new();
    for (index, &(x, y)) in points.iter().enumerate() {
        if index == 0 {
            path.move_to(Point::new(x, y));
        } else {
            path.line_to(Point::new(x, y));
        }
    }
    path
}

fn round(width: f64) -> Paint {
    Paint::stroke(Color::WHITE, width)
        .with_stroke_cap(StrokeCap::Round)
        .with_stroke_join(StrokeJoin::Round)
}

/// How far `(x, y)` lies from the lines through `points`.
fn distance(points: &[(f64, f64)], x: f64, y: f64) -> f64 {
    points
        .windows(2)
        .map(|line| {
            let [(x0, y0), (x1, y1)] = [line[0], line[1]];
            let (along_x, along_y) = (x1 - x0, y1 - y0);
            let length = along_x * along_x + along_y * along_y;
            let part = ((x - x0) * along_x + (y - y0) * along_y) / length;
            let part = part.clamp(0.0, 1.0);
            (x0 + along_x * part - x).hypot(y0 + along_y * part - y)
        })
        .fold(f64::INFINITY, f64::min)
}

fn red_at(pixels: &[[u8; 4]], x: u32, y: u32) -> u8 {
    pixels[(y * SIZE + x) as usize][0]
}

type Inside<'a> = &'a dyn Fn(f64, f64) -> bool;
type Draw<'a> = &'a dyn Fn(&mut FramePainter);

/// A stroke gives each pixel the share of it the stroke covers: to the
/// oracle's own step along an edge, and a sixty-fourth in the mean. So do the
/// stroked shapes, a stroked line in a mode no instance draws, and the fills
/// of shapes in such a mode. None of them opens a four-sample pass.
#[test]
fn a_stroke_holds_the_share_of_each_pixel_it_covers() {
    let Some(mut bench) = Bench::new("stroke tiles area") else {
        return;
    };
    let bend = [(14.3, 20.7), (100.6, 38.2), (40.9, 104.4)];
    let bent = open(&bend);
    let (cx, cy, radius) = (64.2, 63.6, 41.3);
    let centre = Point::new(cx, cy);
    let bounds = Rect::from_ltrb(cx - radius, cy - radius, cx + radius, cy + radius);
    let off_circle = |x: f64, y: f64| ((x - cx).hypot(y - cy) - radius).abs();
    let (start, sweep) = (0.3_f64, 2.4_f64);
    let on_arc = |x: f64, y: f64| {
        let angle = (y - cy).atan2(x - cx).rem_euclid(std::f64::consts::TAU);
        off_circle(x, y) <= 4.0 && (start..start + sweep).contains(&angle)
    };
    let under = |paint: Paint| paint.with_blend_mode(BlendMode::DstOver);
    let line = [(12.4, 30.2), (113.1, 77.9)];
    let cases: [(&str, Draw<'_>, Inside<'_>); 8] = [
        (
            "a bend 7 wide",
            &|painter| painter.draw_path(&bent, &round(7.0)),
            &|x, y| distance(&bend, x, y) <= 3.5,
        ),
        (
            "a bend 1.5 wide",
            &|painter| painter.draw_path(&bent, &round(1.5)),
            &|x, y| distance(&bend, x, y) <= 0.75,
        ),
        (
            "a circle",
            &|painter| painter.draw_circle(centre, radius as f32, &round(8.0)),
            &|x, y| off_circle(x, y) <= 4.0,
        ),
        (
            "an oval",
            &|painter| painter.draw_oval(bounds, &round(2.0)),
            &|x, y| off_circle(x, y) <= 1.0,
        ),
        (
            "an arc with butt caps",
            &|painter| {
                let paint = round(8.0).with_stroke_cap(StrokeCap::Butt);
                painter.draw_arc(bounds, start as f32, sweep as f32, false, &paint);
            },
            &on_arc,
        ),
        (
            "a line under the rest",
            &|painter| {
                let [from, to] = line.map(|(x, y)| Point::new(x, y));
                painter.draw_line(from, to, &under(round(5.0)));
            },
            &|x, y| distance(&line, x, y) <= 2.5,
        ),
        (
            "a disc under the rest",
            &|painter| {
                painter.draw_circle(centre, radius as f32, &under(Paint::fill(Color::WHITE)));
            },
            &|x, y| (x - cx).hypot(y - cy) <= radius,
        ),
        (
            "a sector under the rest",
            &|painter| {
                painter.draw_arc(
                    bounds,
                    start as f32,
                    sweep as f32,
                    true,
                    &under(Paint::fill(Color::WHITE)),
                );
            },
            &|x, y| {
                let angle = (y - cy).atan2(x - cx).rem_euclid(std::f64::consts::TAU);
                (x - cx).hypot(y - cy) <= radius && (start..start + sweep).contains(&angle)
            },
        ),
    ];
    for (name, draw, inside) in cases {
        let (work, pixels) = bench.frame(|painter| draw(painter));
        assert_eq!(work.multisample_passes, 0, "{name}: one sample");
        assert_eq!(work.draws, 1, "{name}");
        // A curve's edges lie within a sixteenth of a pixel of it.
        let error = edge_error(&pixels, inside, EXACT + 1.0 / 16.0);
        assert!(
            error.edge_pixels > 100 && error.past <= 2 && error.mean <= 1.0 / 50.0,
            "{name}: {error:?}"
        );
    }
}

/// A translucent stroke that crosses itself, turns back on itself or lies
/// over its own dashes' caps blends once everywhere, at one sample and with no
/// depth.
#[test]
fn a_translucent_stroke_that_crosses_itself_covers_once() {
    let Some(mut bench) = Bench::new("stroke tiles crossing") else {
        return;
    };
    let right_angle = open(&[
        (20.0, 64.0),
        (108.0, 64.0),
        (108.0, 108.0),
        (64.0, 108.0),
        (64.0, 20.0),
    ]);
    let hairpin = open(&[(20.0, 60.0), (108.0, 64.0), (20.0, 68.0)]);
    let straight = open(&[(20.0, 64.0), (108.0, 64.0)]);
    let half = Paint::stroke(Color::rgba(255, 0, 0, 128), 20.0);
    let dashed = half
        .clone()
        .with_stroke_cap(StrokeCap::Round)
        .with_dash(vec![10.0, 6.0], 0.0);
    let cases = [
        ("a crossing", &right_angle, half.clone()),
        ("a hairpin", &hairpin, half),
        ("caps over caps", &straight, dashed),
    ];
    for (name, path, paint) in cases {
        for mode in [BlendMode::SrcOver, BlendMode::DstOver] {
            let paint = paint.clone().with_blend_mode(mode);
            let (work, pixels) = bench.frame(|painter| painter.draw_path(path, &paint));
            assert_eq!(work.multisample_passes, 0, "{name}, {mode:?}");
            assert_eq!(
                bench
                    .painter
                    .pass_attachments()
                    .entries_of(wgpu::TextureFormat::Depth16Unorm),
                0
            );
            let most = pixels.iter().map(|pixel| pixel[0]).max();
            assert_eq!(most, Some(128), "{name}, {mode:?}");
            assert_eq!(red_at(&pixels, 64, 64), 128, "{name}, {mode:?}");
        }
    }
}

/// A stroke thinner than a pixel adds up to its width across it, wherever it
/// lies between the pixels, and is never lost. A frame that draws its other
/// paths from triangles still draws this one as tiles, and so all of them.
#[test]
fn a_stroke_thinner_than_a_pixel_adds_up_to_its_width() {
    let Some(mut bench) = Bench::new("thin stroke tiles") else {
        return;
    };
    let wedge = polygon(
        &[(4.0, 4.0), (20.0, 4.0), (4.0, 20.0)],
        PathFillType::NonZero,
    );
    for route in [None, Some(FillRoute::Triangles)] {
        for width in [0.1, 0.25, 0.5] {
            for step in 0..5 {
                let y = 64.0 + f64::from(step) * 0.21;
                let line = open(&[(30.0, y), (110.0, y + 6.0)]);
                bench.painter.follow_fills(route);
                let (work, pixels) = bench.frame(|painter| {
                    painter.draw_path(&wedge, &Paint::fill(Color::WHITE));
                    painter.draw_path(&line, &Paint::stroke(Color::WHITE, width));
                });
                assert_eq!(work.multisample_passes, 0, "{route:?}");
                let slant = (1.0 + (6.0_f64 / 80.0).powi(2)).sqrt();
                for x in [40, 70, 100] {
                    let across: f64 = (50..90)
                        .map(|y| f64::from(red_at(&pixels, x, y)) / 255.0)
                        .sum();
                    assert!(
                        (across - width * slant).abs() < 0.02,
                        "{width} at {y}, column {x}: {across}"
                    );
                }
            }
        }
    }
}

/// A stroke of no width is a pixel wide at every scale, and one of a width is
/// as wide as the scale makes it.
#[test]
fn a_hairline_is_a_pixel_wide_at_every_scale() {
    let Some(mut bench) = Bench::new("hairline tiles") else {
        return;
    };
    let line = open(&[(0.0, 0.1), (400.0, 0.1)]);
    for scale in [0.4_f32, 1.0, 1.7, 3.0] {
        for (width, across) in [(0.0, 1.0), (2.0, 2.0 * f64::from(scale))] {
            let (work, pixels) = bench.frame(|painter| {
                painter.save();
                painter.translate(flui_foundation::geometry::Offset::new(0.0, 60.0));
                painter.scale(scale, scale);
                painter.draw_path(&line, &Paint::stroke(Color::WHITE, width));
                painter.restore();
            });
            assert_eq!(work.multisample_passes, 0);
            let sum: f64 = (40..80)
                .map(|y| f64::from(red_at(&pixels, 64, y)) / 255.0)
                .sum();
            assert!(
                (sum - across).abs() < 0.02,
                "{width} wide at {scale}: {sum}, not {across}"
            );
        }
    }
}

/// The dashes of a circle start at its rightmost point and go clockwise, and
/// those of a rectangle at its top left.
#[test]
fn the_dashes_of_a_shape_start_where_its_path_does() {
    let Some(mut bench) = Bench::new("dashed shapes") else {
        return;
    };
    let radius = 40.0_f64;
    let quarter = radius * std::f64::consts::FRAC_PI_2;
    let dashed = |length: f64| {
        Paint::stroke(Color::WHITE, 6.0)
            .with_stroke_cap(StrokeCap::Butt)
            .with_dash(vec![length, 1000.0], 0.0)
    };
    let (work, circle) = bench.frame(|painter| {
        painter.draw_circle(Point::new(64.0, 64.0), radius as f32, &dashed(quarter));
    });
    assert_eq!(work.multisample_passes, 0);
    let (work, rect) = bench.frame(|painter| {
        painter.draw_rect(Rect::from_ltrb(24.0, 24.0, 104.0, 104.0), &dashed(80.0));
    });
    assert_eq!(work.multisample_passes, 0);
    // On the diagonals of the circle, clockwise from the lower right.
    let on_circle = [(92, 92), (35, 92), (35, 35), (92, 35)].map(|(x, y)| red_at(&circle, x, y));
    assert_eq!(on_circle, [255, 0, 0, 0]);
    // The middles of the sides, clockwise from the top.
    let on_rect = [(64, 24), (104, 64), (64, 104), (24, 64)].map(|(x, y)| red_at(&rect, x, y));
    assert_eq!(on_rect, [255, 0, 0, 0]);
}

/// A stroke wider than what it goes round covers its middle, as tiles and from
/// triangles.
#[test]
fn a_stroke_wider_than_its_circle_has_no_hole() {
    let Some(mut bench) = Bench::new("wide strokes") else {
        return;
    };
    let center = Point::new(64.0, 64.0);
    for route in [FillRoute::Tiles, FillRoute::Triangles] {
        for width in [11.0, 14.0, 30.0] {
            bench.painter.follow_fills(Some(route));
            let (_, pixels) = bench.frame(|painter| {
                painter.draw_circle(center, 5.0, &Paint::stroke(Color::WHITE, width));
            });
            assert_eq!(bench.painter.fills_drawn(), route);
            let reach = 5.0 + width / 2.0;
            for (index, pixel) in pixels.iter().enumerate() {
                let (x, y) = (index as u32 % SIZE, index as u32 / SIZE);
                let away = (f64::from(x) + 0.5 - 64.0).hypot(f64::from(y) + 0.5 - 64.0);
                if (away - reach).abs() > 1.0 {
                    let expected = if away < reach { 255 } else { 0 };
                    assert_eq!(pixel[3], expected, "{route:?} {width} wide at {x}, {y}");
                }
            }
        }
    }
}

/// A rectangle's stroke thinner than a pixel is an unbroken line under a turn,
/// whatever draws it: a blend the tiles do not have, or a frame asked for
/// triangles, which keeps to the tiles for it.
#[test]
fn a_turned_thin_border_is_not_broken() {
    let Some(mut bench) = Bench::new("thin borders") else {
        return;
    };
    for (blend, route) in [
        (BlendMode::Plus, FillRoute::Tiles),
        (BlendMode::DstOver, FillRoute::Triangles),
    ] {
        for width in [0.05, 0.2] {
            bench.painter.follow_fills(Some(route));
            let (_, pixels) = bench.frame(|painter| {
                painter.translate(Offset::new(20.0, 20.0));
                painter.rotate(0.05);
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 80.0, 60.0),
                    &Paint::stroke(Color::WHITE, width).with_blend_mode(blend),
                );
            });
            for x in 30..90 {
                let inked = (15..40).any(|y| pixels[(y * SIZE + x) as usize][3] > 0);
                assert!(inked, "{blend:?} {width} wide is broken at {x}");
            }
        }
    }
}

/// Copies of a stroked path are one draw of one set of tiles; another width,
/// cap or dash is another.
#[test]
fn copies_of_a_stroke_are_one_draw() {
    let Some(mut bench) = Bench::new("stroke copies") else {
        return;
    };
    let mark = |x: f64, y: f64| open(&[(x, y), (x + 6.0, y + 7.0), (x + 15.0, y - 5.0)]);
    let (work, _) = bench.frame(|painter| {
        for place in 0..24_u32 {
            let (x, y) = (f64::from(place % 6) * 20.0, f64::from(place / 6) * 25.0);
            painter.draw_path(&mark(4.3 + x, 20.7 + y), &round(2.0));
        }
    });
    assert_eq!(work.draws, 1, "{work:?}");
    assert_eq!(bench.painter.batcher.path_cache.len(), 1);
    let (work, _) = bench.frame(|painter| {
        let at = mark(20.0, 20.0);
        painter.draw_path(&at, &round(2.0));
        painter.draw_path(&at, &round(3.0));
        painter.draw_path(&at, &round(2.0).with_stroke_cap(StrokeCap::Butt));
        painter.draw_path(&at, &round(2.0).with_dash(vec![3.0, 2.0], 0.0));
        painter.draw_path(&at, &round(2.0).with_dash(vec![3.0, 2.0], 1.0));
    });
    assert_eq!(work.multisample_passes, 0);
    assert_eq!(bench.painter.batcher.path_cache.len(), 5);
}

/// The borders of rectangles are instances of one draw with no path behind
/// them, on the grid, between pixels and turned.
#[test]
fn the_borders_of_rectangles_are_one_draw() {
    let Some(mut bench) = Bench::new("rectangle borders") else {
        return;
    };
    let (work, pixels) = bench.frame(|painter| {
        for place in 0..12_u32 {
            painter.save();
            let (x, y) = (f64::from(place % 4) * 30.0, f64::from(place / 4) * 40.0);
            painter.translate(Offset::new(x + 6.0, y + 6.0));
            if place >= 8 {
                painter.rotate(0.3);
            }
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 16.0, 20.0),
                &Paint::stroke(Color::WHITE, 2.0),
            );
            painter.restore();
        }
    });
    assert_eq!((work.draws, work.multisample_passes), (1, 0), "{work:?}");
    assert_eq!(bench.painter.batcher.path_cache.len(), 0);
    // Across the left side of the first: outside, its two pixels, inside.
    let row = 15 * SIZE as usize;
    let across = [4, 5, 6, 7].map(|x| pixels[row + x][3]);
    assert_eq!(across, [0, 255, 255, 0]);
}

/// In a frame that draws its paths from triangles, a stroke's are those of
/// the same outline: they cover a crossing once with no depth, and lie within
/// what four samples can tell of the tiles.
#[test]
fn the_triangles_of_a_stroke_are_those_of_its_outline() {
    let Some(mut bench) = Bench::new("stroke triangles") else {
        return;
    };
    let points = [(16.4, 30.1), (110.2, 80.6), (90.3, 20.2), (30.7, 108.8)];
    let path = open(&points);
    let half = Paint::stroke(Color::rgba(255, 0, 0, 128), 9.0)
        .with_stroke_cap(StrokeCap::Round)
        .with_stroke_join(StrokeJoin::Round);
    bench.painter.follow_fills(Some(FillRoute::Triangles));
    let (work, pixels) = bench.frame(|painter| painter.draw_path(&path, &half));
    assert_eq!(bench.painter.fills_drawn(), FillRoute::Triangles);
    assert_eq!(work.multisample_passes, 1);
    assert_eq!(
        bench
            .painter
            .pass_attachments()
            .entries_of(wgpu::TextureFormat::Depth16Unorm),
        0
    );
    assert_eq!(pixels.iter().map(|pixel| pixel[0]).max(), Some(128));
    bench.painter.follow_fills(Some(FillRoute::Triangles));
    let (_, pixels) = bench.frame(|painter| painter.draw_path(&path, &round(9.0)));
    let error = edge_error(&pixels, |x, y| distance(&points, x, y) <= 4.5, 0.3);
    assert!(
        error.edge_pixels > 100 && error.past <= 4 && error.mean <= 0.125,
        "{error:?}"
    );
    // Under a wide lean the outline leans as the tiles do.
    let leaned = |painter: &mut FramePainter| {
        painter.save();
        painter.transform(&Matrix4::skew_2d(1.2_f64.atan(), 0.0));
        painter.draw_path(
            &open(&[(10.0, 20.0), (40.0, 60.0), (2.0, 90.0)]),
            &round(9.0),
        );
        painter.restore();
    };
    let mut by = |route| {
        bench.painter.follow_fills(Some(route));
        let (work, pixels) = bench.frame(leaned);
        let from_triangles = work.multisample_passes > 0;
        assert_eq!(from_triangles, route == FillRoute::Triangles, "{route:?}");
        pixels
    };
    let (tiles, triangles) = (by(FillRoute::Tiles), by(FillRoute::Triangles));
    let away = tiles.iter().zip(&triangles);
    let away = away.map(|(one, other)| one[0].abs_diff(other[0])).max();
    assert!(away <= Some(110), "{away:?} levels from the tiles");
    assert!(tiles.iter().filter(|pixel| pixel[0] == 255).count() > 200);
}

/// A stroke of a pixel and a half has triangles however large it is: tiles doubled for its grid
/// to fit are not taken for a line four samples would lose, which would keep its whole
/// frame on tiles.
///
/// Red-check: measure the stroke in the units of the doubled tiles.
/// ```diff
/// src/record/path_cache.rs
/// -        let units = scale.units() * f64::from(*doublings).exp2();
/// +        let units = scale.units();
/// ```
#[test]
fn a_thin_stroke_of_twelve_thousand_pixels_leaves_the_frame_its_triangles() {
    let Some(mut bench) = Bench::new("a wide thin stroke") else {
        return;
    };
    let line = open(&[(10.0, 10.0), (12_000.0, 11_000.0), (60.0, 100.0)]);
    bench.painter.follow_fills(Some(FillRoute::Triangles));
    let (work, pixels) = bench.frame(|painter| painter.draw_path(&line, &round(1.5)));
    assert!(work.multisample_passes > 0, "from triangles");
    assert!(pixels.iter().any(|pixel| pixel[0] > 200), "the line draws");
}

/// A stroke whose dash pattern draws nothing is a solid one and is reported
/// once, whether tiles draw it, their triangles, or `lyon` for a line longer
/// than a grid of tiles.
#[test]
fn a_stroke_that_loses_its_dashes_is_reported_once() {
    let Some(mut bench) = Bench::new("lost dashes") else {
        return;
    };
    let paint = round(3.0).with_dash(vec![0.0, 0.0], 0.0);
    for (end, route) in [
        (100.0, FillRoute::Tiles),
        (99.0, FillRoute::Triangles),
        (20_000.0, FillRoute::Tiles),
    ] {
        let path = open(&[(10.0, 10.0), (end, end)]);
        bench.painter.follow_fills(Some(route));
        bench.frame(|painter| painter.draw_path(&path, &paint));
        let reported = bench.painter.take_dashed_strokes_drawn_solid();
        assert_eq!(reported, 1, "to {end} by {route:?}");
    }
}
