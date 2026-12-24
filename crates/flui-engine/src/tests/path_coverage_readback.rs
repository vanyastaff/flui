//! GPU readback and frame-work confirmation tests for 4x MSAA on 2D content
//! targets (ADR-0454).

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, Clip, ClipOp, DashPattern, Image, Paint, Path, PathFillType, Shader, TileMode,
    },
    styling::Color,
};

use crate::HeadlessRenderer;

fn pixel(rgba: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let off = ((y * width + x) * 4) as usize;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
}

fn render_canvas(
    renderer: &HeadlessRenderer,
    size: (u32, u32),
    draw: impl FnOnce(&mut Canvas),
) -> Vec<u8> {
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    renderer
        .render_scene(&builder.build(), size)
        .expect("path coverage readback render")
}

/// Star polygon with 5 points (self-intersecting pentagram) for EvenOdd vs NonZero.
fn pentagram(cx: f64, cy: f64, radius: f64, fill_type: PathFillType) -> Path {
    let mut path = Path::with_fill_type(fill_type);
    let order = [0, 2, 4, 1, 3];
    for (idx, &vertex) in order.iter().enumerate() {
        let angle = -std::f64::consts::FRAC_PI_2 + f64::from(vertex) * std::f64::consts::TAU / 5.0;
        let p = Point::new(cx + radius * angle.cos(), cy + radius * angle.sin());
        if idx == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    path
}

/// Sloped fills, small fills, self-intersecting stars, thin strokes (0.25, 0.5,
/// 1.0, 3.0 px), dashes, and hairlines all produce antialiased edges under 4x
/// MSAA, and sub-pixel strokes conserve total integrated alpha across their
/// width (ADR-0454 §4–§5).
#[test]
fn path_edges_match_the_coverage_oracle() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };

    // 1. Small 6x6 fill shifted by 0.5 px + 300 px rotated 17 deg fill + pentagram.
    let rgba = render_canvas(&renderer, (128, 128), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::BLACK),
        );
        // A 6x6 fractional fill.
        let mut small = Path::new();
        small.move_to(Point::new(10.5, 10.5));
        small.line_to(Point::new(16.5, 11.2));
        small.line_to(Point::new(15.8, 16.5));
        small.line_to(Point::new(10.2, 16.0));
        small.close();
        canvas.draw_path(&small, &Paint::fill(Color::WHITE));

        // Self-intersecting pentagram under EvenOdd (hollow centre) and NonZero (solid centre).
        canvas.draw_path(
            &pentagram(44.0, 80.0, 24.0, PathFillType::EvenOdd),
            &Paint::fill(Color::RED),
        );
        canvas.draw_path(
            &pentagram(96.0, 80.0, 24.0, PathFillType::NonZero),
            &Paint::fill(Color::GREEN),
        );
    });

    // Small 6x6 path must have fractional (antialiased) edge pixels.
    let rgba_ref = &rgba;
    let small_fractional = (8..20)
        .flat_map(|y| (8..20).map(move |x| pixel(rgba_ref, 128, x, y)[0]))
        .filter(|&r| r > 0 && r < 255)
        .count();
    assert!(
        small_fractional >= 4,
        "6x6 path must have antialiased edge pixels under 4x MSAA, got {small_fractional}"
    );

    // Pentagram EvenOdd centre is empty (black); NonZero centre is filled (green).
    assert_eq!(
        pixel(&rgba, 128, 44, 80)[0],
        0,
        "EvenOdd pentagram centre must be hollow"
    );
    assert!(
        pixel(&rgba, 128, 96, 80)[1] > 200,
        "NonZero pentagram centre must be filled"
    );

    // 2. Thin strokes (0.25, 0.5, 1.0, 3.0 px) + hairline (0.0 px) + dashed stroke.
    for width in [0.0_f64, 0.25, 0.5, 1.0, 3.0] {
        let stroke_rgba = render_canvas(&renderer, (64, 64), |canvas| {
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                &Paint::fill(Color::BLACK),
            );
            let mut path = Path::new();
            path.move_to(Point::new(8.0, 32.0));
            path.line_to(Point::new(56.0, 32.0));
            canvas.draw_path(&path, &Paint::stroke(Color::WHITE, width));
        });
        let expected_width = if width == 0.0 { 1.0 } else { width };
        // Sum normalized red channel across column x = 32 (cross-section of the horizontal stroke).
        let summed: f64 = (24..40)
            .map(|y| f64::from(pixel(&stroke_rgba, 64, 32, y)[0]) / 255.0)
            .sum();
        assert!(
            (summed - expected_width).abs() <= 0.15,
            "stroke width {width}: integrated cross-section {summed:.3} must be within 0.15 of {expected_width}"
        );
    }

    // 3. 300 px fill rotated 17 deg. Drawn as a fill that shares edges, at four samples, every
    // edge holds the three fractional levels (1/4, 1/2, 3/4) and stays within
    // mean error 1/8 of the 8x8 coverage oracle. Drawn by the default, as
    // tiles, a pixel holds the area the fill covers of it: mean error 1/32.
    let fill_angle = 17.0_f32.to_radians();
    let (fill_w, fill_h) = (384_u32, 256_u32);
    let (fill_cx, fill_cy) = (192.0_f32, 128.0_f32);
    let (half_w, half_h) = (150.0_f32, 48.0_f32);
    let rot_corners = [
        (-half_w, -half_h),
        (half_w, -half_h),
        (half_w, half_h),
        (-half_w, half_h),
    ]
    .map(|(lx, ly)| {
        let (sin_a, cos_a) = fill_angle.sin_cos();
        (
            fill_cx + lx * cos_a - ly * sin_a,
            fill_cy + lx * sin_a + ly * cos_a,
        )
    });
    let rotated_fill = |shared: bool| {
        render_canvas(&renderer, (fill_w, fill_h), |canvas| {
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(fill_w), f64::from(fill_h)),
                &Paint::fill(Color::BLACK),
            );
            let mut poly = Path::new();
            for (i, &(px, py)) in rot_corners.iter().enumerate() {
                let pt = Point::new(f64::from(px), f64::from(py));
                if i == 0 {
                    poly.move_to(pt);
                } else {
                    poly.line_to(pt);
                }
            }
            poly.close();
            canvas.draw_path(&poly, &Paint::fill(Color::WHITE).with_shared_edges(shared));
        })
    };
    let in_fill =
        |px, py| inside_rotated_rect(px - fill_cx, py - fill_cy, half_w, half_h, fill_angle);
    assert_four_sample_levels_and_oracle(
        &rotated_fill(true),
        fill_w,
        fill_h,
        "300 px 17 deg fill that shares edges",
        in_fill,
    );
    let as_tiles = edge_error(&rotated_fill(false), fill_w, fill_h, in_fill);
    assert!(
        as_tiles.pixels >= 20 && as_tiles.mean <= 1.0 / 32.0 && as_tiles.worst <= 1.0 / 12.0,
        "300 px 17 deg fill as tiles: {as_tiles:?} against the 8x8 oracle"
    );

    // 4. Sloped 17 deg stroke and dashed stroke: fractional levels (1/4, 1/2,
    // 3/4) and oracle error <= 1/8 on the solid 17 deg stroke.
    let angle_deg = 17.0_f64;
    let angle = angle_deg.to_radians();
    let stroke_len = 70.0_f64;
    let stroke_width = 2.0_f64;
    let stroke_start = Point::new(12.0, 20.0);
    let sloped_rgba = render_canvas(&renderer, (96, 96), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
            &Paint::fill(Color::BLACK),
        );
        let mut line = Path::new();
        line.move_to(stroke_start);
        line.line_to(Point::new(
            stroke_start.x + stroke_len * angle.cos(),
            stroke_start.y + stroke_len * angle.sin(),
        ));
        canvas.draw_path(&line, &Paint::stroke(Color::WHITE, stroke_width));

        let mut dashed = Path::new();
        dashed.move_to(Point::new(12.0, 60.0));
        dashed.line_to(Point::new(
            12.0 + 70.0 * angle.cos(),
            60.0 + 70.0 * angle.sin(),
        ));
        let mut dash_paint = Paint::stroke(Color::WHITE, 2.0);
        dash_paint.dash_pattern = Some(DashPattern::new(vec![8.0, 6.0], 0.0));
        canvas.draw_path(&dashed, &dash_paint);
    });
    let mid_x = (stroke_start.x + 0.5 * stroke_len * angle.cos()) as f32;
    let mid_y = (stroke_start.y + 0.5 * stroke_len * angle.sin()) as f32;
    assert_four_sample_levels_and_oracle(&sloped_rgba, 96, 52, "17 deg stroke", |px, py| {
        inside_rotated_rect(
            px - mid_x,
            py - mid_y,
            (stroke_len * 0.5) as f32,
            (stroke_width * 0.5) as f32,
            angle as f32,
        )
    });
    let sloped_ref = &sloped_rgba;
    let dashed_fractional = (54..96_u32)
        .flat_map(|y| (0..96_u32).map(move |x| pixel(sloped_ref, 96, x, y)[0]))
        .filter(|&r| r > 0 && r < 255)
        .count();
    assert!(
        dashed_fractional >= 12,
        "17 deg dashed stroke must have antialiased edge pixels, got {dashed_fractional}"
    );

    // 5. A rotated image quad in a pass holding a path matches the oracle at
    // its edge (ADR-0454 §6).
    let img_white = Image::from_rgba8(16, 16, vec![255; 16 * 16 * 4]);
    let (img_cx, img_cy) = (64.0_f32, 64.0_f32);
    let (img_hw, img_hh) = (24.0_f32, 16.0_f32);
    let rotated_img_rgba = render_canvas(&renderer, (128, 128), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
            &Paint::fill(Color::BLACK),
        );
        // A small path in the corner promotes the pass to four samples.
        let mut corner = Path::new();
        corner.move_to(Point::new(2.0, 2.0));
        corner.line_to(Point::new(10.0, 3.0));
        corner.line_to(Point::new(3.0, 10.0));
        corner.close();
        canvas.draw_path(&corner, &Paint::fill(Color::BLUE).with_shared_edges(true));

        canvas.save();
        canvas.translate(f64::from(img_cx), f64::from(img_cy));
        canvas.rotate(f64::from(fill_angle));
        canvas.draw_image(
            img_white,
            Rect::from_xywh(
                f64::from(-img_hw),
                f64::from(-img_hh),
                f64::from(img_hw * 2.0),
                f64::from(img_hh * 2.0),
            ),
            None,
        );
        canvas.restore();
    });
    assert_four_sample_levels_and_oracle(
        &rotated_img_rgba,
        128,
        128,
        "17 deg rotated image in path pass",
        |px, py| {
            // Restrict the check away from the corner path (x < 16, y < 16).
            if px < 16.0 && py < 16.0 {
                return false;
            }
            inside_rotated_rect(px - img_cx, py - img_cy, img_hw, img_hh, fill_angle)
        },
    );
}

