//! Warm-frame CPU allocation gates for `FramePainter` recording (50 clipped rects +
//! tessellated stroke + path + gradient + text, and a frame whose clips overflow one
//! segment's clip table) and `RenderGraph` compilation + `TransientBindings::materialize`.
//!
//! Note: `wgpu::CommandEncoder` and `Device::create_bind_group` inside `render_to_view`
//! allocate inside `wgpu-core`; FLUI's own warm recording stage and `RenderGraph`
//! scheduler perform zero heap allocations.

#![cfg(feature = "testing")]

use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

static HEAP_LOCK: flui_foundation::sync::CrossThreadMutex<()> =
    flui_foundation::sync::CrossThreadMutex::new(());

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
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (800, 600),
    );

    let spans = [("Hello, flui zero-alloc frame!".into(), None)];
    let label = Arc::new(
        TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec::new(&spans, 20.0, TextDirection::Ltr))
            .expect("valid text")
            .to_shaped(),
    );
    let gradient_paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
        Offset::new(0.0, 500.0),
        Offset::new(800.0, 600.0),
        [Color::RED, Color::GREEN, Color::BLUE],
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

    // A frame's scope opens the device's error window and closes it: two
    // uncontended locks, no allocation on a frame without a fault.
    let window = flui_engine::testing::measure_frame_error_window(&painter, |step| {
        let before = HeapCounts::now();
        step();
        HeapCounts::now().since(before)
    });
    assert_eq!(
        window.allocations, 0,
        "a frame's error window allocates nothing when no fault is raised: {window:?}"
    );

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
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (512, 512),
    );

    // Scenario 1: warm repaint of a retained boundary holding effects and 24 chunks (> 16,
    // exercising the reuse of its blocks of siblings, spare `BoundaryContent`/`Chunk` recycling,
    // and walk).
    let surface = SurfaceKey::new((512, 512), SurfaceGeneration::ZERO);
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
/// them into the region in `fill_region` and the thousand-cube frame
/// allocates a thousand times more than the one-cube frame.
/// ```diff
/// src/replay/scene3d/instances.rs
/// -        region[start(position)..start(position + 1)].copy_from_slice(bytes_of(&instance));
/// +        region[start(position)..start(position + 1)].copy_from_slice(&bytes_of(&instance).to_vec());
/// ```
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
    let format = wgpu::TextureFormat::Rgba8Unorm;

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

    // The heap counts of the encode of each of four frames of `scene`. Each run
    // gets an isolated device so deferred tombstones and descriptor-pool bucket
    // growth from the first painter's teardown never shift the second run's counts.
    let encode_allocations = |scene: &flui_layer::Scene| {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("Instanced Scene3d allocation test"),
            ..Default::default()
        }))
        .expect("allocation test device");
        let device = Arc::new(device);
        let queue = Arc::new(queue);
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
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&wgpu::TextureViewDescriptor::default());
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
        drop(painter);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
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

/// A tick of a tracked scene asks nothing of the heap (ADR-0439 §3): the executor reads the
/// clock, finds the cadence's newest tick and hands the retained scene to the backend, whose
/// records the test gave room first. 120 ticks are one second of a 120 Hz display.
///
/// The painter's own draw is held by the tests above; a tracked layer adds one evaluation of
/// its track to it, which flui-layer's `sampling_a_track_allocates_nothing` holds.
#[test]
fn a_track_tick_allocates_nothing() {
    let _guard = HEAP_LOCK.lock();
    use std::{rc::Rc, time::Duration};

    use flui_engine::{
        RasterExecutor,
        executor::{FrameOutcome, RasterCommand, SendOutcome, SlotConfig, SlotTarget},
        testing::ScriptedSlots,
    };
    use flui_foundation::{
        FrameEpoch, FrameStamp, ManualClock, PresentationAddress, PresentationId, UiRuntimeId,
        geometry::{DeviceSize, Matrix4},
    };
    use flui_layer::{
        DamageRegion, Layer, LayerTree, MotionTrack, Scene, SceneSnapshot, Spring, SpringTrack,
        TrackCadence, TrackTime, TransformLayer, TransformTrack,
    };

    const INTERVAL: Duration = Duration::from_nanos(8_333_333);
    const TICKS: usize = 120;

    let clock = ManualClock::new();
    let backend = ScriptedSlots::new();
    let (mut executor, sender) =
        RasterExecutor::new(backend.clone(), Rc::new(clock.clone()), || {}, || {});
    let slot = sender.mint_slot().expect("a slot id is left");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let receipt = sender
        .send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(8, 8),
                format: flui_engine::wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("the attach is accepted");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("a positive size configures the slot: {receipt:?}");
    };

    // A spring slow enough to move through every tick counted: it settles after 7 s.
    let start = TrackTime::now(&clock);
    let spring = Spring::try_with_damping_ratio(1.0, 1.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, to, 0.5).expect("an axis"))
    };
    let track = TransformTrack::translation(axis(120.0), axis(0.0));
    assert!(track.settles_at() > start.saturating_add(INTERVAL * 200));
    let scene = Scene::new(LayerTree::new(Layer::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        track,
    ))));
    let snapshot = SceneSnapshot::new(
        FrameStamp::new(address, FrameEpoch::ZERO.next(), generation),
        DamageRegion::Unchanged,
        scene,
    )
    .cadence(TrackCadence::try_new(start, INTERVAL).expect("a cadence"));
    let _receipt = sender
        .send(RasterCommand::Frame { slot, snapshot })
        .expect("the frame is accepted");
    let _ = executor.step();
    let mut settled: Vec<FrameOutcome> = Vec::new();
    assert_eq!(sender.drain_outcomes(slot, &mut settled), 1);
    backend.reserve_renders(TICKS + 8);
    // One tick outside the count, so anything a first tick sets up is set up.
    clock.advance(INTERVAL);
    assert_eq!(executor.step().ticks, 1);

    let (heap, drawn) = HeapCounts::during(|| {
        let mut drawn = 0;
        for _ in 0..TICKS {
            clock.advance(INTERVAL);
            drawn += executor.step().ticks;
        }
        drawn
    });
    assert_eq!(drawn, TICKS, "every refresh drew a tick");
    assert_eq!(
        (heap.allocations, heap.reallocations),
        (0, 0),
        "{TICKS} ticks asked the heap for {heap:?}"
    );
}

