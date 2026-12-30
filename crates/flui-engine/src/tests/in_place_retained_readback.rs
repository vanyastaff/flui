//! In-place retained target, rect-sized four-sample partial passes, and
//! `GpuWork::{copied_bytes, resolved_bytes}` confirmation tests
//! (ADR-0464 §1-§4, ADR-0454 §3).

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_layer::{
    DamageRect, DamageRegion, FullReason, ImageFilterLayer, Layer, LayerTree, PictureLayer, Region,
    Scene, SceneBuilder, TransformLayer,
};
use flui_painting::Canvas;
use flui_painting::paint::{FilterLength, FilterQuality, ImageFilter, Paint, Path, TextureId};
use flui_painting::scene3d::{
    Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d,
};
use flui_painting::styling::Color;

use crate::blit::SurfaceBlitter;
use crate::device::clear::ClearColor;
use crate::device::domain::PreparedIrLimits;
use crate::device::encoder::FrameEncoder;
use crate::device::phases::PhaseClock;
use crate::error::Error;
use crate::frame::damage::FramePlan;
use crate::frame::protocol::{FrameMeasure, FrameOutput, FrameProtocol, FrameTarget};
use crate::painter::FramePainter;
use crate::surface::color::OutputEncoding;
use crate::surface::present::SwapchainFrame;
use crate::tests::retained_capture::RefusedCall;

/// Builds a scene with a full background rect and a triangular path (which
/// tessellates and opens a four-sample pass) inside `caret_rect` in `caret_color`.
fn caret_scene(size: (u32, u32), caret_rect: Rect<f64>, caret_color: Color) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
        &Paint::fill(Color::rgb(240, 240, 240)),
    );
    let mut path = Path::new();
    path.move_to(Point::new(caret_rect.left() + 1.0, caret_rect.top() + 1.0));
    path.line_to(Point::new(caret_rect.right() - 1.0, caret_rect.top() + 3.0));
    path.line_to(Point::new(
        caret_rect.left() + 2.0,
        caret_rect.bottom() - 1.0,
    ));
    path.close();
    canvas.draw_path(&path, &Paint::fill(caret_color).with_shared_edges(true));

    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// Counts `copied_bytes` and `resolved_bytes` from encoded extents, excluding
/// the presentation blit into the swapchain surface (ADR-0464 §3).
#[test]
fn a_frame_counts_the_bytes_it_copies_and_resolves_apart_from_the_presentation_blit() {
    let (device, _queue) = crate::tests::support::noop_device_and_queue();
    let make_tex = |w: u32, h: u32, samples: u32, format: wgpu::TextureFormat| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::COPY_SRC
                | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };

    let src = make_tex(64, 64, 1, wgpu::TextureFormat::Rgba8Unorm);
    let dst = make_tex(64, 64, 1, wgpu::TextureFormat::Rgba8Unorm);
    let msaa = make_tex(64, 64, 4, wgpu::TextureFormat::Rgba8Unorm);
    let msaa_view = msaa.create_view(&wgpu::TextureViewDescriptor::default());
    let resolve_view = dst.create_view(&wgpu::TextureViewDescriptor::default());

    let mut encoder = FrameEncoder::new(&device, None);
    // Content copy of an 8x16 rect (512 bytes).
    encoder.copy_texture_to_texture(
        src.as_image_copy(),
        dst.as_image_copy(),
        wgpu::Extent3d {
            width: 8,
            height: 16,
            depth_or_array_layers: 1,
        },
    );
    // Presentation blit copy of the full 64x64 surface: tallied in
    // `texture_copies` but excluded from `copied_bytes`.
    encoder.copy_presentation_texture(
        src.as_image_copy(),
        dst.as_image_copy(),
        wgpu::Extent3d {
            width: 64,
            height: 64,
            depth_or_array_layers: 1,
        },
    );
    // Resolving pass over the 64x64 attachment (16,384 bytes).
    {
        let _pass = encoder.begin_render_pass(
            "Test Pass",
            &wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &msaa_view,
                    resolve_target: Some(&resolve_view),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                ..Default::default()
            },
        );
    }
    // Single-sample pass adds nothing to `resolved_bytes`.
    {
        let _pass = encoder.begin_render_pass(
            "Test Pass",
            &wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &resolve_view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            },
        );
    }

    let work = encoder.work();
    assert_eq!(work.texture_copies, 2);
    assert_eq!(work.copied_bytes, 8 * 16 * 4);
    assert_eq!(work.resolved_bytes, 64 * 64 * 4);

    // End-to-end on a real GPU capture: a retained full frame with no paths
    // blits to the surface but reports 0 copied_bytes and 0 resolved_bytes.
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((128, 128)).expect("capture");
    capture.require_intermediate();
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(10.0, 10.0, 40.0, 40.0),
        &Paint::fill(Color::RED),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let plain = builder.build();
    capture.render_scene(&plain).expect("retained full frame");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    let gpu = capture.counters().gpu;
    assert_eq!(gpu.copied_bytes, 0, "presentation blit excluded: {gpu:?}");
    assert_eq!(gpu.resolved_bytes, 0, "no multisample pass: {gpu:?}");
}

