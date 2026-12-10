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

static HEAP_LOCK: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

#[test]
fn warm_rect_gradient_text_record_allocates_nothing() {
    let _guard = HEAP_LOCK.lock();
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
        painter.draw_shadow(&star_path, Color::BLACK, 6.0);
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
        queue.submit(enc.finish());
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
    queue.submit(enc.finish());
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

#[test]
fn warm_retained_boundary_repaint_and_scene3d_record_allocate_nothing() {
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter, record_scene_version},
        wgpu,
    };
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_foundation::{RenderId, SurfaceGeneration};
    use flui_layer::{
        ClipRectLayer, Effect, OpacityLayer, SceneOp, SceneOwner, SurfaceKey, TransformLayer,
    };
    use flui_painting::{
        Canvas, DisplayList,
        paint::{Clip, Paint},
        scene3d::{Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
        styling::Color,
    };

    let _guard = HEAP_LOCK.lock();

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
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Warm boundary and Scene3d allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm boundary target"),
        size: wgpu::Extent3d {
            width: 512,
            height: 512,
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
        (512, 512),
    );

    // Scenario 1: warm repaint of a retained boundary holding effects and 24 chunks (> 16,
    // exercising `ChunkBlocks` reuse, spare `BoundaryContent`/`Chunk` recycling, and walk).
    let surface = SurfaceKey {
        size: (512, 512),
        generation: SurfaceGeneration::ZERO,
    };
    let mut owner = SceneOwner::new();
    let boundary = {
        let mut writer = owner.writer();
        let node = writer.mint_node();
        let mut root_content = writer.content_builder();
        root_content.slot(node);
        let root_id = writer.current().root();
        writer.push(SceneOp::Publish {
            node: root_id,
            content: root_content.finish_shared(),
        });
        let mut child = writer.content_builder();
        let mut list = DisplayList::new();
        let mut canvas = Canvas::new();
        for idx in 0_u32..24 {
            canvas.record_into(list);
            canvas.draw_rect(
                Rect::from_xywh(f64::from(idx * 8), 8.0, 6.0, 6.0),
                &Paint::fill(Color::RED),
            );
            list = canvas.take_recording();
            let cv = writer.next_content_version().expect("version");
            child.chunk(writer.chunk(RenderId::new(100 + idx as usize), 0, cv, &mut list));
        }
        writer.push(SceneOp::Publish {
            node,
            content: child.finish_shared(),
        });
        node
    };
    let initial = owner.apply(surface).expect("initial apply");
    owner.restock(initial.released.reclaim());
    let ack_init = owner.completed(Some(initial.id));
    owner.restock(ack_init.reclaim());

    let mut list_buf = DisplayList::new();
    let mut canvas_buf = Canvas::new();
    let mut repaint_boundary = |owner: &mut SceneOwner, tick: u8| {
        let applied = {
            let mut writer = owner.writer();
            let mut builder = writer.content_builder();
            builder.push_effect(
                Effect::from(ClipRectLayer::new(
                    Rect::from_xywh(0.0, 0.0, 400.0, 400.0),
                    Clip::HardEdge,
                )),
                RenderId::new(10),
                0,
            );
            builder.push_effect(Effect::from(OpacityLayer::new(0.95)), RenderId::new(11), 0);
            builder.push_effect(
                Effect::from(TransformLayer::at_rest(Matrix4::translation(4.0, 4.0, 0.0))),
                RenderId::new(12),
                0,
            );
            let fill_color =
                [Color::rgb(40, 120, 200), Color::rgb(200, 120, 40)][usize::from(tick % 2)];
            for idx in 0_u32..24 {
                canvas_buf.record_into(std::mem::take(&mut list_buf));
                canvas_buf.draw_rect(
                    Rect::from_xywh(f64::from(idx * 8) + f64::from(tick), 8.0, 6.0, 6.0),
                    &Paint::fill(fill_color),
                );
                list_buf = canvas_buf.take_recording();
                let cv = writer.next_content_version().expect("version");
                builder.chunk(writer.chunk(
                    RenderId::new(100 + idx as usize),
                    0,
                    cv,
                    &mut list_buf,
                ));
            }
            builder.pop_effect();
            builder.pop_effect();
            builder.pop_effect();
            writer.push(SceneOp::Publish {
                node: boundary,
                content: builder.finish_shared(),
            });
            owner.apply(surface).expect("repaint apply")
        };
        owner.restock(applied.released.reclaim());
        let completed = owner.completed(Some(applied.id));
        owner.restock(completed.reclaim());
    };

    // Warm 3 frames so spare pools and painter segment arenas reach steady state.
    for tick in 1_u8..=3 {
        repaint_boundary(&mut owner, tick);
        painter.begin_frame().expect("warmup begin");
        record_scene_version(&mut painter, owner.current()).expect("warmup record");
        let mut enc = FrameEncoder::new(&device, Some("warmup boundary"));
        painter.render_to_view(&view, &mut enc).expect("encode");
        queue.submit(enc.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    let before_repaint = HeapCounts::now();
    repaint_boundary(&mut owner, 4);
    let repaint_spent = HeapCounts::now().since(before_repaint);
    assert_eq!(
        repaint_spent.allocations, 0,
        "warm retained boundary repaint (effects + 24 chunks) must perform 0 heap allocations, got {} ({} bytes)",
        repaint_spent.allocations, repaint_spent.allocated_bytes
    );

    // Scenario 2: warm `Scene3d` CPU-prep recording (PBR mesh + live 2D surface texture).
    let mut panel_canvas = Canvas::new();
    panel_canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
        &Paint::fill(Color::rgb(40, 180, 240)),
    );
    let panel_dl = Arc::new(panel_canvas.finish());
    let panel_mat = PbrMaterial::default()
        .roughness(0.7)
        .try_live_2d_surface(panel_dl, 64, 64, Color::WHITE)
        .expect("valid surface depth");
    let cam = Camera3d::perspective([0.0, 0.5, 2.5], [0.0, 0.0, 0.0], 45.0_f64.to_radians());
    let sun = DirectionalLight3d::new([-0.3, -0.8, -0.5], [1.0, 1.0, 1.0], 3.0);
    let scene3d = Scene3d::new(cam)
        .with_lights(vec![sun])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.2, 1.2),
            panel_mat,
            Matrix4::IDENTITY,
        ));
    let mut s3d_canvas = Canvas::new();
    s3d_canvas.draw_scene3d(Rect::from_xywh(16.0, 16.0, 256.0, 256.0), scene3d);
    let mut s3d_builder = flui_layer::SceneBuilder::new();
    s3d_builder.add_picture(s3d_canvas.finish());
    let s3d_scene = s3d_builder.build();

    for _ in 0..2 {
        painter.begin_frame().expect("warmup 3d begin");
        record_scene_version(&mut painter, s3d_scene.version()).expect("warmup 3d record");
        let mut enc = FrameEncoder::new(&device, Some("warmup 3d"));
        painter.render_to_view(&view, &mut enc).expect("encode 3d");
        queue.submit(enc.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    painter.begin_frame().expect("measured 3d begin");
    let before_3d = HeapCounts::now();
    record_scene_version(&mut painter, s3d_scene.version()).expect("measured 3d record");
    let spent_3d = HeapCounts::now().since(before_3d);
    assert_eq!(
        spent_3d.allocations, 0,
        "warm Scene3d recording must perform 0 heap allocations, got {} ({} bytes)",
        spent_3d.allocations, spent_3d.allocated_bytes
    );
    let mut enc = FrameEncoder::new(&device, Some("measured 3d"));
    painter.render_to_view(&view, &mut enc).expect("encode 3d");
    queue.submit(enc.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
}

/// A warm frame's encode of a thousand identical cubes allocates exactly
/// what the encode of one cube allocates, and the same from frame to frame:
/// the scene's batching, its region of the frame buffer and its kept bind
/// groups ask nothing of the heap per instance, and nothing FLUI keeps grows
/// between frames. What both frames allocate is wgpu's command recording
/// (about seventy allocations on lavapipe); an allocation FLUI made once per
/// frame whatever the instance count would hide in that constant, so this
/// test holds no absolute zero for the scene's preparation, only none per
/// instance and none that grows (ADR-0434).
///
/// Red-check: copy each instance's bytes through `to_vec()` before writing
/// them into the region in `prepare_scene3d` and the thousand-cube frame
/// allocates a thousand times more than the one-cube frame.
#[test]
fn a_warm_instanced_scene3d_encode_allocates_what_one_instance_allocates() {
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter, record_scene_version},
        wgpu,
    };
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_painting::{
        Canvas,
        scene3d::{
            Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, PointLight3d,
            Scene3d, SpotLight3d,
        },
        styling::Color,
    };

    let _guard = HEAP_LOCK.lock();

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
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Instanced Scene3d allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Instanced Scene3d target"),
        size: wgpu::Extent3d {
            width: 256,
            height: 256,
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

    let cubes = |count: usize| {
        let camera = Camera3d::perspective([0.0, 3.0, 4.0], [0.0, 0.0, 0.0], 50.0_f64.to_radians());
        let sun = DirectionalLight3d::new([-0.3, -0.9, -0.3], [1.0, 1.0, 1.0], 3.0).shadows(true);
        let cube = Mesh3d::cube(0.04);
        let material = PbrMaterial::from_color(Color::rgb(200, 140, 60), 0.5);
        // Point and spot lights take their uniform slots without a heap
        // allocation of their own.
        let mut scene = Scene3d::new(camera)
            .with_lights(vec![sun])
            .punctual_light(PointLight3d::new([0.0, 0.6, 0.0], [1.0, 0.9, 0.8], 0.8))
            .punctual_light(SpotLight3d::new(
                [0.5, 1.0, 0.5],
                [0.0, -1.0, 0.0],
                [1.0; 3],
                2.0,
            ));
        for index in 0..count {
            #[expect(
                clippy::cast_precision_loss,
                reason = "a grid index far below f64's integer range"
            )]
            let (x, z) = (
                (index % 40) as f64 * 0.06 - 1.2,
                (index / 40) as f64 * 0.06 - 0.75,
            );
            scene = scene.with_instance(MeshInstance3d::new(
                cube.clone(),
                material.clone(),
                Matrix4::translation(x, 0.0, z),
            ));
        }
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(Rect::from_xywh(0.0, 0.0, 256.0, 256.0), scene);
        let mut builder = flui_layer::SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    };

    // The heap counts of the encode of each of four frames of `scene`.
    let encode_allocations = |scene: &flui_layer::Scene| {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            (256, 256),
        );
        // In place, so the counts hold no encode worker thread's scheduling.
        painter.set_parallel_encoding(false);
        let mut counts = [0_u64; 4];
        for count in &mut counts {
            painter.begin_frame().expect("frame begins");
            record_scene_version(&mut painter, scene.version()).expect("scene records");
            let mut encoder = FrameEncoder::new(&device, Some("instanced allocation frame"));
            let before = HeapCounts::now();
            painter
                .render_to_view(&view, &mut encoder)
                .expect("frame encodes");
            *count = HeapCounts::now().since(before).allocations;
            queue.submit(encoder.finish());
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            painter.finish_frame();
        }
        counts
    };

    let thousand = encode_allocations(&cubes(1000));
    let one = encode_allocations(&cubes(1));
    eprintln!("encode allocations per frame: 1000 cubes {thousand:?}, 1 cube {one:?}");
    assert_eq!(
        thousand[2..],
        one[2..],
        "a warm frame of a thousand cubes allocates what a warm frame of one allocates"
    );
    assert_eq!(
        thousand[2], thousand[3],
        "a warm frame allocates what the frame before it allocated"
    );
}
