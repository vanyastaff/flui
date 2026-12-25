use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

use super::FramePainter;

mod band_route;
mod blend_in_place;
mod box_parts;
mod chunk_scope;
mod clip_frames;
mod colour_glyph_route;
mod command_transform;
#[cfg(any(debug_assertions, feature = "debug-groups"))]
mod debug_groups;
mod elliptical_corners;
mod external_surface;
mod far_content;
mod frame_graph;
mod glyph_coverage;
mod glyph_page_growth;
mod glyph_route;
mod gradient_path;
mod gradient_points;
mod gradient_text;
mod held_draws;
mod image_boundary;
mod image_mip_chain;
mod image_routes;
mod image_sampling;
mod image_tiles;
mod kept_masks;
mod mask_filter_miter_points;
mod oversized_levels;
mod packed_levels;
mod path_shape;
mod projective;
mod rounded_clip;
mod solid_shader;
mod textured_vertices;
mod thin_early_z;
mod vertex_alpha;
mod vertex_shaders;

static SHARED_TEST_DEVICE: std::sync::OnceLock<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> =
    std::sync::OnceLock::new();

/// Waits for the shared device when the thread that drew on it ends. The device is a static, so
/// nothing drops it, and a test that submits a frame and reads nothing back would end its process
/// while the driver still draws, over statics that are gone.
struct IdleAtTheEnd(Arc<wgpu::Device>);

impl Drop for IdleAtTheEnd {
    fn drop(&mut self) {
        // A device that is lost has nothing left to wait for.
        let _ = self.0.poll(wgpu::PollType::wait_indefinitely());
    }
}

thread_local! {
    static IDLE_AT_THE_END: std::cell::OnceCell<IdleAtTheEnd> =
        const { std::cell::OnceCell::new() };
}

/// Headless GPU device + queue for painter tests, which the end of the test waits for.
fn test_device_and_queue() -> (Arc<wgpu::Device>, Arc<wgpu::Queue>) {
    let (device, queue) = SHARED_TEST_DEVICE
        .get_or_init(|| crate::tests::support::test_device_and_queue("Painter Test Device"));
    IDLE_AT_THE_END.with(|end| {
        end.get_or_init(|| IdleAtTheEnd(Arc::clone(device)));
    });
    (Arc::clone(device), Arc::clone(queue))
}

/// The end of a thread that submitted work waits for it.
#[test]
fn a_test_leaves_no_work_on_the_shared_device() {
    let is_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let told = Arc::clone(&is_done);
    let test = std::thread::spawn(move || {
        let (device, queue) = test_device_and_queue();
        let encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        queue.submit([encoder.finish()]);
        queue.on_submitted_work_done(move || {
            told.store(true, std::sync::atomic::Ordering::SeqCst);
        });
    });
    test.join().expect("the thread ends");
    assert!(is_done.load(std::sync::atomic::Ordering::SeqCst));
}

#[test]
fn integral_hard_rect_clip_needs_no_mask_texture() {
    use flui_painting::{
        paint::Paint,
        paint::{Clip, Path},
        styling::Color,
    };
    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let (target, view) = crate::tests::support::create_target(
        &device,
        "hard rectangle clip",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    {
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    let mut painter = FramePainter::with_domain(domain, READBACK_FORMAT, (64, 64));
    // A clip past the `f32` lattice holds the whole target: its draw needs no
    // mask, whichever way its edge is cut.
    for clip in [Clip::AntiAlias, Clip::HardEdge] {
        painter.begin_frame().expect("frame under a vast clip");
        painter.clip_rect(Rect::from_ltrb(-1.0e20, -1.0e20, 1.0e20, 1.0e20), clip);
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::BLUE),
        );
        let mut vast_encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut vast_encoder)
            .unwrap_or_else(|error| panic!("{clip:?}: {error}"));
        let work = vast_encoder.work();
        assert_eq!((work.draws, work.clip_masks), (1, 0), "{clip:?}");
        drop(vast_encoder);
        painter.finish_frame();
    }
    painter.begin_frame().expect("frame");
    painter.save();
    painter.clip_rect(
        Rect::from_xywh(16.0 + 16.0 * f64::EPSILON, 16.0, 32.0, 32.0),
        Clip::HardEdge,
    );
    let shadow = Path::from_rrect(flui_foundation::geometry::RRect::from_rect_circular(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        8.0,
    ));
    painter.draw_shadow(&shadow, Color::BLUE, 2.0);
    painter.restore();
    for _ in 0..16 {
        painter.save();
        painter.clip_rect(
            Rect::from_xywh(16.0 - 16.0 * f64::EPSILON, 16.0, 32.0, 32.0),
            Clip::HardEdge,
        );
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        painter.restore();
    }
    painter
        .render_to_view_with_load(&view, wgpu::LoadOp::Clear(wgpu::Color::BLACK), &mut encoder)
        .expect("integral hard rectangles share one disabled mask binding within the attachment");
    assert_eq!(
        encoder.work().clip_masks,
        0,
        "an integral hard rectangle clips by scissor, with no mask texture"
    );
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 8, 32), [0, 0, 0, 255]);
    assert_eq!(
        pixel_at(&pixels, 64, 15, 32),
        [0, 0, 0, 255],
        "DPR roundoff cannot admit a pixel outside the packed clip edge"
    );
}

// ===== Color-readback helpers (BUG 1/2/3 regression tests) =====

fn a_path_under_a_hard_clip_fills_the_clip_and_nothing_else() {
    use flui_foundation::geometry::Point;
    use flui_painting::{
        paint::Paint,
        paint::{Clip, Path},
        styling::Color,
    };
    let (device, queue) = test_device_and_queue();
    // The triangle covers the whole clip, which is neither square nor at equal
    // offsets, so each of the clip's corners tells a scissor measured or
    // scaled wrongly from one that is right.
    let mut triangle = Path::new();
    triangle.move_to(Point::new(4.0, 4.0));
    triangle.line_to(Point::new(124.0, 4.0));
    triangle.line_to(Point::new(4.0, 124.0));
    triangle.close();
    let pixels = render_to_rgba(&device, &queue, 128, wgpu::Color::BLACK, |painter| {
        painter.clip_rect(Rect::from_xywh(24.0, 16.0, 40.0, 24.0), Clip::HardEdge);
        painter.draw_path(&triangle, &Paint::fill(Color::BLUE));
    });
    for (x, y) in [(25, 17), (62, 17), (25, 38), (62, 38), (44, 28)] {
        assert_eq!(
            pixel_at(&pixels, 128, x, y),
            [0, 0, 255, 255],
            "({x}, {y}) is inside the clip and the path"
        );
    }
    for (x, y) in [(22, 17), (66, 38), (25, 13), (62, 42), (10, 10), (80, 30)] {
        assert_eq!(
            pixel_at(&pixels, 128, x, y),
            [0, 0, 0, 255],
            "({x}, {y}) is outside the clip"
        );
    }
}

/// A path made with radii its sides do not hold, or none, draws the rounded
/// rectangle that hit testing fits them to.
fn a_path_of_radii_past_its_sides_draws_the_fitted_shape() {
    use flui_foundation::geometry::RRect;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};
    let (device, queue) = test_device_and_queue();
    let bounds = Rect::from_xywh(24.0, 24.0, 32.0, 24.0);
    for (radius, fitted) in [(-8.0, 0.0), (20.0, 12.0), (48.0, 12.0)] {
        let path = Path::from_rrect(RRect::from_rect_circular(bounds, radius));
        let paint = Paint::fill(Color::RED);
        let drawn = render_to_rgba(&device, &queue, 96, wgpu::Color::BLACK, |painter| {
            painter.draw_path(&path, &paint);
        });
        let shape = RRect::from_rect_circular(bounds, fitted);
        let expected = render_to_rgba(&device, &queue, 96, wgpu::Color::BLACK, |painter| {
            painter.draw_rrect(shape, &paint);
        });
        assert!(drawn == expected, "radius {radius} is drawn as {fitted}");
    }
}

fn rounded_rect_route_quality() {
    use flui_foundation::geometry::{Offset, Point, RRect};
    use flui_painting::{
        paint::Paint,
        paint::{Path, PathCommand},
        styling::Color,
    };

    let (device, queue) = test_device_and_queue();
    let rounded = RRect::from_rect_circular(Rect::from_xywh(-12.0, -9.0, 24.0, 18.0), 6.0);
    let hinted = Path::from_rrect(rounded);
    // Reconstruct the same contours through the public command vocabulary, so a
    // path that is no rounded rectangle takes the tessellated route at four samples.
    let mut contours = Path::with_fill_type(hinted.fill_type());
    for command in hinted.commands() {
        match command {
            PathCommand::MoveTo(point) => contours.move_to(point),
            PathCommand::LineTo(point) => contours.line_to(point),
            PathCommand::QuadraticTo(control, end) => contours.quadratic_bezier_to(control, end),
            PathCommand::CubicTo(first, second, end) => contours.cubic_to(first, second, end),
            PathCommand::Close => contours.close(),
        }
    }
    for (name, sx, sy, angle, alpha) in [
        ("unit_scale", 1.0_f32, 1.0_f32, 0.0_f32, 255_u8),
        ("fractional", 1.5, 1.5, 0.0, 255),
        ("phone_dpr", 3.0, 3.0, 0.0, 255),
        ("nonuniform", 2.0, 0.75, 0.0, 255),
        ("rotated", 2.0, 2.0, 0.37, 255),
        ("transparent", 1.5, 1.5, 0.21, 128),
    ] {
        const SIZE: u32 = 96;
        let draw = |painter: &mut FramePainter, path: &Path| {
            painter.translate(Offset::new(48.375, 48.125));
            painter.rotate(angle);
            painter.scale(sx, sy);
            painter.draw_path(path, &Paint::fill(Color::rgba(255, 0, 0, alpha)));
        };
        let direct = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            draw(painter, &hinted);
        });
        let previous = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
            draw(painter, &contours);
        });
        let inverse = (glam::DMat4::from_translation(glam::dvec3(48.375, 48.125, 0.0))
            * glam::DMat4::from_rotation_z(f64::from(angle))
            * glam::DMat4::from_scale(glam::dvec3(f64::from(sx), f64::from(sy), 1.0)))
        .inverse();
        // Under a frame parallel to the axes the direct route fits the box's edges to the
        // device grid (ADR-0425 §4), so its reference is the fitted box in device space;
        // the route through contours keeps the exact edges.
        let fit = |x: f64| {
            let floor = x.floor();
            if x - floor >= 0.5 - 1.0 / 512.0 {
                floor + 1.0
            } else {
                floor
            }
        };
        let (sx64, sy64) = (f64::from(sx), f64::from(sy));
        let fitted = (angle == 0.0).then(|| {
            RRect::from_rect_xy(
                Rect::from_ltrb(
                    fit(48.375 + sx64 * rounded.left()),
                    fit(48.125 + sy64 * rounded.top()),
                    fit(48.375 + sx64 * rounded.right()),
                    fit(48.125 + sy64 * rounded.bottom()),
                ),
                6.0 * sx64,
                6.0 * sy64,
            )
        });
        let mut direct_error = 0.0;
        let mut previous_error = 0.0;
        let mut max_difference = 0_u8;
        // Independent geometric area coverage, rather than reproducing either
        // the shader's distance approximation or the tessellated route's sample pattern.
        for y in 0..SIZE {
            for x in 0..SIZE {
                let mut inside = 0_u32;
                for dy in 0..32 {
                    for dx in 0..32 {
                        let sample = glam::dvec4(
                            f64::from(x) + (f64::from(dx) + 0.5) / 32.0,
                            f64::from(y) + (f64::from(dy) + 0.5) / 32.0,
                            0.0,
                            1.0,
                        );
                        let covered = if let Some(device) = &fitted {
                            device.contains(Point::new(sample.x, sample.y))
                        } else {
                            let local = inverse * sample;
                            rounded.contains(Point::new(local.x, local.y))
                        };
                        inside += u32::from(covered);
                    }
                }
                let reference = f64::from(inside) / 1024.0 * f64::from(alpha);
                let index = ((y * SIZE + x) * 4) as usize;
                direct_error += (f64::from(direct[index]) - reference).powi(2);
                previous_error += (f64::from(previous[index]) - reference).powi(2);
                max_difference = max_difference.max(direct[index].abs_diff(previous[index]));
            }
        }
        let direct_rmse = (direct_error / f64::from(SIZE * SIZE)).sqrt();
        let previous_rmse = (previous_error / f64::from(SIZE * SIZE)).sqrt();
        eprintln!(
            "coverage {name}: direct_rmse={direct_rmse:.4}, contour_rmse={previous_rmse:.4}, max_route_delta={max_difference}"
        );
        if let Some(directory) = std::env::var_os("FLUI_COVERAGE_REPORT_DIR") {
            let directory = std::path::PathBuf::from(directory);
            std::fs::create_dir_all(&directory).expect("coverage artifact directory");
            for (suffix, pixels) in [("direct", &direct), ("contours", &previous)] {
                image::save_buffer(
                    directory.join(format!("{name}-{suffix}.png")),
                    pixels,
                    SIZE,
                    SIZE,
                    image::ColorType::Rgba8,
                )
                .expect("coverage PNG artifact");
            }
        }
        assert!(
            direct_rmse <= previous_rmse + 1.0,
            "{name}: direct coverage must be no worse than the contour route within one UNorm code value: direct={direct_rmse}, contours={previous_rmse}"
        );
    }
}

/// Two nested rounded clips over sixteen segments that reach their corners
/// resolve one mask, which every segment reads: the mask budget holds one.
#[test]
fn shared_clip_snapshot_survives_segment_barriers_with_one_mask_budget() {
    use flui_foundation::geometry::RRect;
    use flui_painting::paint::Clip;
    let (work, pixels) = segments_under_one_clip(
        |painter| {
            for inset in [4.0, 6.0] {
                let side = 64.0 - 2.0 * inset;
                painter.clip_rrect(
                    RRect::from_rect_circular(Rect::from_xywh(inset, inset, side, side), 12.0),
                    Clip::AntiAlias,
                );
            }
        },
        1000,
    )
    .expect("one immutable clip snapshot fits its mask budget across segment barriers");
    assert_eq!(
        work.clip_masks, 1,
        "every segment reads the one mask: {work:?}"
    );
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [255, 0, 0, 255]);
    assert_eq!(
        pixel_at(&pixels, 64, 5, 5),
        [0, 0, 0, 255],
        "the corner outside the curve stays clear"
    );
}

/// A clip that contains the draws of sixteen segments is lowered once: the
/// first segment keeps the verdict and the others take it. Each lowering
/// reserves three prepared objects, so sixteen would not fit the sixteen the
/// domain admits beside the frame's own.
#[test]
fn a_contained_clip_is_lowered_once_across_segment_barriers() {
    use flui_painting::paint::Clip;
    let (work, pixels) = segments_under_one_clip(
        |painter| painter.clip_rect(Rect::from_xywh(16.0, 16.0, 32.0, 32.0), Clip::AntiAlias),
        16,
    )
    .expect("the contained verdict is lowered once and fits sixteen prepared objects");
    assert_eq!(work.clip_masks, 0, "the clip contains its draws: {work:?}");
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 8, 32), [0, 0, 0, 255]);
}

/// Format used for all color-readback tests: plain UNorm so the stored bytes
/// equal the sRGB-encoded bytes the shader emits 1:1 (no OETF on store),
/// matching the production surface format chosen by `select_sdr`
/// and the usual onscreen convention.
const READBACK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Render `draw` into a `size`×`size` UNorm target cleared to `clear`, then
/// return the tightly-packed RGBA bytes (`size*size*4`, row stride
/// `size*4`). Use [`pixel_at`] to sample an individual texel. Every pixel is
/// exposed so edge/column sampling (e.g. atlas-bleed checks) is possible.
fn render_to_rgba(
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    size: u32,
    clear: wgpu::Color,
    draw: impl FnOnce(&mut FramePainter),
) -> Vec<u8> {
    let (target, target_view) = crate::tests::support::create_target(
        device,
        "readback target",
        size,
        size,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );

    let mut painter = FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        READBACK_FORMAT,
        (size, size),
    );

    let mut encoder = crate::device::encoder::FrameEncoder::new(device, None);
    painter.begin_frame().expect("public painter frame begins");
    draw(&mut painter);
    painter
        .render_to_view_with_load(&target_view, wgpu::LoadOp::Clear(clear), &mut encoder)
        .expect("painter.render must succeed for readback");
    painter
        .submit_encoder(encoder)
        .expect("managed painter submission");
    painter.finish_frame();

    crate::tests::support::readback_bytes(device, queue, &target, size, size)
}

/// Sample one RGBA texel from a tightly-packed buffer produced by
/// [`render_to_rgba`].
fn pixel_at(rgba: &[u8], size: u32, x: u32, y: u32) -> [u8; 4] {
    let off = (y as usize * size as usize + x as usize) * 4;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
}

