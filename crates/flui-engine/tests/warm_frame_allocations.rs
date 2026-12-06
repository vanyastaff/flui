//! Warm-frame CPU allocation gates for `FramePainter` recording (50 clipped rects +
//! tessellated stroke + path + gradient + text) and `RenderGraph` compilation +
//! `TransientBindings::materialize`.
//!
//! Note: `wgpu::CommandEncoder` and `Device::create_bind_group` inside `render_to_view`
//! allocate inside `wgpu-core`; FLUI's own warm recording stage and `RenderGraph`
//! scheduler perform zero heap allocations.

#![cfg(feature = "testing")]

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

#[test]
fn warm_rect_gradient_text_record_allocates_nothing() {
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter},
        wgpu,
    };
    use flui_foundation::TextDirection;
    use flui_foundation::geometry::{Offset, Point, RRect, Radius, Rect};
    use flui_painting::parley_text::ParagraphSpec;
    use flui_painting::{
        FontCollection, TextContext,
        paint::{Clip, Paint, Path, Shader},
        styling::Color,
    };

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
            eprintln!("warm_frame_allocations skipped: no GPU adapter ({error})");
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Warm frame allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm frame target"),
        size: wgpu::Extent3d {
            width: 800,
            height: 600,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (800, 600),
    );

    let spans = [("Hello, flui zero-alloc frame!".to_owned(), None)];
    let label = Arc::new(
        TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                default_style: None,
                font_size: 20.0,
                max_width: None,
                min_width: 0.0,
                text_align: flui_painting::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                ellipsis: None,
            })
            .expect("valid text")
            .to_shaped(None),
    );
    let gradient_paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
        Offset::new(0.0, 500.0),
        Offset::new(800.0, 600.0),
        vec![Color::RED, Color::GREEN, Color::BLUE],
    ));
    let stroke_rect_paint = Paint::stroke(Color::rgb(220, 180, 60), 2.0);
    let mut star_path = Path::new();
    star_path.move_to(Point::new(400.0, 120.0));
    star_path.line_to(Point::new(440.0, 220.0));
    star_path.line_to(Point::new(350.0, 160.0));
    star_path.line_to(Point::new(450.0, 160.0));
    star_path.line_to(Point::new(360.0, 220.0));
    star_path.close();
    let path_fill_paint = Paint::fill(Color::rgba(90, 200, 250, 220));
    let clip_box = RRect::from_rect_and_radius(
        Rect::from_xywh(16.0, 16.0, 768.0, 568.0),
        Radius::circular(16.0),
    );

    // Clear startup counters if any before warming.
    let _ = painter.take_pipeline_builds();

    let record_once = |painter: &mut FramePainter| {
        painter.save();
        painter.clip_rrect(clip_box, Clip::AntiAlias);
        painter.clip_rect(Rect::from_xywh(8.0, 8.0, 784.0, 584.0), Clip::HardEdge);
        for i in 0_u32..50 {
            let col = f64::from(i % 10);
            let row = f64::from(i / 10);
            let rect = Rect::from_xywh(col * 80.0, row * 100.0, 70.0, 90.0);
            painter.draw_rect(rect, &Paint::fill(Color::rgb(40, 80, 120)));
        }
        painter.draw_rect(
            Rect::from_xywh(24.0, 24.0, 200.0, 120.0),
            &stroke_rect_paint,
        );
        painter.draw_path(&star_path, &path_fill_paint);
        painter.draw_rect(Rect::from_xywh(0.0, 500.0, 800.0, 100.0), &gradient_paint);
        painter.draw_paragraph(&label, Point::new(10.0, 480.0), Color::WHITE);
        painter.restore();
    };

    // Warm up 2 frames so all arenas, clip pools, path cache, StagingBelt, and glyph atlas settle.
    for _ in 0..2 {
        painter.begin_frame().expect("warmup begin");
        record_once(&mut painter);
        let mut enc = FrameEncoder::new(&device, Some("warmup"));
        painter
            .render_to_view(&view, &mut enc)
            .expect("warmup encode");
        queue.submit([enc.finish()]);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }
    let _ = painter.take_pipeline_builds();

    // Measure ONLY the recording + tessellation + clip-chain path of a warm frame.
    painter.begin_frame().expect("measured begin");
    let before = HeapCounts::now();
    record_once(&mut painter);
    let spent = HeapCounts::now().since(before);
    eprintln!(
        "warm frame recording (50 clipped rects + tessellated stroke + path + gradient + text): {} allocations, {} bytes",
        spent.allocations, spent.allocated_bytes
    );
    assert_eq!(
        spent.allocations, 0,
        "warm frame recording must perform 0 heap allocations, got {} ({} bytes)",
        spent.allocations, spent.allocated_bytes
    );

    let mut enc = FrameEncoder::new(&device, Some("measured"));
    painter
        .render_to_view(&view, &mut enc)
        .expect("measured encode");
    assert_eq!(
        painter.take_pipeline_builds(),
        0,
        "warm frame replay must compile 0 pipelines mid-frame"
    );
    queue.submit([enc.finish()]);
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();

    let rg_spent = flui_engine::testing::measure_warm_render_graph(&device, |step| {
        let before = HeapCounts::now();
        step();
        HeapCounts::now().since(before)
    });
    assert_eq!(
        rg_spent.allocations, 0,
        "warm RenderGraph build + compile + materialize must perform 0 heap allocations, got {} ({} bytes)",
        rg_spent.allocations, rg_spent.allocated_bytes
    );
}
