//! GPU-resident cached path meshes (ADR-0466): upload byte counting,
//! pixel-equal readback under rotation and non-uniform scale, draw ordering,
//! scissor splitting, hairline strokes, gradient exclusion, baked fallback when
//! GPU buffers are gone, scale-crossing non-promotion, and splice-time
//! generation checks.

use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::memory::MemoryPressureLevel;
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{Paint, Path, Shader, TileMode},
    styling::Color,
};

use crate::{
    device::encoder::{FrameEncoder, GpuWork},
    painter::FramePainter,
    tests::support::{readback_pixels, try_test_device_and_queue},
};

const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Regular convex polygon with `sides` vertices centred at `(cx, cy)` with
/// radius `r`. Lyon tessellates a convex N-gon into N vertices and N-2
/// triangles, giving exact control over the vertex count.
fn polygon_path(cx: f64, cy: f64, r: f64, sides: usize) -> Path {
    let mut path = Path::new();
    for i in 0..sides {
        let angle = std::f64::consts::TAU * (i as f64) / (sides as f64);
        let p = Point::new(cx + r * angle.cos(), cy + r * angle.sin());
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    path
}

fn target_texture(device: &wgpu::Device) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("resident path test target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn render_frame(
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    painter: &mut FramePainter,
    texture: &wgpu::Texture,
    record: impl FnOnce(&mut FramePainter),
) -> (GpuWork, Vec<[u8; 4]>) {
    painter.begin_frame().expect("frame begins");
    record(painter);
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = FrameEncoder::new(device, Some("resident path frame"));
    painter
        .render_with_load(
            crate::device::RenderTarget::sampleable(&view, texture),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("frame encodes");
    let work = encoder.work();
    let _ = queue.submit(encoder.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
    let pixels = readback_pixels(device, queue, texture, SIZE, SIZE);
    (work, pixels)
}

fn pixel(pixels: &[[u8; 4]], x: u32, y: u32) -> [u8; 4] {
    pixels[(y * SIZE + x) as usize]
}

/// ADR-0466 Confirmation #1: a 10 000-vertex path drawn on 10 frames under 10
/// translations writes its positions once, on the second frame, and each later
/// frame's `uploaded_bytes` for it is 40 (the `ResidentMeshDraw` instance).
#[test]
fn uploaded_bytes_of_a_resident_path_frame_is_the_instance_only() {
    let Some((device, queue)) = try_test_device_and_queue("resident path uploaded_bytes") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(40.0, 40.0, 24.0, 10_000);
    let paint = Paint::fill(Color::rgb(220, 60, 40)).with_shared_edges(true);

    let mut uploads = Vec::new();
    for frame in 0..10_u32 {
        let dx = f64::from(frame) * 3.0;
        let (work, _) = render_frame(&device, &queue, &mut painter, &texture, |p| {
            p.save();
            p.translate(Offset::new(dx, 2.0));
            p.draw_path(&path, &paint);
            p.restore();
        });
        uploads.push(work.uploaded_bytes);
    }

    assert_eq!(painter.batcher.path_cache.resident_count(), 1);
    // Frame 1 (index 0): baked vertices (10_000 * 32) + indices (~30_000 * 4).
    assert!(
        uploads[0] >= 10_000 * 32,
        "frame 1 must draw baked, got {} bytes",
        uploads[0]
    );
    // Frame 2 (index 1): promotes to GPU (positions 8 B/v + indices 4 B/i) +
    // 40-byte instance, far smaller than frame 1's 32 B/v bake.
    assert!(
        uploads[1] > 40 && uploads[1] < uploads[0],
        "frame 2 uploads resident mesh once + 40-byte instance, got {} vs frame 1 {}",
        uploads[1],
        uploads[0]
    );
    // Frames 3..=10: only the 40-byte `ResidentMeshDraw` instance is uploaded.
    for (idx, &bytes) in uploads[2..].iter().enumerate() {
        assert_eq!(
            bytes,
            40,
            "frame {} must upload only the 40-byte ResidentMeshDraw instance",
            idx + 3
        );
    }
}

/// ADR-0466 Confirmation #2: the path drawn resident and drawn baked read back
/// equal under a rotation and a non-uniform scale.
#[test]
fn resident_and_baked_path_read_back_equal_under_rotation_and_non_uniform_scale() {
    let Some((device, queue)) =
        try_test_device_and_queue("resident vs baked rotation and non-uniform scale")
    else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(0.0, 0.0, 28.0, 300);
    let paint = Paint::fill(Color::rgba(40, 140, 220, 200)).with_shared_edges(true);

    let draw_transformed = |p: &mut FramePainter| {
        p.save();
        p.translate(Offset::new(64.0, 64.0));
        p.rotate(0.43);
        p.scale(1.35, 0.65);
        p.draw_path(&path, &paint);
        p.restore();
    };

    let (work1, baked_pixels) =
        render_frame(&device, &queue, &mut painter, &texture, draw_transformed);
    assert_eq!(painter.batcher.path_cache.resident_count(), 0);
    assert!(work1.multisample_passes > 0);

    let (_work2, _) = render_frame(&device, &queue, &mut painter, &texture, draw_transformed);
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);

    let (work3, resident_pixels) =
        render_frame(&device, &queue, &mut painter, &texture, draw_transformed);
    assert!(work3.multisample_passes > 0);
    assert_eq!(work3.sample_downgrades, 0);
    assert_eq!(
        baked_pixels, resident_pixels,
        "resident path under rotation and non-uniform scale must match baked readback"
    );
}

/// ADR-0466 Confirmation #3a: an evicted entry's draw in a cached recording is
/// refused at splice and the chunk is recorded again.
#[test]
fn an_evicted_resident_mesh_in_a_cached_recording_misses_at_splice() {
    let Some((device, queue)) = try_test_device_and_queue("resident mesh splice eviction") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(64.0, 64.0, 36.0, 300);
    let mut canvas = Canvas::new();
    canvas.draw_path(
        &path,
        &Paint::fill(Color::rgb(60, 190, 90)).with_shared_edges(true),
    );
    let dl = canvas.finish();

    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(dl)));
    let scene = Scene::new(tree);

    let run_scene = |p: &mut FramePainter| {
        p.begin_frame().expect("frame begins");
        let walk = {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(p);
            crate::layers::recorder::record_scene(
                scene.version(),
                None,
                crate::record::cache::CachePolicy::Enabled,
                &mut dispatcher,
            )
            .expect("scene records")
        };
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = FrameEncoder::new(&device, Some("splice test"));
        p.render_with_load(
            crate::device::RenderTarget::sampleable(&view, &texture),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("frame encodes");
        let _ = queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        p.finish_frame();
        let pixels = readback_pixels(&device, &queue, &texture, SIZE, SIZE);
        (walk, pixels)
    };

    // Frames 1..=4: promote path to resident AND admit + hit the recording cache.
    let (_w1, _) = run_scene(&mut painter);
    let (_w2, _) = run_scene(&mut painter);
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);
    let (_w3, _) = run_scene(&mut painter);
    let (w4, pixels_before) = run_scene(&mut painter);
    assert!(
        w4.recording_cache_hits > 0,
        "chunk holding resident mesh should hit the recording cache before eviction"
    );

    // Evict only the path cache (not the recording cache) by reclaiming at
    // Critical on PathCache's holder via direct eviction.
    use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};
    let _ = painter.batcher.path_cache.evict_oldest(
        MemoryClass::Cache,
        DrawTick::from_count(u64::MAX),
        u64::MAX,
    );
    assert_eq!(painter.batcher.path_cache.resident_count(), 0);
    assert!(painter.batcher.path_cache.is_empty());

    // Next frame: the kept recording names an evicted resident mesh generation,
    // so splice must refuse it and re-record the chunk cleanly.
    let (w5, pixels_after) = run_scene(&mut painter);
    assert_eq!(
        w5.recording_cache_hits, 0,
        "stale resident mesh generation must miss at splice"
    );
    assert!(w5.chunks_recorded > 0, "chunk must be recorded again");
    assert_eq!(pixels_before, pixels_after);
}