/// BUG 3 sharpness: a 2×1 image drawn exactly 1:1 must sample each texel
/// with its own color, not a blend with its neighbor.
///
/// With the (wrong) half-texel UV inset, `min_u` for a 2-wide image in a
/// 2048-wide atlas shifts right by `0.5/2048 ≈ 0.000244`, and `max_u`
/// shifts left symmetrically.  The left screen pixel's UV maps to roughly
/// `texel 0.25` (mix of 75% RED + 25% GREEN) rather than `texel 0.5` (pure
/// RED); the right pixel maps to roughly `texel 1.75` (25% RED + 75% GREEN)
/// rather than `texel 1.5` (pure GREEN).  The RED and GREEN channels would
/// both read ~191 instead of 255/0.
///
/// With exact texel-boundary UVs and a transparent gutter: left pixel maps to
/// `texel 0.5` → pure RED; right pixel maps to `texel 1.5` → pure GREEN.
fn atlas_image_is_sharp_at_one_to_one() {
    use flui_painting::paint::Image;

    // 2-pixel wide, 1-pixel tall render target (drawn 1:1).
    const W: u32 = 2;
    const H: u32 = 1;
    let (device, queue) = test_device_and_queue();

    // Left texel = RED, right texel = GREEN.
    let pixels: Vec<u8> = vec![
        255, 0, 0, 255, // left pixel: RED
        0, 255, 0, 255, // right pixel: GREEN
    ];
    let img = Image::from_rgba8(W, H, pixels);

    let rgba = render_to_rgba(&device, &queue, W, wgpu::Color::BLACK, |painter| {
        painter.draw_image(
            &img,
            Rect::from_xywh(0.0, 0.0, 2.0, 1.0),
            flui_painting::paint::BlendMode::SrcOver,
        );
    });

    let left = pixel_at(&rgba, W, 0, 0);
    let right = pixel_at(&rgba, W, 1, 0);
    let (lr, lg) = (i32::from(left[0]), i32::from(left[1]));
    let (rr, rg) = (i32::from(right[0]), i32::from(right[1]));
    assert!(
        lr > 200 && lg < 55,
        "left pixel = (R={lr}, G={lg}): expected RED (~255,~0). \
             A blended value means uv_coords has a half-texel inset that \
             shifts sampling away from the texel center."
    );
    assert!(
        rg > 200 && rr < 55,
        "right pixel = (R={rr}, G={rg}): expected GREEN (~0,~255). \
             A blended value means uv_coords has a half-texel inset that \
             shifts sampling away from the texel center."
    );
}

// ===== per-draw blend mode (fixed-function Porter-Duff) =====
//
// These tests exercise the TESSELLATED path: a filled `Path` and stroked
// shapes always tessellate (never the instanced fast path), so they go
// through `PipelineKey::from_paint` -> the blend pipeline keyed by
// `PipelineKey::blend_mode`. All values are premultiplied-alpha results on
// the UNorm readback target.

// ===== Shape-batcher characterisation readback safety net =====
//
// Locks down the relocated batcher slow path (non-axis-aligned rect with a
// non-SrcOver blend mode).  A regression in the moved branch would pass the
// instanced-path tests but silently break the tessellated-path segment seal.

// ===== T6 Characterisation readback safety-net =====
//
// These tests lock down the SDF-clip baking (clip_rrect / clip_rsuperellipse
// corner cutouts) and the nested save+clip+restore scissor restoration that
// had ZERO pixel coverage before T6. They are characterisation tests: they
// pass on the current (correct) code and will FAIL if the GpuStateStack
// extraction) breaks clip/scissor behaviour.
//
// Each test discriminates: the assertion would fail if the clip were a plain
// axis-aligned square (no SDF applied) or if save/restore leaked the scissor.

/// An offscreen result composited with a blend mode other than `SrcOver`
/// must actually use that mode.
///
/// An empty save layer with Clear must erase its region, at the root and
/// inside another isolated layer. SrcOver would preserve the opaque red input.
fn an_offscreen_result_composites_with_its_own_blend_mode() {
    clear_offscreen_result(false);
    clear_offscreen_result(true);
}

fn clear_offscreen_result(nested: bool) {
    use flui_painting::paint::Paint;

    const SIZE: u32 = 64;
    let (device, queue) = test_device_and_queue();

    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        if nested {
            painter.save_layer(
                None,
                &Paint::fill(flui_painting::styling::Color::rgba(255, 255, 255, 128)),
            );
        }
        // Step 1: opaque red, so the frame has something to erase.
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(SIZE as f32), f64::from(SIZE as f32)),
            &Paint::fill(flui_painting::styling::Color::rgb(255, 0, 0)),
        );

        // A public empty isolated Clear group erases even with transparent source.
        painter.save_layer(
            Some(Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE))),
            &Paint::fill(flui_painting::styling::Color::WHITE).with_blend_mode(BlendMode::Clear),
        );
        painter.restore_layer();
        if nested {
            painter.restore_layer();
        }
    });

    let center = pixel_at(&rgba, SIZE, SIZE / 2, SIZE / 2);
    assert_eq!(
        center,
        [0, 0, 0, if nested { 255 } else { 0 }],
        "centre pixel = {center:?}; a Clear composite of a transparent offscreen \
         must erase the red content (nested={nested})."
    );
}

fn retained_presentation_preserves_bytes_and_fallbacks() {
    use crate::tests::support::{create_target, readback_bytes};
    use wgpu::{TextureFormat as Format, TextureUsages as Usage};
    let (device, queue) = test_device_and_queue();
    for format in [
        Format::Rgba8Unorm,
        Format::Rgba8UnormSrgb,
        Format::Bgra8Unorm,
        Format::Bgra8UnormSrgb,
    ] {
        for (copy_source, copy_destination, times, convert) in [
            (true, true, 1, false),
            (true, false, 1, false),
            (false, true, 1, false),
            (true, true, 2, false),
            (true, true, 1, true),
        ] {
            let mut source_usage = Usage::COPY_DST;
            // A same-size copy source need not be sampleable. This makes the
            // fallback-only implementation fail for the missing copy route.
            if copy_source {
                source_usage |= Usage::COPY_SRC;
            }
            if !copy_destination || !copy_source || times != 1 || convert {
                source_usage |= Usage::TEXTURE_BINDING;
            }
            let (source, _) =
                create_target(&device, "presentation source", 32, 16, format, source_usage);
            let bytes: Vec<u8> = (0..16_u32)
                .flat_map(|y| {
                    (0..32_u32).flat_map(move |x| {
                        [
                            ((17 * x + 9 * y) % 256) as u8,
                            ((5 * x + 23 * y) % 256) as u8,
                            ((29 * x + 3 * y) % 256) as u8,
                            ((11 * x + 7 * y) % 256) as u8,
                        ]
                    })
                })
                .collect();
            queue.write_texture(
                source.as_image_copy(),
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(128),
                    rows_per_image: Some(16),
                },
                source.size(),
            );
            let destination_usage = Usage::RENDER_ATTACHMENT
                | Usage::COPY_SRC
                | if copy_destination {
                    Usage::COPY_DST
                } else {
                    Usage::empty()
                };
            let (destination, view) = create_target(
                &device,
                "presentation output",
                32 * times,
                16 * times,
                if convert {
                    match format {
                        Format::Rgba8Unorm => Format::Bgra8Unorm,
                        Format::Rgba8UnormSrgb => Format::Bgra8UnormSrgb,
                        Format::Bgra8Unorm => Format::Rgba8Unorm,
                        Format::Bgra8UnormSrgb => Format::Rgba8UnormSrgb,
                        _ => unreachable!("the table only admits RGBA/BGRA formats"),
                    }
                } else {
                    format
                },
                destination_usage,
            );
            let mut presenter =
                crate::blit::SurfaceBlitter::new(Arc::clone(&device), Arc::clone(&queue));
            presenter
                .present_to_surface(
                    &source,
                    &destination,
                    &view,
                    crate::surface::color::OutputEncoding::Identity,
                )
                .expect("presentation submits");
            let actual = readback_bytes(&device, &queue, &destination, 32 * times, 16 * times);
            for y in 0..16 * times {
                for x in 0..32 * times {
                    let output = ((y * 32 * times + x) * 4) as usize;
                    // Past the image its last row and column run on.
                    let input = ((y.min(15) * 32 + x.min(31)) * 4) as usize;
                    let mut expected: [u8; 4] =
                        bytes[input..input + 4].try_into().expect("one pixel");
                    if convert {
                        expected.swap(0, 2);
                    }
                    assert_eq!(
                        &actual[output..output + 4],
                        &expected,
                        "{format:?}, copy-source={copy_source}, copy-destination={copy_destination}, times={times}, convert={convert}, ({x},{y})"
                    );
                }
            }
        }
    }
}

/// The debug overlay marks a frame where the frame is: in the corner of a target
/// larger than it, one texel for one, and nothing past it.
///
/// Red-check: leave the viewport to wgpu, which spans the target, and the marks are
/// stretched over it.
fn a_debug_overlay_marks_the_frame_in_the_corner_of_a_larger_target() {
    use crate::blit::overlay::{OverlayDamage, OverlayPass};
    use crate::tests::support::{create_target, readback_bytes};
    use wgpu::{TextureFormat, TextureUsages as Usage};

    let (device, queue) = test_device_and_queue();
    let format = TextureFormat::Rgba8Unorm;
    let (target, view) = create_target(
        &device,
        "overlay target",
        64,
        48,
        format,
        Usage::RENDER_ATTACHMENT | Usage::COPY_SRC,
    );
    let mut blitter = crate::blit::SurfaceBlitter::new(Arc::clone(&device), Arc::clone(&queue));
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    let encoded = blitter.encode_debug_overlay(
        OverlayPass {
            overlays: flui_foundation::DebugOverlays::DAMAGE,
            recorded_tint_phase: 0,
            damage: OverlayDamage::Whole,
            recorded: &[],
            layer_bounds: &[],
            surface_view: &view,
            surface_format: format,
            size: (32, 16),
            output: crate::surface::color::OutputEncoding::Identity,
        },
        &mut encoder,
    );
    assert!(encoded.permit.is_some(), "the overlay draws");
    queue.submit(encoder.finish());
    let bytes = readback_bytes(&device, &queue, &target, 64, 48);
    for y in 0..48_usize {
        for x in 0..64_usize {
            let in_frame = x < 32 && y < 16;
            let inside_the_line = (2..30).contains(&x) && (2..14).contains(&y);
            let at = (y * 64 + x) * 4;
            let expected = if in_frame && !inside_the_line {
                [255, 56, 56, 255]
            } else {
                [0; 4]
            };
            assert_eq!(bytes[at..at + 4], expected, "({x},{y})");
        }
    }
}

/// Painter readbacks: an atlas image is sharp at 1:1, and an offscreen result
/// composites with its own blend mode.
#[test]
fn painter_images_and_offscreen_results_read_back_as_specified() {
    let cases: [(&str, fn()); 103] = [
        (
            "debug overlay in the corner of a larger target",
            a_debug_overlay_marks_the_frame_in_the_corner_of_a_larger_target,
        ),
        (
            "rounded paths of radii past their sides",
            a_path_of_radii_past_its_sides_draws_the_fitted_shape,
        ),
        (
            "retained presentation copy and fallback",
            retained_presentation_preserves_bytes_and_fallbacks,
        ),
        (
            "path under a hard clip",
            a_path_under_a_hard_clip_fills_the_clip_and_nothing_else,
        ),
        (
            "rounded rectangle route quality",
            rounded_rect_route_quality,
        ),
        (
            "filtered image device limits refuse and recover",
            image_boundary::filtered_image_device_limits_refuse_and_recover,
        ),
        (
            "filtered image matrix range",
            image_boundary::filtered_image_matrix_range,
        ),
        (
            "filtered image preparation failure recovers",
            image_boundary::filtered_image_preparation_failure_recovers,
        ),
        (
            "filtered image independent clip coverage",
            image_boundary::filtered_image_independent_clip_coverage,
        ),
        (
            "image feathered Src transparent texels",
            image_boundary::feathered_src_transparency,
        ),
        ("decoration Cover crop", image_boundary::decoration_cover),
        (
            "decoration Cover Repeat alignment overshoot",
            image_boundary::decoration_cover_repeat_overshoot,
        ),
        (
            "decoration Cover RepeatX alignment overshoot",
            image_boundary::decoration_cover_repeat_x_overshoot,
        ),
        (
            "decoration Cover RepeatY alignment overshoot",
            image_boundary::decoration_cover_repeat_y_overshoot,
        ),
        (
            "decoration None crop preserves other-axis repeat",
            image_boundary::decoration_none_crop_keeps_other_axis_repeat,
        ),
        (
            "decoration Cover positive alignment overshoot",
            image_boundary::decoration_cover_positive_overshoot,
        ),
        (
            "decoration Cover negative alignment overshoot",
            image_boundary::decoration_cover_negative_overshoot,
        ),
        (
            "decoration Cover vertical alignment overshoot",
            image_boundary::decoration_cover_vertical_overshoot,
        ),
        (
            "decoration Cover fully outside source",
            image_boundary::decoration_cover_fully_outside,
        ),
        (
            "decoration filter and opacity",
            image_boundary::decoration_filter_opacity,
        ),
        (
            "Canvas image Paint propagation",
            image_boundary::canvas_image_paint,
        ),
        (
            "RenderImage scale and Cover crop",
            image_boundary::render_image_scaled_cover,
        ),
        (
            "RenderImage subnormal-scale Cover crop",
            image_boundary::render_image_subnormal_scale_cover,
        ),
        (
            "RenderImage natural-scale crop",
            image_boundary::render_image_natural_crop,
        ),
        (
            "decoration fitted repeat phase",
            image_boundary::decoration_repeat_phase,
        ),
        (
            "nine-slice placement keeps logical corners",
            image_boundary::sliced_placement_keeps_logical_corners,
        ),
        (
            "atlas affine and Paint",
            image_boundary::atlas_affine_and_paint,
        ),
        ("advanced image affine", image_boundary::advanced_affine),
        (
            "standalone source crop",
            image_boundary::standalone_source_crop,
        ),
        (
            "degenerate image quad keeps sibling",
            image_boundary::degenerate_image_quad_keeps_sibling,
        ),
        (
            "packed original image edge",
            image_boundary::packed_original_edge,
        ),
        (
            "standalone original image edge",
            image_boundary::standalone_original_edge,
        ),
        (
            "source crop clamps to source bounds",
            image_boundary::crop_clamps_to_source_bounds,
        ),
        ("image ambient shear", image_boundary::ambient_shear),
        ("image rotated UV", image_boundary::rotated_uv),
        ("image Paint tint and alpha", image_boundary::tint_and_alpha),
        (
            "image Src transparent texels",
            image_boundary::src_transparency,
        ),
        ("repeat x ordinary stall", repeat_x_ordinary_stall),
        ("repeat x ordinary crop", repeat_x_ordinary_crop),
        ("repeat y ordinary stall", repeat_y_ordinary_stall),
        ("repeat y ordinary crop", repeat_y_ordinary_crop),
        ("repeat both ordinary stall", repeat_both_ordinary_stall),
        ("repeat both ordinary crop", repeat_both_ordinary_crop),
        ("repeat ordinary quota", repeat_ordinary_quota),
        ("repeat ordinary nonfinite", repeat_ordinary_nonfinite),
        ("repeat x advanced stall", repeat_x_advanced_stall),
        ("repeat x advanced crop", repeat_x_advanced_crop),
        ("repeat y advanced stall", repeat_y_advanced_stall),
        ("repeat y advanced crop", repeat_y_advanced_crop),
        ("repeat both advanced stall", repeat_both_advanced_stall),
        ("repeat both advanced crop", repeat_both_advanced_crop),
        ("repeat advanced quota", repeat_advanced_quota),
        ("repeat advanced nonfinite", repeat_advanced_nonfinite),
        (
            "horizontal glyph bitmap bearings",
            horizontal_glyph_bearings_do_not_overflow_before_clipping,
        ),
        (
            "vertical glyph bitmap bearings",
            vertical_glyph_bearings_do_not_overflow_before_clipping,
        ),
        (
            "plugin fonts after format replacement",
            plugin_fonts_survive_format_replacement,
        ),
        (
            "plugin fonts after device-domain replacement",
            plugin_fonts_survive_domain_replacement,
        ),
        (
            "ordinary fonts after replacement",
            ordinary_fonts_retain_sources_after_replacement,
        ),
        (
            "plugin fonts after another window's ordinary frame",
            plugin_fonts_survive_another_windows_ordinary_frame,
        ),
        (
            "ordinary fonts after another window's plugin frame",
            ordinary_fonts_survive_another_windows_plugin_frame,
        ),
        (
            "dash progress refusal recovery",
            dashed_intervals_that_cannot_advance_refuse_the_whole_stroke,
        ),
        (
            "tiny finite circle scale",
            tiny_finite_circle_scale_remains_visible,
        ),
        (
            "invalid dashed contour recovery",
            invalid_dashed_contour_recovers,
        ),
        (
            "uninterrupted closed dash join",
            uninterrupted_closed_dash_uses_miter_join,
        ),
        (
            "exact perimeter closed dash join",
            exact_perimeter_closed_dash_uses_miter_join,
        ),
        (
            "wrapped closed dash join",
            wrapped_closed_dash_uses_miter_join,
        ),
        ("closed dash seam gap", closed_dash_gap_keeps_seam_open),
        (
            "dashed closed contour",
            dashed_closed_contour_has_its_closing_edge,
        ),
        (
            "dashed disconnected contours",
            dashed_contours_do_not_bridge,
        ),
        (
            "dashed curves and phase",
            dashed_curves_and_phase_follow_contour_length,
        ),
        (
            "cached paths update colour and transform across blend routes",
            cached_paths_reconstruct_colour_and_transform,
        ),
        (
            "offscreen pool adapts to resized working set",
            offscreen_pool_reuses_a_resized_working_set,
        ),
        (
            "limited MRT coverage recovery",
            limited_mrt_coverage_refusal_recovers,
        ),
        (
            "invalid texture target recovery",
            invalid_texture_target_recovers,
        ),
        ("view-only hard group blends", view_only_hard_group_blends),
        (
            "limited fragment uniforms clip recovery",
            a_device_of_two_fragment_uniforms_draws_under_a_clip_mask,
        ),
        (
            "featureless direct AA refusal recovery",
            featureless_direct_aa_refusal_recovers,
        ),
        (
            "external completion after repeated submit",
            external_repeated_submission_keeps_allocation,
        ),
        (
            "external competing recording failures",
            external_competing_recording_failures,
        ),
        (
            "external nested opacity allocation",
            external_nested_opacity_preserves_recorded_allocation,
        ),
        (
            "external resource sampling update",
            external_resource_sampling_survives_update,
        ),
        (
            "external straight linear filtering has no halo",
            external_straight_linear_filtering_has_no_halo,
        ),
        (
            "external alpha and opacity",
            external_alpha_contract_scales_opacity,
        ),
        (
            "external invalid imports preserve old draw",
            external_invalid_registration_and_update_preserve_old_resource,
        ),
        (
            "external missing ID next frame",
            external_missing_id_and_unregister_recover,
        ),
        (
            "external latest same allocation",
            external_contents_are_live_within_the_same_allocation,
        ),
        (
            "external per-draw sampling",
            external_draw_sampling_overrides_registration,
        ),
        (
            "external recorded allocation",
            external_recorded_draw_survives_update_and_rebind,
        ),
        (
            "tess adjacent merge boundaries",
            tess_merge_preserves_order_and_clip_boundaries,
        ),
        (
            "frame submission limit recovery",
            cumulative_frame_submit_limit_survives_gpu_retirement,
        ),
        (
            "resize offscreen-only",
            offscreen_only_flushes_freeze_viewport_after_resize,
        ),
        (
            "recording quota shared by layers",
            recording_quota_is_shared_by_isolated_layers,
        ),
        (
            "recording quota shared by advanced siblings",
            advanced_sibling_segments_charge_one_frame_budget,
        ),
        (
            "clip and effect work restart each frame",
            clip_and_effect_work_restart_each_frame,
        ),
        (
            "foreground filter within recording allowance",
            foreground_filter_renders_within_recording_allowance,
        ),
        (
            "recording admission recovery",
            recording_quota_refuses_then_next_frame_renders,
        ),
        (
            "cached image scissor changes",
            cached_image_draws_keep_their_own_scissors,
        ),
        (
            "frozen viewport between flushes",
            viewport_bindings_survive_resize_before_submit,
        ),
        ("atlas sharpness", atlas_image_is_sharp_at_one_to_one),
        (
            "transient image lifetime",
            transient_images_keep_their_own_pixels,
        ),
        (
            "filtered image dimensions",
            filtered_images_keep_their_dimensions,
        ),
        (
            "low-alpha images",
            low_alpha_images_preserve_their_contribution,
        ),
        (
            "offscreen blend",
            an_offscreen_result_composites_with_its_own_blend_mode,
        ),
    ];
    if let Ok(selected) = std::env::var("FLUI_REPEAT_CHILD") {
        let (_, case) = cases
            .iter()
            .find(|(name, _)| *name == selected)
            .expect("bounded repeat child names an existing row");
        case();
        return;
    }
    let mut failures = Vec::new();
    for (name, case) in cases {
        if std::panic::catch_unwind(case).is_err() {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "painter image rows failed: {failures:?}"
    );
}

/// A full pool must learn new effect dimensions after a window resize rather
/// than retaining the old descriptors and reallocating the new ones forever.
fn offscreen_pool_reuses_a_resized_working_set() {
    let (device, _queue) = test_device_and_queue();
    // Choose the fixture's capacity explicitly, independent of renderer defaults.
    let mut pool = crate::resources::texture_pool::TexturePool::with_capacity(device, 4);
    let original: Vec<_> = (0..4)
        .map(|_| pool.acquire(16, 16, READBACK_FORMAT))
        .collect();
    for entry in original {
        pool.release(entry);
    }
    let resized: Vec<_> = (0..4)
        .map(|_| pool.acquire(32, 32, READBACK_FORMAT))
        .collect();
    let allocations: Vec<_> = resized
        .iter()
        .map(|entry| entry.texture().clone())
        .collect();
    for entry in resized {
        pool.release(entry);
    }
    let reused: Vec<_> = (0..4)
        .map(|_| pool.acquire(32, 32, READBACK_FORMAT))
        .collect();
    for (entry, allocation) in reused.iter().zip(&allocations) {
        assert_eq!(
            entry.texture(),
            allocation,
            "the resized effect working set reuses its GPU allocations"
        );
    }
    for entry in reused {
        pool.release(entry);
    }
}

/// The second draw hits the same local geometry, but must use its current
/// colour and translation on every route a blend mode takes.
fn cached_paths_reconstruct_colour_and_transform() {
    use flui_foundation::geometry::Offset;
    use flui_painting::{paint::Paint, paint::Path, styling::Color};

    let (device, queue) = test_device_and_queue();
    let mut path = Path::new();
    path.add_rect(Rect::from_xywh(8.0, 8.0, 16.0, 32.0));
    for mode in [
        BlendMode::Src,
        BlendMode::SrcOver,
        BlendMode::Multiply,
        BlendMode::Darken,
    ] {
        let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
            painter.draw_path(&path, &Paint::fill(Color::RED).with_blend_mode(mode));
            painter.translate(Offset::new(24.0, 0.0));
            painter.draw_path(&path, &Paint::fill(Color::GREEN).with_blend_mode(mode));
        });
        assert_eq!(pixel_at(&pixels, 64, 16, 24), [255, 0, 0, 255], "{mode:?}");
        assert_eq!(pixel_at(&pixels, 64, 40, 24), [0, 255, 0, 255], "{mode:?}");
        assert_eq!(
            pixel_at(&pixels, 64, 28, 24),
            [255, 255, 255, 255],
            "{mode:?}"
        );
    }
}

