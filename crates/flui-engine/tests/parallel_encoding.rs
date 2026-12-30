//! A frame's top-level 3D scenes record on the encode worker beside the 2D
//! walk, and the frame submits its buffers in graph order (ADR-0432).

use std::{sync::Arc, time::Instant};

use flui_engine::{
    testing::{FrameEncoder, FramePainter, record_scene_version},
    wgpu,
};
use flui_foundation::geometry::{Matrix4, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{
    Canvas,
    paint::Paint,
    scene3d::{Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
    styling::Color,
};

const SIZE: (u32, u32) = (256, 256);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
/// The heavy hybrid frame: shadowed meshes and translucent cards.
const MESHES: usize = 600;
const CARDS: u32 = 16;

pub(crate) struct Gpu {
    pub(crate) device: Arc<wgpu::Device>,
    pub(crate) queue: Arc<wgpu::Queue>,
    target: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
}

pub(crate) fn gpu_or_skip() -> Option<Gpu> {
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
            eprintln!("parallel_encoding skipped: no GPU adapter ({error})");
            return None;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("Parallel encoding test"),
        ..Default::default()
    }))
    .expect("test device");
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Parallel encoding target"),
        size: wgpu::Extent3d {
            width: SIZE.0,
            height: SIZE.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&wgpu::TextureViewDescriptor::default());
    Some(Gpu {
        device: Arc::new(device),
        queue: Arc::new(queue),
        target,
        view,
    })
}

pub(crate) fn painter(gpu: &Gpu) -> FramePainter {
    FramePainter::with_shared_device(
        Arc::clone(&gpu.device),
        Arc::clone(&gpu.queue),
        FORMAT,
        SIZE,
    )
}

/// A lit scene of `meshes` spheres casting shadows, behind a panel whose
/// material is a live 2D surface filled with `surface`.
fn scene3d(meshes: usize, surface: Color) -> Scene3d {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), &Paint::fill(surface));
    let panel = PbrMaterial::default()
        .roughness(0.8)
        .try_live_2d_surface(Arc::new(canvas.finish()), 64, 64, Color::WHITE)
        .expect("a surface one level deep");
    let camera = Camera3d::perspective([0.0, 1.2, 3.4], [0.0, 0.0, 0.0], 45.0_f64.to_radians());
    let sun = DirectionalLight3d::new([-0.4, -0.8, -0.4], [1.0, 1.0, 1.0], 3.0).shadows(true);
    let mut scene = Scene3d::new(camera)
        .with_lights(vec![sun])
        .with_clear_color(Color::rgb(16, 20, 28))
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.4, 1.0),
            panel,
            Matrix4::translation(0.0, 0.2, 0.6),
        ));
    let sphere = Mesh3d::uv_sphere(0.12, 12, 8);
    for index in 0..meshes {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a grid index far below f64's integer range"
        )]
        let (x, z) = (
            (index % 20) as f64 * 0.15 - 1.4,
            (index / 20) as f64 * 0.15 - 1.5,
        );
        scene = scene.with_instance(MeshInstance3d::new(
            sphere.clone(),
            PbrMaterial::from_color(Color::rgb(220, 160, 60), 0.4).metallic(0.6),
            Matrix4::translation(x, -0.4, z),
        ));
    }
    scene
}