/// How far a white-on-black shape's edge pixels are from the 8x8 coverage
/// oracle, as fractions of full coverage.
#[derive(Debug)]
struct EdgeError {
    pixels: u32,
    mean: f64,
    worst: f64,
}

/// The [`EdgeError`] of `rgba` over the pixels the oracle finds partly covered.
fn edge_error(
    rgba: &[u8],
    width: u32,
    height: u32,
    inside: impl Fn(f32, f32) -> bool,
) -> EdgeError {
    let (mut pixels, mut summed, mut worst) = (0_u32, 0.0_f64, 0.0_f64);
    for y in 0..height {
        for x in 0..width {
            let coverage = f64::from(super::aa_oracle::analytic_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                &inside,
            ));
            if !(0.05..=0.95).contains(&coverage) {
                continue;
            }
            let error = (f64::from(pixel(rgba, width, x, y)[0]) / 255.0 - coverage).abs();
            pixels += 1;
            summed += error;
            worst = worst.max(error);
        }
    }
    EdgeError {
        pixels,
        mean: summed / f64::from(pixels.max(1)),
        worst,
    }
}

/// Checks that a white-on-black shape's edge holds all three 4x MSAA
/// fractional levels (1/4, 1/2, 3/4) and has mean error <= 1/8 against the
/// 8x8 coverage oracle.
fn assert_four_sample_levels_and_oracle(
    rgba: &[u8],
    width: u32,
    height: u32,
    label: &str,
    inside: impl Fn(f32, f32) -> bool,
) {
    let mut seen_quarter = false;
    let mut seen_half = false;
    let mut seen_three_quarters = false;
    let mut edge_pixels = 0_u32;
    let mut summed_error = 0.0_f64;

    for y in 0..height {
        for x in 0..width {
            let coverage = f64::from(super::aa_oracle::analytic_coverage(
                x as f32 + 0.5,
                y as f32 + 0.5,
                &inside,
            ));
            if !(0.05..=0.95).contains(&coverage) {
                continue;
            }
            let r = pixel(rgba, width, x, y)[0];
            if r.abs_diff(64) <= 2 {
                seen_quarter = true;
            }
            if r.abs_diff(128) <= 2 {
                seen_half = true;
            }
            if r.abs_diff(191) <= 2 {
                seen_three_quarters = true;
            }
            let actual = f64::from(r) / 255.0;
            summed_error += (actual - coverage).abs();
            edge_pixels += 1;
        }
    }
    assert!(
        edge_pixels >= 20,
        "{label}: precondition, expected >= 20 edge pixels, got {edge_pixels}"
    );
    assert!(
        seen_quarter && seen_half && seen_three_quarters,
        "{label}: 17 deg edge must hold all three 4x MSAA fractional levels (1/4={seen_quarter}, 1/2={seen_half}, 3/4={seen_three_quarters})"
    );
    let mean_error = summed_error / f64::from(edge_pixels);
    assert!(
        mean_error <= 1.0 / 8.0,
        "{label}: edge mean error against 8x8 oracle {mean_error:.4} exceeds 1/8"
    );
}