fn tiny_finite_circle_scale_remains_visible() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.translate(Offset::new(32.0, 32.0));
        painter.scale(1e-23, 1e-23);
        painter.draw_circle(Point::new(0.0, 0.0), 1e24, &Paint::fill(Color::RED));
    });
    // A large local circle under a tiny finite transform has device radius
    // approximately ten pixels. Squaring the transform underflowed its
    // instance columns to zero, degenerating the quad instead of drawing it.
    // Sample away from the edge so the shader's AA fringe is not the oracle.
    for (x, y) in [(30, 32), (32, 32), (34, 32)] {
        assert_eq!(pixel_at(&pixels, 64, x, y), [255, 0, 0, 255]);
    }
    for (x, y) in [(8, 8), (55, 55)] {
        assert_eq!(pixel_at(&pixels, 64, x, y), [0, 0, 0, 255]);
    }
}

fn dashed_intervals_that_cannot_advance_refuse_the_whole_stroke() {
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

fn invalid_dashed_contour_recovers() {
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

fn uninterrupted_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![100.0, 100.0], 0.0, true);
}
fn exact_perimeter_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![64.0, 64.0], 0.0, true);
}
fn wrapped_closed_dash_uses_miter_join() {
    closed_dash_seam(vec![20.0, 10.0], 4.0, true);
}
fn closed_dash_gap_keeps_seam_open() {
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

fn dashed_closed_contour_has_its_closing_edge() {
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

fn dashed_contours_do_not_bridge() {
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

fn dashed_curves_and_phase_follow_contour_length() {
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

fn low_alpha_images_preserve_their_contribution() {
    use flui_painting::paint::Image;

    const SIZE: u32 = 4;
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::WHITE, |painter| {
        for alpha in 1..=3u8 {
            let image = Image::from_rgba8(1, 1, vec![255, 0, 0, alpha]);
            painter.draw_image(
                &image,
                Rect::from_xywh(f64::from(alpha - 1), 0.0, 1.0, 1.0),
                BlendMode::SrcOver,
            );
        }
    });
    for alpha in 1..=3u8 {
        assert_eq!(
            pixel_at(&rgba, SIZE, u32::from(alpha - 1), 0),
            [255, 255 - alpha, 255 - alpha, 255],
            "alpha {alpha}/255 must contribute to the destination"
        );
    }
}

/// Equal bytes can describe different row layouts. A CPU filter must not make
/// the vertical image reuse the horizontal image's uploaded texture.
fn filtered_images_keep_their_dimensions() {
    use flui_painting::paint::{ColorFilter, Image};

    const SIZE: u32 = 4;
    let (device, queue) = test_device_and_queue();
    let pixels = vec![255, 0, 0, 255, 0, 255, 0, 255];
    let horizontal = Image::from_rgba8(2, 1, pixels.clone());
    let vertical = Image::from_rgba8(1, 2, pixels);
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        for (image, dst) in [
            (&horizontal, Rect::from_xywh(0.0, 0.0, 2.0, 1.0)),
            (&vertical, Rect::from_xywh(3.0, 0.0, 1.0, 2.0)),
        ] {
            painter.draw_image_filtered(
                image,
                dst,
                ColorFilter::Mode {
                    color: flui_painting::styling::Color::TRANSPARENT,
                    blend_mode: BlendMode::Dst,
                },
                BlendMode::SrcOver,
            );
        }
    });
    assert_eq!(pixel_at(&rgba, SIZE, 1, 0), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&rgba, SIZE, 3, 1), [0, 255, 0, 255]);
}

/// Recording may outlive the caller's image handle. Each short-lived image
/// must still sample its own pixels when the accumulated commands replay.
fn transient_images_keep_their_own_pixels() {
    use flui_painting::paint::Image;

    const SIZE: u32 = 16;
    let (device, queue) = test_device_and_queue();
    let rgba = render_to_rgba(&device, &queue, SIZE, wgpu::Color::BLACK, |painter| {
        for index in 0..SIZE * SIZE {
            let image = Image::from_rgba8(1, 1, vec![index as u8, 255, 0, 255]);
            painter.draw_image(
                &image,
                Rect::from_xywh(f64::from(index % SIZE), f64::from(index / SIZE), 1.0, 1.0),
                BlendMode::SrcOver,
            );
        }
    });
    for index in 0..SIZE * SIZE {
        assert_eq!(
            pixel_at(&rgba, SIZE, index % SIZE, index / SIZE),
            [index as u8, 255, 0, 255],
            "image {index} must survive its caller dropping the CPU handle"
        );
    }
}

fn viewport_bindings_survive_resize_before_submit() {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (first, first_view) = crate::tests::support::create_target(
        &device,
        "first viewport",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let (second, second_view) = crate::tests::support::create_target(
        &device,
        "second viewport",
        128,
        128,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &first_view, wgpu::Color::BLACK);
    crate::tests::support::clear_target(&device, &queue, &second_view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    painter.begin_frame().expect("painter frame must begin");
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter.draw_rect(
        Rect::from_xywh(40.0, 8.0, 16.0, 16.0),
        &Paint::fill(Color::rgb(255, 0, 0)).with_anti_alias(false),
    );
    painter
        .render_to_texture(&first, &mut encoder)
        .expect("first viewport encodes");
    painter.resize(128, 128);
    painter.draw_rect(
        Rect::from_xywh(80.0, 16.0, 32.0, 32.0),
        &Paint::fill(Color::rgb(0, 0, 255)).with_anti_alias(false),
    );
    painter
        .render_to_texture(&second, &mut encoder)
        .expect("second viewport encodes");
    painter
        .submit_encoder(encoder)
        .expect("both viewport flushes submit together");
    painter.finish_frame();
    let first_pixels = crate::tests::support::readback_bytes(&device, &queue, &first, 64, 64);
    let second_pixels = crate::tests::support::readback_bytes(&device, &queue, &second, 128, 128);
    assert_eq!(
        pixel_at(&first_pixels, 64, 48, 16),
        [255, 0, 0, 255],
        "first flush retains 64px viewport after resize"
    );
    assert_eq!(
        pixel_at(&first_pixels, 64, 24, 8),
        [0, 0, 0, 255],
        "first geometry must not shrink under later viewport"
    );
    assert_eq!(
        pixel_at(&second_pixels, 128, 96, 32),
        [0, 0, 255, 255],
        "second flush uses resized viewport"
    );
    assert_eq!(
        pixel_at(&second_pixels, 128, 48, 16),
        [0, 0, 0, 255],
        "second geometry stays offcenter"
    );
}

fn cached_image_draws_keep_their_own_scissors() {
    use flui_painting::paint::{Clip, Image};
    let (device, queue) = test_device_and_queue();
    // A large solid source keeps sample points far from atlas gutter filtering.
    // A 1x1 source mixes its single texel with transparent gutter under linear sampling.
    let image = Image::from_rgba8(32, 32, [255, 0, 0, 255].repeat(32 * 32));
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        for clip in [
            Rect::from_xywh(0.0, 0.0, 24.0, 64.0),
            Rect::from_xywh(40.0, 0.0, 24.0, 64.0),
        ] {
            painter.save();
            painter.clip_rect(clip, Clip::HardEdge);
            painter.draw_image(
                &image,
                Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                BlendMode::SrcOver,
            );
            painter.restore();
        }
    });
    assert_eq!(
        pixel_at(&pixels, 64, 8, 32),
        [255, 0, 0, 255],
        "first draw retains left scissor instead of last right scissor"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 56, 32),
        [255, 0, 0, 255],
        "second draw fills right scissor"
    );
    assert_eq!(
        pixel_at(&pixels, 64, 32, 32),
        [0, 0, 0, 255],
        "neither draw may fill the gap between scissors"
    );
}

fn recording_quota_case(bytes: usize, elements: usize, draw: fn(&mut FramePainter)) {
    recording_failure_case(bytes, elements, false, draw);
}

fn recording_failure_case(
    bytes: usize,
    elements: usize,
    external_first: bool,
    draw: fn(&mut FramePainter),
) {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "recording recovery",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    painter.begin_frame().expect("painter frame must begin");
    // Private admission seam, but recording/rendering are the consumer's public API.
    *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
        crate::record::budget::RecordingBudget::new(bytes, elements),
    );
    draw(&mut painter);
    let mut failed = crate::device::encoder::FrameEncoder::new(&device, None);
    let error = painter
        .render_to_view(&view, &mut failed)
        .expect_err("recording refusal reaches render");
    if external_first {
        assert!(
            matches!(
                error,
                crate::Error::ExternalTexture(crate::ExternalTextureError::Unknown { id: 99 })
            ),
            "first missing resource remains authoritative: {error:?}"
        );
    } else {
        assert!(
            matches!(error, crate::Error::PreparedResourceLimit { .. }),
            "first quota refusal remains authoritative: {error:?}"
        );
    }
    drop(failed);
    painter.finish_frame();
    let unchanged = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&unchanged, 64, 32, 32),
        [0, 0, 0, 255],
        "failed unsubmitted frame leaves target untouched"
    );
    painter.begin_frame().expect("painter frame must begin");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(0, 255, 0)).with_anti_alias(false),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("next admitted frame encodes");
    painter
        .submit_encoder(encoder)
        .expect("next admitted frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&pixels, 64, 32, 32),
        [0, 255, 0, 255],
        "next frame makes visible progress after quota refusal"
    );
}

fn recording_quota_refuses_then_next_frame_renders() {
    recording_quota_case(0, 0, |painter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
        );
    });
}
fn recording_quota_is_shared_by_isolated_layers() {
    recording_quota_case(1024 * 1024, 3, |painter| {
        use flui_painting::{paint::Paint, styling::Color};
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 24.0, 64.0),
            &Paint::fill(Color::RED).with_anti_alias(false),
        );
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
        painter.draw_rect(
            Rect::from_xywh(40.0, 0.0, 24.0, 64.0),
            &Paint::fill(Color::BLUE).with_anti_alias(false),
        );
        painter.restore_layer();
    });
}
fn advanced_sibling_segments_charge_one_frame_budget() {
    use flui_foundation::geometry::{Matrix4, Offset};
    use flui_painting::{
        paint::{BlendMode, Image, ImageRepeat, Paint, Shader, TileMode},
        styling::Color,
    };

    use crate::record::{budget::RecordingBudget, command_ir::DrawSegment};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    let rect = Rect::from_xywh(0.0, 0.0, 32.0, 32.0);
    let gradient = Paint::fill(Color::WHITE)
        .with_shader(Shader::linear_gradient(
            Offset::new(0.0, 0.0),
            Offset::new(32.0, 0.0),
            [Color::RED, Color::BLUE],
            TileMode::Clamp,
        ))
        .with_blend_mode(BlendMode::Darken);
    let limited = |painter: &mut FramePainter, elements: usize| {
        painter.begin_frame().expect("painter frame must begin");
        *painter.current_segment =
            DrawSegment::with_budget(RecordingBudget::new(1024 * 1024, elements));
    };
    let refused = |painter: &FramePainter| {
        matches!(
            painter.current_segment.recording_result(),
            Err(crate::Error::PreparedResourceLimit { .. })
        )
    };

    // Each advanced gradient records into its own sibling, and every sibling
    // charges the one frame budget.
    limited(&mut painter, 1_000_000);
    painter.draw_rect(rect, &gradient);
    let one = painter.current_segment.budget.used_elements();
    assert!(one > 0, "an advanced gradient charges the frame budget");
    painter.draw_rect(rect, &gradient);
    assert_eq!(
        painter.current_segment.budget.used_elements(),
        2 * one,
        "a second advanced gradient adds its charge to the first"
    );
    painter.finish_frame();

    limited(&mut painter, one);
    painter.draw_rect(rect, &gradient);
    assert!(
        !refused(&painter),
        "one advanced gradient fits its own charge"
    );
    painter.draw_rect(rect, &gradient);
    assert!(
        refused(&painter),
        "the second advanced gradient exceeds the frame cap and fails the frame"
    );
    painter.finish_frame();

    // An advanced image, 9-patch or atlas records into a sibling the image
    // path keeps (`try_record_sibling`), whose charges are the frame's.
    let image = Image::from_rgba8(4, 4, vec![255; 64]);
    let multiply = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Multiply);
    let sprite = Rect::from_xywh(0.0, 0.0, 4.0, 4.0);
    let draw = |painter: &mut FramePainter, kind: &str| match kind {
        "image" => painter.draw_image_region(
            &image,
            sprite,
            rect,
            None,
            ImageRepeat::NoRepeat,
            None,
            Some(&multiply),
        ),
        "9-patch" => painter.draw_image_nine_slice_painted(
            &image,
            Rect::from_xywh(1.0, 1.0, 2.0, 2.0),
            rect,
            Some(&multiply),
        ),
        _ => painter.draw_atlas_painted(
            &image,
            &[sprite],
            &[Matrix4::IDENTITY],
            None,
            BlendMode::Modulate,
            Some(&multiply),
        ),
    };
    for kind in ["image", "9-patch", "atlas"] {
        limited(&mut painter, 1_000_000);
        draw(&mut painter, kind);
        let one = painter.current_segment.budget.used_elements();
        assert!(one > 0, "{kind}: an advanced draw charges the frame budget");
        draw(&mut painter, kind);
        assert_eq!(
            painter.current_segment.budget.used_elements(),
            2 * one,
            "{kind}: a second advanced draw adds its charge to the first"
        );
        painter.finish_frame();

        limited(&mut painter, one);
        draw(&mut painter, kind);
        assert!(!refused(&painter), "{kind}: one draw fits its own charge");
        draw(&mut painter, kind);
        assert!(
            refused(&painter),
            "{kind}: the second draw exceeds the frame cap and fails the frame"
        );
        painter.finish_frame();
    }

    // A sibling the atlas discards (its second sprite has no finite
    // placement) charges the frame nothing, and fails nothing.
    limited(&mut painter, 1_000_000);
    painter.draw_atlas_painted(
        &image,
        &[sprite, sprite],
        &[Matrix4::IDENTITY, Matrix4::translation(f64::NAN, 0.0, 0.0)],
        None,
        BlendMode::Modulate,
        Some(&multiply),
    );
    assert_eq!(
        painter.current_segment.budget.used_elements(),
        0,
        "the discarded atlas's first sprite is not charged"
    );
    assert!(!refused(&painter), "a discarded draw fails nothing");
    painter.finish_frame();

    // A sibling the image paths discard on a refused append still hands its
    // failure back.
    limited(&mut painter, 0);
    painter.draw_image_nine_slice_painted(
        &image,
        Rect::from_xywh(1.0, 1.0, 2.0, 2.0),
        rect,
        Some(&multiply),
    );
    assert!(
        refused(&painter),
        "a refused advanced 9-patch fails the frame"
    );
    painter.finish_frame();

    limited(&mut painter, 0);
    painter.draw_atlas_painted(
        &image,
        &[Rect::from_xywh(0.0, 0.0, 4.0, 4.0)],
        &[Matrix4::IDENTITY],
        None,
        BlendMode::Modulate,
        Some(&multiply),
    );
    assert!(
        refused(&painter),
        "a refused advanced atlas fails the frame"
    );
    painter.finish_frame();
}