/// `scenes` drawn side by side under `rects` rectangles of 2D UI and `cards`
/// translucent rounded cards, each a layer of its own under a rounded clip.
fn hybrid(scenes: &[Scene3d], rects: u32, cards: u32) -> flui_layer::Scene {
    let mut canvas = Canvas::new();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a handful of scenes, far below f64's integer range"
    )]
    let width = f64::from(SIZE.0) / scenes.len() as f64;
    for (index, scene) in scenes.iter().enumerate() {
        #[expect(
            clippy::cast_precision_loss,
            reason = "a handful of scenes, far below f64's integer range"
        )]
        let left = index as f64 * width;
        canvas.draw_scene3d(
            Rect::from_xywh(left, 0.0, width, f64::from(SIZE.1)),
            scene.clone(),
        );
    }
    for index in 0..rects {
        let x = f64::from(index % 32) * 8.0;
        let y = f64::from((index / 32) % 32) * 8.0;
        let shade = u8::try_from(index % 200).expect("below 200") + 40;
        canvas.draw_rect(
            Rect::from_xywh(x, y, 6.0, 6.0),
            &Paint::fill(Color::rgba(shade, 80, 200 - shade / 2, 96)),
        );
    }
    for index in 0..cards {
        let x = f64::from(index % 8) * 32.0;
        let y = f64::from((index / 8) % 8) * 32.0;
        let card = Rect::from_xywh(x + 2.0, y + 2.0, 28.0, 28.0);
        canvas.save_layer_alpha(Some(card), 180);
        canvas.save();
        canvas.clip_rrect(RRect::from_rect_circular(card, 6.0));
        canvas.draw_rect(card, &Paint::fill(Color::rgb(250, 250, 255)));
        canvas.draw_circle(
            Point::new(x + 16.0, y + 16.0),
            9.0,
            &Paint::fill(Color::rgb(30, 90, 200)),
        );
        canvas.restore();
        canvas.restore();
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// What one frame of `scene` encodes into, and its pixels.
struct Drawn {
    command_buffers: usize,
    pixels: Vec<u8>,
}

fn draw(gpu: &Gpu, painter: &mut FramePainter, scene: &flui_layer::Scene) -> Drawn {
    painter.begin_frame().expect("frame begins");
    record_scene_version(painter, scene.version()).expect("scene records");
    let mut encoder = FrameEncoder::new(&gpu.device, Some("parallel encoding frame"));
    painter
        .render_to_view(&gpu.view, &mut encoder)
        .expect("frame encodes");
    let command_buffers = encoder.command_buffers();
    gpu.queue.submit(encoder.finish());
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
    Drawn {
        command_buffers,
        pixels: read_back(gpu),
    }
}

fn read_back(gpu: &Gpu) -> Vec<u8> {
    let row = SIZE.0 * 4;
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Parallel encoding readback"),
        size: u64::from(row * SIZE.1),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu
        .device
        .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        gpu.target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(SIZE.1),
            },
        },
        wgpu::Extent3d {
            width: SIZE.0,
            height: SIZE.1,
            depth_or_array_layers: 1,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |mapped| {
        mapped.expect("readback maps");
    });
    let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
    buffer
        .slice(..)
        .get_mapped_range()
        .expect("readback is mapped")
        .to_vec()
}

fn worker_runs() -> bool {
    std::thread::available_parallelism().is_ok_and(|cores| cores.get() > 1)
}