/// Analytic inside-test for a rect centred at the origin with half-extents
/// `(half_w, half_h)`, rotated clockwise by `angle_rad` in Y-down screen space.
fn inside_rotated_rect(px: f32, py: f32, half_w: f32, half_h: f32, angle_rad: f32) -> bool {
    let (sin_a, cos_a) = angle_rad.sin_cos();
    let lx = cos_a * px + sin_a * py;
    let ly = -sin_a * px + cos_a * py;
    lx.abs() <= half_w && ly.abs() <= half_h
}

/// Analytic inside-test for a rounded rectangle with uniform corner radii
/// `(rx, ry)`.
fn inside_rrect(rect: Rect<f64>, rx: f32, ry: f32, px: f32, py: f32) -> bool {
    let left = rect.left() as f32;
    let top = rect.top() as f32;
    let right = rect.right() as f32;
    let bottom = rect.bottom() as f32;
    if px < left || px > right || py < top || py > bottom {
        return false;
    }
    let dx = (left + rx - px).max(px - (right - rx)).max(0.0);
    let dy = (top + ry - py).max(py - (bottom - ry)).max(0.0);
    if dx == 0.0 && dy == 0.0 {
        return true;
    }
    let nx = dx / rx;
    let ny = dy / ry;
    nx * nx + ny * ny <= 1.0
}

/// A stroke drawn by `draw` over a 64 px square of `backdrop`, read back as
/// the change of `channel` at each pixel, in units of full coverage.
fn stroke_change(
    renderer: &HeadlessRenderer,
    backdrop: Color,
    channel: usize,
    draw: impl FnOnce(&mut Canvas),
) -> Vec<f64> {
    let rgba = render_canvas(renderer, (64, 64), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(backdrop),
        );
        draw(canvas);
    });
    let base = pixel(
        &render_canvas(renderer, (64, 64), |canvas| {
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                &Paint::fill(backdrop),
            );
        }),
        64,
        0,
        0,
    )[channel];
    rgba.as_chunks::<4>()
        .0
        .iter()
        .map(|texel| f64::from(texel[channel].abs_diff(base)) / 255.0)
        .collect()
}