/// A painter of a 256 by 256 target whose frames a test encodes one at a time.
struct OffscreenPainter {
    device: std::sync::Arc<flui_engine::wgpu::Device>,
    queue: std::sync::Arc<flui_engine::wgpu::Queue>,
    view: flui_engine::wgpu::TextureView,
    painter: flui_engine::testing::FramePainter,
}

impl OffscreenPainter {
    /// `None` where the machine has no adapter and none is required.
    fn new(label: &str) -> Option<Self> {
        use std::sync::Arc;

        use flui_engine::wgpu;

        const SIDE: u32 = 256;
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
        let adapter =
            match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                apply_limit_buckets: false,
                ..Default::default()
            })) {
                Ok(adapter) => adapter,
                Err(error) => {
                    assert!(
                        std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                        "FLUI_REQUIRE_GPU is set, but no GPU adapter was available: {error}"
                    );
                    eprintln!("{label} skipped: no GPU adapter ({error})");
                    return None;
                }
            };
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some(label),
            ..Default::default()
        }))
        .expect("allocation test device");
        let (device, queue) = (Arc::new(device), Arc::new(queue));
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: SIDE,
                height: SIDE,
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
        Some(Self {
            view: target.create_view(&wgpu::TextureViewDescriptor::default()),
            painter: flui_engine::testing::FramePainter::with_shared_device(
                Arc::clone(&device),
                Arc::clone(&queue),
                format,
                (SIDE, SIDE),
            ),
            device,
            queue,
        })
    }

    /// Records a frame through `record`, encodes and submits it, and answers
    /// what the recording asked of the heap beside how the encode ended.
    fn frame(
        &mut self,
        record: impl FnOnce(&mut flui_engine::testing::FramePainter),
    ) -> (HeapCounts, flui_engine::Result<()>) {
        use flui_engine::wgpu;

        self.painter.begin_frame().expect("the frame begins");
        let (spent, ()) = HeapCounts::during(|| record(&mut self.painter));
        let mut encoder =
            flui_engine::testing::FrameEncoder::new(&self.device, Some("allocation test frame"));
        let encoded = self.painter.render_to_view(&self.view, &mut encoder);
        if encoded.is_ok() {
            self.queue.submit(encoder.finish());
            let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        }
        self.painter.finish_frame();
        (spent, encoded)
    }
}

/// More rounded clips than one segment's clip table holds
/// (`MAX_SEGMENT_CLIPS`, 160), so a frame of [`draw_under_rounded_clips`]
/// seals its open segment mid-frame.
const ROUNDED_CLIPS: u32 = 170;

/// Draws [`ROUNDED_CLIPS`] cells, each under a rounded clip of its own.
fn draw_under_rounded_clips(painter: &mut flui_engine::testing::FramePainter) {
    use flui_foundation::geometry::{RRect, Radius, Rect};
    use flui_painting::{
        paint::{Clip, Paint},
        styling::Color,
    };

    let fill = Paint::fill(Color::rgb(40, 80, 120));
    for i in 0..ROUNDED_CLIPS {
        let cell = Rect::from_xywh(
            f64::from(i % 20) * 12.0,
            f64::from(i / 20) * 24.0,
            20.0,
            20.0,
        );
        // A place of its own per cell: every clip is a new entry of the table.
        let radius = Radius::circular(1.0 + f64::from(i % 72) * 0.125);
        painter.save();
        painter.clip_rrect(RRect::from_rect_and_radius(cell, radius), Clip::AntiAlias);
        painter.draw_rect(cell, &fill);
        painter.restore();
    }
}

/// A frame whose clips overflow one segment's table seals its open segment
/// mid-frame. Once warm, that seal takes its successor from the segment pool,
/// so the frame's recording asks the heap for nothing.
///
/// Red-check: make `RecordTarget::seal` open `Box::new(DrawSegment::with_budget(..))`
/// in place of `SegmentPool::successor`, and the measured frame allocates.
/// ```diff
/// src/record/batches.rs
/// -        let successor = self.pool.successor(self.segment.budget.clone());
/// +        let successor = Box::new(DrawSegment::with_budget(self.segment.budget.clone()));
/// ```
#[test]
fn a_warm_frame_that_overflows_the_clip_table_records_without_allocating() {
    let _guard = HEAP_LOCK.lock();
    let Some(mut stage) = OffscreenPainter::new("clip table overflow allocation test") else {
        return;
    };
    // Warm frames give the pool their segments, and settle the arenas, the
    // clip pool and the staging belt.
    for _ in 0..3 {
        let (_, encoded) = stage.frame(draw_under_rounded_clips);
        encoded.expect("a warm-up frame encodes");
    }
    let (spent, encoded) = stage.frame(draw_under_rounded_clips);
    encoded.expect("the measured frame encodes");
    assert_eq!(
        (spent.allocations, spent.reallocations),
        (0, 0),
        "a warm frame whose clips overflow one segment's table asked the heap for {spent:?}"
    );
}