/// The clip mask and effect sampling work a frame admits is that
/// frame's: each frame, whichever way it begins, starts from none, so frames
/// that each fit never add up to a refusal.
///
/// Red-check: drop `reset_frame_work` from `FramePainter::reset_frame_state`
/// and the second frame's admission is refused.
fn clip_and_effect_work_restart_each_frame() {
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    // All the clip work a frame admits and over half of the effect work, so
    // two frames' work does not fit in one.
    let (clips, effects) = (painter.resources.clip_work_left(), 600_000_000);
    let admit = |painter: &mut FramePainter, frame: &str| {
        assert_eq!(painter.resources.clip_work_left(), clips, "{frame}");
        painter.resources.charge_clip_work(clips);
        painter
            .resources
            .admit_effect_work(effects)
            .unwrap_or_else(|error| panic!("{frame}: effect work refused: {error}"));
    };
    painter.begin_frame().expect("the first frame begins");
    admit(&mut painter, "first frame");
    assert_eq!(painter.resources.clip_work_left(), 0);
    assert!(
        painter.resources.admit_effect_work(effects).is_err(),
        "one frame's work is capped"
    );
    painter.finish_frame();
    painter.begin_frame().expect("the second frame begins");
    admit(&mut painter, "a frame begun by begin_frame");
    painter.finish_frame();
    painter.begin_frame_in_scope();
    admit(&mut painter, "a frame begun in an outer scope");
    painter.finish_frame();
}

fn foreground_filter_renders_within_recording_allowance() {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_sampleable_target(
        &device,
        "bounded foreground recording",
        64,
        64,
        READBACK_FORMAT,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    painter
        .begin_frame()
        .expect("bounded foreground frame begins");
    *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
        crate::record::budget::RecordingBudget::new(1024 * 1024, 3),
    );
    painter.save_layer_with_image_filter(crate::record::command_ir::ImageFilterSpec::Blur {
        sigma_x: 1.0,
        sigma_y: 1.0,
        tile_mode: flui_painting::paint::TileMode::Decal,
    });
    painter.draw_rect(
        Rect::from_xywh(16.0, 16.0, 24.0, 24.0),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    painter.restore_layer();
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("the filter must fit the same recording allowance as its recorded source");
    painter
        .submit_encoder(encoder)
        .expect("bounded filter submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&pixels, 64, 28, 28),
        [255, 0, 0, 255],
        "admitted filter source must visibly render"
    );
    painter.begin_frame().expect("next bounded frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    let mut next = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut next)
        .expect("following frame encodes");
    painter
        .submit_encoder(next)
        .expect("following frame submits");
    painter.finish_frame();
    let next_pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    assert_eq!(
        pixel_at(&next_pixels, 64, 28, 28),
        [0, 255, 0, 255],
        "following frame must remain deliverable"
    );
}

fn offscreen_only_flushes_freeze_viewport_after_resize() {
    use flui_painting::paint::Paint;
    let (device, queue) = test_device_and_queue();
    let (first, first_view) = crate::tests::support::create_target(
        &device,
        "first offscreen viewport",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let (second, second_view) = crate::tests::support::create_target(
        &device,
        "second offscreen viewport",
        128,
        128,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &first_view, wgpu::Color::BLACK);
    crate::tests::support::clear_target(&device, &queue, &second_view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("offscreen frame begins");
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    // Only a completed isolated group is queued; public API pins viewport freezing.
    painter.resize(64, 64);
    let bounds = Rect::from_xywh(40.0, 8.0, 16.0, 16.0);
    painter.save_layer(
        Some(bounds),
        &Paint::fill(flui_painting::styling::Color::WHITE).with_blend_mode(BlendMode::Src),
    );
    painter.draw_rect(
        bounds,
        &Paint::fill(flui_painting::styling::Color::RED).with_anti_alias(false),
    );
    painter.restore_layer();
    painter
        .render_to_texture(&first, &mut encoder)
        .expect("first offscreen-only flush encodes");
    painter.resize(128, 128);
    let bounds = Rect::from_xywh(80.0, 16.0, 32.0, 32.0);
    painter.save_layer(
        Some(bounds),
        &Paint::fill(flui_painting::styling::Color::WHITE).with_blend_mode(BlendMode::Src),
    );
    painter.draw_rect(
        bounds,
        &Paint::fill(flui_painting::styling::Color::BLUE).with_anti_alias(false),
    );
    painter.restore_layer();
    painter
        .render_to_texture(&second, &mut encoder)
        .expect("resized offscreen-only flush encodes");
    painter
        .submit_encoder(encoder)
        .expect("both offscreen flushes submit together");
    painter.finish_frame();
    let first = crate::tests::support::readback_bytes(&device, &queue, &first, 64, 64);
    let second = crate::tests::support::readback_bytes(&device, &queue, &second, 128, 128);
    assert_eq!(
        pixel_at(&first, 64, 48, 16),
        [255, 0, 0, 255],
        "first resized offscreen-only quad uses 64-pixel viewport"
    );
    assert_eq!(
        pixel_at(&first, 64, 24, 8),
        [0, 0, 0, 255],
        "later viewport must not rescale first quad"
    );
    assert_eq!(
        pixel_at(&second, 128, 96, 32),
        [0, 0, 255, 255],
        "second offscreen-only quad uses 128-pixel viewport"
    );
    assert_eq!(
        pixel_at(&second, 128, 48, 16),
        [0, 0, 0, 255],
        "stale 64-pixel viewport must not double second quad placement"
    );
}

fn cumulative_frame_submit_limit_survives_gpu_retirement() {
    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::with_limits(
        Arc::clone(&device),
        Arc::clone(&queue),
        crate::device::domain::PreparedIrLimits {
            frame_submissions: 64,
            ..Default::default()
        },
    );
    let mut painter = FramePainter::with_domain(domain, READBACK_FORMAT, (64, 64));
    painter.begin_frame().expect("first frame begins");
    assert!(
        matches!(painter.begin_frame(), Err(crate::Error::FrameAlreadyActive)),
        "nested begin cannot reset an active frame's submission allowance"
    );
    for _ in 0..64 {
        let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .submit_encoder(encoder)
            .expect("within the frame's cumulative submission limit");
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU retires each empty submission");
    }
    let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    assert!(
        matches!(
            painter.submit_encoder(encoder),
            Err(crate::Error::PreparedResourceLimit {
                resource: "frame submissions",
                ..
            })
        ),
        "completed GPU work must not reset the cumulative frame limit"
    );
    painter.finish_frame();
    painter
        .begin_frame()
        .expect("next frame starts after exhausted frame is finished");
    let encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .submit_encoder(encoder)
        .expect("next frame gets a fresh allowance");
    painter.finish_frame();
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("recovered frame retires");
}

fn tess_quad(painter: &mut FramePainter, rect: Rect<f64>, color: flui_painting::styling::Color) {
    use flui_foundation::geometry::Point;
    painter.draw_vertices(
        &flui_painting::VertexMesh::new(
            flui_painting::paint::VertexMode::Triangles,
            vec![
                Point::new(rect.left(), rect.top()),
                Point::new(rect.right(), rect.top()),
                Point::new(rect.right(), rect.bottom()),
                Point::new(rect.left(), rect.bottom()),
            ],
            None,
            None,
            vec![0, 1, 2, 0, 2, 3],
        ),
        flui_painting::paint::VertexBlendMode::Modulate,
        &flui_painting::paint::Paint::fill(color).with_anti_alias(false),
    );
}

fn tess_merge_preserves_order_and_clip_boundaries() {
    use flui_foundation::geometry::RRect;
    use flui_painting::{paint::Clip, paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::RED);
        painter.draw_rect(
            Rect::from_xywh(8.0, 8.0, 16.0, 16.0),
            &Paint::fill(Color::GREEN),
        );
        painter.save();
        painter.clip_rect(Rect::from_xywh(40.0, 40.0, 16.0, 16.0), Clip::HardEdge);
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLUE);
        painter.restore();
        painter.draw_rect(
            Rect::from_xywh(32.0, 8.0, 16.0, 16.0),
            &Paint::fill(Color::YELLOW),
        );
    });
    for (x, y, expected) in [
        (12, 12, [0, 255, 0, 255]),
        (36, 12, [255, 255, 0, 255]),
        (44, 44, [0, 0, 255, 255]),
        (60, 60, [255, 0, 0, 255]),
        (24, 32, [255, 0, 0, 255]),
    ] {
        assert_eq!(
            pixel_at(&pixels, 64, x, y),
            expected,
            "mixed geometry at ({x}, {y})"
        );
    }
    // Two explicit quads need 20 geometry entries. The small admission seam
    // leaves room for one batch and one ordered run, so compatible adjacency
    // must render successfully without allocating another descriptor.
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
            crate::record::budget::RecordingBudget::new(1024 * 1024, 22),
        );
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 24.0, 64.0), Color::RED);
        tess_quad(
            painter,
            Rect::from_xywh(40.0, 0.0, 24.0, 64.0),
            Color::GREEN,
        );
    });
    assert_eq!(pixel_at(&pixels, 64, 12, 32), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 52, 32), [0, 255, 0, 255]);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::RED);
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::GREEN),
        );
        tess_quad(
            painter,
            Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
            Color::BLUE,
        );
    });
    assert_eq!(pixel_at(&pixels, 64, 8, 32), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [0, 0, 255, 255]);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.save();
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 24.0, 64.0), Clip::HardEdge);
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::RED);
        painter.restore();
        painter.clip_rect(Rect::from_xywh(40.0, 0.0, 24.0, 64.0), Clip::HardEdge);
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN);
    });
    assert_eq!(pixel_at(&pixels, 64, 12, 32), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [0, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 52, 32), [0, 255, 0, 255]);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.save();
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), 0.0),
            Clip::AntiAlias,
        );
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::RED);
        painter.restore();
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), 24.0),
            Clip::AntiAlias,
        );
        tess_quad(painter, Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::GREEN);
    });
    assert_eq!(pixel_at(&pixels, 64, 2, 2), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [0, 255, 0, 255]);
}

fn external_pixels(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    pixels: &[u8],
) -> wgpu::Texture {
    external_pixels_in_format(device, queue, width, pixels, READBACK_FORMAT)
}

fn external_pixels_in_format(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    pixels: &[u8],
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    let mut upload = pixels.to_vec();
    if format == wgpu::TextureFormat::Bgra8Unorm {
        for pixel in upload.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("External contract texels"),
        size: wgpu::Extent3d {
            width,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &upload,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    texture
}

fn external_draw_sampling_overrides_registration() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    for (quality, default_linear, expected) in [
        (FilterQuality::None, true, [255, 0, 0, 255]),
        (FilterQuality::Low, false, [183, 0, 72, 255]),
    ] {
        let texture = external_pixels(&device, &queue, 2, &[255, 0, 0, 255, 0, 0, 255, 255]);
        let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
            painter
                .external_texture_registry_mut()
                .register(
                    TextureId::new(10),
                    texture,
                    external_descriptor(
                        crate::resources::external_textures::ExternalAlpha::Straight,
                        if default_linear {
                            crate::resources::external_textures::ExternalSampling::Linear
                        } else {
                            crate::resources::external_textures::ExternalSampling::Nearest
                        },
                    ),
                )
                .expect("valid external texture");
            painter.draw_texture(
                TextureId::new(10),
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                None,
                quality,
                1.0,
            );
        });
        let actual = pixel_at(&pixels, 32, 12, 16);
        for channel in 0..4 {
            assert!(
                (i32::from(actual[channel]) - expected[channel]).abs() <= 1,
                "{quality:?}: {actual:?}, expected {expected:?}"
            );
        }
    }
}

fn external_recorded_draw_survives_update_and_rebind() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    for rebind in [false, true] {
        let red = external_pixels(&device, &queue, 1, &[255, 0, 0, 255]);
        let blue = external_pixels(&device, &queue, 1, &[0, 0, 255, 255]);
        let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
            painter
                .external_texture_registry_mut()
                .register(
                    TextureId::new(11),
                    red,
                    external_descriptor(
                        crate::resources::external_textures::ExternalAlpha::Straight,
                        crate::resources::external_textures::ExternalSampling::Linear,
                    ),
                )
                .expect("valid external texture");
            painter.draw_texture(
                TextureId::new(11),
                Rect::from_xywh(0.0, 0.0, 16.0, 32.0),
                None,
                FilterQuality::None,
                1.0,
            );
            let registry = painter.external_texture_registry_mut();
            if rebind {
                registry.unregister(TextureId::new(11));
                registry
                    .register(
                        TextureId::new(11),
                        blue,
                        external_descriptor(
                            crate::resources::external_textures::ExternalAlpha::Straight,
                            crate::resources::external_textures::ExternalSampling::Linear,
                        ),
                    )
                    .expect("explicit rebind");
            } else {
                registry
                    .update(TextureId::new(11), blue)
                    .expect("compatible update");
            }
            painter.draw_texture(
                TextureId::new(11),
                Rect::from_xywh(16.0, 0.0, 16.0, 32.0),
                None,
                FilterQuality::None,
                1.0,
            );
        });
        assert_eq!(
            pixel_at(&pixels, 32, 8, 16),
            [255, 0, 0, 255],
            "recorded A must survive allocation replacement (rebind={rebind})"
        );
        assert_eq!(
            pixel_at(&pixels, 32, 24, 16),
            [0, 0, 255, 255],
            "later draw resolves B"
        );
    }
}

fn external_descriptor(
    alpha: crate::resources::external_textures::ExternalAlpha,
    sampling: crate::resources::external_textures::ExternalSampling,
) -> crate::resources::external_textures::ExternalTextureDescriptor {
    crate::resources::external_textures::ExternalTextureDescriptor::new(
        sampling,
        alpha,
        crate::resources::external_textures::ExternalColorEncoding::EncodedSrgb,
    )
}

fn external_resource_sampling_survives_update() {
    use flui_painting::paint::TextureId;
    let (device, queue) = test_device_and_queue();
    for (sampling, expected) in [
        (
            crate::resources::external_textures::ExternalSampling::Nearest,
            [255, 0, 0, 255],
        ),
        (
            crate::resources::external_textures::ExternalSampling::Linear,
            [183, 0, 72, 255],
        ),
    ] {
        for update in [false, true] {
            let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
                let registry = painter.external_texture_registry_mut();
                registry
                    .register(
                        TextureId::new(12),
                        external_pixels(&device, &queue, 2, &[255, 0, 0, 255, 0, 0, 255, 255]),
                        external_descriptor(
                            crate::resources::external_textures::ExternalAlpha::Straight,
                            sampling,
                        ),
                    )
                    .expect("resource sampler registration");
                if update {
                    registry
                        .update(
                            TextureId::new(12),
                            external_pixels(&device, &queue, 2, &[255, 0, 0, 255, 0, 0, 255, 255]),
                        )
                        .expect("update preserves resource sampler");
                }
                painter.draw_texture_with_resource_sampling(
                    TextureId::new(12),
                    Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                    None,
                    1.0,
                );
            });
            assert_external_pixel(pixel_at(&pixels, 32, 12, 16), expected);
        }
    }
}

fn assert_external_pixel(actual: [u8; 4], expected: [u8; 4]) {
    for channel in 0..4 {
        assert!(
            (i32::from(actual[channel]) - i32::from(expected[channel])).abs() <= 1,
            "{actual:?}, expected {expected:?}"
        );
    }
}

