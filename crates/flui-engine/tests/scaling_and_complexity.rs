//! Scaling, asymptotic complexity (Big-O), heap allocation, and `GpuWork`
//! verification suite for `flui-engine`.
//!
//! Runs in its own integration-test binary so [`CountingAllocator`] measures
//! exact warm-frame heap allocations and byte counts alongside CPU scaling
//! ratios and GPU draw/pass counts across increasing input sizes.

#![cfg(feature = "testing")]

use std::sync::Arc;
use std::time::Instant;

use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_engine::wgpu;
use flui_foundation::geometry::{Point, RRect, Radius, Rect};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::{Clip, Paint, Path},
    styling::Color,
};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

static HEAP_LOCK: flui_foundation::sync::CrossThreadMutex<()> =
    flui_foundation::sync::CrossThreadMutex::new(());

fn try_device_and_queue() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        apply_limit_buckets: false,
        ..Default::default()
    })) {
        Ok(adapter) => adapter,
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set, but no GPU adapter was available: {error}"
            );
            eprintln!("scaling_and_complexity skipped: no GPU adapter ({error})");
            return None;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Scaling complexity test device"),
        ..Default::default()
    }))
    .expect("scaling test device");
    Some((Arc::new(device), Arc::new(queue)))
}

fn create_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Scaling Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

/// Measures a non-overlapping dashboard grid of `N` cards, each drawing a
/// rounded rect and a circle (2*N alternating runs): how the join of its runs
/// and the early-Z pass scale, in warm CPU allocations and in GPU draws.
#[test]
fn dashboard_grid_early_z_scaling_allocs_and_gpu_work() {
    let _guard = HEAP_LOCK.lock();
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_target, view) = create_target(&device, 1920, 1080, format);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (1920, 1080),
    );

    let card_paint = Paint::fill(Color::rgba(60, 90, 140, 230));
    let badge_paint = Paint::fill(Color::rgba(230, 140, 50, 240));
    let mut encode_times_us = Vec::new();

    for cards in [64usize, 256, 512] {
        let mut canvas = Canvas::new();
        for i in 0..cards {
            let col = (i % 32) as f64;
            let row = (i / 32) as f64;
            let x = col * 58.0 + 4.0;
            let y = row * 58.0 + 4.0;
            canvas.draw_rrect(
                RRect::from_rect_and_radius(
                    Rect::from_xywh(x, y, 52.0, 52.0),
                    Radius::circular(8.0),
                ),
                &card_paint,
            );
            canvas.draw_circle(Point::new(x + 26.0, y + 26.0), 12.0, &badge_paint);
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let scene = builder.build();

        // Warm 2 frames so arenas, caches, and pipelines settle.
        for _ in 0..2 {
            painter.begin_frame().expect("warm begin");
            record_scene_version(&mut painter, scene.version()).expect("warm record");
            let mut enc = FrameEncoder::new(&device, None);
            painter
                .render_to_view(&view, &mut enc)
                .expect("warm encode");
            let _ = queue.submit(enc.finish());
            painter.finish_frame();
        }
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        // Measure warm record allocations.
        painter.begin_frame().expect("measure begin");
        let heap_before = HeapCounts::now();
        let rec_t0 = Instant::now();
        record_scene_version(&mut painter, scene.version()).expect("measure record");
        let rec_us = rec_t0.elapsed().as_secs_f64() * 1e6;
        let rec_heap = HeapCounts::now().since(heap_before);

        // Measure CPU encode time + GPU work counters.
        let mut enc = FrameEncoder::new(&device, None);
        let enc_t0 = Instant::now();
        painter
            .render_to_view(&view, &mut enc)
            .expect("measure encode");
        let enc_us = enc_t0.elapsed().as_secs_f64() * 1e6;
        let work = enc.work();
        let _ = queue.submit(enc.finish());
        painter.finish_frame();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        encode_times_us.push((cards, enc_us));
        eprintln!(
            "dashboard_grid(cards={cards}, runs={}): record={rec_us:.1}us (allocs={}, bytes={}), encode={enc_us:.1}us, work={work:?}",
            cards * 2,
            rec_heap.allocations,
            rec_heap.allocated_bytes
        );

        assert_eq!(
            rec_heap.allocations, 0,
            "warm cached dashboard_grid({cards}) record must allocate 0 times"
        );
        assert_eq!(
            work.render_passes, 1,
            "early_z must keep {cards} cards in 1 render pass"
        );
        assert!(
            work.draws <= 4,
            "early_z must batch {} alternating runs into O(1) draws (got {})",
            cards * 2,
            work.draws
        );
    }

    let ratio_4x = encode_times_us[1].1 / encode_times_us[0].1.max(0.001);
    let ratio_2x = encode_times_us[2].1 / encode_times_us[1].1.max(0.001);
    eprintln!(
        "dashboard_grid encode scaling ratios: T(256)/T(64)={ratio_4x:.2}x (O(N)=4x, O(N^2)=16x), T(512)/T(256)={ratio_2x:.2}x (O(N)=2x, O(N^2)=4x)"
    );
}