/// ADR-0466 Confirmation #3b: a mesh re-tessellated every frame by a crossing
/// scale stays baked and never promotes.
#[test]
fn a_mesh_retessellated_every_frame_by_a_crossing_scale_stays_baked() {
    let Some((device, queue)) = try_test_device_and_queue("crossing scale stays baked") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(0.0, 0.0, 20.0, 300);
    let paint = Paint::fill(Color::rgb(200, 120, 40)).with_shared_edges(true);

    let mut scale = 1.0_f32;
    for _ in 0..6 {
        let s = scale;
        let _ = render_frame(&device, &queue, &mut painter, &texture, |p| {
            p.save();
            p.translate(Offset::new(64.0, 64.0));
            p.scale(s, s);
            p.draw_path(&path, &paint);
            p.restore();
        });
        assert_eq!(
            painter.batcher.path_cache.resident_count(),
            0,
            "crossing scale bucket every frame must never promote"
        );
        scale *= 1.25;
    }
}

/// T38 trap 1: baked A, resident P, baked B under `SrcOver` preserve exact
/// painter's order (A underneath P underneath B).
#[test]
fn resident_mesh_keeps_draw_order_between_baked_neighbours() {
    let Some((device, queue)) = try_test_device_and_queue("resident mesh draw order") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    // Small baked paths (< 256 vertices) and one large resident path (>= 256 vertices).
    let baked_a = polygon_path(64.0, 64.0, 48.0, 4);
    let resident_p = polygon_path(64.0, 64.0, 36.0, 300);
    let baked_b = polygon_path(64.0, 64.0, 20.0, 4);

    let draw_all = |p: &mut FramePainter| {
        p.draw_path(&baked_a, &Paint::fill(Color::RED).with_shared_edges(true));
        p.draw_path(
            &resident_p,
            &Paint::fill(Color::GREEN).with_shared_edges(true),
        );
        p.draw_path(&baked_b, &Paint::fill(Color::BLUE).with_shared_edges(true));
    };

    // Warm through frame 3 so `resident_p` is resident while A and B stay baked.
    let (_, _) = render_frame(&device, &queue, &mut painter, &texture, draw_all);
    let (_, _) = render_frame(&device, &queue, &mut painter, &texture, draw_all);
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);
    let (_, pixels) = render_frame(&device, &queue, &mut painter, &texture, draw_all);

    // Centre (64, 64) must be BLUE (baked B on top of resident P).
    assert_eq!(pixel(&pixels, 64, 64), [0, 0, 255, 255]);
    // Ring between B (r=20) and P (r=36): (64 + 28, 64) must be GREEN (resident P on top of baked A).
    assert_eq!(pixel(&pixels, 92, 64), [0, 255, 0, 255]);
    // Outer corner inside A only: (64 + 42, 64) must be RED (baked A).
    assert_eq!(pixel(&pixels, 106, 64), [255, 0, 0, 255]);
}