fn external_alpha_contract_scales_opacity() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    for (alpha, source_alpha, opacity, expected) in [
        (
            crate::resources::external_textures::ExternalAlpha::Premultiplied,
            128,
            1.0,
            [128, 0, 127, 255],
        ),
        (
            crate::resources::external_textures::ExternalAlpha::Premultiplied,
            128,
            0.5,
            [64, 0, 191, 255],
        ),
        (
            crate::resources::external_textures::ExternalAlpha::Straight,
            128,
            1.0,
            [64, 0, 127, 255],
        ),
        (
            crate::resources::external_textures::ExternalAlpha::Straight,
            128,
            0.5,
            [32, 0, 191, 255],
        ),
        // Opaque metadata means source alpha is ignored, even if its byte is zero.
        (
            crate::resources::external_textures::ExternalAlpha::Opaque,
            0,
            1.0,
            [128, 0, 0, 255],
        ),
        (
            crate::resources::external_textures::ExternalAlpha::Opaque,
            0,
            0.5,
            [64, 0, 128, 255],
        ),
    ] {
        let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLUE, |painter| {
            painter
                .external_texture_registry_mut()
                .register(
                    TextureId::new(13),
                    external_pixels(&device, &queue, 1, &[128, 0, 0, source_alpha]),
                    external_descriptor(
                        alpha,
                        crate::resources::external_textures::ExternalSampling::Nearest,
                    ),
                )
                .expect("alpha source registration");
            painter.draw_texture(
                TextureId::new(13),
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                None,
                FilterQuality::None,
                opacity,
            );
        });
        assert_external_pixel(pixel_at(&pixels, 32, 16, 16), expected);
    }
}

fn external_invalid_registration_and_update_preserve_old_resource() {
    use crate::{Error, ExternalTextureError};
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    let descriptor = external_descriptor(
        crate::resources::external_textures::ExternalAlpha::Straight,
        crate::resources::external_textures::ExternalSampling::Nearest,
    );
    let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
        let registry = painter.external_texture_registry_mut();
        registry
            .register(
                TextureId::new(14),
                external_pixels(&device, &queue, 2, &[255, 0, 0, 255, 0, 0, 255, 255]),
                descriptor,
            )
            .expect("original crop source");
        assert!(matches!(
            registry.register(
                TextureId::new(14),
                external_pixels(&device, &queue, 2, &[0, 0, 255, 255, 0, 0, 255, 255]),
                descriptor
            ),
            Err(Error::ExternalTexture(
                ExternalTextureError::Duplicate { .. }
            ))
        ));
        assert!(matches!(
            registry.update(
                TextureId::new(14),
                external_pixels(&device, &queue, 1, &[0, 0, 255, 255])
            ),
            Err(Error::ExternalTexture(
                ExternalTextureError::IncompatibleReplacement { .. }
            ))
        ));
        assert!(matches!(
            registry.update(
                TextureId::new(99),
                external_pixels(&device, &queue, 1, &[0, 0, 255, 255])
            ),
            Err(Error::ExternalTexture(ExternalTextureError::Unknown { .. }))
        ));
        for (dimension, layers, samples, format, usage) in [
            (
                wgpu::TextureDimension::D2,
                1,
                1,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            (
                wgpu::TextureDimension::D2,
                1,
                1,
                READBACK_FORMAT,
                wgpu::TextureUsages::COPY_DST,
            ),
            (
                wgpu::TextureDimension::D2,
                2,
                1,
                READBACK_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            (
                wgpu::TextureDimension::D3,
                1,
                1,
                READBACK_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            (
                wgpu::TextureDimension::D2,
                1,
                4,
                READBACK_FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            ),
        ] {
            let make_texture = || {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("Rejected import descriptor"),
                    size: wgpu::Extent3d {
                        width: 2,
                        height: 1,
                        depth_or_array_layers: layers,
                    },
                    mip_level_count: 1,
                    sample_count: samples,
                    dimension,
                    format,
                    usage,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            };
            let error = registry
                .register(TextureId::new(15), make_texture(), descriptor)
                .expect_err("unsupported import must be rejected before binding");
            assert!(matches!(error, Error::ExternalTexture(_)));
            registry
                .update(TextureId::new(14), make_texture())
                .expect_err("invalid update cannot replace original source");
        }
        // The fresh lookup and crop must still sample A after every rejected operation.
        painter.draw_texture(
            TextureId::new(14),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            Some(Rect::from_xywh(0.0, 0.0, 1.0, 1.0)),
            FilterQuality::None,
            1.0,
        );
    });
    assert_eq!(pixel_at(&pixels, 32, 16, 16), [255, 0, 0, 255]);
}

fn external_missing_id_and_unregister_recover() {
    use crate::{Error, ExternalTextureError};
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "External failure recovery",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("recorded allocation frame");
    painter
        .external_texture_registry_mut()
        .register(
            TextureId::new(16),
            external_pixels(&device, &queue, 1, &[255, 0, 0, 255]),
            external_descriptor(
                crate::resources::external_textures::ExternalAlpha::Straight,
                crate::resources::external_textures::ExternalSampling::Nearest,
            ),
        )
        .expect("initial source");
    painter.draw_texture(
        TextureId::new(16),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    assert!(
        painter
            .external_texture_registry_mut()
            .unregister(TextureId::new(16))
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("recorded lease survives unregister");
    painter
        .submit_encoder(encoder)
        .expect("managed external texture submission");
    painter.finish_frame();
    assert_eq!(
        pixel_at(
            &crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32),
            32,
            16,
            16
        ),
        [255, 0, 0, 255]
    );
    painter.begin_frame().expect("missing-ID frame");
    painter.draw_texture(
        TextureId::new(16),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    assert!(matches!(
        painter.render_to_view(&view, &mut encoder),
        Err(Error::ExternalTexture(ExternalTextureError::Unknown { .. }))
    ));
    drop(encoder);
    painter.finish_frame();
    painter
        .begin_frame()
        .expect("valid frame after missing-ID error");
    painter
        .external_texture_registry_mut()
        .register(
            TextureId::new(16),
            external_pixels(&device, &queue, 1, &[0, 0, 255, 255]),
            external_descriptor(
                crate::resources::external_textures::ExternalAlpha::Straight,
                crate::resources::external_textures::ExternalSampling::Nearest,
            ),
        )
        .expect("fresh valid registration");
    painter.draw_texture(
        TextureId::new(16),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("next valid frame renders");
    painter
        .submit_encoder(encoder)
        .expect("managed external texture submission");
    painter.finish_frame();
    assert_eq!(
        pixel_at(
            &crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32),
            32,
            16,
            16
        ),
        [0, 0, 255, 255]
    );
}

fn external_contents_are_live_within_the_same_allocation() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    let texture = external_pixels(&device, &queue, 1, &[255, 0, 0, 255]);
    let write_handle = texture.clone();
    let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
        painter
            .external_texture_registry_mut()
            .register(
                TextureId::new(17),
                texture,
                external_descriptor(
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    crate::resources::external_textures::ExternalSampling::Nearest,
                ),
            )
            .expect("live source registration");
        painter.draw_texture(
            TextureId::new(17),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        );
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &write_handle,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[0, 0, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: Some(1),
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
    });
    assert_eq!(
        pixel_at(&pixels, 32, 16, 16),
        [0, 0, 255, 255],
        "allocation lease does not snapshot producer texels"
    );
}

fn external_nested_opacity_preserves_recorded_allocation() {
    use flui_painting::{
        paint::Paint,
        paint::{FilterQuality, TextureId},
        styling::Color,
    };
    let (device, queue) = test_device_and_queue();
    let red = external_pixels(&device, &queue, 1, &[255, 0, 0, 255]);
    let blue = external_pixels(&device, &queue, 1, &[0, 0, 255, 255]);
    let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
        painter
            .external_texture_registry_mut()
            .register(
                TextureId::new(18),
                red,
                external_descriptor(
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    crate::resources::external_textures::ExternalSampling::Nearest,
                ),
            )
            .expect("nested source registration");
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
        painter.draw_texture(
            TextureId::new(18),
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        );
        painter
            .external_texture_registry_mut()
            .update(TextureId::new(18), blue)
            .expect("future allocation replacement");
        painter.restore_layer();
        painter.restore_layer();
    });
    assert_external_pixel(pixel_at(&pixels, 32, 16, 16), [64, 0, 0, 255]);
}

fn external_competing_recording_failures() {
    use flui_painting::{
        paint::Paint,
        paint::{FilterQuality, TextureId},
        styling::Color,
    };
    fn missing(painter: &mut FramePainter) {
        painter.draw_texture(
            TextureId::new(99),
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            None,
            FilterQuality::None,
            1.0,
        );
    }
    fn exceed(painter: &mut FramePainter) {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
    }
    recording_failure_case(0, 0, false, |painter| {
        exceed(painter);
        missing(painter);
    });
    recording_failure_case(0, 0, true, |painter| {
        missing(painter);
        exceed(painter);
    });
    fn excessive_gradient(painter: &mut FramePainter) {
        use flui_painting::paint::{Shader, TileMode};
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED).with_shader(Shader::LinearGradient {
                from: flui_foundation::geometry::Offset::new(0.0, 0.0),
                to: flui_foundation::geometry::Offset::new(64.0, 0.0),
                ramp: flui_painting::styling::ColorRamp::try_even(vec![
                    Color::RED;
                    crate::record::batches::MAX_GRADIENT_STOPS
                        + 1
                ])
                .expect("a ramp of one colour repeated"),
                tile_mode: TileMode::Clamp,
            }),
        );
    }
    fn isolate(painter: &mut FramePainter) {
        // The preceding recorder is sealed before subsequent recording begins.
        painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
    }
    recording_failure_case(1024 * 1024, 1024, false, |painter| {
        excessive_gradient(painter);
        isolate(painter);
        missing(painter);
        painter.restore_layer();
    });
    recording_failure_case(1024 * 1024, 1024, true, |painter| {
        missing(painter);
        isolate(painter);
        excessive_gradient(painter);
        painter.restore_layer();
    });
}

// Private lifetime observation is required here: wgpu itself retaining a texture
// backing would let a pixel-only test pass without the engine's completion lease.
fn external_repeated_submission_keeps_allocation() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    let (_, view) = crate::tests::support::create_target(
        &device,
        "Repeated external submit",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("managed frame");
    let id = TextureId::new(24);
    painter
        .external_texture_registry_mut()
        .register(
            id,
            external_pixels(&device, &queue, 1, &[255, 0, 0, 255]),
            external_descriptor(
                crate::resources::external_textures::ExternalAlpha::Straight,
                crate::resources::external_textures::ExternalSampling::Nearest,
            ),
        )
        .expect("external allocation");
    let probe = painter
        .external_texture_registry()
        .get(id)
        .expect("registered texture")
        .lease()
        .lifetime_probe();
    for submit in 0..2 {
        painter.draw_texture(
            id,
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            None,
            FilterQuality::None,
            1.0,
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut encoder)
            .expect("encoded draw");
        let index = painter.submit_encoder(encoder).expect("managed submission");
        if submit == 1 {
            painter.external_texture_registry_mut().unregister(id);
            painter.finish_frame();
            assert!(
                probe.is_alive(),
                "second submit owns a fresh lease after CPU finish"
            );
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: index,
                timeout: Some(std::time::Duration::from_secs(10)),
            })
            .expect("bounded completion");
        assert_eq!(
            probe.is_alive(),
            submit == 0,
            "only registry/cache retain allocation after first completed submit"
        );
    }
}

fn external_straight_linear_filtering_has_no_halo() {
    use flui_painting::paint::{FilterQuality, TextureId};
    let (device, queue) = test_device_and_queue();
    // Pixel centre x=12.5 on a 32px quad gives source coordinate 0.28125:
    // the opaque red texel contributes 0.71875, hence 183 red (92 at half opacity).
    // A straight-alpha interpolation followed by multiplication gives 132 red.
    for format in [
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureFormat::Bgra8Unorm,
    ] {
        for (opacity, expected_red) in [(1.0, 183), (0.5, 92)] {
            for (alpha, transparent_rgb) in [
                (
                    crate::resources::external_textures::ExternalAlpha::Premultiplied,
                    [0, 0, 0],
                ),
                (
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    [0, 0, 0],
                ),
                (
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    [0, 0, 255],
                ),
                (
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    [0, 255, 0],
                ),
                (
                    crate::resources::external_textures::ExternalAlpha::Straight,
                    [255, 255, 255],
                ),
            ] {
                let source = external_pixels_in_format(
                    &device,
                    &queue,
                    2,
                    &[
                        255,
                        0,
                        0,
                        255,
                        transparent_rgb[0],
                        transparent_rgb[1],
                        transparent_rgb[2],
                        0,
                    ],
                    format,
                );
                let pixels = render_to_rgba(&device, &queue, 32, wgpu::Color::BLACK, |painter| {
                    painter
                        .external_texture_registry_mut()
                        .register(
                            TextureId::new(19),
                            source,
                            external_descriptor(
                                alpha,
                                crate::resources::external_textures::ExternalSampling::Linear,
                            ),
                        )
                        .expect("filtered alpha source registration");
                    painter.draw_texture(
                        TextureId::new(19),
                        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                        None,
                        FilterQuality::Low,
                        opacity,
                    );
                });
                assert_external_pixel(pixel_at(&pixels, 32, 12, 16), [expected_red, 0, 0, 255]);
            }
        }
    }
}

/// A clip that covers the pixels of its corners in part. A rectangle would not
/// do: at rest it lies on whole pixels, and a clip there has no soft edge.
fn soft_clip() -> flui_foundation::geometry::RRect {
    flui_foundation::geometry::RRect::from_rect_circular(Rect::from_xywh(8.0, 0.0, 16.0, 32.0), 6.0)
}

/// A device without dual-source blending refuses unsupported direct coverage
/// instead of publishing wrong pixels, and the same public painter recovers.
fn featureless_direct_aa_refusal_recovers() {
    use flui_painting::{paint::BlendMode, paint::Clip, paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    assert!(
        !device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING),
        "fixture requests no optional features"
    );
    let (target, view) = crate::tests::support::create_target(
        &device,
        "featureless coverage recovery",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::RED);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("refusal frame begins");
    painter.clip_rrect(soft_clip(), Clip::AntiAlias);
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::BLUE)
            .with_anti_alias(false)
            .with_blend_mode(BlendMode::Clear),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    let error = painter
        .render_to_view(&view, &mut encoder)
        .expect_err("direct soft Clear has no capability");
    assert!(matches!(
        error,
        crate::Error::UnsupportedCoverageBlend {
            mode: BlendMode::Clear
        }
    ));
    drop(encoder);
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    assert_eq!(
        pixel_at(&pixels, 32, 8, 16),
        [255, 0, 0, 255],
        "refused unsubmitted frame preserves target"
    );
    painter.begin_frame().expect("next valid frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    // At rest an antialiased rectangle lies on whole pixels: nothing to refuse.
    painter.clip_rect(Rect::from_xywh(8.25, 0.0, 16.0, 32.0), Clip::AntiAlias);
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::BLUE)
            .with_anti_alias(false)
            .with_blend_mode(BlendMode::Clear),
    );
    let mut next = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut next)
        .expect("next frame encodes");
    painter.submit_encoder(next).expect("next frame submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    assert_eq!(pixel_at(&pixels, 32, 7, 16), [0, 255, 0, 255]);
    assert_eq!(pixel_at(&pixels, 32, 8, 16), [0; 4]);
    assert_eq!(pixel_at(&pixels, 32, 23, 16), [0; 4]);
    assert_eq!(pixel_at(&pixels, 32, 24, 16), [0, 255, 0, 255]);
}

/// A device that binds two uniform buffers a fragment stage draws under a
/// clip mask, which takes none of its own to resolve, and fills by an image and by a program.
fn a_device_of_two_fragment_uniforms_draws_under_a_clip_mask() {
    use flui_painting::{paint::Clip, paint::Paint, styling::Color};
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("GPU test adapter");
    let limits = wgpu::Limits {
        max_uniform_buffers_per_shader_stage: 2,
        // Affine gradient packing must preserve the existing attribute floor.
        max_vertex_attributes: 13,
        ..wgpu::Limits::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Two fragment uniforms device"),
        required_limits: limits,
        ..wgpu::DeviceDescriptor::default()
    }))
    .expect("custom device with legal uniform count");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let (target, view) = crate::tests::support::create_target(
        &device,
        "limited uniform recovery",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    for color in [Color::RED, Color::GREEN] {
        painter.begin_frame().expect("ordinary frame begins");
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(color).with_anti_alias(false),
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut encoder)
            .expect("ordinary frame encodes with two uniforms");
        painter
            .submit_encoder(encoder)
            .expect("ordinary frame submits");
        painter.finish_frame();
        let frame = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
        let expected = if color == Color::RED {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        };
        assert_eq!(pixel_at(&frame, 32, 16, 16), expected);
        if color == Color::RED {
            painter.begin_frame().expect("clipped frame begins");
            // Two rounded clips need a coverage mask: a draw carries one slot (ADR-0489).
            for left in [8.25, 6.25] {
                painter.clip_rrect(
                    flui_foundation::geometry::RRect::from_rect_circular(
                        Rect::from_xywh(left, 0.0, 16.0, 32.0),
                        4.0,
                    ),
                    Clip::AntiAlias,
                );
            }
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                &Paint::fill(Color::BLUE).with_anti_alias(false),
            );
            let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
            painter
                .render_to_view(&view, &mut encoder)
                .expect("a clip mask draws with no uniform of its own");
            assert_eq!(encoder.work().clip_masks, 1);
            painter
                .submit_encoder(encoder)
                .expect("the clipped frame submits");
            painter.finish_frame();
            let frame = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
            assert_eq!(
                [4, 16, 28].map(|x| pixel_at(&frame, 32, x, 16)),
                [[255, 0, 0, 255], [0, 0, 255, 255], [255, 0, 0, 255]],
                "the draw is cut to what both clips leave"
            );
        }
    }

    // A fill by an image or a program binds its block where a shape binds the table of clips.
    let texel = flui_painting::paint::Image::from_rgba8(1, 1, vec![0, 0, 255, 255]);
    let repeat = flui_painting::paint::TileMode::Repeat;
    let image = flui_painting::paint::Shader::image(flui_painting::paint::ImageShader::from_image(
        texel, repeat, repeat,
    ));
    let program = flui_painting::paint::FragmentProgram::try_new(
        "red",
        "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(1.0, 0.0, 0.0, 1.0);
        }",
        0,
    )
    .expect("a valid program");
    painter.begin_frame().expect("the filled frame begins");
    for (left, shader) in [
        (0.0, image),
        (
            16.0,
            flui_painting::paint::Shader::fragment(program.shader()),
        ),
    ] {
        painter.draw_rect(
            Rect::from_xywh(left, 0.0, 16.0, 32.0),
            &Paint::fill(Color::WHITE).with_shader(shader),
        );
    }
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("the fills encode with two uniforms");
    painter
        .submit_encoder(encoder)
        .expect("the filled frame submits");
    painter.finish_frame();
    let frame = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    assert_eq!(
        [8, 24].map(|x| pixel_at(&frame, 32, x, 16)),
        [[0, 0, 255, 255], [255, 0, 0, 255]],
        "a fill by an image, then one by a program"
    );
}

