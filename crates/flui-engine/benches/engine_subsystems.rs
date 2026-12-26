//! Subsystem benchmarks for `flui-engine` covering areas outside
//! `render_throughput`: `RenderGraph` compile/materialize, `LayerDispatcher` +
//! `RecordingCache` scene walks, clipped ordered replay (`ClipRRect`),
//! `BackdropFilter` blur (single vs grouped), and a mixed heavy UI frame.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use flui_engine::testing::{
    FrameEncoder, FramePainter, measure_warm_render_graph, record_scene_version,
};
use flui_engine::wgpu;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Radius, Rect};
use flui_layer::{BackdropFilterLayer, BackdropGroupKey, Scene, SceneBuilder, TransformLayer};
use flui_painting::paint::{
    BlendMode, Clip, FilterLength, ImageFilter, Paint, Path, Shader, TileMode,
};
use flui_painting::{Canvas, styling::Color};

#[cfg(target_os = "windows")]
const BACKENDS: wgpu::Backends = wgpu::Backends::DX12;
#[cfg(target_os = "macos")]
const BACKENDS: wgpu::Backends = wgpu::Backends::METAL;
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN;

fn noop_device() -> Arc<wgpu::Device> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::NOOP,
        backend_options: wgpu::BackendOptions {
            noop: wgpu::NoopBackendOptions::enabled(),
            ..Default::default()
        },
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
            .expect("noop adapter");
    let (device, _queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("noop device");
    Arc::new(device)
}

fn try_create_gpu() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: BACKENDS,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("engine-subsystems-bench"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                trace: wgpu::Trace::Off,
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await
            .ok()?;
        Some((Arc::new(device), Arc::new(queue)))
    })
}

fn render_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Subsystems Bench Target"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

fn submit_and_wait(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    painter: &mut FramePainter,
    target: &wgpu::Texture,
) {
    let mut enc = FrameEncoder::new(device, None);
    painter
        .render_to_texture(target, &mut enc)
        .expect("encode frame");
    let _ = queue.submit(enc.finish());
    painter.finish_frame();
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
}

/// Pure-CPU `RenderGraph` lowering, DAG compilation, dead-pass culling,
/// transient aliasing, and `TexturePool` materialize/release on NOOP.
fn bench_render_graph(c: &mut Criterion) {
    let device = noop_device();
    let mut group = c.benchmark_group("render_graph");
    measure_warm_render_graph(&device, |step| {
        group.bench_function("warm_lower_compile_materialize", |b| {
            b.iter(|| {
                step();
            });
        });
    });
    group.finish();
}

fn build_layered_scene(layer_count: usize) -> Scene {
    let mut builder = SceneBuilder::new();
    for i in 0..layer_count {
        let row = (i / 8) as f64;
        let col = (i % 8) as f64;
        let x = col * 140.0 + 16.0;
        let y = row * 96.0 + 16.0;
        let clip = RRect::from_rect_circular(Rect::from_xywh(0.0, 0.0, 128.0, 80.0), 10.0);
        builder.push_transform(TransformLayer::at_rest(Matrix4::translation(x, y, 0.0)));
        builder.push_clip_rrect(clip, Clip::AntiAlias);
        let mut canvas = Canvas::new();
        canvas.draw_rrect(
            clip,
            &Paint::fill(Color::rgb(
                ((i * 19) % 255) as u8,
                ((i * 37) % 255) as u8,
                ((i * 73) % 255) as u8,
            )),
        );
        canvas.draw_rect(
            Rect::from_xywh(8.0, 8.0, 112.0, 24.0),
            &Paint::fill(Color::rgba(255, 255, 255, 220)),
        );
        builder.add_picture(canvas.finish());
        builder.pop();
        builder.pop();
    }
    builder.build()
}

/// Measures `LayerDispatcher` + `recorder::record_scene` with `RecordingCache`
/// enabled on a 64-layer scene.
fn bench_compositor_scene_walk(c: &mut Criterion) {
    let Some((device, queue)) = try_create_gpu() else {
        return;
    };
    let mut painter = FramePainter::with_shared_device(
        device,
        queue,
        wgpu::TextureFormat::Rgba8Unorm,
        (1280, 720),
    );
    let scene = build_layered_scene(64);
    painter.begin_frame().expect("warm scene walk");
    record_scene_version(&mut painter, scene.version()).expect("record warm scene");
    painter.finish_frame();

    let mut group = c.benchmark_group("compositor_scene_walk");
    group.bench_function("warm_cached_64_layers", |b| {
        b.iter(|| {
            painter.begin_frame().expect("begin");
            record_scene_version(&mut painter, black_box(scene.version())).expect("record");
            painter.finish_frame();
        });
    });
    group.finish();
}