/// A frame its replay refuses at the first item gives every segment it
/// recorded back to the pool, as a frame that is drawn does, so the next
/// recording asks the heap for nothing.
///
/// Red-check: leave `items.drain(..)` out of `FramePainter::render_with_load`'s
/// `recycle_draw_items` and clear `items` instead, and the measured frame
/// allocates.
/// ```diff
/// src/painter.rs
/// -        self.segment_pool.recycle_draw_items(items.drain(..));
/// +        items.clear();
/// ```
#[test]
fn the_frame_after_a_refused_one_records_without_allocating() {
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{
        paint::{Paint, Path},
        styling::Color,
    };

    let _guard = HEAP_LOCK.lock();
    let Some(mut stage) = OffscreenPainter::new("refused frame allocation test") else {
        return;
    };
    // A clip whose contours take more work than a frame's masks may
    // (ADR-0499 §4): each curve crosses the target twice, some 200 pieces of it.
    let mut scribble = Path::new();
    scribble.move_to(Point::new(0.0, 0.0));
    for _ in 0..20_000 {
        scribble.cubic_to(
            Point::new(300.0, 90.0),
            Point::new(-200.0, 90.0),
            Point::new(90.0, 0.0),
        );
        scribble.line_to(Point::new(0.0, 0.0));
    }
    for _ in 0..3 {
        let (_, encoded) = stage.frame(draw_under_rounded_clips);
        encoded.expect("a warm-up frame encodes");
    }

    let (_, refused) = stage.frame(|painter| {
        painter.save();
        painter.clip_path(&scribble);
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 96.0, 96.0),
            &Paint::fill(Color::RED),
        );
        painter.restore();
        draw_under_rounded_clips(painter);
    });
    assert!(
        matches!(
            refused,
            Err(flui_engine::Error::PreparedResourceLimit { .. })
        ),
        "{refused:?}"
    );

    let (spent, encoded) = stage.frame(draw_under_rounded_clips);
    encoded.expect("the measured frame encodes");
    assert_eq!(
        (spent.allocations, spent.reallocations),
        (0, 0),
        "the frame after a refused one asked the heap for {spent:?}"
    );
}

/// A warm walk of nested offsets, clips and transforms keeps its scopes on
/// the painter's one stack, whose capacity outlives the frame, and records
/// each list inside a scope that asks the heap for nothing (ADR-0463 §1, §5).
///
/// Red-check: give `LayerDispatcher::new` a `Vec` of scopes of its own and the
/// measured walk allocates.
/// ```diff
/// src/layers/dispatcher.rs
///      pub(crate) fn new(painter: &'frame mut FramePainter) -> Self {
/// +        let _scopes = std::hint::black_box(Vec::<u64>::with_capacity(8));
/// ```
#[test]
fn a_warm_walk_of_nested_clips_and_transforms_allocates_nothing() {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter, record_scene_version},
        wgpu,
    };
    use flui_foundation::geometry::{Matrix4, Offset, Rect};
    use flui_layer::{SceneBuilder, TransformLayer};
    use flui_painting::{
        Canvas,
        paint::{Clip, Paint},
        styling::Color,
    };

    /// How deep the walk nests: each level opens three scopes, so a stack
    /// the walk owned per frame would ask the heap at the first push.
    const DEPTH: u32 = 2;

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
            eprintln!("warm walk allocation test skipped: no GPU adapter ({error})");
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Warm walk allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm walk target"),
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
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (256, 256),
    );

    let mut builder = SceneBuilder::new();
    for level in 0..DEPTH {
        builder.push_offset(Offset::new(2.0, 2.0));
        builder.push_clip_rect(
            Rect::from_xywh(0.0, 0.0, 240.0 - f64::from(level), 240.0),
            Clip::HardEdge,
        );
        builder.push_transform(TransformLayer::at_rest(Matrix4::translation(1.0, 0.0, 0.0)));
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            &Paint::fill(Color::rgb(40, 80, 120)),
        );
        builder.add_picture(canvas.finish());
    }
    for _ in 0..DEPTH * 3 {
        builder.pop();
    }
    let scene = builder.build();

    for _ in 0..3 {
        painter.begin_frame().expect("warmup begin");
        record_scene_version(&mut painter, scene.version()).expect("warmup record");
        let mut encoder = FrameEncoder::new(&device, Some("warmup"));
        painter
            .render_to_view(&view, &mut encoder)
            .expect("warmup encode");
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    painter.begin_frame().expect("measured begin");
    let (spent, recorded) =
        HeapCounts::during(|| record_scene_version(&mut painter, scene.version()));
    recorded.expect("measured record");
    assert_eq!(
        (spent.allocations, spent.reallocations),
        (0, 0),
        "a warm walk of {DEPTH} nested offsets, clips and transforms asked the heap for {spent:?}"
    );

    let mut encoder = FrameEncoder::new(&device, Some("measured"));
    painter
        .render_to_view(&view, &mut encoder)
        .expect("measured encode");
    queue.submit(encoder.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
}

/// A warm slot frame read back from its timestamp ring allocates nothing while nobody asked for the times of
/// its passes, and otherwise the one list that is handed over: the
/// ring's entries, its published times and what it collects pass times in have their room from
/// the start (ADR-0516, ADR-0328). The no-op backend offers
/// timestamp queries, so this runs on a host without a GPU.
///
/// Red-check: collect the ticks of the passes in a `Vec` in
/// `timestamps::pass_times`, or arm the ring for every frame.
/// ```diff
/// src/device/timestamps.rs
/// +    let passes = passes.collect::<Vec<_>>().into_iter();
///      let mut kept = [("", 0_u64, 0_u64); PASS_PAIRS];
/// ```
/// ```diff
/// src/device/timestamps.rs
/// -        let armed = self.armed_by_reader || by_viewer;
/// +        let armed = true;
/// @@
/// -        if self.armed_by_reader
/// -            && let Some(submitted_at) = stamped.submitted_at
/// +        if let Some(submitted_at) = stamped.submitted_at
/// ```
#[test]
fn a_warm_timed_frame_allocates_only_the_pass_times_it_was_asked_for() {
    let _guard = HEAP_LOCK.lock();
    use flui_engine::wgpu;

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
            .expect("the no-op adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        ..Default::default()
    }))
    .expect("a no-op device with timestamp queries");
    for (armed, passes, lists) in [(false, 128, 0), (true, 128, 1)] {
        let spent = flui_engine::testing::measure_warm_timestamp_readback(
            &device,
            &queue,
            armed,
            passes,
            |step| {
                let before = HeapCounts::now();
                step();
                HeapCounts::now().since(before)
            },
        )
        .expect("a device with timestamp queries builds a ring");
        assert_eq!(
            spent.allocations, lists,
            "armed: {armed}, {passes} passes: {spent:?}"
        );
    }
}

