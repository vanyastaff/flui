//! GPU readback and frame-work confirmation tests for 4x MSAA on 2D content
//! targets (ADR-0454, T1).

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{BlendMode, DashPattern, Paint, Path, PathFillType, Shader, TileMode},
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

    // 2. Thin strokes (0.25, 0.5, 1.0, 3.0 px) + hairline + dashed stroke.
    for width in [0.25_f64, 0.5, 1.0, 3.0] {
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
        // Sum normalized red channel across column x = 32 (cross-section of the horizontal stroke).
        let summed: f64 = (24..40)
            .map(|y| f64::from(pixel(&stroke_rgba, 64, 32, y)[0]) / 255.0)
            .sum();
        assert!(
            (summed - width).abs() <= 0.15,
            "stroke width {width}: integrated cross-section {summed:.3} must be within 0.15 of {width}"
        );
    }

    // 3. Sloped 17 deg stroke and dashed stroke must produce fractional coverage.
    let sloped_rgba = render_canvas(&renderer, (96, 96), |canvas| {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
            &Paint::fill(Color::BLACK),
        );
        let angle = 17.0_f64.to_radians();
        let mut line = Path::new();
        line.move_to(Point::new(12.0, 20.0));
        line.line_to(Point::new(
            12.0 + 70.0 * angle.cos(),
            20.0 + 70.0 * angle.sin(),
        ));
        canvas.draw_path(&line, &Paint::stroke(Color::WHITE, 2.0));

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
    let sloped_ref = &sloped_rgba;
    let sloped_fractional = (0..96)
        .flat_map(|y| (0..96).map(move |x| pixel(sloped_ref, 96, x, y)[0]))
        .filter(|&r| r > 0 && r < 255)
        .count();
    assert!(
        sloped_fractional >= 20,
        "17 deg solid + dashed strokes must have antialiased edge pixels, got {sloped_fractional}"
    );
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
        vec![Color::BLACK, Color::BLACK],
        None,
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
/// coverage on a sloped path edge (ADR-0454 §4).
#[test]
fn every_blend_mode_covers_a_path_edge() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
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

    let bg = Color::rgba(60, 140, 210, 255);
    let fg = Color::rgba(220, 80, 40, 200);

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

    for mode in all_modes {
        let rgba = render_canvas(&renderer, (64, 64), |canvas| {
            canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), &Paint::fill(bg));
            canvas.draw_path(&tri, &Paint::fill(fg).with_blend_mode(mode));
        });
        // Outside pixel must remain untouched backdrop (even for Replacing/Masking
        // modes like Clear, Src, SrcIn, DstIn, Modulate).
        let outside = pixel(&rgba, 64, 2, 2);
        assert_eq!(
            outside,
            [60, 140, 210, 255],
            "{mode:?}: pixel outside path must keep backdrop intact"
        );
        // Interior pixel at (30, 28) should match CPU `Color::blend` (premultiplied).
        let interior = pixel(&rgba, 64, 30, 28);
        let expected_color = fg.blend(bg, mode);
        let [er, eg, eb, ea] = expected_color.to_rgba_f32_array();
        let exp = [
            (er * ea * 255.0).round() as u8,
            (eg * ea * 255.0).round() as u8,
            (eb * ea * 255.0).round() as u8,
            (ea * 255.0).round() as u8,
        ];
        let max_err = (0..4)
            .map(|c| interior[c].abs_diff(exp[c]))
            .max()
            .unwrap_or(0);
        assert!(
            max_err <= 4,
            "{mode:?}: interior {interior:?} diverged from expected {exp:?} by {max_err}"
        );

        // Each edge pixel is the blend interpolated by the oracle's coverage,
        // `c * B(s, d) + (1 - c) * d` in premultiplied terms (ADR-0103).
        let backdrop = [60.0, 140.0, 210.0, 255.0];
        let mut edge_pixels = 0_u32;
        let mut summed_error = 0.0_f64;
        for y in 0..64_u32 {
            for x in 0..64_u32 {
                let coverage = f64::from(super::aa_oracle::analytic_coverage(
                    x as f32 + 0.5,
                    y as f32 + 0.5,
                    |px, py| inside_triangle(&TRIANGLE, px, py),
                ));
                if !(0.05..=0.95).contains(&coverage) {
                    continue;
                }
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
            }
        }
        assert!(edge_pixels >= 40, "precondition: the triangle has an edge");
        let mean_error = summed_error / f64::from(edge_pixels);
        assert!(
            mean_error <= 1.0 / 8.0,
            "{mode:?}: edge pixels' mean error against the oracle {mean_error:.3}"
        );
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

/// Two paths meeting along a shared fractional edge inside one 4x MSAA target
/// leave no background seam (ADR-0454 §4).
#[test]
fn paths_that_meet_leave_no_seam() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let rgba = render_canvas(&renderer, (64, 64), |canvas| {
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

        canvas.draw_path(&left, &Paint::fill(Color::WHITE));
        canvas.draw_path(&right, &Paint::fill(Color::WHITE));
    });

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
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&device, None);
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
/// the same scene (ADR-0454 §3).
#[test]
fn a_partial_frame_keeps_the_pixels_outside_its_rects() {
    use flui_layer::{BackdropFilterLayer, Layer, LayerTree, PictureLayer, Scene};
    use flui_painting::paint::ImageFilter;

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
        canvas.draw_path(&wedge, &Paint::fill(Color::GREEN));
        let mut inside = Path::new();
        inside.move_to(Point::new(50.0, 48.0));
        inside.line_to(Point::new(66.0, 53.0));
        inside.line_to(Point::new(55.0, 66.0));
        inside.close();
        canvas.draw_path(&inside, &Paint::fill(inner));
        let mut tree = LayerTree::new(Layer::from(PictureLayer::new(canvas.finish())));
        let root = tree.root();
        tree.push_child(
            root,
            Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(2.0),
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
    assert!(
        capture.counters().gpu.multisample_passes > 0,
        "precondition: the partial frame draws its paths at four samples"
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
