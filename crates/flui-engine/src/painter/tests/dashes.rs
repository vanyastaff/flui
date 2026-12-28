//! Dashed strokes: where the pattern starts and joins, and the ones that are refused.

use flui_foundation::geometry::Rect;

use super::{pixel_at, render_to_rgba, test_device_and_queue};

pub(super) fn dashed_intervals_that_cannot_advance_refuse_the_whole_stroke() {
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};
    let (device, queue) = test_device_and_queue();
    let mut unrepresentable = Path::new();
    unrepresentable.move_to(Point::new(8.0, 16.0));
    unrepresentable.line_to(Point::new(48.0, 16.0));
    unrepresentable.move_to(Point::new(8.0, 24.0));
    unrepresentable.line_to(Point::new(20_000_000_000_000_008.0, 24.0));
    // After the 40 px prefix contour, the remaining first interval still exceeds
    // 2^53 (`9_007_199_254_741_016`), where adding one in the `f64` walker
    // rounds back. Larger intervals later in the cycle keep a broken baseline
    // bounded as well.
    let paint =
        Paint::stroke(Color::RED, 4.0).with_dash(vec![9_007_199_254_741_056.0, 1.0, 1.0, 1.0], 0.0);
    let mut valid = Path::new();
    valid.move_to(Point::new(8.0, 40.0));
    valid.line_to(Point::new(48.0, 40.0));
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(&unrepresentable, &paint);
        painter.draw_path(&valid, &paint);
    });
    assert_eq!(
        pixel_at(&pixels, 64, 24, 16),
        [0, 0, 0, 255],
        "refused stroke must not retain its finite prefix"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 24, 40),
        [255, 0, 0, 255],
        "next dashed draw renders after progress refusal"
    );
}

pub(super) fn invalid_dashed_contour_recovers() {
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};
    let (device, queue) = test_device_and_queue();
    let mut invalid = Path::new();
    invalid.move_to(Point::new(8.0, 16.0));
    invalid.line_to(Point::new(48.0, 16.0));
    // Both endpoints survive the f32 raster boundary, but their difference
    // overflows. Large finite intervals bound the broken baseline's walk;
    // debug Lyon would reject its generated NaN point rather than hang.
    invalid.move_to(Point::new(-3e38, 16.0));
    invalid.line_to(Point::new(3e38, 16.0));
    let mut valid = Path::new();
    valid.move_to(Point::new(8.0, 40.0));
    valid.line_to(Point::new(48.0, 40.0));
    let paint = Paint::stroke(Color::RED, 4.0).with_dash(vec![1e38, 1e38], 0.0);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(&invalid, &paint);
        painter.draw_path(&valid, &paint);
    });
    assert_eq!(pixel_at(&pixels, 64, 24, 16), [0, 0, 0, 255]);
    assert_eq!(
        pixel_at(&pixels, 64, 24, 40),
        [255, 0, 0, 255],
        "next dashed contour still renders"
    );
}

pub(super) fn uninterrupted_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![100.0, 100.0], 0.0, true);
}
pub(super) fn exact_perimeter_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![64.0, 64.0], 0.0, true);
}
pub(super) fn wrapped_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![20.0, 10.0], 4.0, true);
}
pub(super) fn closed_dash_gap_keeps_seam_open() {
    closed_dash_seam(vec![20.0, 10.0], 24.0, false);
}
fn closed_dash_seam(intervals: Vec<f64>, phase: f64, covered: bool) {
    use flui_painting::{paint::Paint, paint::Path, styling::Color};
    let (device, queue) = test_device_and_queue();
    let mut path = Path::new();
    path.add_rect(Rect::from_xywh(8.0, 8.0, 16.0, 16.0));
    let solid = Paint::stroke(Color::RED, 4.0);
    let reference = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(&path, &solid);
    });
    let joined_corner = pixel_at(&reference, 64, 7, 7);
    assert_eq!(joined_corner, [255, 0, 0, 255], "solid closed miter join");
    let dashed = solid.with_dash(intervals, phase);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(&path, &dashed);
    });
    assert_eq!(
        pixel_at(&pixels, 64, 7, 7),
        if covered {
            joined_corner
        } else {
            [0, 0, 0, 255]
        },
        "only covered contour seams have the solid stroke's join"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 16, 8),
        [255, 0, 0, 255],
        "on-dash edge"
    );
}

pub(super) fn dashed_closed_contour_has_its_closing_edge() {
    use flui_painting::{paint::Paint, paint::Path, styling::Color};

    let (device, queue) = test_device_and_queue();
    let mut path = Path::new();
    path.add_rect(Rect::from_xywh(8.0, 8.0, 16.0, 16.0));
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(
            &path,
            &Paint::stroke(Color::RED, 4.0).with_dash(vec![100.0, 100.0], 0.0),
        );
    });
    assert_eq!(
        pixel_at(&pixels, 64, 8, 16),
        [255, 0, 0, 255],
        "implicit left closing edge"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 16, 8),
        [255, 0, 0, 255],
        "explicit top edge"
    );
}

pub(super) fn dashed_contours_do_not_bridge() {
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};

    let (device, queue) = test_device_and_queue();
    let mut path = Path::new();
    for (start, end) in [(8.0, 16.0), (40.0, 48.0)] {
        path.move_to(Point::new(start, 16.0));
        path.line_to(Point::new(end, 16.0));
    }
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(
            &path,
            &Paint::stroke(Color::RED, 4.0).with_dash(vec![100.0, 100.0], 0.0),
        );
    });
    assert_eq!(pixel_at(&pixels, 64, 12, 16), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 44, 16), [255, 0, 0, 255]);
    assert_eq!(
        pixel_at(&pixels, 64, 28, 16),
        [0, 0, 0, 255],
        "disconnected contour gap"
    );
}

pub(super) fn dashed_curves_and_phase_follow_contour_length() {
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};

    let (device, queue) = test_device_and_queue();
    // Each contour restarts the pattern at `phase`: at phase 4 into `[8, 8]`,
    // both `(8..20)` and `(32..44)` draw 4 units of dash (`8..12`, `32..36`)
    // followed by 8 units of gap (`12..20`, `36..44`), so `x = 38` is gap.
    for phase in [4.0, -12.0] {
        let mut path = Path::new();
        for (start, end) in [(8.0, 20.0), (32.0, 44.0)] {
            path.move_to(Point::new(start, 16.0));
            path.line_to(Point::new(end, 16.0));
        }
        let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
            painter.draw_path(
                &path,
                &Paint::stroke(Color::RED, 4.0).with_dash(vec![8.0, 8.0], phase),
            );
        });
        for (x, red) in [
            (10, true),
            (16, false),
            (34, true),
            (38, false),
            (42, false),
        ] {
            assert_eq!(
                pixel_at(&pixels, 64, x, 16),
                [if red { 255 } else { 0 }, 0, 0, 255],
                "phase {phase}, x {x}"
            );
        }
    }
    let mut curve = Path::new();
    curve.move_to(Point::new(8.0, 40.0));
    curve.quadratic_bezier_to(Point::new(24.0, 8.0), Point::new(40.0, 40.0));
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_path(
            &curve,
            &Paint::stroke(Color::RED, 4.0).with_dash(vec![100.0, 100.0], 0.0),
        );
    });
    assert_eq!(
        pixel_at(&pixels, 64, 24, 24),
        [255, 0, 0, 255],
        "flattened curve apex"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 24, 40),
        [0, 0, 0, 255],
        "curve must not become a chord"
    );
}