fn column_sum(change: &[f64], x: usize, rows: std::ops::Range<usize>) -> f64 {
    rows.map(|y| change[y * 64 + x]).sum()
}

fn row_sum(change: &[f64], y: usize, columns: std::ops::Range<usize>) -> f64 {
    columns.map(|x| change[y * 64 + x]).sum()
}

/// A straight path from `from`, `length` px long at `degrees` below the x axis.
fn segment(from: Point<f64>, degrees: f64, length: f64) -> Path {
    let angle = degrees.to_radians();
    let mut path = Path::new();
    path.move_to(from);
    path.line_to(Point::new(
        from.x + length * angle.cos(),
        from.y + length * angle.sin(),
    ));
    path
}
/// A draw of one stroked shape onto a canvas.
type ShapeDraw<'a> = Box<dyn Fn(&mut Canvas) + 'a>;

/// A tessellated stroke thinner than a pixel (ADR-0454 §5). In `SrcOver`,
/// `Plus` and `Multiply` it sums to its device width across its length at
/// 0°, 17° and 45°; in `Src` and `DstIn` it keeps its true width; under a
/// (1, 3) scale a stroke with a device length above a pixel keeps its true
/// width and a thinner one draws at the hairline's width with its alpha scaled
/// by the mean of its lengths; and the stroked shapes that tessellate follow
/// the same rule as a path.
#[test]
fn thin_strokes_follow_the_stroke_rule() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    // Each mode with a backdrop and an ink whose full coverage moves the red
    // channel from 0 to 1.
    let absorbing = [
        (BlendMode::SrcOver, Color::BLACK, Color::WHITE),
        (BlendMode::Plus, Color::BLACK, Color::WHITE),
        (BlendMode::Multiply, Color::WHITE, Color::BLACK),
    ];
    let length = 40.0;
    for (mode, backdrop, ink) in absorbing {
        for width in [0.25_f64, 0.5] {
            for degrees in [0.0_f64, 17.0, 45.0] {
                let change = stroke_change(&renderer, backdrop, 0, |canvas| {
                    canvas.draw_path(
                        &segment(Point::new(12.0, 12.3), degrees, length),
                        &Paint::stroke(ink, width).with_blend_mode(mode),
                    );
                });
                let mean = change.iter().sum::<f64>() / length;
                assert!(
                    (mean - width).abs() <= 1.0 / 8.0,
                    "{mode:?} {width} px at {degrees}°: summed alpha per pixel of length {mean:.3}"
                );
            }
        }
    }

    // A replacing or masking stroke keeps its true width: an alpha scaled
    // over a pixel-wide stroke would replace or clear the whole pixel.
    let replacing = [
        (BlendMode::Src, Color::BLACK, 0),
        (BlendMode::DstIn, Color::TRANSPARENT, 3),
    ];
    for (mode, ink, channel) in replacing {
        let change = stroke_change(&renderer, Color::WHITE, channel, |canvas| {
            canvas.draw_path(
                &segment(Point::new(12.0, 12.3), 17.0, length),
                &Paint::stroke(ink, 0.25).with_blend_mode(mode),
            );
        });
        let mean = change.iter().sum::<f64>() / length;
        assert!(
            (mean - 0.25).abs() <= 0.25 / 4.0,
            "{mode:?} 0.25 px at 17°: covered width per pixel of length {mean:.3}"
        );
    }

    // Under a (1, 3) scale a horizontal stroke's device width is three times
    // a vertical one's. 0.5 px has lengths 0.5 and 1.5, so it is not thin;
    // 0.25 px has lengths 0.25 and 0.75, so it draws at a local width of 1/3
    // with alpha 1/2: 1/2 across a horizontal stroke, 1/6 across a vertical one.
    for (width, across_horizontal, across_vertical) in [(0.5, 1.5, 0.5), (0.25, 0.5, 1.0 / 6.0)] {
        let paint = Paint::stroke(Color::BLACK, width).with_blend_mode(BlendMode::Multiply);
        let change = stroke_change(&renderer, Color::WHITE, 0, |canvas| {
            canvas.scale(1.0, 3.0);
            canvas.draw_path(&segment(Point::new(8.0, 10.0), 0.0, 48.0), &paint);
        });
        let horizontal = column_sum(&change, 32, 20..40);
        assert!(
            (horizontal - across_horizontal).abs() <= 1.0 / 8.0,
            "{width} px under (1, 3), horizontal: {horizontal:.3}, not {across_horizontal}"
        );
        let change = stroke_change(&renderer, Color::WHITE, 0, |canvas| {
            canvas.scale(1.0, 3.0);
            canvas.draw_path(&segment(Point::new(32.0, 2.0), 90.0, 18.0), &paint);
        });
        let vertical = row_sum(&change, 32, 24..40);
        assert!(
            (vertical - across_vertical).abs() <= 1.0 / 8.0,
            "{width} px under (1, 3), vertical: {vertical:.3}, not {across_vertical}"
        );
    }

    // A line and each stroked shape that tessellates, thin under the (1, 3)
    // scale, each with its top at device row 30, where it runs horizontally:
    // 1/2 across it, where its true width would give 3/4.
    let paint = Paint::stroke(Color::BLACK, 0.25).with_blend_mode(BlendMode::Multiply);
    let radius = 200.0;
    let bounds = Rect::from_xywh(32.0 - radius, 10.0, 2.0 * radius, 2.0 * radius);
    let mut dashed = paint.clone();
    dashed.dash_pattern = Some(DashPattern::new(vec![1000.0, 1.0], 0.0));
    // A shader over the stroke takes the gradient branch of an oval and an
    // arc; black at both stops keeps its change that of the solid stroke.
    let shaded = paint.clone().with_shader(Shader::linear_gradient(
        Offset::new(0.0, 0.0),
        Offset::new(64.0, 0.0),
        [Color::BLACK, Color::BLACK],
        TileMode::Clamp,
    ));
    let shapes: [(&str, ShapeDraw<'_>); 8] = [
        (
            "line",
            Box::new(|canvas| {
                canvas.draw_line(Point::new(8.0, 10.0), Point::new(56.0, 10.0), &paint);
            }),
        ),
        (
            "circle",
            Box::new(|canvas| {
                canvas.draw_circle(Point::new(32.0, 10.0 + radius), radius, &paint);
            }),
        ),
        (
            "oval",
            Box::new(|canvas| {
                canvas.draw_oval(bounds, &paint);
            }),
        ),
        (
            "arc",
            Box::new(|canvas| {
                canvas.draw_arc(
                    bounds,
                    -std::f64::consts::FRAC_PI_2 - 0.2,
                    0.4,
                    false,
                    &paint,
                );
            }),
        ),
        (
            "rounded rect",
            Box::new(|canvas| {
                canvas.draw_rrect(
                    RRect::from_rect_xy(Rect::from_ltrb(8.0, 10.0, 56.0, 20.0), 4.0, 2.0),
                    &paint,
                );
            }),
        ),
        (
            "shaded oval",
            Box::new(|canvas| {
                canvas.draw_oval(bounds, &shaded);
            }),
        ),
        (
            "shaded arc",
            Box::new(|canvas| {
                canvas.draw_arc(
                    bounds,
                    -std::f64::consts::FRAC_PI_2 - 0.2,
                    0.4,
                    false,
                    &shaded,
                );
            }),
        ),
        (
            "dashed rect",
            Box::new(|canvas| {
                canvas.draw_rect(Rect::from_ltrb(8.0, 10.0, 56.0, 20.0), &dashed);
            }),
        ),
    ];
    for (shape, draw) in shapes {
        let change = stroke_change(&renderer, Color::WHITE, 0, |canvas| {
            canvas.scale(1.0, 3.0);
            draw(canvas);
        });
        let across = column_sum(&change, 32, 20..40);
        assert!(
            (across - 0.5).abs() <= 1.0 / 8.0,
            "{shape}: {across:.3} across its top, not 1/2"
        );
    }
}