/// Verifies O(1) clip mask count and O(1) warm record allocations when scaling
/// clipped primitives inside one `ClipRRect` from 16 -> 64 -> 256.
#[test]
fn shared_rrect_clip_scaling_keeps_constant_clip_masks_and_zero_record_allocs() {
    let _guard = HEAP_LOCK.lock();
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_target, view) = create_target(&device, 1280, 720, format);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (1280, 720),
    );
    let clip = RRect::from_rect_circular(Rect::from_xywh(32.0, 32.0, 1216.0, 656.0), 20.0);
    let fill = Paint::fill(Color::rgb(80, 150, 230));

    for count in [16usize, 64, 256] {
        // Warm 2 frames.
        for _ in 0..2 {
            painter.begin_frame().expect("warm");
            painter.save();
            painter.clip_rrect(clip, Clip::AntiAlias);
            for i in 0..count {
                let x = 40.0 + ((i % 16) as f64) * 72.0;
                let y = 40.0 + ((i / 16) as f64) * 36.0;
                painter.draw_rect(Rect::from_xywh(x, y, 64.0, 28.0), &fill);
            }
            painter.restore();
            let mut enc = FrameEncoder::new(&device, None);
            painter.render_to_view(&view, &mut enc).expect("warm");
            let _ = queue.submit(enc.finish());
            painter.finish_frame();
        }
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        painter.begin_frame().expect("measure");
        let heap_before = HeapCounts::now();
        painter.save();
        painter.clip_rrect(clip, Clip::AntiAlias);
        for i in 0..count {
            let x = 40.0 + ((i % 16) as f64) * 72.0;
            let y = 40.0 + ((i / 16) as f64) * 36.0;
            painter.draw_rect(Rect::from_xywh(x, y, 64.0, 28.0), &fill);
        }
        painter.restore();
        let rec_heap = HeapCounts::now().since(heap_before);

        let mut enc = FrameEncoder::new(&device, None);
        painter.render_to_view(&view, &mut enc).expect("encode");
        let work = enc.work();
        let _ = queue.submit(enc.finish());
        painter.finish_frame();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());

        eprintln!(
            "shared_rrect_clip(count={count}): record_allocs={}, record_bytes={}, work={work:?}",
            rec_heap.allocations, rec_heap.allocated_bytes
        );

        assert_eq!(
            rec_heap.allocations, 0,
            "warm clipped rect recording ({count}) must allocate 0 times"
        );
        assert!(
            work.clip_masks <= 1,
            "shared ClipRRect must resolve at most 1 clip mask regardless of draw count (got {})",
            work.clip_masks
        );
    }
}