/// A frame with two scenes records each on the worker into a buffer of its
/// own, ordered after the buffer that rasterized their live surfaces and
/// before the walk's, and draws what the frame recorded in one encoder
/// draws. The two live surfaces have one size, so a surface the pool handed
/// back before its scene's buffer read it would show the other's colour.
///
/// Red-check: release each scene's live surface as soon as it is prepared, in
/// `prepare_scenes_ahead`, and the left scene's panel takes the right one's
/// colour; insert the recordings after the walk's buffer in
/// `join_scenes_ahead` and the composites read empty textures.
/// ```diff
/// src/replay/scene3d/ahead.rs
///                 ahead.prepared.push((index, prepared.resolved));
/// +                ctx.replay_resources.release_scene3d_live(0);
/// ```
/// ```diff
/// src/replay/scene3d/ahead.rs
/// -    let _walk_end = encoder.split();
/// +    position = encoder.split();
/// ```
#[test]
fn top_level_scenes_record_on_the_worker_and_draw_what_one_encoder_draws() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let scene = hybrid(
        &[
            scene3d(24, Color::rgb(255, 0, 0)),
            scene3d(24, Color::rgb(0, 0, 255)),
        ],
        256,
        4,
    );
    let mut inline = painter(&gpu);
    inline.set_parallel_encoding(false);
    let mut parallel = FramePainter::beside(&inline, FORMAT, SIZE);

    // Two frames each: the second is warm, as an animating scene's are.
    for frame in 0..2 {
        let one = draw(&gpu, &mut inline, &scene);
        let split = draw(&gpu, &mut parallel, &scene);
        assert_eq!(
            one.command_buffers, 1,
            "frame {frame}: in place, one buffer"
        );
        assert_eq!(inline.worker_recordings(), 0);
        if worker_runs() {
            // The live surfaces, the two scenes, the walk, and the tail the
            // caller encodes into after the replay.
            assert_eq!(split.command_buffers, 5, "frame {frame}");
            assert_eq!(parallel.worker_recordings(), 2 * (frame + 1));
        } else {
            assert_eq!(split.command_buffers, 1, "frame {frame}: no worker");
            assert_eq!(parallel.worker_recordings(), 0);
        }
        assert!(
            one.pixels == split.pixels,
            "frame {frame}: the worker's frame draws what one encoder draws"
        );
    }
    // The panels show their own surfaces: red on the left, blue on the right.
    let pixels = draw(&gpu, &mut parallel, &scene).pixels;
    let at = |x: u32, y: u32| {
        let index = usize::try_from((y * SIZE.0 + x) * 4).expect("in the frame");
        [pixels[index], pixels[index + 1], pixels[index + 2]]
    };
    let left = at(64, 100);
    let right = at(192, 100);
    assert!(left[0] > 100 && left[2] < 60, "left panel is red: {left:?}");
    assert!(
        right[2] > 100 && right[0] < 60,
        "right panel is blue: {right:?}"
    );
}

/// A frame with no 3D scene keeps its one encoder.
#[test]
fn a_frame_without_a_scene_records_into_one_buffer() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let mut painter = painter(&gpu);
    let drawn = draw(&gpu, &mut painter, &hybrid(&[], 256, 4));
    assert_eq!(drawn.command_buffers, 1);
    assert_eq!(painter.worker_recordings(), 0);
}

/// The CPU time a heavy hybrid frame's encode takes on this thread, with its
/// scene recorded in place and on the worker. Printed, not asserted: timing
/// on a shared machine is noise for a gate. Run with `--nocapture`.
#[test]
fn a_heavy_hybrid_frames_encode_time_with_and_without_the_worker() {
    let Some(gpu) = gpu_or_skip() else {
        return;
    };
    let scene = hybrid(&[scene3d(MESHES, Color::rgb(40, 180, 240))], 4096, CARDS);
    let mut inline = painter(&gpu);
    inline.set_parallel_encoding(false);
    let mut parallel = FramePainter::beside(&inline, FORMAT, SIZE);
    let median = |painter: &mut FramePainter| {
        let mut times = Vec::with_capacity(24);
        for frame in 0..28 {
            painter.begin_frame().expect("frame begins");
            record_scene_version(painter, scene.version()).expect("scene records");
            let started = Instant::now();
            let mut encoder = FrameEncoder::new(&gpu.device, None);
            painter
                .render_to_view(&gpu.view, &mut encoder)
                .expect("frame encodes");
            let buffers = encoder.finish();
            let spent = started.elapsed();
            gpu.queue.submit(buffers);
            let _ = gpu.device.poll(wgpu::PollType::wait_indefinitely());
            painter.finish_frame();
            if frame >= 4 {
                times.push(spent);
            }
        }
        times.sort();
        times[times.len() / 2]
    };
    let in_place = median(&mut inline);
    let beside = median(&mut parallel);
    eprintln!(
        "heavy hybrid frame encode ({MESHES} shadowed meshes, 4096 rects, {CARDS} cards), median of 24: \
         in place {in_place:?}, on the worker {beside:?} ({:.0}% of in place), {} cores",
        beside.as_secs_f64() / in_place.as_secs_f64() * 100.0,
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get),
    );
}