/// Lowering, compiling, materializing and releasing a 200-transient frame graph
/// (and a 200-transient `RenderGraph` with non-monotonic lifetime intervals)
/// allocates zero heap blocks after one warm-up frame.
///
/// Red-check: revert `sort_unstable_by_key` in `graph/compile.rs` to
/// `sort_by_key`, and the 200 permuted transient intervals allocate merge
/// scratch on the measured step.
/// ```diff
/// src/graph/compile.rs
/// -            .sort_unstable_by_key(|interval| interval.first_step);
/// +            .sort_by_key(|interval| interval.first_step);
/// ```
#[test]
fn warm_frame_graph_with_200_transients_allocates_nothing() {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::wgpu;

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
            .expect("the no-op adapter");
    let (device, _queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("a no-op device");
    let device = Arc::new(device);

    let spent = flui_engine::testing::measure_warm_frame_graph_200_transients(&device, |step| {
        let before = HeapCounts::now();
        step();
        HeapCounts::now().since(before)
    });
    assert_eq!(
        (
            spent.allocations,
            spent.reallocations,
            spent.allocated_bytes
        ),
        (0, 0, 0),
        "warm 200-transient FrameGraph build + compile + materialize + release after 1 warm-up frame must perform 0 heap allocations, got {spent:?}"
    );
}

/// A warm frame that records a `ClipRRect`-clipped `FragmentProgram` quad fill
/// and a `fill_past_box` nine-cell mesh fill allocates nothing on the heap:
/// `fill_past_box` builds its 16 unit vertices on the stack, reads the
/// compile-time 54-index grid, and the fills stand in the arena of their
/// segment, which keeps its room.
///
/// Red-check: build `positions` in `DrawBatcher::fill_past_box` with `Vec`, or
/// box each fill on its way into `DrawSegment::shader_fills`, and the measured
/// recording allocates.
/// ```diff
/// src/record/batches/shader_fills.rs
/// -        let positions: [[f32; 2]; 16] = std::array::from_fn(|i| [xs[i % 4], ys[i / 4]]);
/// +        let positions: [[f32; 2]; 16] = Vec::from_iter((0..16).map(|i| [xs[i % 4], ys[i / 4]])).try_into().expect("16");
/// ```
/// ```diff
/// src/record/batches/shader_fills.rs
/// +        let fill = *std::hint::black_box(Box::new(fill));
///          segment.shader_fills.push(&mut segment.budget, fill);
/// ```
#[test]
fn warm_clipped_fragment_program_and_fill_past_box_allocate_nothing() {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter, record_fill_past_box},
        wgpu,
    };
    use flui_foundation::geometry::{RRect, Radius, Rect};
    use flui_painting::{
        paint::{Clip, FragmentProgram, Paint, Shader},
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
            eprintln!("warm fragment program allocation test skipped: no GPU adapter ({error})");
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Warm fragment program allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm fragment program target"),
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
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (256, 256),
    );

    let program = FragmentProgram::try_new(
        "warm_past_box",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, uv.y, 0.5, 1.0);
        }",
        0,
    )
    .expect("valid fragment program");
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::fragment(program.shader()));
    let clip_box = RRect::from_rect_and_radius(
        Rect::from_xywh(8.0, 8.0, 240.0, 240.0),
        Radius::circular(16.0),
    );
    let uv_box = Rect::from_xywh(32.0, 32.0, 120.0, 96.0);
    let cover = Rect::from_xywh(16.0, 16.0, 152.0, 128.0);

    let record_once = |painter: &mut FramePainter| {
        painter.save();
        painter.clip_rrect(clip_box, Clip::AntiAlias);
        painter.draw_rect(uv_box, &paint);
        assert!(
            record_fill_past_box(painter, uv_box, cover, &paint),
            "fragment program past-box fill is handled"
        );
        painter.restore();
    };

    for _ in 0..3 {
        painter.begin_frame().expect("warmup begin");
        record_once(&mut painter);
        let mut encoder = FrameEncoder::new(&device, Some("warmup"));
        painter
            .render_to_view(&view, &mut encoder)
            .expect("warmup encode");
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }
    let _ = painter.take_pipeline_builds();

    painter.begin_frame().expect("measured begin");
    let (spent, ()) = HeapCounts::during(|| record_once(&mut painter));
    eprintln!(
        "warm clipped fragment program + fill_past_box recording: {} allocations, {} bytes",
        spent.allocations, spent.allocated_bytes
    );
    assert_eq!(
        (
            spent.allocations,
            spent.reallocations,
            spent.allocated_bytes
        ),
        (0, 0, 0),
        "warm clipped fragment program and fill_past_box recording allocated: {spent:?}"
    );

    let mut encoder = FrameEncoder::new(&device, Some("measured"));
    painter
        .render_to_view(&view, &mut encoder)
        .expect("measured encode");
    assert_eq!(
        painter.take_pipeline_builds(),
        0,
        "warm fragment program replay must compile 0 pipelines mid-frame"
    );
    queue.submit(encoder.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
}