/// All 29 blend modes (14 Porter-Duff + 15 advanced) render with antialiased
/// coverage on a sloped path edge over a two-colour backdrop, both unclipped
/// and under a rounded clip, on the native device and on a device without
/// `DUAL_SOURCE_BLENDING`. The right backdrop half and foreground red channels
/// sum past 1 so `Plus` saturates per sample before coverage averaging
/// (ADR-0454 §4).
#[test]
fn every_blend_mode_covers_a_path_edge() {
    let Some(native) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let portable = pollster::block_on(native.without_dual_source_blending())
        .expect("portable twin without dual-source blending");
    let all_modes = [
        BlendMode::Clear,
        BlendMode::Src,
        BlendMode::Dst,
        BlendMode::SrcOver,
        BlendMode::DstOver,
        BlendMode::SrcIn,
        BlendMode::DstIn,
        BlendMode::SrcOut,
        BlendMode::DstOut,
        BlendMode::SrcAtop,
        BlendMode::DstAtop,
        BlendMode::Xor,
        BlendMode::Plus,
        BlendMode::Modulate,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
    ];
    assert_eq!(all_modes.len(), 29);

    // Two-colour backdrop: left half (x < 32) cool blue, right half (x >= 32)
    // warm red-orange whose red channel (190) plus premultiplied fg red (~173)
    // exceeds 255 so `Plus` saturates per sample.
    let bg_left = Color::rgba(60, 140, 210, 255);
    let bg_right = Color::rgba(190, 90, 50, 255);
    let fg = Color::rgba(220, 80, 40, 200);
    let clip_rect = Rect::from_ltrb(18.0, 16.0, 42.0, 40.0);
    let clip_rrect = RRect::from_rect_xy(clip_rect, 6.0, 6.0);

    let mut tri = Path::new();
    for (index, &(x, y)) in TRIANGLE.iter().enumerate() {
        let point = Point::new(f64::from(x), f64::from(y));
        if index == 0 {
            tri.move_to(point);
        } else {
            tri.line_to(point);
        }
    }
    tri.close();

    let expected_premul = |mode: BlendMode, bg: Color| -> [u8; 4] {
        let expected_color = fg.blend(bg, mode);
        let [er, eg, eb, ea] = expected_color.to_rgba_f32_array();
        [
            (er * ea * 255.0).round() as u8,
            (eg * ea * 255.0).round() as u8,
            (eb * ea * 255.0).round() as u8,
            (ea * 255.0).round() as u8,
        ]
    };

    for (device_label, renderer, has_dual_source) in [
        ("native", &native, native.supports_dual_source_blending()),
        ("portable", &portable, false),
    ] {
        for clipped in [false, true] {
            let clip_label = if clipped { "clipped" } else { "unclipped" };
            for mode in all_modes {
                let rgba = render_canvas(renderer, (64, 64), |canvas| {
                    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 32.0, 64.0), &Paint::fill(bg_left));
                    canvas.draw_rect(
                        Rect::from_xywh(32.0, 0.0, 32.0, 64.0),
                        &Paint::fill(bg_right),
                    );
                    if clipped {
                        canvas.save();
                        canvas.clip_rrect_with(clip_rrect, ClipOp::Intersect, Clip::AntiAlias);
                    }
                    canvas.draw_path(&tri, &Paint::fill(fg).with_blend_mode(mode));
                    if clipped {
                        canvas.restore();
                    }
                });

                // Outside pixels on both halves must remain untouched backdrop.
                assert_eq!(
                    pixel(&rgba, 64, 2, 2),
                    [60, 140, 210, 255],
                    "{device_label}/{clip_label}/{mode:?}: left outside pixel must keep backdrop"
                );
                assert_eq!(
                    pixel(&rgba, 64, 60, 2),
                    [190, 90, 50, 255],
                    "{device_label}/{clip_label}/{mode:?}: right outside pixel must keep backdrop"
                );

                // Interior pixels on both backdrop halves (both inside clip_rrect).
                let exp_left = expected_premul(mode, bg_left);
                let exp_right = expected_premul(mode, bg_right);
                for (side, (px, py), exp) in [
                    ("left", (26_u32, 28_u32), exp_left),
                    ("right", (36_u32, 28_u32), exp_right),
                ] {
                    let interior = pixel(&rgba, 64, px, py);
                    let max_err = (0..4)
                        .map(|c| interior[c].abs_diff(exp[c]))
                        .max()
                        .unwrap_or(0);
                    assert!(
                        max_err <= 4,
                        "{device_label}/{clip_label}/{mode:?} ({side}): interior {interior:?} diverged from expected {exp:?} by {max_err}"
                    );
                }

                // A clipped draw that routes through portable isolation draws the
                // path's own edge at 1 sample while keeping analytic clip coverage
                // (ADR-0454 §4).
                let uses_portable_isolation = clipped
                    && (matches!(mode, BlendMode::Plus)
                        || (!has_dual_source
                            && matches!(
                                mode,
                                BlendMode::Clear
                                    | BlendMode::Src
                                    | BlendMode::SrcIn
                                    | BlendMode::DstIn
                                    | BlendMode::SrcOut
                                    | BlendMode::DstAtop
                                    | BlendMode::Modulate
                            )));

                let mut edge_pixels = 0_u32;
                let mut summed_error = 0.0_f64;
                let mut plus_saturated_edge_checked = 0_u32;
                for y in 0..64_u32 {
                    for x in 0..64_u32 {
                        // Skip the vertical seam between the two backdrop halves.
                        if x == 31 || x == 32 {
                            continue;
                        }
                        let coverage = f64::from(super::aa_oracle::analytic_coverage(
                            x as f32 + 0.5,
                            y as f32 + 0.5,
                            |px, py| {
                                inside_triangle(&TRIANGLE, px, py)
                                    && (!clipped || inside_rrect(clip_rect, 6.0, 6.0, px, py))
                            },
                        ));
                        if !(0.05..=0.95).contains(&coverage) {
                            continue;
                        }
                        let (exp, backdrop) = if x < 32 {
                            (exp_left, [60.0, 140.0, 210.0, 255.0])
                        } else {
                            (exp_right, [190.0, 90.0, 50.0, 255.0])
                        };
                        let at = pixel(&rgba, 64, x, y);
                        let error = (0..4)
                            .map(|c| {
                                let expected =
                                    coverage * f64::from(exp[c]) + (1.0 - coverage) * backdrop[c];
                                (f64::from(at[c]) - expected).abs() / 255.0
                            })
                            .fold(0.0_f64, f64::max);
                        summed_error += error;
                        edge_pixels += 1;

                        // On the right backdrop half for `Plus`, clamping before
                        // coverage gives `c * 255 + (1 - c) * 190`, strictly below
                        // 255 when coverage is around 0.5, whereas clamping after
                        // coverage would saturate to 255.
                        if mode == BlendMode::Plus && x >= 33 && (0.35..=0.65).contains(&coverage) {
                            let check_pixel = if uses_portable_isolation {
                                // In portable isolation the path edge is 1-sample while
                                // the rounded clip edge is analytic: pick pixels strictly
                                // inside the triangle so coverage comes from the clip.
                                super::aa_oracle::analytic_coverage(
                                    x as f32 + 0.5,
                                    y as f32 + 0.5,
                                    |px, py| inside_triangle(&TRIANGLE, px, py),
                                ) >= 0.99
                            } else {
                                true
                            };
                            if check_pixel {
                                assert!(
                                    at[0] < 250,
                                    "{device_label}/{clip_label}/Plus at ({x}, {y}) cov={coverage:.2}: red {} saturated after coverage instead of before",
                                    at[0]
                                );
                                plus_saturated_edge_checked += 1;
                            }
                        }
                    }
                }
                assert!(
                    edge_pixels >= 30,
                    "{device_label}/{clip_label}/{mode:?}: precondition, expected >= 30 edge pixels, got {edge_pixels}"
                );
                let mean_error = summed_error / f64::from(edge_pixels);
                let max_mean_error = if uses_portable_isolation {
                    0.28
                } else {
                    1.0 / 8.0
                };
                assert!(
                    mean_error <= max_mean_error,
                    "{device_label}/{clip_label}/{mode:?}: edge pixels' mean error against the oracle {mean_error:.3} > {max_mean_error:.3}"
                );
                if mode == BlendMode::Plus {
                    assert!(
                        plus_saturated_edge_checked > 0,
                        "{device_label}/{clip_label}/Plus: precondition, expected at least one saturating mid-coverage edge pixel"
                    );
                }
            }
        }
    }
}