/// Measures cached path recording allocations across working-set sizes
/// (16 -> 64 -> 128 paths), surfacing arena capacity thrashing above 512 KiB.
#[test]
fn cached_path_working_set_scaling_reports_allocations() {
    let _guard = HEAP_LOCK.lock();
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let mut painter = FramePainter::with_shared_device(device, queue, format, (256, 256));

    let mut path = Path::new();
    for i in 0..128 {
        let angle = f64::from(i) * std::f64::consts::TAU / 128.0;
        let point = Point::new(64.0 + 48.0 * angle.cos(), 64.0 + 48.0 * angle.sin());
        if i == 0 {
            path.move_to(point);
        } else {
            path.line_to(point);
        }
    }
    path.close();
    let paint = Paint::stroke(Color::RED, 2.0).with_shared_edges(true);

    for count in [16usize, 64, 128] {
        for _ in 0..2 {
            painter.begin_frame().expect("warm");
            for _ in 0..count {
                painter.draw_path(&path, &paint);
            }
            painter.finish_frame();
        }
        painter.begin_frame().expect("measure");
        let before = HeapCounts::now();
        let t0 = Instant::now();
        for _ in 0..count {
            painter.draw_path(&path, &paint);
        }
        let elapsed_us = t0.elapsed().as_secs_f64() * 1e6;
        let spent = HeapCounts::now().since(before);
        painter.finish_frame();

        eprintln!(
            "cached_path_scaling(count={count}): time={elapsed_us:.1}us, allocs={}, bytes={}",
            spent.allocations, spent.allocated_bytes
        );
    }
}

/// Verifies that after a multi-frame heavy workload, dropping the painter and
/// draining the GPU frees its retained heap allocations rather than leaking
/// across lifecycles.
#[test]
fn post_workload_teardown_releases_retained_heap_resources() {
    let _guard = HEAP_LOCK.lock();
    assert!(
        CountingAllocator::is_installed(),
        "CountingAllocator must be active in scaling_and_complexity"
    );
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (_target, view) = create_target(&device, 640, 480, format);

    let clip = RRect::from_rect_circular(Rect::from_xywh(16.0, 16.0, 608.0, 448.0), 12.0);
    let fill = Paint::fill(Color::rgb(70, 130, 210));
    let stroke = Paint::stroke(Color::WHITE, 2.0).with_shared_edges(true);
    let mut poly = Path::new();
    poly.move_to(Point::new(20.0, 20.0));
    poly.line_to(Point::new(120.0, 30.0));
    poly.line_to(Point::new(90.0, 110.0));
    poly.close();

    let run_lifecycle = || {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (640, 480),
        );
        for _ in 0..10 {
            painter.begin_frame().expect("begin");
            painter.save();
            painter.clip_rrect(clip, Clip::AntiAlias);
            for i in 0..64 {
                let x = 24.0 + ((i % 8) as f64) * 72.0;
                let y = 24.0 + ((i / 8) as f64) * 52.0;
                painter.draw_rect(Rect::from_xywh(x, y, 60.0, 40.0), &fill);
            }
            painter.draw_path(&poly, &stroke);
            painter.restore();
            let mut enc = FrameEncoder::new(&device, None);
            painter.render_to_view(&view, &mut enc).expect("encode");
            let _ = queue.submit(enc.finish());
            painter.finish_frame();
        }
        drop(painter);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
    };

    // Cycle 1 warms one-time driver/wgpu-core internal tables.
    run_lifecycle();

    // Cycles 2 and 3 measure exact net live bytes retained after full teardown.
    // A real per-lifecycle leak retains retained buffers/caches (hundreds of KiB+);
    // wgpu-core/lavapipe internal slab growth is bounded to a few KiB (< 0.5%).
    let mut cycle_live = [0i64; 2];
    let mut cycle_alloc = [0u64; 2];
    for idx in 0..2 {
        let before = HeapCounts::now();
        run_lifecycle();
        let after = HeapCounts::now().since(before);
        cycle_live[idx] = after.live_bytes as i64;
        cycle_alloc[idx] = after.allocated_bytes;
        eprintln!(
            "post_workload_teardown cycle {}: allocated={} B ({} allocs), net_live={} B",
            idx + 2,
            after.allocated_bytes,
            after.allocations,
            cycle_live[idx]
        );
        assert!(
            after.allocated_bytes > 0,
            "lifecycle must exercise real allocations"
        );
    }
    let max_retained = (cycle_alloc[1] / 200).max(32 * 1024) as i64;
    assert!(
        cycle_live[1] <= max_retained,
        "cycle 3 teardown still retained {} B out of {} B allocated (limit {} B, cycle 2 was {} B): possible per-lifecycle leak",
        cycle_live[1],
        cycle_alloc[1],
        max_retained,
        cycle_live[0]
    );
}
