//! Dashes and arrows along the lines of a mesh against their definition: a line holds a whole number of
//! patterns, measured along it and not across its corners, and begins and ends in the middle of one dash.

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    LineMesh, LineMeshBuilder, LinePattern, LineStroke, LineWidth, styling::Color,
};

use super::{
    line_mesh_readback::{distance, first_difference},
    path_tiles_readback::{Bench, SIZE},
};

/// Half covered, so what is blended twice is darker.
const VEIL: Color = Color::rgba(255, 255, 255, 128);

fn mesh(add: impl FnOnce(&mut LineMeshBuilder)) -> LineMesh {
    let mut builder = LineMesh::builder();
    add(&mut builder);
    builder.finish().expect("points within reach")
}

fn dashes(width: f64, on: f64, off: f64) -> LineStroke {
    LineWidth::Physical(width).patterned(LinePattern::dashes(on, off).expect("two lengths"))
}

fn arrows(width: f64, every: f64) -> LinePattern {
    LinePattern::arrows(every / width).expect("far enough apart")
}

fn drawn(bench: &mut Bench, mesh: &LineMesh, stroke: &LineStroke) -> Vec<[u8; 4]> {
    let (_, pixels) = bench.frame(|painter| painter.draw_line_mesh(mesh, stroke, VEIL));
    pixels
}

fn alpha(pixels: &[[u8; 4]], x: usize, y: usize) -> u8 {
    pixels[y * SIZE as usize + x][3]
}

/// Along an axis every pixel is known: 100 pixels hold 8 patterns of 12.5, though one was asked to be 13
/// long, and the first dash is halved by the start of the line. A dash is as long in the middle of a segment
/// as over a point between two.
///
/// Red-check: leave a pattern as long as it was asked for, and the last dash is cut anywhere.
/// ```diff
/// src/shaders/line_pattern.wgsl
/// -        let each = long / count;
/// +        let each = abs(pen.every);
/// ```
#[test]
fn a_line_holds_a_whole_number_of_dashes() {
    let Some(mut bench) = Bench::new("dashes") else {
        return;
    };
    let whole = mesh(|lines| _ = lines.line([[10.0, 40.0], [110.0, 40.0]]));
    let steps = (0..=40_u8).map(|at| [10.0 + 2.5 * f32::from(at), 40.0]);
    let in_steps = mesh(|lines| _ = lines.line(steps));
    // Dashes that a gap of half a pixel parts are of the same length.
    let far = (dashes(4.0, 1.75, 1.5), 7.0 * (12.5 / 13.0));
    let near = (dashes(4.0, 3.0, 0.125), 12.0);
    let cases = [(&whole, &far), (&in_steps, &far), (&whole, &near)];
    for (line, (stroke, dash)) in cases {
        let pixels = drawn(&mut bench, line, stroke);
        for x in 10..110_usize {
            let from = x as f64 - 10.0;
            // The dash is stretched as its pattern is.
            let half = dash / 2.0;
            let covered: f64 = (0..=8_u8)
                .map(|at| 12.5 * f64::from(at))
                .map(|middle| {
                    let (left, right) = (from.max(middle - half), (from + 1.0).min(middle + half));
                    (right - left).max(0.0)
                })
                .sum();
            for y in 38..42 {
                let alpha = f64::from(alpha(&pixels, x, y));
                assert!(
                    (alpha - 128.0 * covered).abs() <= 1.5,
                    "{alpha} for {covered} at {x}, {y}"
                );
            }
        }
        // The round ends stay, so that the next tile's line goes on from here.
        assert!(alpha(&pixels, 9, 39) > 90 && alpha(&pixels, 110, 40) > 90);
    }
}

/// A line cut where it holds a whole number of patterns is the line in one, and so is one drawn at another
/// scale: the lengths are of the screen.
#[test]
fn dashes_go_on_over_a_cut() {
    let Some(mut bench) = Bench::new("cut dashes") else {
        return;
    };
    let stroke = dashes(4.0, 2.0, 1.0);
    let ends = [[16.0, 30.0], [64.0, 30.0], [112.0, 30.0]];
    let whole = mesh(|lines| _ = lines.line([ends[0], ends[2]]));
    let cut = mesh(|lines| _ = lines.line([ends[0], ends[1]]).line([ends[1], ends[2]]));
    let expected = drawn(&mut bench, &whole, &stroke);
    let pixels = drawn(&mut bench, &cut, &stroke);
    // Where the two round ends lie over each other they are blended twice, as whole lines are.
    let at_cut = |x: usize| (61..67).contains(&x);
    for (at, (a, b)) in expected.iter().zip(&pixels).enumerate() {
        if !at_cut(at % SIZE as usize) {
            assert_eq!(a, b, "pixel {at}");
        }
    }

    let small = mesh(|lines| _ = lines.line([[4.0, 7.5], [28.0, 7.5]]));
    let (_, scaled) = bench.frame(|painter| {
        painter.scale(4.0, 4.0);
        painter.draw_line_mesh(&small, &stroke, VEIL);
    });
    assert_eq!(first_difference(&expected, &scaled), None);
}