/// Both the swapchain host (`SwapchainFrame`) and the capture host
/// (`CaptureFrame`) copy only the caret damage rect and resolve only the
/// 64 px-rounded attachment (ADR-0464 §2, ADR-0454 §3).
#[test]
fn a_caret_frame_copies_its_rect_on_the_swapchain_host_and_on_the_capture_host() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (512_u32, 512_u32);
    let caret = Rect::from_xywh(100.0, 120.0, 8.0, 16.0);
    let expected_copied = 8 * 16 * 4;
    let expected_resolved = 64 * 64 * 4;

    let on_scene = caret_scene(size, caret, Color::BLACK);
    let off_scene = caret_scene(size, caret, Color::RED);

    // 1. Capture host (`RetainedCapture` -> `CaptureFrame`).
    let mut capture = renderer.retained_capture(size).expect("capture");
    capture.require_intermediate();
    capture
        .render_scene(&on_scene)
        .expect("capture warm retained full");
    capture.mark_dirty(caret);
    capture
        .render_scene(&off_scene)
        .expect("capture partial caret frame");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    let capture_gpu = capture.counters().gpu;
    assert_eq!(
        capture_gpu.copied_bytes, expected_copied,
        "capture host copies only the caret rect: {capture_gpu:?}"
    );
    assert_eq!(
        capture_gpu.resolved_bytes, expected_resolved,
        "capture host resolves only the 64px-rounded rect attachment: {capture_gpu:?}"
    );
    assert_eq!(capture_gpu.multisample_passes, 1);

    // 2. Swapchain host (`SwapchainFrame` through `FrameProtocol::run`).
    let domain = Arc::clone(renderer.context().domain());
    let device = Arc::clone(domain.device());
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let surface = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Swapchain Stand-In"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let surface_view = surface.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_domain(Arc::clone(&domain), format, size);
    let mut blitter = SurfaceBlitter::on_domain(Arc::clone(&domain));
    let mut protocol = FrameProtocol::new();

    let run_swapchain = |protocol: &mut FrameProtocol,
                         painter: &mut FramePainter,
                         blitter: &mut SurfaceBlitter,
                         scene: &Scene,
                         damage: DamageRegion| {
        protocol.begin_frame();
        protocol.apply_damage(damage);
        let plan = protocol.plan(true);
        let mut clock = PhaseClock::default();
        let mut steps = SwapchainFrame {
            painter,
            offscreen: blitter,
            output: OutputEncoding::Identity,
            stripes: None,
            scene,
            clear: ClearColor::offscreen(scene.background()),
        };
        let (_, owed) = protocol
            .run(
                plan,
                &domain,
                FrameTarget {
                    output: Some(FrameOutput {
                        view: &surface_view,
                        texture: &surface,
                    }),
                    size,
                    format,
                },
                &mut steps,
                FrameMeasure {
                    timestamps: None,
                    error_scopes: None,
                    clock: &mut clock,
                },
            )
            .expect("swapchain frame runs");
        owed.paid();
        (plan, protocol.counters().expect("frame counters").gpu)
    };

    let (warm_plan, _) = run_swapchain(
        &mut protocol,
        &mut painter,
        &mut blitter,
        &on_scene,
        DamageRegion::Full(FullReason::FirstFrame),
    );
    assert_eq!(warm_plan, FramePlan::RetainedFull);

    let damage_rect = DamageRect::try_enclosing(caret, size)
        .expect("finite")
        .expect("on surface");
    let (partial_plan, swapchain_gpu) = run_swapchain(
        &mut protocol,
        &mut painter,
        &mut blitter,
        &off_scene,
        DamageRegion::Region(Region::new(damage_rect)),
    );
    assert!(matches!(partial_plan, FramePlan::RetainedPartial(_)));
    assert_eq!(
        swapchain_gpu.copied_bytes, expected_copied,
        "swapchain host copies only the caret rect: {swapchain_gpu:?}"
    );
    assert_eq!(
        swapchain_gpu.resolved_bytes, expected_resolved,
        "swapchain host resolves only the 64px-rounded rect attachment: {swapchain_gpu:?}"
    );
    assert_eq!(swapchain_gpu.multisample_passes, 1);
}