/// Once `GpuContext::step_warmup` has built the queue, a further call (the slice after a frame
/// on wasm32) allocates nothing and answers that nothing is left; a registered program and a
/// new target format wake it, and after what they queued is built it allocates nothing again.
///
/// Red-check: name each call with a `format!` in `PipelineWarmup::step` and a call on an empty
/// queue allocates.
/// ```diff
/// src/gpu_context/pipeline_warmup.rs
///      pub(crate) fn step(&mut self, budget: web_time::Duration) -> bool {
/// +        let _named = std::hint::black_box(format!("a warm-up step of {budget:?}"));
/// ```
#[test]
fn step_warmup_after_completion_allocates_nothing_and_wakes_on_new_work() {
    let _guard = HEAP_LOCK.lock();
    use flui_engine::{
        ProgramDraws,
        testing::{noop_context_for_step_warmup, order_context_format},
        wgpu,
    };
    use flui_painting::paint::FragmentProgram;

    let mut context = noop_context_for_step_warmup();
    let mut slices = 0_u32;
    while context.step_warmup(web_time::Duration::ZERO) {
        slices += 1;
        assert!(slices < 1_000, "deferred warmup is bounded");
    }
    assert!(slices > 1, "initial warmup spans multiple slices");

    let (spent, more) =
        HeapCounts::during(|| context.step_warmup(web_time::Duration::from_secs(60)));
    assert!(!more, "completed warmup reports nothing remaining");
    assert_eq!(
        (
            spent.allocations,
            spent.reallocations,
            spent.allocated_bytes
        ),
        (0, 0, 0),
        "completed step_warmup must perform 0 heap allocations, got {spent:?}"
    );

    // Registering a new fragment program invalidates completion once, wakes
    // `step_warmup` on a newly selected target format, and returns to 0
    // allocations once drained.
    let program = FragmentProgram::try_new(
        "post_warmup_registered",
        "fn flui_fragment(_fc: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(0.2, 0.4, 0.8, 1.0);
        }",
        0,
    )
    .expect("valid fragment program");
    context
        .register_fragment_program(ProgramDraws::new(program))
        .expect("program registers");
    // Even immediately after registering a new program on the existing format,
    // one settling `step_warmup` transitions back to complete and every later
    // `step_warmup` allocates 0 bytes.
    assert!(!context.step_warmup(web_time::Duration::from_secs(60)));
    let (after_reg, more) =
        HeapCounts::during(|| context.step_warmup(web_time::Duration::from_secs(60)));
    assert!(!more);
    assert_eq!(
        (
            after_reg.allocations,
            after_reg.reallocations,
            after_reg.allocated_bytes
        ),
        (0, 0, 0),
        "step_warmup after settling a newly registered program must allocate 0 bytes, got {after_reg:?}"
    );

    // Adding a second target format (`Bgra8Unorm`) wakes `step_warmup` to build
    // the registered program and the queue for that format, then returns to
    // 0 allocations again.
    order_context_format(&mut context, wgpu::TextureFormat::Bgra8Unorm);
    assert!(
        context.step_warmup(web_time::Duration::ZERO),
        "new target format wakes step_warmup back up"
    );
    while context.step_warmup(web_time::Duration::ZERO) {}
    let (after_second_format, more) =
        HeapCounts::during(|| context.step_warmup(web_time::Duration::from_secs(60)));
    assert!(!more);
    assert_eq!(
        (
            after_second_format.allocations,
            after_second_format.reallocations,
            after_second_format.allocated_bytes
        ),
        (0, 0, 0),
        "step_warmup after completing the second format must allocate 0 bytes, got {after_second_format:?}"
    );
}