/// Binary bounds coverage needs no readable destination: fixed-function
/// Porter-Duff blending writes the inside and discards the outside mask.
fn view_only_hard_group_blends() {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let mut failed = Vec::new();
    for (mode, inside) in [
        (BlendMode::Clear, [0, 0, 0, 0]),
        (BlendMode::Src, [128, 0, 0, 128]),
        (BlendMode::DstIn, [0, 0, 128, 128]),
    ] {
        // render_to_rgba intentionally passes only a TextureView, never the
        // destination Texture required by a backdrop-read composite.
        let rgba = render_to_rgba(&device, &queue, 32, wgpu::Color::BLUE, |painter| {
            painter.save_layer(
                Some(Rect::from_xywh(8.0, 8.0, 16.0, 16.0)),
                &Paint::fill(Color::WHITE).with_blend_mode(mode),
            );
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                &Paint::fill(Color::rgba(255, 0, 0, 128)).with_anti_alias(false),
            );
            painter.restore_layer();
        });
        let actual = pixel_at(&rgba, 32, 16, 16);
        let outside = pixel_at(&rgba, 32, 4, 16);
        if actual.iter().zip(inside).any(|(&a, b)| a.abs_diff(b) > 1) || outside != [0, 0, 255, 255]
        {
            failed.push(format!("{mode:?}: inside {actual:?}, outside {outside:?}"));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

fn limited_mrt_coverage_refusal_recovers() {
    use flui_painting::{paint::BlendMode, paint::Clip, paint::Paint, styling::Color};
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        force_fallback_adapter: false,
        compatible_surface: None,
        apply_limit_buckets: false,
    }))
    .expect("GPU test adapter");
    let limits = wgpu::Limits {
        max_color_attachments: 1,
        ..wgpu::Limits::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("One color attachment device"),
        required_limits: limits,
        ..wgpu::DeviceDescriptor::default()
    }))
    .expect("custom device with legal uniform count");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let (target, view) = crate::tests::support::create_target(
        &device,
        "limited uniform recovery",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    for color in [Color::RED, Color::GREEN] {
        painter.begin_frame().expect("ordinary frame begins");
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(color).with_anti_alias(false),
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        painter
            .render_to_view(&view, &mut encoder)
            .expect("ordinary frame encodes with one attachment");
        painter
            .submit_encoder(encoder)
            .expect("ordinary frame submits");
        painter.finish_frame();
        let frame = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
        let expected = if color == Color::RED {
            [255, 0, 0, 255]
        } else {
            [0, 255, 0, 255]
        };
        assert_eq!(pixel_at(&frame, 32, 16, 16), expected);
        if color == Color::RED {
            painter.begin_frame().expect("clipped frame begins");
            painter.clip_rrect(soft_clip(), Clip::AntiAlias);
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
                &Paint::fill(Color::BLUE)
                    .with_anti_alias(false)
                    .with_blend_mode(BlendMode::Clear),
            );
            let mut failed = crate::device::encoder::FrameEncoder::new(&device, None);
            assert!(
                matches!(
                    painter.render_to_texture(&target, &mut failed),
                    Err(crate::Error::PreparedResourceLimit {
                        requested: 2,
                        limit: 1,
                        ..
                    })
                ),
                "MRT requirement returns typed refusal before wgpu validation"
            );
            drop(failed);
            painter.finish_frame();
            let frame = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
            assert_eq!(
                pixel_at(&frame, 32, 16, 16),
                [255, 0, 0, 255],
                "refused clipped frame preserves prior target"
            );
        }
    }
}

fn invalid_texture_target_recovers() {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("valid multi-mip render target"),
        size: wgpu::Extent3d {
            width: 32,
            height: 32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 2,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: READBACK_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor {
        mip_level_count: Some(1),
        ..wgpu::TextureViewDescriptor::default()
    });
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::RED);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    for (width, usage) in [
        (
            16,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        ),
        (32, wgpu::TextureUsages::RENDER_ATTACHMENT),
    ] {
        let (invalid, _) = crate::tests::support::create_target(
            &device,
            "invalid target",
            width,
            32,
            READBACK_FORMAT,
            usage,
        );
        painter.begin_frame().expect("invalid frame begins");
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(Color::BLUE).with_anti_alias(false),
        );
        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        assert!(matches!(
            painter.render_to_texture(&invalid, &mut encoder),
            Err(crate::Error::InvalidRenderTarget { .. })
        ));
        drop(encoder);
        painter.finish_frame();
        let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
        assert_eq!(pixel_at(&pixels, 32, 16, 16), [255, 0, 0, 255]);
    }
    painter.begin_frame().expect("valid frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("valid target encodes");
    painter
        .submit_encoder(encoder)
        .expect("valid target submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    assert_eq!(pixel_at(&pixels, 32, 16, 16), [0, 255, 0, 255]);
}

fn plugin_fonts_survive_format_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::FormatChanged,
    );
}

fn plugin_fonts_survive_domain_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::DomainReplaced,
    );
}

fn ordinary_fonts_retain_sources_after_replacement() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Ordinary,
        FontsDisplaced::DomainReplaced,
    );
}

fn plugin_fonts_survive_another_windows_ordinary_frame() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Plugin,
        FontsDisplaced::OtherWindow,
    );
}

fn ordinary_fonts_survive_another_windows_plugin_frame() {
    window_keeps_its_font_policy(
        crate::frame::protocol::FontSource::Ordinary,
        FontsDisplaced::OtherWindow,
    );
}

fn horizontal_glyph_bearings_do_not_overflow_before_clipping() {
    extreme_glyph_bearings_do_not_overflow_before_clipping(flui_foundation::geometry::Point::new(
        f64::from(i32::MIN),
        0.0,
    ));
}

fn vertical_glyph_bearings_do_not_overflow_before_clipping() {
    extreme_glyph_bearings_do_not_overflow_before_clipping(flui_foundation::geometry::Point::new(
        0.0,
        f64::from(i32::MIN),
    ));
}

fn extreme_glyph_bearings_do_not_overflow_before_clipping(
    origin: flui_foundation::geometry::Point<f64>,
) {
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::glyphs::FontRasterizer;
    use flui_painting::styling::Color;
    use flui_painting::typography::{TextSpan, TextStyle};
    use flui_painting::{
        Canvas, DrawOp, FontCollection, TextContext, TextPainter, glyphs::GlyphRasterizer,
    };

    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::styled(
            "j",
            TextStyle::new().with_font_size(24.0).with_height(0.0),
        ))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, f64::INFINITY)
        .expect("glyph bearing fixture has valid text geometry");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    let paragraph = list
        .iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("public paint records the paragraph");
    let run = paragraph.runs().next().expect("bundled glyph run");
    let mut rasterizer = FontRasterizer::new();
    let key = rasterizer
        .fonts_mut()
        .prepare_run(&run)
        .expect("face registers");
    let (device, queue) = test_device_and_queue();
    let reference = render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
        painter.draw_paragraph(&paragraph, Point::new(8.0, 24.0), Color::BLACK);
    });
    assert!(
        reference.as_chunks::<4>().0.iter().any(|p| p[0] < 200),
        "visible reference has real glyph ink"
    );
    {
        let glyph = run
            .placed_glyphs(key, (0.0, 0.0), (origin.x, origin.y), 1.0)
            .next()
            .expect("extreme placed origin is admitted");
        let bitmap = rasterizer
            .rasterize(glyph.key)
            .expect("fixture glyph rasterizes");
        assert!(
            i64::from(glyph.x) + i64::from(bitmap.left()) < i64::from(i32::MIN)
                || i64::from(glyph.y) - i64::from(bitmap.top()) < i64::from(i32::MIN),
            "fixture bearing crosses the integer endpoint"
        );
        let actual = render_to_rgba(&device, &queue, 64, wgpu::Color::WHITE, |painter| {
            painter.draw_paragraph(&paragraph, origin, Color::BLACK);
            painter.draw_paragraph(&paragraph, Point::new(8.0, 24.0), Color::BLACK);
        });
        assert_eq!(
            actual, reference,
            "clipped endpoint must preserve the next visible glyph"
        );
    }
}

/// What leaves a window's painter on a font namespace other than the one the
/// window's last frame drew with.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FontsDisplaced {
    FormatChanged,
    DomainReplaced,
    OtherWindow,
}

/// A window whose painter was rebuilt for a new device domain or working
/// format draws its next frame with its own namespace's policy, though the
/// frame asks for no reset. One whose painter another window's frame switched
/// finds its own faces, and a reset drops them: its real atlas, including
/// opaque source retirement.
fn window_keeps_its_font_policy(
    source: crate::frame::protocol::FontSource,
    displaced: FontsDisplaced,
) {
    use flui_painting::glyphs::GlyphRasterizer;
    use flui_painting::glyphs::{FaceKey, FontRasterizer, GlyphKey, SubpixelBin};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Source {
        bytes: Vec<u8>,
        reads: Arc<AtomicUsize>,
        drops: Arc<AtomicUsize>,
    }
    impl AsRef<[u8]> for Source {
        fn as_ref(&self) -> &[u8] {
            self.reads.fetch_add(1, Ordering::Relaxed);
            &self.bytes
        }
    }
    impl Drop for Source {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut frame = crate::frame::protocol::FrameProtocol::new();
    let mut painter = FramePainter::with_domain(Arc::clone(&domain), READBACK_FORMAT, (32, 32));
    frame.select_font_source(&mut painter, source, false);
    let face = FaceKey {
        blob_id: 1,
        index: 0,
    };
    painter
        .glyph_atlas
        .rasterizer_mut()
        .fonts_mut()
        .register_face(face, Arc::new(flui_painting::fonts::MATERIAL_ICONS_REGULAR))
        .expect("old namespace face registers");

    match displaced {
        // A new domain on recovery, or a changed format on the existing
        // domain: `GpuContext` builds the replacement painter, which starts
        // on the ordinary namespace whatever the window's last frame drew.
        FontsDisplaced::DomainReplaced | FontsDisplaced::FormatChanged => {
            let (replacement_domain, format) = if displaced == FontsDisplaced::DomainReplaced {
                (
                    crate::device::domain::DeviceDomain::new(device, queue),
                    READBACK_FORMAT,
                )
            } else {
                (domain, wgpu::TextureFormat::Bgra8Unorm)
            };
            painter = FramePainter::with_domain(replacement_domain, format, (32, 32));
        }
        // Another window of the context draws a scene of the other namespace
        // through the same painter.
        FontsDisplaced::OtherWindow => {
            let other = match source {
                crate::frame::protocol::FontSource::Ordinary => {
                    crate::frame::protocol::FontSource::Plugin
                }
                crate::frame::protocol::FontSource::Plugin => {
                    crate::frame::protocol::FontSource::Ordinary
                }
            };
            crate::frame::protocol::FrameProtocol::new().select_font_source(
                &mut painter,
                other,
                false,
            );
            painter
                .glyph_atlas
                .rasterizer_mut()
                .fonts_mut()
                .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
                .expect("a face key names another face in another namespace");
        }
    }
    // The window's next frame names its namespace with no reset, as a warm
    // plugin frame does: the painter it finds must serve that namespace.
    frame.select_font_source(&mut painter, source, false);
    if displaced == FontsDisplaced::OtherWindow {
        let kept = painter
            .glyph_atlas
            .rasterizer_mut()
            .fonts_mut()
            .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR));
        assert!(kept.is_err(), "the window's faces waited for it");
        // Its scene is loaded anew, with the blob ids of the last one.
        frame.select_font_source(&mut painter, source, true);
    }
    let reads = Arc::new(AtomicUsize::new(0));
    let drops = Arc::new(AtomicUsize::new(0));
    let backing = Arc::new(Source {
        bytes: flui_painting::fonts::ROBOTO_REGULAR.to_vec(),
        reads: Arc::clone(&reads),
        drops: Arc::clone(&drops),
    });
    painter
        .glyph_atlas
        .rasterizer_mut()
        .fonts_mut()
        .register_face(face, backing.clone())
        .expect("replacement namespace admits different bytes under the same face key");
    drop(backing);
    reads.store(0, Ordering::Relaxed);
    let key = GlyphKey::new(face, 36, 18.0, SubpixelBin::Zero);
    let mut reference = FontRasterizer::new();
    reference
        .fonts_mut()
        .register_face(face, Arc::new(flui_painting::fonts::ROBOTO_REGULAR))
        .expect("reference face registers");
    let expected = reference
        .rasterize(key)
        .expect("reference glyph rasterizes");
    assert!(
        expected.width() > 0 && expected.height() > 0,
        "sample glyph has ink"
    );
    let actual = painter
        .glyph_atlas
        .rasterizer_mut()
        .rasterize(key)
        .expect("replacement glyph rasterizes after caller source retirement");
    assert_eq!(actual, expected, "replacement draws the new font");
    let slot = painter
        .glyph_atlas
        .slot(key)
        .expect("replacement atlas uploads the glyph");
    assert_eq!(slot.size, [expected.width(), expected.height()]);
    match source {
        crate::frame::protocol::FontSource::Plugin => {
            assert_eq!(
                drops.load(Ordering::Relaxed),
                1,
                "plugin source retires before painter"
            );
            assert_eq!(
                reads.load(Ordering::Relaxed),
                0,
                "glyph reads use host-owned bytes"
            );
        }
        crate::frame::protocol::FontSource::Ordinary => {
            assert_eq!(
                drops.load(Ordering::Relaxed),
                0,
                "ordinary source retains weak-cache identity"
            );
            assert!(
                reads.load(Ordering::Relaxed) > 0,
                "ordinary glyph reads retained shared source"
            );
        }
    }
    drop(painter);
    assert_eq!(
        drops.load(Ordering::Relaxed),
        1,
        "source is retired exactly once"
    );
}

#[derive(Clone, Copy)]
enum RepeatInput {
    Stall,
    Quota,
    Nonfinite,
}