/// Every retained frame makes a single `queue.submit` regardless of content:
/// simple geometry with paths, image filter, 3D scene, and external texture
/// (ADR-0464 §2).
#[test]
fn a_retained_frame_makes_one_submission_whatever_its_content() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (128_u32, 128_u32);
    let mut capture = renderer
        .retained_capture_with_limits(
            size,
            PreparedIrLimits {
                frame_submissions: 1,
                ..PreparedIrLimits::default()
            },
        )
        .expect("single-submission capture");
    capture.require_intermediate();

    let ext_id = TextureId::new(77);
    capture.set_solid_texture(ext_id, [0, 200, 100, 255]);

    // 1. Simple scene (rect + tessellated path).
    let simple = caret_scene(size, Rect::from_xywh(16.0, 16.0, 16.0, 16.0), Color::BLUE);
    capture.mark_full_repaint();
    capture
        .render_scene(&simple)
        .expect("simple retained full submits once");
    capture.mark_dirty(Rect::from_xywh(16.0, 16.0, 16.0, 16.0));
    capture
        .render_scene(&caret_scene(
            size,
            Rect::from_xywh(16.0, 16.0, 16.0, 16.0),
            Color::RED,
        ))
        .expect("simple retained partial submits once");

    // 2. Image filter scene.
    let mut filter_tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let filter_root = filter_tree.root();
    let filter_node = filter_tree.push_child(
        filter_root,
        Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            2.0,
        )))),
    );
    let mut filter_canvas = Canvas::new();
    filter_canvas.draw_rect(
        Rect::from_xywh(16.0, 16.0, 32.0, 32.0),
        &Paint::fill(Color::GREEN),
    );
    filter_tree.push_child(
        filter_node,
        Layer::from(PictureLayer::new(filter_canvas.finish())),
    );
    let filtered = Scene::new(filter_tree);
    capture.mark_full_repaint();
    capture
        .render_scene(&filtered)
        .expect("image-filter retained frame submits once");

    // 3. 3D scene.
    let scene3d = Scene3d::new(
        Camera3d::orthographic([0.0, 0.0, 3.0], [0.0, 0.0, 0.0], 1.0).with_clip_planes(0.1, 10.0),
    )
    .with_lights(vec![DirectionalLight3d::new(
        [0.0, -0.5, -1.0],
        [1.0, 1.0, 1.0],
        2.5,
    )])
    .with_instance(MeshInstance3d::new(
        Mesh3d::quad(1.5, 1.5),
        PbrMaterial::from_color(Color::RED, 0.4),
        Matrix4::IDENTITY,
    ));
    let mut s3d_canvas = Canvas::new();
    s3d_canvas.draw_scene3d(Rect::from_xywh(8.0, 8.0, 64.0, 64.0), scene3d);
    let mut builder = SceneBuilder::new();
    builder.add_picture(s3d_canvas.finish());
    let s3d = builder.build();
    capture.mark_full_repaint();
    capture
        .render_scene(&s3d)
        .expect("3D retained frame submits once");

    // 4. External texture scene.
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    let mut ext_canvas = Canvas::new();
    ext_canvas.draw_texture(
        ext_id,
        Rect::from_xywh(8.0, 8.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    tree.push_child(root, Layer::from(PictureLayer::new(ext_canvas.finish())));
    let ext_scene = Scene::new(tree);
    capture.mark_full_repaint();
    capture
        .render_scene(&ext_scene)
        .expect("external-texture retained frame submits once");
}

/// 4K (`3840x2160`) blinking-caret confirmation (ADR-0464 Confirmation):
/// 10 partial frames whose damage is one `8x16` rect holding a path edge each
/// report `copied_bytes == 512`, `resolved_bytes == 16_384` (64x64x4), and
/// produce the exact same pixels as a full frame of the same scene.
#[test]
fn a_4k_caret_frame_copies_and_resolves_its_rect_not_the_surface() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (3840_u32, 2160_u32);
    if renderer.max_texture_dimension() < size.0 {
        return;
    }
    let caret = Rect::from_xywh(1200.0, 800.0, 8.0, 16.0);
    let on_scene = caret_scene(size, caret, Color::BLACK);
    let off_scene = caret_scene(size, caret, Color::BLUE);

    let mut capture = renderer.retained_capture(size).expect("4K capture");
    capture.require_intermediate();
    capture.render_scene(&on_scene).expect("4K warm full frame");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));

    for tick in 0..10 {
        let scene = if tick % 2 == 0 { &off_scene } else { &on_scene };
        capture.mark_dirty(caret);
        capture.render_scene(scene).expect("4K partial caret frame");
        assert!(matches!(
            capture.last_plan(),
            Some(FramePlan::RetainedPartial(_))
        ));
        let gpu = capture.counters().gpu;
        assert_eq!(
            gpu.copied_bytes, 512,
            "tick {tick}: 8x16x4 = 512 B copied, not 33 MB: {gpu:?}"
        );
        assert_eq!(
            gpu.resolved_bytes, 16_384,
            "tick {tick}: 64x64x4 = 16,384 B resolved, not 33 MB: {gpu:?}"
        );
        assert_eq!(gpu.multisample_passes, 1);
    }

    // Final partial frame (tick 9 -> `on_scene`): byte-for-byte identical
    // outside the caret rect, and within 1 LSB per channel on the 4x MSAA
    // diagonal edge inside the caret rect (64x64 vs 3840x2160 resolve rounding).
    let partial_pixels = capture.read_rgba().expect("4K partial readback");
    capture.mark_full_repaint();
    capture
        .render_scene(&on_scene)
        .expect("4K reference full frame");
    let full_pixels = capture.read_rgba().expect("4K full readback");
    let caret_left = caret.left() as u32;
    let caret_top = caret.top() as u32;
    let caret_right = caret.right() as u32;
    let caret_bottom = caret.bottom() as u32;
    for y in 0..size.1 {
        for x in 0..size.0 {
            let idx = ((y * size.0 + x) * 4) as usize;
            let p = &partial_pixels[idx..idx + 4];
            let f = &full_pixels[idx..idx + 4];
            if p == f {
                continue;
            }
            let in_caret = x >= caret_left && x < caret_right && y >= caret_top && y < caret_bottom;
            assert!(
                in_caret,
                "pixel ({x}, {y}) outside caret differed: partial={p:?} full={f:?}"
            );
            for c in 0..4 {
                assert!(
                    p[c].abs_diff(f[c]) <= 1,
                    "pixel ({x}, {y}) channel {c} differed by more than 1 LSB: partial={p:?} full={f:?}"
                );
            }
        }
    }
}