/// The triangle `every_blend_mode_covers_a_path_edge` draws, in device pixels.
const TRIANGLE: [(f32, f32); 3] = [(12.3, 10.7), (54.8, 22.1), (26.4, 55.2)];

/// Whether `(x, y)` lies inside the triangle `vertices`, of either winding.
fn inside_triangle(vertices: &[(f32, f32); 3], x: f32, y: f32) -> bool {
    let side =
        |(ax, ay): (f32, f32), (bx, by): (f32, f32)| (bx - ax) * (y - ay) - (by - ay) * (x - ax);
    let [first, second, third] = *vertices;
    let sides = [side(first, second), side(second, third), side(third, first)];
    sides.iter().all(|&s| s >= 0.0) || sides.iter().all(|&s| s <= 0.0)
}

/// Two fills that share a fractional edge, white on red, whose paint says they share edges, or not.
fn fills_that_meet(renderer: &HeadlessRenderer, shared: bool) -> Vec<u8> {
    render_canvas(renderer, (64, 64), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        let mut left = Path::new();
        left.move_to(Point::new(8.0, 8.0));
        left.line_to(Point::new(32.37, 8.0));
        left.line_to(Point::new(28.63, 56.0));
        left.line_to(Point::new(8.0, 56.0));
        left.close();

        let mut right = Path::new();
        right.move_to(Point::new(32.37, 8.0));
        right.line_to(Point::new(56.0, 8.0));
        right.line_to(Point::new(56.0, 56.0));
        right.line_to(Point::new(28.63, 56.0));
        right.close();

        let white = Paint::fill(Color::WHITE).with_shared_edges(shared);
        canvas.draw_path(&left, &white);
        canvas.draw_path(&right, &white);
    })
}