/// A ring closes: the dash over its first point is as long as the others, and the line is measured around
/// its corners.
#[test]
fn a_ring_of_dashes_closes() {
    let Some(mut bench) = Bench::new("a ring of dashes") else {
        return;
    };
    let square = [[20.5, 20.5], [80.5, 20.5], [80.5, 80.5], [20.5, 80.5]];
    let ring = mesh(|lines| _ = lines.ring(square));
    let pixels = drawn(&mut bench, &ring, &dashes(1.0, 10.0, 10.0));
    let runs = |line: &[bool]| {
        let mut runs = Vec::new();
        for run in line.chunk_by(|a, b| a == b) {
            runs.push((run[0], run.len()));
        }
        runs
    };
    let top: Vec<_> = (21..80).map(|x| alpha(&pixels, x, 20) > 100).collect();
    let left: Vec<_> = (21..80).map(|y| alpha(&pixels, 20, y) > 100).collect();
    let expected = [
        (true, 4),
        (false, 11),
        (true, 9),
        (false, 11),
        (true, 9),
        (false, 11),
        (true, 4),
    ];
    for side in [top, left] {
        for ((is_on, long), (expected_on, expected_long)) in runs(&side).into_iter().zip(expected) {
            assert_eq!(is_on, expected_on, "{side:?}");
            assert!(long.abs_diff(expected_long) <= 1, "{side:?}");
        }
    }
}

/// A line shorter than half a pattern is whole, and dashes too fine for pixels are a fainter line.
#[test]
fn what_no_dash_fits_in_is_a_line() {
    let Some(mut bench) = Bench::new("short dashes") else {
        return;
    };
    let short = mesh(|lines| {
        _ = lines
            .line([[20.0, 20.0], [26.0, 23.0]])
            .line([[60.0, 60.0]]);
    });
    let whole = drawn(&mut bench, &short, &LineWidth::Physical(4.0).into());
    let dashed = drawn(&mut bench, &short, &dashes(4.0, 3.0, 3.0));
    assert_eq!(first_difference(&whole, &dashed), None);

    let line = mesh(|lines| _ = lines.line([[10.0, 40.5], [110.0, 40.5]]));
    let fine = drawn(&mut bench, &line, &dashes(1.0, 0.5, 0.5));
    for x in 12..108 {
        assert!(alpha(&fine, x, 40).abs_diff(64) <= 1);
    }
}

/// An arrow lies in the line's own width, points the way the line goes, or back, and turns with it. Its head
/// is as high as the line, and the shaft behind it is thin.
///
/// Red-check: point every arrow one way.
/// ```diff
/// src/shaders/line_pattern.wgsl
/// -        let along = (fract(patterns) - 0.5) * long * sign(pen.every);
/// +        let along = (fract(patterns) - 0.5) * long;
/// ```
#[test]
fn arrows_point_the_way_of_their_line() {
    let Some(mut bench) = Bench::new("arrows") else {
        return;
    };
    let pattern = arrows(12.0, 50.0);
    let stroke = |pattern| LineWidth::Physical(12.0).patterned(pattern);
    let points = [[14.0, 40.0], [114.0, 40.0]];
    let there = mesh(|lines| _ = lines.line(points));
    let back = mesh(|lines| _ = lines.line([points[1], points[0]]));
    let pixels = drawn(&mut bench, &there, &stroke(pattern));
    // Two arrows, half a pattern from the ends: at 39 and at 89.
    for middle in [39, 89] {
        let column = |x: usize| (30..50).filter(|&y| alpha(&pixels, x, y) > 60).count();
        assert_eq!(column(middle - 14), 0, "nothing behind it");
        assert!((2..=4).contains(&column(middle - 8)), "a shaft");
        assert!(
            (9..=12).contains(&column(middle + 1)),
            "the back of the head"
        );
        assert!((1..=5).contains(&column(middle + 9)), "the tip");
        assert_eq!(column(middle + 14), 0, "nothing before it");
    }
    let reversed = drawn(&mut bench, &back, &stroke(pattern.backwards()));
    assert_eq!(first_difference(&pixels, &reversed), None);
    let pointing_back = drawn(&mut bench, &back, &stroke(pattern));
    assert!(first_difference(&pixels, &pointing_back).is_some());

    let bent = [[20.0, 100.0], [60.0, 60.0], [70.0, 20.0], [110.0, 30.0]];
    let line = mesh(|lines| _ = lines.line(bent));
    let pixels = drawn(&mut bench, &line, &stroke(arrows(12.0, 50.0)));
    let mut coloured = 0;
    for (at, pixel) in pixels.iter().enumerate() {
        let (x, y) = (at % SIZE as usize, at / SIZE as usize);
        let away = distance(&bent, &Matrix4::IDENTITY, x as f64 + 0.5, y as f64 + 0.5);
        assert!(pixel[3] <= 128, "blended once");
        if pixel[3] > 0 {
            coloured += 1;
            assert!(away <= 6.5, "{x}, {y} is {away} from the line");
        }
    }
    assert!(coloured > 200, "{coloured}");

    let short = mesh(|lines| _ = lines.line([[20.0, 20.0], [40.0, 20.0]]));
    let pixels = drawn(&mut bench, &short, &stroke(pattern));
    assert!(pixels.iter().all(|pixel| pixel[3] == 0), "no room for one");
}

/// The lengths go to the GPU at the first draw by a pattern, once, and another pattern sends none: neither do
/// the whole lines drawn before it.
#[test]
fn another_pattern_uploads_nothing() {
    let Some(mut bench) = Bench::new("a change of dashes") else {
        return;
    };
    let line = mesh(|lines| _ = lines.line((0..100_u8).map(|at| [f32::from(at), 50.0])));
    let mut uploaded = |stroke: LineStroke| {
        let (work, _) = bench.frame(|painter| painter.draw_line_mesh(&line, &stroke, VEIL));
        work.uploaded_bytes
    };
    let points = 102 * 8;
    let whole = uploaded(LineWidth::Physical(3.0).into());
    let first = uploaded(dashes(3.0, 2.0, 1.0));
    let second = uploaded(dashes(5.0, 4.0, 3.0));
    let again = uploaded(LineWidth::Physical(3.0).into());
    assert!(whole >= points && first >= points, "{whole}, {first}");
    assert!(second < points && again < points, "{second}, {again}");
}