fn repeat_crop(repeat: flui_painting::paint::ImageRepeat, mode: BlendMode) {
    use flui_painting::paint::{Image, ImageRepeat};
    let (device, queue) = test_device_and_queue();
    let mut bytes = Vec::new();
    for y in 0..4 {
        for x in 0..4 {
            let red = match repeat {
                ImageRepeat::RepeatX => x < 2,
                ImageRepeat::RepeatY => y < 2,
                _ => x < 2 && y < 2,
            };
            bytes.extend_from_slice(if red {
                &[255, 0, 0, 255]
            } else {
                &[0, 0, 255, 255]
            });
        }
    }
    let image = Image::from_rgba8(4, 4, bytes);
    let (width, height, last_x, last_y, full_x, full_y) = match repeat {
        ImageRepeat::RepeatX => (6.0, 4.0, 13, 9, 11, 9),
        ImageRepeat::RepeatY => (4.0, 6.0, 9, 13, 9, 11),
        _ => (6.0, 6.0, 13, 13, 11, 11),
    };
    let (target, view) = crate::tests::support::create_target(
        &device,
        "repeat cropped source",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("repeat crop frame begins");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &flui_painting::paint::Paint::fill(flui_painting::styling::Color::WHITE)
            .with_anti_alias(false),
    );
    painter.draw_image_repeat(
        &image,
        Rect::from_xywh(8.0, 8.0, width, height),
        repeat,
        mode,
    );
    painter.draw_rect(
        Rect::from_xywh(8.0, 8.0, 1.0, 1.0),
        &flui_painting::paint::Paint::fill(flui_painting::styling::Color::GREEN)
            .with_anti_alias(false),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    // Advanced images require the actual readable destination, not a view-only
    // helper which intentionally cannot execute a destination-read shape.
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("repeat crop encodes");
    painter
        .submit_encoder(encoder)
        .expect("repeat crop submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    assert_eq!(
        pixel_at(&pixels, 32, 8, 8),
        [0, 255, 0, 255],
        "following draw stays above repeat"
    );
    assert_eq!(
        pixel_at(&pixels, 32, last_x, last_y),
        [255, 0, 0, 255],
        "terminal tile crops the red source prefix"
    );
    assert_eq!(
        pixel_at(&pixels, 32, full_x, full_y),
        [0, 0, 255, 255],
        "full tile retains its blue source suffix"
    );
    assert_eq!(
        pixel_at(&pixels, 32, 14, 14),
        [255, 255, 255, 255],
        "repeat does not cross its destination"
    );
}

// Adapter startup and GPU readback are outside the recording deadline. This
// lets the old infinite loop fail without attributing a slow adapter to tiling.
fn bounded_repeat_child(name: &str) {
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
    let unique = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    let ready =
        std::env::temp_dir().join(format!("flui-repeat-{}-{unique}.ready", std::process::id()));
    let recorded = ready.with_extension("recorded");
    let mut child = std::process::Command::new(std::env::current_exe().expect("test executable"))
        .arg("--exact")
        .arg("painter::tests::painter_images_and_offscreen_results_read_back_as_specified")
        .arg("--nocapture")
        .env("FLUI_REPEAT_CHILD", name)
        .env("FLUI_REPEAT_READY", &ready)
        .spawn()
        .expect("bounded repeat child starts");
    let mut failure = None;
    for (marker, timeout, phase) in [
        (
            &ready,
            Duration::from_secs(60),
            "adapter and target preparation",
        ),
        (&recorded, Duration::from_secs(5), "repeat recording"),
    ] {
        let deadline = Instant::now() + timeout;
        while !marker.exists() {
            if child.try_wait().expect("repeat child status").is_some() {
                failure = Some(format!("{name}: child exited before {phase}"));
                break;
            }
            if Instant::now() >= deadline {
                failure = Some(format!("{name}: timed out during {phase}"));
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if failure.is_some() {
            break;
        }
    }
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().expect("repeat child status") {
            break Some(status);
        }
        if failure.is_some() || Instant::now() >= deadline {
            child.kill().expect("stop bounded repeat child");
            child.wait().expect("reap bounded repeat child");
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let _ = std::fs::remove_file(ready);
    let _ = std::fs::remove_file(recorded);
    assert!(failure.is_none(), "{failure:?}");
    assert!(
        status.is_some_and(|status| status.success()),
        "{name}: child did not finish successfully"
    );
}

fn repeat_refusal(
    name: &str,
    repeat: flui_painting::paint::ImageRepeat,
    mode: BlendMode,
    input: RepeatInput,
) {
    if std::env::var_os("FLUI_REPEAT_CHILD").is_none() {
        bounded_repeat_child(name);
        return;
    }
    use flui_foundation::geometry::Offset;
    use flui_painting::{paint::Image, paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let (target, view) = crate::tests::support::create_target(
        &device,
        "repeat recovery",
        32,
        32,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    crate::tests::support::clear_target(&device, &queue, &view, wgpu::Color::BLACK);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (32, 32),
    );
    painter.begin_frame().expect("repeat frame begins");
    if matches!(input, RepeatInput::Quota) {
        // Public painter limits cannot select a tiny arena; this admission seam
        // tests the production budget shared by isolated repeat segments.
        *painter.current_segment = crate::record::command_ir::DrawSegment::with_budget(
            crate::record::budget::RecordingBudget::new(0, 0),
        );
    } else {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(Color::BLUE).with_anti_alias(false),
        );
    }
    let image = Image::from_rgba8(1, 1, vec![255, 0, 0, 255]);
    // Two edges advance before the third stalls at 2^53. A silent return after
    // publishing those edges would leak a visible red prefix after rebasing.
    let base = 9_007_199_254_740_990.0;
    let (x, y) = match repeat {
        flui_painting::paint::ImageRepeat::RepeatX => (base, 0.0),
        flui_painting::paint::ImageRepeat::RepeatY => (0.0, base),
        _ => (base, base),
    };
    let dst = match input {
        RepeatInput::Stall => Rect::from_xywh(x, y, 6.0, 6.0),
        RepeatInput::Quota => Rect::from_xywh(0.0, 0.0, 1e300, 1.0),
        RepeatInput::Nonfinite => Rect::from_ltrb(0.0, 0.0, f64::INFINITY, 1.0),
    };
    painter.save();
    if matches!(input, RepeatInput::Stall) {
        painter.translate(Offset::new(-x, -y));
    }
    let ready = std::path::PathBuf::from(
        std::env::var_os("FLUI_REPEAT_READY").expect("child readiness marker"),
    );
    std::fs::write(&ready, b"ready").expect("signal prepared device and target");
    painter.draw_image_repeat(&image, dst, repeat, mode);
    std::fs::write(ready.with_extension("recorded"), b"recorded")
        .expect("signal completed repeat recording");
    painter.restore();
    painter.draw_rect(
        Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    if matches!(input, RepeatInput::Quota) {
        assert!(matches!(
            painter.render_to_view(&view, &mut encoder),
            Err(crate::Error::PreparedResourceLimit { .. })
        ));
        drop(encoder);
        painter.finish_frame();
        let old = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
        assert_eq!(
            pixel_at(&old, 32, 12, 12),
            [0, 0, 0, 255],
            "quota failure preserves target"
        );
        painter.begin_frame().expect("next repeat frame begins");
        painter.draw_rect(
            Rect::from_xywh(8.0, 8.0, 8.0, 8.0),
            &Paint::fill(Color::GREEN).with_anti_alias(false),
        );
        encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    }
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("healthy sibling encodes after omitted repeat or next frame");
    painter
        .submit_encoder(encoder)
        .expect("repeat recovery submits");
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 32, 32);
    let untouched = if matches!(input, RepeatInput::Quota) {
        [0, 0, 0, 255]
    } else {
        [0, 0, 255, 255]
    };
    assert_eq!(
        pixel_at(&pixels, 32, 0, 0),
        untouched,
        "no finite repeat prefix escapes; earlier draw remains"
    );
    assert_eq!(
        pixel_at(&pixels, 32, 12, 12),
        [0, 255, 0, 255],
        "healthy sibling/next frame makes visible progress"
    );
}

fn repeat_x_ordinary_stall() {
    repeat_refusal(
        "repeat x ordinary stall",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::SrcOver,
        RepeatInput::Stall,
    );
}
fn repeat_x_ordinary_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::SrcOver,
    );
}
fn repeat_y_ordinary_stall() {
    repeat_refusal(
        "repeat y ordinary stall",
        flui_painting::paint::ImageRepeat::RepeatY,
        BlendMode::SrcOver,
        RepeatInput::Stall,
    );
}
fn repeat_y_ordinary_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::RepeatY,
        BlendMode::SrcOver,
    );
}
fn repeat_both_ordinary_stall() {
    repeat_refusal(
        "repeat both ordinary stall",
        flui_painting::paint::ImageRepeat::Repeat,
        BlendMode::SrcOver,
        RepeatInput::Stall,
    );
}
fn repeat_both_ordinary_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::Repeat,
        BlendMode::SrcOver,
    );
}
fn repeat_ordinary_quota() {
    repeat_refusal(
        "repeat ordinary quota",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::SrcOver,
        RepeatInput::Quota,
    );
}
fn repeat_ordinary_nonfinite() {
    repeat_refusal(
        "repeat ordinary nonfinite",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::SrcOver,
        RepeatInput::Nonfinite,
    );
}
fn repeat_x_advanced_stall() {
    repeat_refusal(
        "repeat x advanced stall",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::Multiply,
        RepeatInput::Stall,
    );
}
fn repeat_x_advanced_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::Multiply,
    );
}
fn repeat_y_advanced_stall() {
    repeat_refusal(
        "repeat y advanced stall",
        flui_painting::paint::ImageRepeat::RepeatY,
        BlendMode::Multiply,
        RepeatInput::Stall,
    );
}
fn repeat_y_advanced_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::RepeatY,
        BlendMode::Multiply,
    );
}
fn repeat_both_advanced_stall() {
    repeat_refusal(
        "repeat both advanced stall",
        flui_painting::paint::ImageRepeat::Repeat,
        BlendMode::Multiply,
        RepeatInput::Stall,
    );
}
fn repeat_both_advanced_crop() {
    repeat_crop(
        flui_painting::paint::ImageRepeat::Repeat,
        BlendMode::Multiply,
    );
}
fn repeat_advanced_quota() {
    repeat_refusal(
        "repeat advanced quota",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::Multiply,
        RepeatInput::Quota,
    );
}
fn repeat_advanced_nonfinite() {
    repeat_refusal(
        "repeat advanced nonfinite",
        flui_painting::paint::ImageRepeat::RepeatX,
        BlendMode::Multiply,
        RepeatInput::Nonfinite,
    );
}

#[test]
fn painter_vertices_use_effective_colors_for_compositing() {
    let cases: [(&str, fn()); 23] = [
        ("uniform translucent", vertex_alpha::uniform_translucent),
        (
            "Canvas uniform translucent",
            vertex_alpha::canvas_uniform_translucent,
        ),
        ("mixed alpha", vertex_alpha::mixed_alpha),
        ("Canvas mixed alpha", vertex_alpha::canvas_mixed_alpha),
        ("zero alpha", vertex_alpha::zero_alpha),
        ("Canvas zero alpha", vertex_alpha::canvas_zero_alpha),
        ("all opaque", vertex_alpha::all_opaque),
        ("Canvas all opaque", vertex_alpha::canvas_all_opaque),
        (
            "opaque vertex colors under fractional clip",
            vertex_alpha::opaque_vertex_colors_under_fractional_clip,
        ),
        (
            "opaque paint under fractional clip",
            vertex_alpha::opaque_paint_under_fractional_clip,
        ),
        ("paint fallback", vertex_alpha::paint_fallback),
        ("Canvas paint fallback", vertex_alpha::canvas_paint_fallback),
        ("Src", vertex_alpha::src),
        ("Canvas Src", vertex_alpha::canvas_src),
        ("Clear", vertex_alpha::clear),
        ("Canvas Clear", vertex_alpha::canvas_clear),
        ("Plus", vertex_alpha::plus),
        ("Canvas Plus", vertex_alpha::canvas_plus),
        ("Multiply", vertex_alpha::multiply),
        ("Canvas Multiply", vertex_alpha::canvas_multiply),
        ("parent opacity", vertex_alpha::parent_opacity),
        ("Canvas parent opacity", vertex_alpha::canvas_parent_opacity),
        (
            "invalid input keeps sibling",
            vertex_alpha::invalid_input_keeps_sibling,
        ),
    ];
    let mut failures = Vec::new();
    for (name, case) in cases {
        if std::panic::catch_unwind(case).is_err() {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "vertex color rows failed: {failures:?}"
    );
}

#[test]
fn painter_solid_shaders_use_effective_colors_for_compositing() {
    let mut failures = Vec::new();
    for &(name, case) in solid_shader::CASES {
        if std::panic::catch_unwind(case).is_err() {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "Solid shader rows failed: {failures:?}"
    );
}

/// Pooled buffers are of the transient class, which either level of memory
/// pressure releases whole, the buffers the last draw used included.
#[test]
fn pressure_releases_every_free_buffer_at_either_level() {
    use flui_foundation::memory::MemoryPressureLevel;

    const MIB: usize = 1024 * 1024;
    const BUFFER_BYTES: usize = 16 * MIB;
    let payload = vec![0_u8; BUFFER_BYTES];
    for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
        let (device, queue) = test_device_and_queue();
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (64, 64),
        );
        // Four buffers in use at once are four allocations, 64 MiB in all,
        // under the budget, so the end-of-frame pass would keep them.
        painter.begin_draw();
        for _ in 0..4 {
            painter
                .resources
                .buffer_pool_mut()
                .acquire_vertex_buffer(&device, &queue, "trim", &payload);
        }
        painter.resources.buffer_pool_mut().reset();
        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            4 * BUFFER_BYTES
        );

        painter.memory_pass();
        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            4 * BUFFER_BYTES,
            "the end-of-frame pass keeps buffers under the budget"
        );

        painter.reclaim(level);

        assert_eq!(
            painter.resources.buffer_pool_mut().total_capacity_bytes(),
            0,
            "{level:?}"
        );
        assert_eq!(painter.memory_snapshot().transient, 0, "{level:?}");
    }
}

/// Between frames, a moderate release evicts the cache class down to half the
/// budget, the image textures older draws used first, and keeps what the last
/// draw used and the atlas; a critical one evicts every texture and releases
/// the atlas texture, freeing the pixels the cache pinned.
#[test]
fn trim_evicts_image_textures_by_level() {
    use crate::resources::texture_cache::TextureKey;
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::paint::Image;

    // Above the atlas's largest dimension, so standalone textures.
    const SIDE: u32 = 300;
    let standalone =
        |shade: u8| Image::from_rgba8(SIDE, SIDE, vec![shade; (SIDE * SIDE * 4) as usize]);
    let icon = Image::from_rgba8(8, 8, vec![9; 8 * 8 * 4]);
    let hidden_bytes = u64::from(SIDE * SIDE * 4);
    for level in [MemoryPressureLevel::Moderate, MemoryPressureLevel::Critical] {
        let (device, queue) = test_device_and_queue();
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            wgpu::TextureFormat::Rgba8Unorm,
            (64, 64),
        );
        let drawn = standalone(1);
        let hidden = standalone(2);
        painter.begin_draw();
        let cache = painter.resources.texture_cache_mut();
        for image in [&drawn, &hidden, &icon] {
            cache.load_image(image).expect("texture uploads");
        }
        // The last draw drew `drawn` and the icon, not `hidden`.
        painter.begin_draw();
        let cache = painter.resources.texture_cache_mut();
        cache.get(&TextureKey::from_image(&drawn));
        cache.get(&TextureKey::from_image(&icon));
        painter.memory_pass();
        let held = painter.resources.texture_cache_mut().memory_bytes();
        // Half the budget is what the cache class holds less `hidden`, so a
        // moderate release has to evict exactly the oldest entry.
        let cache_class = painter.memory_snapshot().cache;
        painter
            .memory_mut()
            .set_explicit_budget(Some(2 * (cache_class - hidden_bytes)));

        painter.reclaim(level);

        let kept_bytes = if level == MemoryPressureLevel::Moderate {
            held - hidden_bytes
        } else {
            0
        };
        let cache = painter.resources.texture_cache_mut();
        assert_eq!(cache.memory_bytes(), kept_bytes, "{level:?}");
        assert_eq!(
            cache.get(&TextureKey::from_image(&drawn)).is_some(),
            level == MemoryPressureLevel::Moderate,
            "{level:?} keeps a texture on screen only under moderate pressure"
        );
        assert!(
            cache.get(&TextureKey::from_image(&hidden)).is_none(),
            "{level:?} evicts a texture the last frame did not draw"
        );
        assert_eq!(
            cache.has_atlas_texture(),
            level == MemoryPressureLevel::Moderate,
            "{level:?}: the atlas texture is released under critical pressure only"
        );
        if level == MemoryPressureLevel::Critical {
            cache.load_image(&icon).expect("the icon uploads again");
            assert!(
                cache.has_atlas_texture(),
                "the next small atlas image allocates a fresh atlas"
            );
        }
    }
}