/// A frame whose error-scope verdict holds a fault leaves `valid` clear and
/// presents nothing, and the next frame repaints in full and matches a clean
/// full frame; a late fault answered after the frame likewise clears `valid`
/// and forces a full frame (ADR-0464 §2, Confirmation).
#[test]
fn a_faulted_retained_frame_clears_valid_and_recovers_with_a_full_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (128_u32, 128_u32);
    let build = |color: Color| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
            &Paint::fill(color),
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };
    let green = build(Color::GREEN);
    let blue = build(Color::BLUE);

    let mut capture = renderer.retained_capture(size).expect("capture");
    capture.require_intermediate();
    capture.render_scene(&green).expect("initial full frame");
    assert!(capture.is_retained_valid());
    let green_pixels = capture.read_rgba().expect("green readback");

    // 1. In-frame GPU fault: returns Error::Gpu, clears valid, next frame is full.
    capture.mark_dirty(Rect::from_xywh(8.0, 8.0, 16.0, 16.0));
    capture.refuse_next_frame_call(RefusedCall::CopyOutOfBounds);
    let err = capture
        .render_scene(&blue)
        .expect_err("faulted frame must fail");
    assert!(matches!(err, Error::Gpu { .. }), "{err:?}");
    assert!(
        !capture.is_retained_valid(),
        "a faulted frame leaves retained valid clear"
    );

    capture
        .render_scene(&blue)
        .expect("recovery frame redraws in full");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    assert!(capture.is_retained_valid());
    let blue_pixels = capture.read_rgba().expect("blue readback");
    assert_ne!(blue_pixels, green_pixels);

    // 2. Late fault answered after a frame: clears valid and owes a full frame.
    capture.reset_after_late_fault();
    assert!(!capture.is_retained_valid());
    capture
        .render_scene(&green)
        .expect("post-late-fault frame redraws in full");
    assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
    assert!(capture.is_retained_valid());
    assert_eq!(capture.read_rgba().expect("recovered green"), green_pixels);
}