/// Two fills whose paint says they share edges, meeting along a fractional edge inside one 4x
/// MSAA target leave no background seam (ADR-0454 §4, ADR-0512 §5).
#[test]
fn paths_that_say_they_share_an_edge_leave_no_seam() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rgba = fills_that_meet(&renderer, true);

    // Every pixel across the shared seam between y = 12 and y = 52 must be pure
    // white with zero red background bleed.
    for y in 12..52 {
        for x in 20..44 {
            let p = pixel(&rgba, 64, x, y);
            assert_eq!(
                p,
                [255, 255, 255, 255],
                "shared fractional edge at ({x}, {y}) must have no background seam, got {p:?}"
            );
        }
    }
}

/// Two fills drawn by the default meet in a seam: each holds its own share of
/// a pixel on the edge, and the two shares are composited one after the other,
/// so at most a quarter of the background stays (ADR-0512 §5). The pixels off
/// the edge are whole.
#[test]
fn paths_that_meet_by_default_keep_at_most_a_quarter_of_the_background() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rgba = fills_that_meet(&renderer, false);

    let mut faintest = 255_u8;
    for y in 12..52 {
        // The shared edge runs from x = 32.37 at y = 8 to x = 28.63 at y = 56.
        let edge = 32.37 - (f64::from(y) + 0.5 - 8.0) * (32.37 - 28.63) / 48.0;
        for x in 20..44 {
            let p = pixel(&rgba, 64, x, y);
            assert_eq!([p[0], p[3]], [255, 255], "({x}, {y}) is {p:?}");
            if (f64::from(x) + 0.5 - edge).abs() > 1.0 {
                assert_eq!(p, [255, 255, 255, 255], "({x}, {y}) is off the edge");
            } else {
                // 255 * (1 - 1/4), less two steps of rounding.
                assert!(p[1] >= 189 && p[1] == p[2], "({x}, {y}) is {p:?}");
                faintest = faintest.min(p[1]);
            }
        }
    }
    assert!(
        faintest < 255,
        "precondition: the fills are drawn at one sample, where the seam shows"
    );
}