/// The painter holds the budget at each chunk boundary across every holder:
/// an image an earlier draw left is evicted as soon as the frame's paths put
/// the whole over the budget, and the paths the frame drew stay, so none is
/// tessellated again. Under a budget only the frame's own entries pass, the
/// frame runs over it and reports by how much.
///
/// Red-check: let `hold_budget` evict only the path cache, and the image is
/// still cached at the end of the recording; let it take the current draw's
/// entries, and the path cache holds fewer than the frame's paths.
#[test]
fn the_chunk_hold_evicts_earlier_draws_across_holders_and_keeps_the_frames_paths() {
    use flui_foundation::{MemoryHolderKind, RenderId, SurfaceGeneration, geometry::Point};
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
    use flui_painting::{
        Canvas,
        paint::{Image, Paint, Path},
        styling::Color,
    };

    const CHUNKS: u32 = 10;
    const PATHS_PER_CHUNK: u32 = 10;
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let record = |painter: &mut FramePainter, owner: &SceneOwner| {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        crate::layers::walk::record_scene(
            owner.current(),
            None,
            crate::record::cache::CachePolicy::Bypass,
            &mut dispatcher,
        )
        .expect("the scene records");
    };
    let scene = |chunks: Vec<flui_painting::DisplayList>| {
        let mut owner = SceneOwner::new();
        {
            let mut writer = owner.writer();
            let mut content = BoundaryContent::builder();
            for (index, picture) in (0_u32..).zip(chunks) {
                content.chunk(Arc::new(Chunk::new(
                    RenderId::new(2),
                    index,
                    writer.next_content_version().expect("a content version"),
                    picture,
                )));
            }
            writer.push(SceneOp::Publish {
                node: writer.current().root(),
                content: Arc::new(content.finish()),
            });
        }
        owner
            .apply(flui_layer::SurfaceKey {
                size: (64, 64),
                generation: SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        owner
    };

    // An earlier draw leaves an image in the texture cache.
    let mut canvas = Canvas::new();
    let image = Image::from_rgba8(300, 300, vec![90; 300 * 300 * 4]);
    canvas.draw_image(
        image,
        flui_foundation::geometry::Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
    );
    let imaged = scene(vec![canvas.finish()]);
    painter.begin_frame().expect("the frame begins");
    record(&mut painter, &imaged);
    painter.finish_frame();
    let before = painter.memory_snapshot();
    let image_bytes = before.holder(MemoryHolderKind::Images);
    assert!(image_bytes > 0, "the image is cached: {before:?}");

    let paths = scene(
        (0..CHUNKS)
            .map(|chunk| {
                let mut canvas = Canvas::new();
                for index in 0..PATHS_PER_CHUNK {
                    // A distinct apex per path, so no two share a cache key.
                    let apex = f64::from(chunk * PATHS_PER_CHUNK + index) * 1e-3;
                    let mut path = Path::new();
                    path.move_to(Point::new(2.0, 2.0));
                    path.line_to(Point::new(40.0 + apex, 6.0));
                    path.line_to(Point::new(14.0, 50.0));
                    path.close();
                    canvas.draw_path(&path, &Paint::stroke(Color::RED, 1.5));
                }
                canvas.finish()
            })
            .collect(),
    );
    let frame_paths = (CHUNKS * PATHS_PER_CHUNK) as usize;
    for (row, budget) in [
        (
            "the image over the budget",
            before.total() - before.transient - image_bytes / 2,
        ),
        ("only the frame's own entries", 0),
    ] {
        painter.memory_mut().set_explicit_budget(None);
        painter.begin_frame().expect("the frame begins");
        if row == "only the frame's own entries" {
            record(&mut painter, &imaged);
        }
        painter.memory_mut().set_explicit_budget(Some(budget));
        record(&mut painter, &paths);
        let held = painter.memory_snapshot();
        assert_eq!(
            painter.batcher.path_cache.len(),
            frame_paths,
            "{row}: every path the frame drew is kept"
        );
        if row == "the image over the budget" {
            assert_eq!(
                held.holder(MemoryHolderKind::Images),
                0,
                "{row}: the earlier draw's image went: {held:?}"
            );
        } else {
            assert!(
                held.holder(MemoryHolderKind::Images) > 0 && held.overrun > 0,
                "{row}: the frame's image stays and the frame runs over: {held:?}"
            );
        }
        painter.finish_frame();
    }
}

/// Ten thousand distinct paths in a hundred chunks: a boundary that cannot
/// meet the budget without the frame's own entries leaves the frame over it,
/// and the frame's report carries the most any boundary held past it.
///
/// Red-check: drop `note_overrun` from `FramePainter::hold_budget`, and the
/// report says the frame fit.
#[test]
fn a_frame_of_ten_thousand_distinct_paths_reports_what_it_held_past_the_budget() {
    use flui_foundation::{RenderId, SurfaceGeneration, geometry::Point};
    use flui_layer::{BoundaryContent, Chunk, SceneOp, SceneOwner};
    use flui_painting::{
        Canvas,
        paint::{Paint, Path},
        styling::Color,
    };

    const CHUNKS: u32 = 100;
    const PATHS_PER_CHUNK: u32 = 100;
    const HEADROOM: u64 = 16 * 1024;
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut content = BoundaryContent::builder();
        for chunk in 0..CHUNKS {
            let mut canvas = Canvas::new();
            for index in 0..PATHS_PER_CHUNK {
                // A distinct apex per path, so no two share a cache key.
                let apex = f64::from(chunk * PATHS_PER_CHUNK + index) * 1e-3;
                let mut path = Path::new();
                path.move_to(Point::new(2.0, 2.0));
                path.line_to(Point::new(40.0 + apex, 6.0));
                path.line_to(Point::new(14.0, 50.0));
                path.close();
                canvas.draw_path(&path, &Paint::stroke(Color::RED, 1.5));
            }
            content.chunk(Arc::new(Chunk::new(
                RenderId::new(2),
                chunk,
                writer.next_content_version().expect("a content version"),
                canvas.finish(),
            )));
        }
        writer.push(SceneOp::Publish {
            node: writer.current().root(),
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(flui_layer::SurfaceKey {
            size: (64, 64),
            generation: SurfaceGeneration::ZERO,
        })
        .expect("the scene applies");

    painter.begin_frame().expect("the frame begins");
    let baseline = painter.memory_snapshot();
    let budget = baseline.cache + baseline.transient + HEADROOM;
    painter.memory_mut().set_explicit_budget(Some(budget));
    let _ = painter.memory_mut().take_held_peak();
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::walk::record_scene(
            owner.current(),
            None,
            crate::record::cache::CachePolicy::Bypass,
            &mut dispatcher,
        )
        .expect("the scene records");
    }
    let (peak, boundaries) = painter.memory_mut().take_held_peak();
    assert_eq!(boundaries, u64::from(CHUNKS), "one boundary per chunk");
    let held = painter.memory_snapshot();
    assert_eq!(
        held.overrun,
        peak.saturating_sub(budget),
        "the most a boundary held past the budget is the frame's overrun: {held:?}"
    );
    assert!(
        held.holder(flui_foundation::MemoryHolderKind::Paths) > 0,
        "the paths were cached, so the hold ran, not idle"
    );
}

/// An image the ledger evicts takes its bind group with it in the same
/// pass, so no binding keeps the evicted texture alive until the next frame
/// that draws an image. The recording that sampled it stays kept, under the
/// same epoch: its splice checks the generations it holds (ADR-0461 §3).
///
/// Red-check: drop the purge from `FramePainter::follow_eviction` and the
/// evicted image's binding stays.
#[test]
fn an_evicted_images_bind_group_does_not_keep_its_texture_alive() {
    use crate::resources::texture_cache::TextureKey;
    use flui_layer::SceneBuilder;
    use flui_painting::{Canvas, paint::Image};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let (target, _view) = crate::tests::support::create_target(
        &device,
        "Evicted Image Target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let standalone = Image::from_rgba8(300, 300, vec![7; 300 * 300 * 4]);
    let icon = Image::from_rgba8(8, 8, vec![9; 8 * 8 * 4]);
    let mut canvas = Canvas::new();
    canvas.draw_image(
        standalone.clone(),
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
    );
    canvas.draw_image(icon.clone(), Rect::from_xywh(32.0, 0.0, 8.0, 8.0), None);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    painter.begin_frame().expect("the frame begins");
    {
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(&mut painter);
        crate::layers::walk::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("the images record");
    }
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_texture(&target, &mut encoder)
        .expect("the images draw");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();
    assert_eq!(
        painter.cached_standalone_bind_group_count(),
        2,
        "one binding per drawn image"
    );

    // The next draw uses neither image, and a budget of nothing evicts both.
    let recorded_at = painter.recording_cache.epoch();
    assert!(recorded_at.is_some(), "the picture's recording is kept");
    painter.begin_draw();
    painter.memory_mut().set_explicit_budget(Some(0));
    painter.memory_pass();
    assert_eq!(
        painter.recording_cache.epoch(),
        recorded_at,
        "an eviction leaves the recording epoch, so other recordings stay"
    );
    let cache = painter.texture_cache_mut();
    assert!(!cache.textures_contains_test(&TextureKey::from_image(&standalone)));
    assert!(!cache.textures_contains_test(&TextureKey::from_image(&icon)));
    assert!(
        !cache.has_atlas_texture(),
        "the atlas page went with its last entry"
    );
    assert_eq!(
        painter.cached_standalone_bind_group_count(),
        0,
        "no binding outlives the texture it binds"
    );
}

/// An image with a range is charged its map's samples and its range's
/// parameters beside its pixels, so the cache's budget sees the map.
#[test]
fn an_image_range_is_charged_to_its_texture_entry() {
    use flui_painting::paint::{
        GainMap, GainMapChannels, GainMapMetadata, GainMapPixels, Image, ImageRange,
    };
    use flui_painting::styling::Color;

    let (device, queue) = crate::tests::support::noop_device_and_queue();
    let mut painter =
        FramePainter::with_shared_device(device, queue, wgpu::TextureFormat::Rgba8Unorm, (64, 64));
    let cache = painter.resources.texture_cache_mut();
    let map = GainMapPixels::try_new(4, 4, GainMapChannels::Three, vec![200; 4 * 4 * 4])
        .expect("a sample a pixel");
    let gain_map = GainMap::try_new(map, GainMapMetadata::new(0.0, 2.0)).expect("in range");
    // The range's parameters are six `Rgba32Float` texels.
    let params = 6 * 16;
    for (what, range, charged) in [
        (
            "a gain map",
            ImageRange::GainMapped(gain_map),
            4 * 4 * 4 + params,
        ),
        ("an HDR range", ImageRange::Hdr, params),
    ] {
        let image = Image::solid_color(8, 8, Color::WHITE)
            .try_with_range(range)
            .expect("the map fits its base");
        let before = cache.memory_bytes();
        let entry = cache
            .load_image_with_options(&image, false)
            .expect("the image uploads");
        assert_eq!(entry.size_bytes, 8 * 8 * 4 + charged, "{what}");
        assert_eq!(cache.memory_bytes() - before, 8 * 8 * 4 + charged, "{what}");
    }
}

#[test]
fn reclaim_critical_releases_glyph_bindings_and_replay_scratch() {
    use flui_foundation::memory::MemoryPressureLevel;
    use flui_painting::{paint::Paint, styling::Color};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    let (target, view) = crate::tests::support::create_target(
        &device,
        "Reclaim Scratch Target",
        64,
        64,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let _ = &target;

    // Render a frame with rects so replay populates its glyph bind group and
    // scratch capacities.
    painter.begin_frame().expect("begin frame");
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::RED),
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    painter
        .render_to_view(&view, &mut encoder)
        .expect("render frame");
    painter.submit_encoder(encoder).expect("submit");
    painter.finish_frame();

    assert!(
        painter.replay.glyph_bindings.is_none(),
        "finish_external_frame must release glyph_bindings so atlas grows/resets drop old VRAM"
    );

    // Simulate retained scratch capacity before Critical reclaim.
    painter.replay.glyph_bindings = Some(painter.glyph_atlas.bindings().clone());
    painter.replay.reserve_scratch_for_test();
    assert!(painter.replay.retained_scratch_capacity() > 0);
    let shader = flui_painting::paint::Shader::simple_linear(
        flui_foundation::geometry::Offset::ZERO,
        flui_foundation::geometry::Offset::new(32.0, 0.0),
        flui_painting::styling::ColorRamp::from([Color::BLACK, Color::WHITE]),
    );
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::RED).with_shader(shader),
    );
    assert!(painter.ramps.bytes() > 0);

    painter.reclaim(MemoryPressureLevel::Critical);

    assert_eq!(painter.ramps.bytes(), 0);

    assert!(
        painter.replay.glyph_bindings.is_none(),
        "Critical reclaim must drop glyph_bindings alongside glyph_atlas.reset()"
    );
    assert_eq!(painter.replay.retained_scratch_capacity(), 0);
}

/// Transient reclaim drops pooled filter transients while keeping the texture
/// cache and LUT cache warm; moderate pressure trims caches down to half the
/// budget (including LUTs), and critical pressure clears both caches.
///
/// Red-check: evict `MemoryClass::Cache` in `FramePainter::release_transient`
/// and the texture cache loses its entry; omit `LutCache` from
/// `ReplayResources::memory_holders` and moderate/critical reclaim leaves LUTs
/// held.
#[cfg(feature = "testing")]
#[test]
fn transient_reclaim_keeps_the_texture_cache_and_trims_luts_moderately() {
    use flui_foundation::{EngineMemory, MemoryHolderKind, memory::MemoryPressureLevel};
    use flui_painting::paint::{ColorLut, Image};

    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        wgpu::TextureFormat::Rgba8Unorm,
        (64, 64),
    );
    // Populate transient pool, texture cache, and LUT cache under the default
    // budget so `begin_frame` does not evict the atlas before `release_transient`.
    let image = Image::from_rgba8(16, 16, vec![200_u8; 16 * 16 * 4]);
    painter.draw_image(
        &image,
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        flui_painting::paint::BlendMode::SrcOver,
    );
    let lut = ColorLut::try_from_1d_rgba8([128_u8; 1024]).expect("valid 1D LUT");
    let _ = painter
        .replay_resources
        .get_or_upload_lut(&device, &queue, &lut);
    painter.hold_frame_textures();

    let held_by = |snapshot: &EngineMemory, kind: MemoryHolderKind| snapshot.holder(kind);

    // Advance the draw tick so cache entries are older than `now` and eligible
    // for LRU eviction on moderate pressure.
    painter.begin_frame().expect("advance draw tick");
    painter.finish_frame();

    // 1. Transient reclaim empties the layer pool while keeping texture cache
    //    and LUT cache entries intact.
    painter.release_transient();
    let after_transient = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_transient, MemoryHolderKind::LayerTextures),
        0,
        "transient reclaim must empty the layer pool"
    );
    assert!(
        held_by(&after_transient, MemoryHolderKind::Images) > 0,
        "transient reclaim must keep the texture cache warm"
    );
    assert!(
        held_by(&after_transient, MemoryHolderKind::ColorLuts) > 0,
        "transient reclaim must keep LUTs before pressure eviction"
    );

    // 2. Moderate reclaim trims caches (including LUTs) down to half the budget.
    painter.memory_mut().set_explicit_budget(Some(1024));
    painter.reclaim(MemoryPressureLevel::Moderate);
    let after_moderate = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_moderate, MemoryHolderKind::ColorLuts),
        0,
        "moderate reclaim must trim older LUT entries when over half budget"
    );

    // 3. Re-upload LUT and confirm critical reclaim empties both caches.
    let _ = painter
        .replay_resources
        .get_or_upload_lut(&device, &queue, &lut);
    painter.reclaim(MemoryPressureLevel::Critical);
    let after_critical = painter.memory_snapshot();
    assert_eq!(
        held_by(&after_critical, MemoryHolderKind::Images),
        0,
        "critical reclaim must clear the texture cache"
    );
    assert_eq!(
        held_by(&after_critical, MemoryHolderKind::ColorLuts),
        0,
        "critical reclaim must clear the LUT cache"
    );
}

/// An arc drawn under a rounded clip names that clip's slot of the segment's
/// clip table, as every other instanced shape does, and one drawn outside it
/// names slot 0; the clipped arc draws inside the clip and not outside it
/// (ADR-0427 §2).
#[test]
fn arc_reads_its_rounded_clip_from_the_table() {
    use flui_foundation::geometry::RRect;
    use flui_painting::{
        paint::{Clip, Paint},
        styling::Color,
    };
    let (device, queue) = test_device_and_queue();
    let mut clip_ids = Vec::new();
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        let disc = Rect::from_xywh(4.0, 4.0, 56.0, 56.0);
        let paint = Paint::fill(Color::RED);
        painter.draw_arc(disc, 0.0, 0.5, true, &paint);
        painter.save();
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(16.0, 16.0, 32.0, 32.0), 8.0),
            Clip::AntiAlias,
        );
        painter.draw_arc(disc, 0.0, std::f32::consts::TAU, true, &paint);
        painter.restore();
        clip_ids = painter.current_arc_clip_ids();
    });
    assert_eq!(clip_ids.len(), 2, "both arcs are instanced: {clip_ids:?}");
    assert_eq!(clip_ids[0], 0, "the unclipped arc names slot 0");
    assert_ne!(clip_ids[1], 0, "the clipped arc names its clip's slot");
    assert_eq!(pixel_at(&pixels, 64, 32, 32), [255, 0, 0, 255]);
    assert_eq!(pixel_at(&pixels, 64, 10, 32), [0, 0, 0, 255]);
}

/// Sixteen full-surface rectangles, each in a segment of its own, under the
/// one clip `clip` installs, on a domain that admits `objects` prepared
/// objects: what the frame encoded and its pixels, or the refusal.
fn segments_under_one_clip(
    clip: impl FnOnce(&mut FramePainter),
    objects: usize,
) -> crate::error::Result<(crate::device::encoder::GpuWork, Vec<u8>)> {
    use flui_painting::{paint::Paint, styling::Color};
    let (device, queue) = test_device_and_queue();
    let domain = crate::device::domain::DeviceDomain::with_limits(
        Arc::clone(&device),
        Arc::clone(&queue),
        crate::device::domain::PreparedIrLimits {
            cost: crate::device::domain::PreparedCost::objects(objects),
            ..Default::default()
        },
    );
    let (target, view) = crate::tests::support::create_target(
        &device,
        "segments under one clip",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    {
        let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
    }
    let mut painter = FramePainter::with_domain(domain, READBACK_FORMAT, (64, 64));
    painter.begin_frame()?;
    clip(&mut painter);
    for _ in 0..16 {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
            &Paint::fill(Color::RED),
        );
        painter.finish_current_segment();
    }
    let rendered = painter.render_to_view_with_load(
        &view,
        wgpu::LoadOp::Clear(wgpu::Color::BLACK),
        &mut encoder,
    );
    let work = encoder.work();
    rendered?;
    painter.submit_encoder(encoder)?;
    painter.finish_frame();
    let pixels = crate::tests::support::readback_bytes(&device, &queue, &target, 64, 64);
    Ok((work, pixels))
}

#[test]
fn degenerate_shapes_draw_no_pixels_and_non_finite_shapes_refuse() {
    use flui_foundation::geometry::Point;
    use flui_painting::{paint::Paint, styling::Color};

    let (device, queue) = test_device_and_queue();
    let fill = Paint::fill(Color::RED);
    let pixels = render_to_rgba(&device, &queue, 64, wgpu::Color::BLACK, |painter| {
        painter.draw_circle(Point::new(32.0, 32.0), 0.0, &fill);
        painter.draw_circle(Point::new(16.0, 16.0), -4.0, &fill);
        painter.draw_oval(Rect::from_xywh(20.0, 20.0, 0.0, 24.0), &fill);
        painter.draw_oval(Rect::from_xywh(20.0, 20.0, 24.0, -2.0), &fill);
        painter.draw_arc(Rect::from_xywh(8.0, 8.0, 48.0, 48.0), 0.0, 0.0, true, &fill);
        painter.draw_arc(Rect::from_xywh(8.0, 8.0, 0.0, 48.0), 0.0, 1.5, true, &fill);
    });
    for y in 0..64 {
        for x in 0..64 {
            assert_eq!(
                pixel_at(&pixels, 64, x, y),
                [0, 0, 0, 255],
                "degenerate shape painted ghost pixel at ({x}, {y})"
            );
        }
    }

    let (_target, view) = crate::tests::support::create_target(
        &device,
        "non-finite shape refusal",
        64,
        64,
        READBACK_FORMAT,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    );
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        READBACK_FORMAT,
        (64, 64),
    );
    for draw_bad in [
        (|p: &mut FramePainter, paint: &Paint| {
            p.draw_circle(Point::new(f64::NAN, 16.0), 8.0, paint);
        }) as fn(&mut FramePainter, &Paint),
        |p, paint| {
            p.draw_oval(Rect::from_xywh(f64::INFINITY, 0.0, 16.0, 16.0), paint);
        },
        |p, paint| {
            p.draw_arc(
                Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
                0.0,
                f32::NAN,
                true,
                paint,
            );
        },
        |p, paint| {
            p.save_layer(None, paint);
            p.draw_circle(Point::new(f64::NAN, 16.0), 8.0, paint);
            p.restore_layer();
        },
        |p, paint| {
            let translucent = Paint::fill(Color::RED.with_opacity(0.5));
            p.save_layer(None, &translucent);
            p.draw_circle(Point::new(f64::NAN, 16.0), 8.0, paint);
            p.restore_layer();
        },
    ] {
        painter.begin_frame().expect("frame begins");
        draw_bad(&mut painter, &fill);
        let mut enc = crate::device::encoder::FrameEncoder::new(&device, None);
        let err = painter.render_to_view(&view, &mut enc);
        assert!(
            matches!(
                err,
                Err(crate::error::Error::InvalidGeometry(
                    crate::error::GeometryError::NonFinite { .. }
                ))
            ),
            "expected NonFinite refusal, got {err:?}"
        );
        drop(enc);
        painter.finish_frame();
    }
}