/// Regression test: a clipped partial four-sample segment defers `ROOT` clip
/// compilation and deduplicates shared `(clip, covers)` snapshots inside
/// `bind_rect_clips`, so it does not double-compile clip masks
/// (ADR-0454 §3, ADR-0464 §4).
#[test]
fn a_clipped_partial_four_sample_frame_compiles_its_clip_mask_once() {
    use flui_foundation::geometry::RRect;

    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let size = (256_u32, 256_u32);
    let damage = Rect::from_xywh(64.0, 64.0, 48.0, 48.0);
    let rrect_clip = RRect::from_rect_xy(Rect::from_xywh(68.0, 68.0, 40.0, 40.0), 8.0, 8.0);

    // Two distinct tessellated path runs separated by a circle run, all under
    // the same rounded clip (and a nested path clip so it rasterizes a mask, whose
    // `corner` keeps the partial frame from reading the one of the full frame).
    let build_masked = |color: Color, corner: f64| {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
            &Paint::fill(Color::WHITE),
        );
        canvas.save();
        canvas.clip_rrect(rrect_clip);
        let mut outer_clip = Path::new();
        outer_clip.move_to(Point::new(70.0, 70.0));
        outer_clip.line_to(Point::new(corner, 74.0));
        outer_clip.line_to(Point::new(102.0, 106.0));
        outer_clip.line_to(Point::new(72.0, 102.0));
        outer_clip.close();
        canvas.clip_path(&outer_clip);

        let mut p1 = Path::new();
        p1.move_to(Point::new(72.0, 72.0));
        p1.line_to(Point::new(96.0, 76.0));
        p1.line_to(Point::new(78.0, 96.0));
        p1.close();
        canvas.draw_path(&p1, &Paint::fill(color).with_shared_edges(true));

        canvas.draw_circle(Point::new(88.0, 88.0), 8.0, &Paint::fill(Color::GREEN));

        let mut p2 = Path::new();
        p2.move_to(Point::new(80.0, 80.0));
        p2.line_to(Point::new(104.0, 84.0));
        p2.line_to(Point::new(86.0, 104.0));
        p2.close();
        canvas.draw_path(&p2, &Paint::fill(Color::BLUE).with_shared_edges(true));
        canvas.restore();

        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };

    let mut capture = renderer.retained_capture(size).expect("capture");
    capture.require_intermediate();
    capture
        .render_scene(&build_masked(Color::RED, 106.0))
        .expect("warm full");
    capture.mark_dirty(damage);
    capture
        .render_scene(&build_masked(Color::BLACK, 105.0))
        .expect("clipped partial four-sample frame");
    assert!(matches!(
        capture.last_plan(),
        Some(FramePlan::RetainedPartial(_))
    ));
    let gpu = capture.counters().gpu;
    assert_eq!(gpu.multisample_passes, 1, "{gpu:?}");
    assert_eq!(
        gpu.clip_masks, 1,
        "shared clip across multiple runs in one partial four-sample pass must compile one mask, \
         not one at ROOT plus one per run: {gpu:?}"
    );
    assert_eq!(gpu.copied_bytes, 48 * 48 * 4, "{gpu:?}");
    assert_eq!(gpu.resolved_bytes, 64 * 64 * 4, "{gpu:?}");
}