/// Measures clipped ordered replay: 64 and 256 alternating primitives inside a
/// shared antialiased `ClipRRect`, exercising clip-binding deduplication and
/// mask reuse.
fn bench_clipped_replay(c: &mut Criterion) {
    let Some((device, queue)) = try_create_gpu() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (target, _view) = render_target(&device, 1280, 720, format);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (1280, 720),
    );
    let clip = RRect::from_rect_circular(Rect::from_xywh(32.0, 32.0, 1216.0, 656.0), 20.0);
    let rect_paint = Paint::fill(Color::rgb(64, 140, 230));
    let grad_paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(80.0, 40.0),
        [Color::rgb(240, 80, 90), Color::rgb(90, 120, 240)],
    ));

    let mut group = c.benchmark_group("clipped_replay");
    for count in [64usize, 256] {
        painter.begin_frame().expect("warm");
        painter.save();
        painter.clip_rrect(clip, Clip::AntiAlias);
        for i in 0..count {
            let x = 40.0 + ((i % 16) as f64) * 72.0;
            let y = 40.0 + ((i / 16) as f64) * 36.0;
            let r = Rect::from_xywh(x, y, 64.0, 28.0);
            if i % 2 == 0 {
                painter.draw_rect(r, &rect_paint);
            } else {
                painter.draw_rect(r, &grad_paint);
            }
        }
        painter.restore();
        submit_and_wait(&device, &queue, &mut painter, &target);

        group.bench_function(
            format!("rrect_clip_{count}_alternating_record_encode"),
            |b| {
                b.iter(|| {
                    painter.begin_frame().expect("begin");
                    painter.save();
                    painter.clip_rrect(clip, Clip::AntiAlias);
                    for i in 0..count {
                        let x = 40.0 + ((i % 16) as f64) * 72.0;
                        let y = 40.0 + ((i / 16) as f64) * 36.0;
                        let r = Rect::from_xywh(x, y, 64.0, 28.0);
                        if i % 2 == 0 {
                            painter.draw_rect(black_box(r), black_box(&rect_paint));
                        } else {
                            painter.draw_rect(black_box(r), black_box(&grad_paint));
                        }
                    }
                    painter.restore();
                    submit_and_wait(&device, &queue, &mut painter, &target);
                });
            },
        );
    }
    group.finish();
}

/// Measures single vs grouped `BackdropFilter` Gaussian blur over a background
/// card scene.
fn bench_backdrop_blur(c: &mut Criterion) {
    let Some((device, queue)) = try_create_gpu() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (target, _view) = render_target(&device, 800, 600, format);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (800, 600),
    );

    let build_scene = |grouped: bool| {
        let mut builder = SceneBuilder::new();
        let mut bg = Canvas::new();
        bg.draw_rect(
            Rect::from_xywh(0.0, 0.0, 800.0, 600.0),
            &Paint::fill(Color::rgb(30, 40, 65)),
        );
        for i in 0..16 {
            bg.draw_rect(
                Rect::from_xywh(f64::from(i) * 48.0, 60.0, 40.0, 480.0),
                &Paint::fill(Color::rgb(220, ((i * 15) % 255) as u8, 120)),
            );
        }
        builder.add_picture(bg.finish());

        let filter = ImageFilter::Blur {
            sigma_x: FilterLength::new(8.0),
            sigma_y: FilterLength::new(8.0),
            tile_mode: TileMode::Clamp,
        };
        let group_key = BackdropGroupKey::new();
        for panel in 0..4 {
            let y = 80.0 + f64::from(panel) * 110.0;
            let bounds = Rect::from_xywh(100.0, y, 600.0, 88.0);
            let layer = BackdropFilterLayer::new(filter.clone(), BlendMode::SrcOver, bounds)
                .with_group(grouped.then(|| group_key.clone()));
            builder.push(layer);
            let mut fg = Canvas::new();
            fg.draw_rect(bounds, &Paint::fill(Color::rgba(255, 255, 255, 40)));
            builder.add_picture(fg.finish());
            builder.pop();
        }
        builder.build()
    };

    let ungrouped_scene = build_scene(false);
    let grouped_scene = build_scene(true);

    let mut group = c.benchmark_group("backdrop_blur");
    for (name, scene) in [
        ("four_panels_ungrouped", &ungrouped_scene),
        ("four_panels_grouped", &grouped_scene),
    ] {
        painter.begin_frame().expect("warm");
        record_scene_version(&mut painter, scene.version()).expect("record");
        submit_and_wait(&device, &queue, &mut painter, &target);

        group.bench_function(name, |b| {
            b.iter(|| {
                painter.begin_frame().expect("begin");
                record_scene_version(&mut painter, black_box(scene.version())).expect("record");
                submit_and_wait(&device, &queue, &mut painter, &target);
            });
        });
    }
    group.finish();
}