/// Disarmed debug-overlay hooks allocate 0 bytes even on a cold painter whose
/// overlay scratch buffers were never touched, and an armed `DebugOverlays::ALL`
/// walk allocates 0 bytes once warmed (ADR-0459 §4, ADR-0328).
///
/// Red-check: clear `OverlayMarks` by replacing its `Vec`s instead of retaining
/// capacity in `OverlayMarks::clear`, or allocate in a hook that is disarmed.
/// ```diff
/// src/painter/overlay_marks.rs
///          self.overlays = DebugOverlays::NONE;
/// -        self.recorded.clear();
/// +        self.recorded = Vec::new();
///          self.recorded_seen.clear();
/// -        self.layer_bounds.clear();
/// +        self.layer_bounds = Vec::new();
/// ```
/// ```diff
/// src/painter/overlay_marks.rs
///          if !self.overlay_marks.collects_layer_bounds() {
/// +            let _scratch = std::hint::black_box(Vec::<DamageRect>::with_capacity(1));
///              return;
/// ```
#[test]
fn warm_debug_overlay_mark_collection_allocates_nothing() {
    use std::sync::Arc;

    use flui_engine::{
        DebugOverlays,
        testing::{
            FrameEncoder, FramePainter, inspect_scene_overlay_marks,
            record_scene_version_with_overlays,
        },
        wgpu,
    };
    use flui_foundation::geometry::Rect;
    use flui_layer::SceneBuilder;
    use flui_painting::{
        Canvas,
        paint::{Clip, Paint},
        styling::Color,
    };

    let _guard = HEAP_LOCK.lock();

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
            .expect("the no-op adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
            .expect("a no-op device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let size = (128, 128);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm overlay allocation target"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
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
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(&device), Arc::clone(&queue), format, size);

    let mut builder = SceneBuilder::new();
    let mut bg = Canvas::new();
    bg.draw_rect(
        Rect::from_xywh(0.0, 0.0, 128.0, 128.0),
        &Paint::fill(Color::rgb(20, 24, 30)),
    );
    builder.add_picture(bg.finish());
    builder.push_opacity(0.5);
    builder.push_clip_rect(Rect::from_xywh(16.0, 16.0, 64.0, 64.0), Clip::HardEdge);
    let mut fg = Canvas::new();
    fg.draw_rect(
        Rect::from_xywh(16.0, 16.0, 48.0, 48.0),
        &Paint::fill(Color::rgb(200, 80, 60)),
    );
    fg.draw_rect(
        Rect::from_xywh(32.0, 32.0, 48.0, 48.0),
        &Paint::fill(Color::rgb(60, 140, 220)),
    );
    builder.add_picture(fg.finish());
    builder.pop();
    builder.pop();
    let scene = builder.build();
    let layer_rects = [
        Rect::from_xywh(16.0, 16.0, 64.0, 64.0),
        Rect::from_xywh(24.0, 24.0, 40.0, 40.0),
    ];

    // Warm the painter's segment arenas with overlays disarmed (`NONE`) first,
    // then verify a disarmed walk performs 0 allocations before `OverlayMarks`
    // has ever allocated capacity.
    for _ in 0..2 {
        painter.begin_frame().expect("warmup begin");
        let counts = record_scene_version_with_overlays(
            &mut painter,
            scene.version(),
            DebugOverlays::NONE,
            size,
            &layer_rects,
        )
        .expect("disarmed warmup");
        assert_eq!(counts, (0, 0));
        let mut enc = FrameEncoder::new(&device, Some("warmup"));
        painter.render_to_view(&view, &mut enc).expect("encode");
        queue.submit(enc.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    painter.begin_frame().expect("disarmed measured begin");
    let (disarmed_spent, disarmed_counts) = HeapCounts::during(|| {
        record_scene_version_with_overlays(
            &mut painter,
            scene.version(),
            DebugOverlays::NONE,
            size,
            &layer_rects,
        )
    });
    assert_eq!(disarmed_counts.expect("disarmed record"), (0, 0));
    assert_eq!(
        (disarmed_spent.allocations, disarmed_spent.reallocations),
        (0, 0),
        "disarmed DebugOverlays::NONE must perform 0 allocations: {disarmed_spent:?}"
    );
    {
        let mut enc = FrameEncoder::new(&device, Some("disarmed flush"));
        painter.render_to_view(&view, &mut enc).expect("encode");
        queue.submit(enc.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    // Now warm 2 frames with `DebugOverlays::ALL`, then verify a warm armed
    // walk collects both recorded and layer-bounds marks with 0 allocations.
    for _ in 0..2 {
        painter.begin_frame().expect("armed warmup begin");
        let (recorded, layers) = record_scene_version_with_overlays(
            &mut painter,
            scene.version(),
            DebugOverlays::ALL,
            size,
            &layer_rects,
        )
        .expect("armed warmup");
        assert_eq!((recorded, layers), (2, 3));
        let mut enc = FrameEncoder::new(&device, Some("armed warmup"));
        painter.render_to_view(&view, &mut enc).expect("encode");
        queue.submit(enc.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    painter.begin_frame().expect("armed measured begin");
    let (armed_spent, armed_counts) = HeapCounts::during(|| {
        record_scene_version_with_overlays(
            &mut painter,
            scene.version(),
            DebugOverlays::ALL,
            size,
            &layer_rects,
        )
    });
    let (recorded, layers) = armed_counts.expect("armed record");
    assert_eq!((recorded, layers), (2, 3));
    assert_eq!(
        (armed_spent.allocations, armed_spent.reallocations),
        (0, 0),
        "warm DebugOverlays::ALL mark collection must perform 0 allocations: {armed_spent:?}"
    );
    let mut enc = FrameEncoder::new(&device, Some("armed flush"));
    painter.render_to_view(&view, &mut enc).expect("encode");
    queue.submit(enc.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();

    // A dry `RetainedOverlay` `LAYER_BOUNDS` inspection finishes without
    // replaying `draw_order`; `finish_frame` must recycle every pooled
    // `DrawSegment` (including nested opacity layers) so the next content frame
    // still performs 0 heap allocations.
    painter.begin_frame().expect("dry overlay inspect begin");
    let inspected_layers =
        inspect_scene_overlay_marks(&mut painter, &scene, size).expect("dry overlay inspect");
    assert_eq!(inspected_layers, 1);
    painter.finish_frame();

    painter
        .begin_frame()
        .expect("post-inspect content frame begin");
    let (post_inspect_spent, post_inspect_counts) = HeapCounts::during(|| {
        record_scene_version_with_overlays(
            &mut painter,
            scene.version(),
            DebugOverlays::ALL,
            size,
            &layer_rects,
        )
    });
    assert_eq!(post_inspect_counts.expect("post-inspect record"), (2, 3));
    assert_eq!(
        (
            post_inspect_spent.allocations,
            post_inspect_spent.reallocations
        ),
        (0, 0),
        "content frame after RetainedOverlay LAYER_BOUNDS inspection must perform 0 allocations: {post_inspect_spent:?}"
    );
    let mut enc = FrameEncoder::new(&device, Some("post-inspect flush"));
    painter.render_to_view(&view, &mut enc).expect("encode");
    queue.submit(enc.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
}

/// After warm-up, a multi-segment frame with 20 distinct clipped gradient and
/// tessellated-path segments plus a per-frame same-size external texture update
/// creates zero GPU textures and zero bind groups, including when alternating
/// between 20 and 3 segments across warm frames.
///
/// Creating the gradient stop ramp, a clip binding, the external texture or its
/// bind group anew in a warm frame raises `texture_creations` or
/// `bind_group_creations` above zero and fails it.
#[test]
fn warm_frame_creates_no_textures_or_bind_groups() {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::{
        testing::{
            FrameEncoder, FramePainter, apply_texture_updates_for_testing, draw_image_for_testing,
            finish_segment_for_testing,
        },
        wgpu,
    };
    use flui_foundation::geometry::{Offset, Point, RRect, Radius, Rect};
    use flui_layer::TextureUpdates;
    use flui_painting::{
        paint::{Clip, FilterQuality, Image, Paint, Path, Shader, TextureId},
        styling::Color,
    };

    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let (device, queue) =
        match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            apply_limit_buckets: false,
            ..Default::default()
        })) {
            Ok(adapter) => pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("Warm frame zero GPU creation test"),
                ..Default::default()
            }))
            .expect("GPU test device"),
            Err(error) => {
                assert!(
                    std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                    "FLUI_REQUIRE_GPU is set, but no GPU adapter was available: {error}"
                );
                let noop = wgpu::Instance::new(wgpu::InstanceDescriptor {
                    backends: wgpu::Backends::NOOP,
                    backend_options: wgpu::BackendOptions {
                        noop: wgpu::NoopBackendOptions::enabled(),
                        ..Default::default()
                    },
                    ..wgpu::InstanceDescriptor::new_without_display_handle()
                });
                let adapter = pollster::block_on(
                    noop.request_adapter(&wgpu::RequestAdapterOptions::default()),
                )
                .expect("the no-op adapter");
                pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                    .expect("a no-op device")
            }
        };
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm frame zero creation target"),
        size: wgpu::Extent3d {
            width: 640,
            height: 480,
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
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (640, 480),
    );
    let ext_id = TextureId::new(7);
    let cached_icon = Image::from_rgba8(16, 16, [40, 160, 220, 255].repeat(16 * 16));

    let mut run_frame = |segments: usize, tick: u8| -> flui_foundation::GpuWork {
        let pixels = [tick, 255_u8.wrapping_sub(tick), 90, 255].repeat(16 * 16);
        let frame_img = Image::from_rgba8(16, 16, pixels);
        apply_texture_updates_for_testing(
            &mut painter,
            TextureUpdates::from_frames(vec![(ext_id, frame_img)]),
        )
        .expect("external frame upload succeeds");

        painter.begin_frame().expect("frame begins");
        for idx in 0..segments {
            let x = (idx % 10) as f64 * 60.0 + 4.0;
            let y = (idx / 10) as f64 * 200.0 + 4.0;
            let bounds = Rect::from_xywh(x, y, 52.0, 180.0);
            let radius = 4.0 + (idx % 4) as f64;
            let clip = RRect::from_rect_and_radius(bounds, Radius::circular(radius));
            let c0 = Color::rgb((idx as u8).wrapping_mul(11), 80, 200);
            let c1 = Color::rgb(220, (idx as u8).wrapping_mul(9), 60);
            let gradient = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
                Offset::new(x, y),
                Offset::new(x + 52.0, y + 180.0),
                [c0, c1, Color::WHITE],
            ));

            let mut tri = Path::new();
            tri.move_to(Point::new(x + 10.0, y + 28.0));
            tri.line_to(Point::new(x + 42.0, y + 28.0));
            tri.line_to(Point::new(x + 26.0, y + 90.0));
            tri.close();

            painter.save();
            painter.clip_rrect(clip, Clip::AntiAlias);
            // Keep the active scissor inside the rounded clip's interior so
            // the clip table carries the rounded clip across all 20
            // segments without triggering per-frame rasterised clip masks.
            painter.clip_rect(
                Rect::from_xywh(x + 8.0, y + 8.0, 36.0, 164.0),
                Clip::HardEdge,
            );
            painter.draw_rect(
                Rect::from_xywh(x + 8.0, y + 8.0, 36.0, 56.0),
                &Paint::fill(Color::rgba(40, 100, 180, 220)),
            );
            painter.draw_path(&tri, &Paint::fill(Color::rgba(240, 180, 70, 210)));
            painter.draw_rect(Rect::from_xywh(x + 8.0, y + 96.0, 36.0, 72.0), &gradient);
            if idx == 0 {
                painter.draw_texture(
                    ext_id,
                    Rect::from_xywh(x + 8.0, y + 8.0, 16.0, 16.0),
                    None,
                    FilterQuality::Low,
                    1.0,
                );
                draw_image_for_testing(
                    &mut painter,
                    &cached_icon,
                    Rect::from_xywh(x + 26.0, y + 8.0, 16.0, 16.0),
                );
            }
            painter.restore();
            finish_segment_for_testing(&mut painter);
        }

        let mut encoder = FrameEncoder::new(&device, Some("warm creation gate"));
        painter
            .render_to_view(&view, &mut encoder)
            .expect("frame encodes");
        let work = encoder.work();
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
        work
    };

    let cold = run_frame(20, 1);
    assert!(
        cold.texture_creations >= 2 && cold.bind_group_creations >= 3,
        "cold 20-segment frame must tally its initial texture and bind group creations: {cold:?}"
    );
    // Second warm-up frame settles any secondary lazy state.
    let _ = run_frame(20, 2);

    for (step, segments) in [20_usize, 3, 20, 3, 20].into_iter().enumerate() {
        let tick = u8::try_from(step + 3).expect("small frame index");
        let work = run_frame(segments, tick);
        assert_eq!(
            (work.texture_creations, work.bind_group_creations),
            (0, 0),
            "warm step {step} ({segments} segments) created textures or bind groups: {work:?}"
        );
    }
}

/// A warm full-frame walk of a scene deeper than eight boundaries allocates
/// nothing because `FramePainter` reuses `SubtreeCullScratch` and its walk
/// stack across frames (ADR-0463 §6).
///
/// Red-check: construct a one-shot `version.subtree_cull(rect)` inside
/// `walk_scene_with_scratch`, and the 12-boundary scene spills `SmallVec<8>`
/// onto the heap on every warm walk.
/// ```diff
/// src/layers/walk.rs
/// -    let mut cull =
/// -        cull.map(|rect| version.subtree_cull_with(rect, std::mem::take(&mut scratch.cull)));
/// +    let mut cull = cull.map(|rect| version.subtree_cull(rect));
/// ```
#[test]
fn a_warm_walk_deeper_than_eight_boundaries_allocates_nothing() {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter, record_scene_version},
        wgpu,
    };
    use flui_foundation::{
        RenderId, SurfaceGeneration,
        geometry::{Offset, Rect},
    };
    use flui_layer::{BoundaryContent, Chunk, Placement, SceneOp, SceneOwner, SurfaceKey};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    const BOUNDARY_DEPTH: usize = 12;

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
            eprintln!("deep warm walk allocation test skipped: no GPU adapter ({error})");
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Deep warm walk allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Deep warm walk target"),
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
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (256, 256),
    );

    // Build a chain of 12 nested boundaries (past the inline depth of 8),
    // publishing each child before the parent slot that references it.
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let mut nodes = vec![writer.current().root()];
    for _ in 1..BOUNDARY_DEPTH {
        nodes.push(writer.mint_node());
    }
    let version = writer.next_content_version().expect("content version");
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 16.0, 16.0),
        &Paint::fill(Color::rgb(40, 120, 200)),
    );
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(Arc::new(Chunk::new(
        RenderId::new(1),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(SceneOp::Publish {
        node: *nodes.last().expect("leaf node"),
        content: Arc::new(leaf.finish()),
    });
    for depth in (0..(BOUNDARY_DEPTH - 1)).rev() {
        let mut content = BoundaryContent::builder();
        content.slot(nodes[depth + 1]);
        writer.push(SceneOp::Place {
            node: nodes[depth + 1],
            placement: Placement::try_new(Offset::new(2.0, 2.0)).expect("finite offset"),
        });
        writer.push(SceneOp::Publish {
            node: nodes[depth],
            content: Arc::new(content.finish()),
        });
    }
    owner
        .apply(SurfaceKey::new((256, 256), SurfaceGeneration::ZERO))
        .expect("deep scene applies");
    let scene_version = owner.current().clone();

    // Warm up the recording cache, walk stack, and SubtreeCullScratch.
    for _ in 0..3 {
        painter.begin_frame().expect("frame begins");
        record_scene_version(&mut painter, &scene_version).expect("scene records");
        let mut encoder = FrameEncoder::new(&device, Some("deep warm walk warmup"));
        painter
            .render_to_view(&view, &mut encoder)
            .expect("frame encodes");
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }

    painter.begin_frame().expect("measured frame begins");
    let (spent, recorded) =
        HeapCounts::during(|| record_scene_version(&mut painter, &scene_version));
    recorded.expect("measured scene records");
    let mut encoder = FrameEncoder::new(&device, Some("deep warm walk measured"));
    painter
        .render_to_view(&view, &mut encoder)
        .expect("measured frame encodes");
    queue.submit(encoder.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();

    assert_eq!(
        (
            spent.allocations,
            spent.reallocations,
            spent.allocated_bytes
        ),
        (0, 0, 0),
        "a warm walk deeper than 8 boundaries must allocate 0 bytes, got {spent:?}"
    );
}

/// A warm four-sample path frame (fills, strokes and dashes rendered into a
/// sampleable target via `render_to_texture`) performs zero heap allocations
/// during recording, creates zero textures, compiles zero pipelines, and keeps
/// its encode allocation count constant from frame to frame (ADR-0454 §3).
#[test]
fn warm_four_sample_path_frame_allocates_nothing() {
    check_a_warm_path_frame(true);
}

/// The same frame drawn by default, its fills, strokes and dashes as tiles at one sample.
#[test]
fn warm_path_tiles_frame_allocates_nothing() {
    check_a_warm_path_frame(false);
}

fn check_a_warm_path_frame(shares_edges: bool) {
    let _guard = HEAP_LOCK.lock();
    use std::sync::Arc;

    use flui_engine::{
        testing::{FrameEncoder, FramePainter},
        wgpu,
    };
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{
        paint::{DashPattern, Paint, Path},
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
            eprintln!("warm_four_sample_path_frame skipped: no GPU adapter ({error})");
            return;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Warm four-sample path allocation test"),
        ..Default::default()
    }))
    .expect("allocation test device");
    let device = Arc::new(device);
    let queue = Arc::new(queue);
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let size = (256_u32, 256_u32);
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Warm four-sample path target"),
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
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(&device), Arc::clone(&queue), format, size);
    painter.set_parallel_encoding(false);

    let mut star = Path::new();
    star.move_to(Point::new(128.0, 24.0));
    star.line_to(Point::new(158.0, 114.0));
    star.line_to(Point::new(78.0, 58.0));
    star.line_to(Point::new(178.0, 58.0));
    star.line_to(Point::new(98.0, 114.0));
    star.close();

    let mut diagonal = Path::new();
    diagonal.move_to(Point::new(16.0, 140.0));
    diagonal.line_to(Point::new(240.0, 210.0));

    let fill_paint = Paint::fill(Color::rgba(60, 180, 240, 220)).with_shared_edges(shares_edges);
    let stroke_paint = Paint::stroke(Color::rgb(240, 160, 40), 2.0).with_shared_edges(shares_edges);
    let mut dash_paint =
        Paint::stroke(Color::rgb(220, 60, 80), 1.5).with_shared_edges(shares_edges);
    dash_paint.dash_pattern = Some(DashPattern::new(vec![8.0, 4.0], 0.0));

    let record_once = |painter: &mut FramePainter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 256.0, 256.0),
            &Paint::fill(Color::rgb(18, 22, 28)),
        );
        painter.draw_path(&star, &fill_paint);
        painter.draw_path(&star, &stroke_paint);
        painter.draw_path(&diagonal, &dash_paint);
    };

    // Warm 3 frames so the path cache, segment arenas, multisample attachment
    // cache, seed scratch and staging belt reach steady state.
    for _ in 0..3 {
        painter.begin_frame().expect("warmup begin");
        record_once(&mut painter);
        let mut encoder = FrameEncoder::new(&device, Some("warmup"));
        painter
            .render_to_texture(&target, &mut encoder)
            .expect("warmup encode");
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }
    let _ = painter.take_pipeline_builds();

    let mut encode_allocs = [0_u64; 2];
    for slot in &mut encode_allocs {
        painter.begin_frame().expect("measured begin");
        let (rec_spent, ()) = HeapCounts::during(|| record_once(&mut painter));
        assert_eq!(
            (rec_spent.allocations, rec_spent.reallocations),
            (0, 0),
            "warm path recording must perform 0 heap allocations: {rec_spent:?}"
        );

        let mut encoder = FrameEncoder::new(&device, Some("measured four-sample"));
        let (enc_spent, encoded) =
            HeapCounts::during(|| painter.render_to_texture(&target, &mut encoder));
        encoded.expect("measured four-sample encode");
        let work = encoder.work();
        assert_eq!(
            work.multisample_passes > 0,
            shares_edges,
            "paths that share edges take four samples, any others one"
        );
        assert_eq!(work.sample_downgrades, 0);
        assert_eq!(
            work.texture_creations, 0,
            "warm frame must reuse its cached attachment and seed scratch"
        );
        assert_eq!(
            painter.take_pipeline_builds(),
            0,
            "warm frame must compile 0 pipelines mid-frame"
        );
        *slot = enc_spent.allocations;
        queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }
    eprintln!("warm path frame encode allocations (wgpu-core): {encode_allocs:?}");
    assert_eq!(
        encode_allocs[0], encode_allocs[1],
        "warm path encode allocations must not grow across frames: {encode_allocs:?}"
    );
}