/// T38 trap 2: consecutive draws of one resident mesh merge into one draw call
/// under matching scissor/clip/pipeline, and stay separate draw calls under
/// different scissors.
#[test]
fn consecutive_resident_draws_under_different_scissors_stay_separate_draws() {
    let Some((device, queue)) = try_test_device_and_queue("resident mesh scissor split") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(32.0, 32.0, 24.0, 300);
    let paint = Paint::fill(Color::rgb(180, 50, 210)).with_shared_edges(true);

    // Promote path to resident.
    for _ in 0..2 {
        let _ = render_frame(&device, &queue, &mut painter, &texture, |p| {
            p.draw_path(&path, &paint);
        });
    }
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);

    // Same scissor: two consecutive draws merge into 1 draw_indexed call.
    let (merged_work, _) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.draw_path(&path, &paint);
        p.save();
        p.translate(Offset::new(48.0, 0.0));
        p.draw_path(&path, &paint);
        p.restore();
    });
    assert_eq!(
        merged_work.draws, 1,
        "consecutive draws of one resident mesh with matching state merge into 1 draw call"
    );
    assert_eq!(
        merged_work.uploaded_bytes, 80,
        "two 40-byte instances upload 80 bytes"
    );

    // Different scissors: must stay 2 separate draw calls, each clipped to its own rect.
    let (split_work, pixels) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.save();
        p.clip_rect(
            Rect::from_xywh(0.0, 0.0, 40.0, 128.0),
            flui_painting::paint::Clip::HardEdge,
        );
        p.draw_path(&path, &paint);
        p.restore();

        p.save();
        p.clip_rect(
            Rect::from_xywh(70.0, 0.0, 58.0, 128.0),
            flui_painting::paint::Clip::HardEdge,
        );
        p.translate(Offset::new(48.0, 0.0));
        p.draw_path(&path, &paint);
        p.restore();
    });
    assert_eq!(
        split_work.draws, 2,
        "different scissors must not merge into one instanced draw"
    );
    // Inside first scissor & first polygon.
    assert_eq!(pixel(&pixels, 32, 32), [180, 50, 210, 255]);
    // Inside second scissor & second polygon (centred at 80, 32).
    assert_eq!(pixel(&pixels, 80, 32), [180, 50, 210, 255]);
    // Gap between scissors (x=55) must remain clear.
    assert_eq!(pixel(&pixels, 55, 32), [0, 0, 0, 0]);
}