/// A frame of 100 large fills and strokes draws in the exact same number of
/// render passes as a frame of 1 large path (0 extra passes per path, ADR-0454 §4).
#[test]
fn a_frames_paths_draw_in_its_content_pass() {
    let (device, queue) = crate::tests::support::test_device_and_queue("MSAA pass count");
    let size = (256_u32, 256_u32);
    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "msaa pass count target",
        size.0,
        size.1,
        wgpu::TextureFormat::Rgba8Unorm,
    );
    let mut painter = crate::painter::FramePainter::with_shared_device(
        std::sync::Arc::clone(&device),
        std::sync::Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        size,
    );

    let run = |painter: &mut crate::painter::FramePainter, count: usize| {
        painter.begin_frame().expect("begin");
        for i in 0..count {
            let ox = f64::from((i % 10) as u32) * 20.0 + 8.0;
            let oy = f64::from((i / 10) as u32) * 20.0 + 8.0;
            let mut tri = Path::new();
            tri.move_to(Point::new(ox, oy));
            tri.line_to(Point::new(ox + 30.0, oy + 5.0));
            tri.line_to(Point::new(ox + 10.0, oy + 30.0));
            tri.close();
            painter.draw_path(&tri, &Paint::fill(Color::RED));
            painter.draw_path(&tri, &Paint::stroke(Color::BLUE, 2.0));
        }
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view_with_load(&view, wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut encoder)
            .expect("render");
        let work = encoder.work();
        painter.submit_encoder(encoder).expect("submit");
        painter.finish_frame();
        work
    };

    let _ = &target;
    let one = run(&mut painter, 1);
    let hundred = run(&mut painter, 100);
    assert_eq!(
        one.render_passes, hundred.render_passes,
        "100 large fills and strokes must not add render passes over 1 path (1: {}, 100: {})",
        one.render_passes, hundred.render_passes
    );
}

/// A partial frame redraws its damage rect, through which a path's edge and a
/// backdrop blur's kernel cross: the pixels outside the rect equal the
/// committed frame byte for byte, and the pixels inside equal a full frame of
/// the same scene (ADR-0454 §3). The paths are drawn from triangles at four
/// samples, and again as tiles at one (ADR-0512).
#[test]
fn a_partial_frame_keeps_the_pixels_outside_its_rects() {
    for shares_edges in [true, false] {
        partial_frame_keeps_the_pixels_outside_its_rects(shares_edges);
    }
}

fn partial_frame_keeps_the_pixels_outside_its_rects(shares_edges: bool) {
    use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer, Scene};
    use flui_painting::paint::{FilterLength, ImageFilter};

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (96_u32, 96_u32);
    let damage = (40..72, 40..72);

    // A wedge crossing the rect's border stays; a path inside it changes colour.
    let build_scene = |inner: Color| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
            &Paint::fill(Color::BLACK),
        );
        for stripe in 0..12 {
            canvas.draw_rect(
                Rect::from_xywh(f64::from(stripe) * 8.0, 0.0, 4.0, 96.0),
                &Paint::fill(Color::rgb(40, 40, 40)),
            );
        }
        let mut wedge = Path::new();
        wedge.move_to(Point::new(16.0, 16.0));
        wedge.line_to(Point::new(80.0, 33.0));
        wedge.line_to(Point::new(31.0, 80.0));
        wedge.close();
        canvas.draw_path(
            &wedge,
            &Paint::fill(Color::GREEN).with_shared_edges(shares_edges),
        );
        let mut inside = Path::new();
        inside.move_to(Point::new(50.0, 48.0));
        inside.line_to(Point::new(66.0, 53.0));
        inside.line_to(Point::new(55.0, 66.0));
        inside.close();
        canvas.draw_path(&inside, &Paint::fill(inner).with_shared_edges(shares_edges));
        let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
        let root = tree.root();
        tree.push_child(
            root,
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(2.0)),
                BlendMode::SrcOver,
                Rect::from_xywh(34.0, 34.0, 44.0, 44.0),
            )),
        );
        Scene::new(tree)
    };

    let mut capture = renderer.retained_capture(size).expect("retained capture");
    capture.require_intermediate();
    capture
        .render_scene(&build_scene(Color::BLUE))
        .expect("full frame");
    let committed = capture.read_rgba().expect("read committed");
    capture.mark_dirty(Rect::from_xywh(40.0, 40.0, 32.0, 32.0));
    capture
        .render_scene(&build_scene(Color::RED))
        .expect("partial frame");
    let partial = capture.read_rgba().expect("read partial");
    assert!(
        matches!(
            capture.last_plan(),
            Some(crate::frame::damage::FramePlan::RetainedPartial(_))
        ),
        "precondition: the frame repaints its damage rects, so its passes load and are seeded"
    );
    assert_eq!(
        capture.counters().gpu.multisample_passes > 0,
        shares_edges,
        "precondition: the partial frame draws its paths at four samples only from triangles"
    );

    let mut reference = renderer.retained_capture(size).expect("reference capture");
    reference.require_intermediate();
    reference
        .render_scene(&build_scene(Color::RED))
        .expect("reference frame");
    let full = reference.read_rgba().expect("read reference");

    let mut changed = 0;
    for y in 0..size.1 {
        for x in 0..size.0 {
            let at = pixel(&partial, size.0, x, y);
            if damage.0.contains(&x) && damage.1.contains(&y) {
                changed += usize::from(at != pixel(&committed, size.0, x, y));
                assert_eq!(
                    at,
                    pixel(&full, size.0, x, y),
                    "pixel ({x}, {y}) inside the damage rect differs from a full frame"
                );
            } else {
                assert_eq!(
                    at,
                    pixel(&committed, size.0, x, y),
                    "pixel ({x}, {y}) outside the damage rect changed"
                );
            }
        }
    }
    assert!(changed > 0, "precondition: the damage rect redraws");
}