/// Realistic mixed UI frame: 128 rects, 32 rounded rects, 32 circles, 32
/// linear gradients, and 32 stroked paths routed through `Scene` + `Canvas`.
fn bench_heavy_mixed_frame(c: &mut Criterion) {
    let Some((device, queue)) = try_create_gpu() else {
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let (target, _view) = render_target(&device, 1280, 720, format);
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (1280, 720),
    );
    let rect_paint = Paint::fill(Color::rgb(52, 74, 110));
    let rrect_paint = Paint::fill(Color::rgb(85, 130, 195));
    let circle_paint = Paint::fill(Color::rgb(230, 160, 60));
    let grad_paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(120.0, 48.0),
        [Color::rgb(80, 200, 140), Color::rgb(60, 120, 220)],
    ));
    let stroke_paint = Paint::stroke(Color::rgb(240, 240, 240), 2.0).with_anti_alias(false);
    let mut wave = Path::new();
    wave.move_to(Point::new(0.0, 12.0));
    for s in 1..=16 {
        let x = f64::from(s) * 6.0;
        let y = 12.0 + (f64::from(s) * 0.7).sin() * 8.0;
        wave.line_to(Point::new(x, y));
    }

    let mut canvas = Canvas::new();
    for i in 0..128 {
        let x = ((i % 16) as f64) * 78.0 + 8.0;
        let y = ((i / 16) as f64) * 86.0 + 8.0;
        canvas.draw_rect(Rect::from_xywh(x, y, 70.0, 74.0), &rect_paint);
    }
    for i in 0..32 {
        let x = ((i % 8) as f64) * 156.0 + 16.0;
        let y = ((i / 8) as f64) * 172.0 + 16.0;
        canvas.draw_rrect(
            RRect::from_rect_and_radius(Rect::from_xywh(x, y, 136.0, 56.0), Radius::circular(12.0)),
            &rrect_paint,
        );
        canvas.draw_circle(Point::new(x + 24.0, y + 92.0), 16.0, &circle_paint);
        canvas.draw_rect(Rect::from_xywh(x + 52.0, y + 76.0, 84.0, 32.0), &grad_paint);
        canvas.save();
        canvas.translate(x + 12.0, y + 120.0);
        canvas.draw_path(&wave, &stroke_paint);
        canvas.restore();
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let scene = builder.build();

    painter.begin_frame().expect("warm");
    record_scene_version(&mut painter, scene.version()).expect("record");
    submit_and_wait(&device, &queue, &mut painter, &target);

    let mut group = c.benchmark_group("heavy_mixed_frame");
    group.bench_function("256_mixed_primitives_scene_record", |b| {
        b.iter(|| {
            painter.begin_frame().expect("begin");
            record_scene_version(&mut painter, black_box(scene.version())).expect("record");
            painter.finish_frame();
        });
    });
    group.bench_function("256_mixed_primitives_full_gpu_frame", |b| {
        b.iter(|| {
            painter.begin_frame().expect("begin");
            record_scene_version(&mut painter, black_box(scene.version())).expect("record");
            submit_and_wait(&device, &queue, &mut painter, &target);
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    bench_render_graph,
    bench_compositor_scene_walk,
    bench_clipped_replay,
    bench_backdrop_blur,
    bench_heavy_mixed_frame
);
criterion_main!(benches);