/// T38 trap 3: a resident hairline stroke under scale uses
/// `effective_stroke_paint` (width widened to 1 device px, alpha scaled) and
/// reads back equal to the baked frame.
#[test]
fn a_resident_hairline_stroke_matches_the_baked_one_under_scale() {
    let Some((device, queue)) = try_test_device_and_queue("resident hairline stroke") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(0.0, 0.0, 24.0, 300);
    // 0.25 logical px at scale 2.0 -> 0.5 device px hairline.
    let paint = Paint::stroke(Color::rgb(255, 200, 0), 0.25).with_shared_edges(true);

    let draw_hairline = |p: &mut FramePainter| {
        p.save();
        p.translate(Offset::new(64.0, 64.0));
        p.scale(2.0, 2.0);
        p.draw_path(&path, &paint);
        p.restore();
    };

    let (_, baked) = render_frame(&device, &queue, &mut painter, &texture, draw_hairline);
    assert_eq!(painter.batcher.path_cache.resident_count(), 0);
    let (_, _) = render_frame(&device, &queue, &mut painter, &texture, draw_hairline);
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);
    let (_, resident) = render_frame(&device, &queue, &mut painter, &texture, draw_hairline);
    assert_eq!(baked, resident);
}

/// A gradient-filled path that is not drawn as tiles stays baked whatever its
/// vertex count.
#[test]
fn a_gradient_filled_path_stays_baked_whatever_its_size() {
    let Some((device, queue)) = try_test_device_and_queue("gradient path stays baked") else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(64.0, 64.0, 40.0, 600);
    let paint = Paint::fill(Color::WHITE)
        .with_shared_edges(true)
        .with_shader(Shader::linear_gradient(
            Offset::new(20.0, 20.0),
            Offset::new(108.0, 108.0),
            [Color::RED, Color::BLUE],
            TileMode::Clamp,
        ));

    for _ in 0..4 {
        let _ = render_frame(&device, &queue, &mut painter, &texture, |p| {
            p.draw_path(&path, &paint);
        });
    }
    assert_eq!(
        painter.batcher.path_cache.resident_count(),
        0,
        "gradient-filled paths must stay baked regardless of vertex count"
    );
}

/// T38 trap 5: a resident draw whose GPU buffers are gone at flush time draws
/// baked from `CachedPath::vertices` and produces identical pixels.
#[test]
fn a_resident_draw_whose_buffers_are_gone_at_flush_draws_baked() {
    let Some((device, queue)) = try_test_device_and_queue("resident fallback when buffers gone")
    else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let path = polygon_path(64.0, 64.0, 36.0, 300);
    let paint = Paint::fill(Color::rgb(90, 170, 240)).with_shared_edges(true);

    // Promote to resident and capture reference pixels.
    let (_, _) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.draw_path(&path, &paint);
    });
    let (_, expected) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.draw_path(&path, &paint);
    });
    assert_eq!(painter.batcher.path_cache.resident_count(), 1);

    // Record a resident draw, then drop the GPU buffers BEFORE flush!
    painter.begin_frame().expect("frame begins");
    painter.draw_path(&path, &paint);
    painter.batcher.path_cache.drop_gpu_meshes_for_test();
    assert_eq!(painter.batcher.path_cache.resident_count(), 0);

    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut encoder = FrameEncoder::new(&device, Some("fallback flush"));
    painter
        .render_with_load(
            crate::device::RenderTarget::sampleable(&view, &texture),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        )
        .expect("fallback frame encodes");
    let _ = queue.submit(encoder.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
    let fallback_pixels = readback_pixels(&device, &queue, &texture, SIZE, SIZE);

    assert_eq!(
        expected, fallback_pixels,
        "missing GPU buffers at flush must fall back to baked CPU vertices"
    );

    // Critical reclaim drops both CPU and GPU halves cleanly.
    painter.reclaim(MemoryPressureLevel::Critical);
    assert!(painter.batcher.path_cache.is_empty());
}

/// Mid-frame `PathCache` capacity overflow must never evict a resident path
/// already recorded in the current frame: Frame 1 draws a 256-vertex path `P`;
/// Frame 2 draws `P` (promoted to resident) followed by 520 distinct new paths
/// in the same frame; `P` stays live and renders its pixels.
#[test]
fn in_frame_overflow_does_not_evict_a_live_resident_path() {
    let Some((device, queue)) = try_test_device_and_queue("in-frame overflow pins resident path")
    else {
        return;
    };
    let texture = target_texture(&device);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        FORMAT,
        (SIZE, SIZE),
    );
    // Use a 512-entry cache so 520 distinct paths trigger capacity overflow
    // within one frame without inflating test runtime.
    painter.batcher.path_cache = crate::record::path_cache::PathCache::new(512);
    let resident_p = polygon_path(32.0, 32.0, 20.0, 256);
    let paint_p = Paint::fill(Color::RED).with_shared_edges(true);

    // Frame 1: insert P (baked).
    let (_, _) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.draw_path(&resident_p, &paint_p);
    });
    assert_eq!(painter.batcher.path_cache.resident_count(), 0);

    // Frame 2: promote P to resident, then insert 520 distinct new paths
    // (exceeding PathCache's 512-entry capacity) in the same frame.
    let overflow_paint = Paint::fill(Color::BLUE).with_shared_edges(true);
    let (_, pixels) = render_frame(&device, &queue, &mut painter, &texture, |p| {
        p.draw_path(&resident_p, &paint_p);
        for i in 0..520_u32 {
            let x = 70.0 + f64::from(i % 20) * 2.5;
            let y = 10.0 + f64::from(i / 20) * 4.0;
            let mut tri = Path::new();
            tri.move_to(Point::new(x, y));
            tri.line_to(Point::new(x + 2.0, y + 0.5 + f64::from(i) * 1e-4));
            tri.line_to(Point::new(x + 0.5, y + 2.0));
            tri.close();
            p.draw_path(&tri, &overflow_paint);
        }
    });

    assert_eq!(
        painter.batcher.path_cache.len(),
        512,
        "520 distinct paths must overflow the 512-entry test cache"
    );
    assert_eq!(
        painter.batcher.path_cache.resident_count(),
        1,
        "in-frame capacity overflow must not evict P"
    );
    assert_eq!(
        pixel(&pixels, 32, 32),
        [255, 0, 0, 255],
        "P must render its pixels even after 520 distinct paths follow in the same frame"
    );
}

/// A layer's offscreen target covers the resident paths drawn into it: from
/// the frame a path is promoted on, its instance is all the segment holds of
/// it, and a layer sized without it crops the path or drops it.
#[test]
fn a_layer_is_sized_to_the_resident_paths_in_it() {
    let Some((device, queue)) = try_test_device_and_queue("resident path in a layer") else {
        return;
    };
    let texture = target_texture(&device);
    let path = polygon_path(64.0, 64.0, 40.0, 1_000);
    let layers = [
        ("opacity", Layer::from(flui_layer::OpacityLayer::new(0.5))),
        (
            "blur",
            Layer::from(flui_layer::ImageFilterLayer::new(
                flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(
                    2.0,
                )),
            )),
        ),
    ];
    for (name, layer) in layers {
        for beside in [false, true] {
            let mut painter = FramePainter::with_shared_device(
                Arc::clone(&device),
                Arc::clone(&queue),
                FORMAT,
                (SIZE, SIZE),
            );
            let mut canvas = Canvas::new();
            canvas.draw_path(&path, &Paint::fill(Color::RED).with_shared_edges(true));
            if beside {
                canvas.draw_rect(
                    Rect::from_xywh(60.0, 60.0, 8.0, 8.0),
                    &Paint::fill(Color::RED),
                );
            }
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
            let root = tree.root();
            let node = tree.push_child(root, layer.clone());
            tree.push_child(node, Layer::from(PictureLayer::new(canvas.finish())));
            let scene = Scene::new(tree);
            let frames: Vec<Vec<[u8; 4]>> = (0..3)
                .map(|_| {
                    render_frame(&device, &queue, &mut painter, &texture, |p| {
                        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(p);
                        crate::layers::recorder::record_scene(
                            scene.version(),
                            None,
                            crate::record::cache::CachePolicy::Bypass,
                            &mut dispatcher,
                        )
                        .expect("scene records");
                    })
                    .1
                })
                .collect();
            assert_eq!(painter.batcher.path_cache.resident_count(), 1);
            for (x, y) in [(64, 64), (40, 64), (64, 90), (85, 80)] {
                assert_eq!(
                    pixel(&frames[2], x, y),
                    pixel(&frames[0], x, y),
                    "{name}, a rect beside it: {beside}: the resident path at ({x}, {y})"
                );
            }
        }
    }
}
