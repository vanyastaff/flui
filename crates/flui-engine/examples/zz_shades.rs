//! Throwaway: what gradients cost a frame. `cargo run --release -p flui-engine --features testing,vulkan
//! --example zz_shades -- <frames>`; `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` name the adapter.
#![allow(missing_docs, clippy::all, clippy::pedantic, reason = "throwaway")]
use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{BoundaryContent, Chunk, Placement, Scene, SceneOp, SceneOwner, SurfaceKey};
use flui_painting::styling::{Color, ColorRamp};
use flui_painting::{Canvas, paint::{Paint, Path, Shader, TileMode}};
use std::sync::Arc;

const SIZE: (u32, u32) = (1920, 1080);
/// Each: the name, whether it is recorded anew each frame, and whether its colours change then.
const SCENES: [(&str, bool, bool); 11] = [
    ("page_color", false, false), ("page_linear", false, false), ("page_vivid", false, false),
    ("page_radial", false, false), ("page_sweep", false, false), ("page_hard_edge", false, false),
    ("cards_200", false, false), ("chips_2000", false, false), ("blobs_60", false, false),
    ("cards_200_anew", true, false), ("cards_200_moving", true, true),
];

fn draw(name: &str, frame: usize) -> Canvas {
    let mut canvas = Canvas::new();
    let (w, h) = (f64::from(SIZE.0), f64::from(SIZE.1));
    let page = Rect::from_xywh(0.0, 0.0, w, h);
    let brand = |i: usize, f: usize| ColorRamp::from([
        Color::rgb((99 + i * 7 % 60) as u8, 102, (241 - f % 60) as u8), Color::rgb(236, (72 + i * 3 % 50) as u8, 153)]);
    let across = |r: Rect<f64>, ramp| Shader::linear_gradient(Offset::new(r.left(), r.top()), Offset::new(r.right(), r.bottom()), ramp, TileMode::Clamp);
    let fill = |shader| Paint::fill(Color::WHITE).with_shader(shader);
    let middle = Offset::new(w / 2.0, h / 2.0);
    let grid = |cols: usize, rows: usize, inset: f64| (0..cols * rows).map(move |i| {
        let (cw, ch) = (w / cols as f64, h / rows as f64);
        Rect::from_xywh((i % cols) as f64 * cw + inset, (i / cols) as f64 * ch + inset, cw - 2.0 * inset, ch - 2.0 * inset)
    });
    match name {
        "page_color" => canvas.draw_rect(page, &Paint::fill(Color::rgb(99, 102, 241))),
        "page_linear" => canvas.draw_rect(page, &fill(across(page, brand(0, 0)))),
        "page_vivid" => canvas.draw_rect(page, &fill(across(page, ColorRamp::from([Color::RED, Color::BLUE])))),
        "page_radial" => canvas.draw_rect(page, &fill(Shader::radial_gradient(middle, 900.0, brand(0, 0), TileMode::Clamp, None, None))),
        "page_sweep" => canvas.draw_rect(page, &fill(Shader::sweep_gradient(middle, brand(0, 0), TileMode::Clamp, 0.0, std::f64::consts::TAU))),
        "page_hard_edge" => canvas.draw_rect(page, &fill(across(page, ColorRamp::from([
            (0.0, Color::rgb(99, 102, 241)), (0.5, Color::rgb(200, 90, 180)), (0.5, Color::rgb(40, 90, 180)), (1.0, Color::rgb(236, 72, 153))])))),
        "chips_2000" => for (i, r) in grid(50, 40, 3.0).enumerate() {
            canvas.draw_rrect(RRect::from_rect_circular(r, 6.0), &fill(across(r, brand(i, 0))));
        },
        "blobs_60" => for (i, r) in grid(10, 6, 4.0).enumerate() {
            let p = |x: f64, y: f64| Point::new(r.left() + x * r.width(), r.top() + y * r.height());
            let mut path = Path::new();
            path.move_to(p(0.0, 0.5));
            path.cubic_to(p(0.0, 0.0), p(0.6, 0.0), p(0.7, 0.2));
            path.cubic_to(p(0.8, 0.4), p(1.0, 0.3), p(1.0, 0.6));
            path.cubic_to(p(1.0, 1.0), p(0.0, 1.0), p(0.0, 0.5));
            path.close();
            canvas.draw_path(&path, &fill(across(r, brand(i, 0))));
        },
        _ => for (i, r) in grid(20, 10, 4.0).enumerate() {
            let f = if name.ends_with("moving") { frame } else { 0 };
            canvas.draw_rrect(RRect::from_rect_circular(r, 12.0), &fill(across(r, brand(i, f))));
        },
    }
    canvas
}

fn main() {
    let frames: usize = std::env::args().nth(1).map_or(120, |a| a.parse().unwrap());
    let instance = wgpu::Instance::new(
        wgpu::InstanceDescriptor::new_without_display_handle_from_env(),
    );
    let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
        &instance, None,
    ))
    .unwrap();
    println!("{:?}", adapter.get_info());
    let stamps = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let has_stamps = adapter.features().contains(stamps);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features()
            & (wgpu::Features::DUAL_SOURCE_BLENDING
                | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
                | stamps),
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let (device, queue) = (Arc::new(device), Arc::new(queue));
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: SIZE.0, height: SIZE.1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let clock = has_stamps.then(|| Clock::new(&device, &queue));
    println!("scene: GPU us, CPU us, and the work of a frame");
    for scene in &SCENES {
        let (gpu, cpu, work) = run(*scene, frames, &device, &queue, &target, format, clock.as_ref());
        println!("{:18} {gpu:8.1} {cpu:7.1}   {work}", scene.0);
    }
}

struct Clock {
    set: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    read: wgpu::Buffer,
    period: f32,
}

impl Clock {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buffer = |usage| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            set: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            read: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            period: queue.get_timestamp_period(),
        }
    }

    fn stamp(&self, device: &wgpu::Device, at: u32) -> wgpu::CommandBuffer {
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.write_timestamp(&self.set, at);
        if at == 1 {
            encoder.resolve_query_set(&self.set, 0..2, &self.resolved, 0);
            encoder.copy_buffer_to_buffer(&self.resolved, 0, &self.read, 0, 16);
        }
        encoder.finish()
    }

    fn micros(&self, device: &wgpu::Device) -> f64 {
        self.read.slice(..).map_async(wgpu::MapMode::Read, |_| ());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let ticks = {
            let view = self.read.slice(..).get_mapped_range().unwrap();
            let at = |i: usize| u64::from_le_bytes(view[i * 8..i * 8 + 8].try_into().unwrap());
            at(1).saturating_sub(at(0))
        };
        self.read.unmap();
        ticks as f64 * f64::from(self.period) / 1000.0
    }
}

fn run(
    (name, anew, _): (&str, bool, bool), frames: usize, device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>,
    target: &wgpu::Texture, format: wgpu::TextureFormat, clock: Option<&Clock>,
) -> (f64, f64, String) {
    let mut painter = FramePainter::with_shared_device(Arc::clone(device), Arc::clone(queue), format, SIZE);
    let mut owner = SceneOwner::new();
    let page = {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let page = writer.mint_node();
        let mut own = BoundaryContent::builder();
        let version = writer.next_content_version().unwrap();
        own.chunk(Arc::new(Chunk::new(RenderId::new(3), 0, version, draw(name, 0).finish())));
        writer.push(SceneOp::Publish { node: page, content: Arc::new(own.finish()) });
        let mut top = BoundaryContent::builder();
        top.slot(page);
        writer.push(SceneOp::Publish { node: root, content: Arc::new(top.finish()) });
        page
    };
    let surface = SurfaceKey { size: SIZE, generation: flui_foundation::SurfaceGeneration::ZERO };
    owner.apply(surface).unwrap();
    let (mut gpu, mut cpu, mut work) = (Vec::new(), Vec::new(), None);
    for frame in 0..frames {
        let mut writer = owner.writer();
        if anew {
            let mut own = BoundaryContent::builder();
            let version = writer.next_content_version().unwrap();
            own.chunk(Arc::new(Chunk::new(RenderId::new(3), 0, version, draw(name, frame).finish())));
            writer.push(SceneOp::Publish { node: page, content: Arc::new(own.finish()) });
        }
        let placement = Placement::try_new(Offset::new(0.0, (frame % 8) as f64)).unwrap();
        writer.push(SceneOp::Place { node: page, placement });
        owner.apply(surface).unwrap();
        let scene = Scene::from_version(owner.current().clone());
        let start = std::time::Instant::now();
        painter.begin_frame().unwrap();
        record_scene_version(&mut painter, scene.version()).unwrap();
        let mut enc = FrameEncoder::new(device, None);
        painter.render_to_texture(target, &mut enc).unwrap();
        work = Some(enc.work());
        let commands = enc.finish();
        let encoded = start.elapsed();
        let first = clock.map(|clock| clock.stamp(device, 0));
        let last = clock.map(|clock| clock.stamp(device, 1));
        queue.submit(first.into_iter().chain(commands).chain(last));
        painter.finish_frame();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let _ = owner.completed(Some(scene.version().id()));
        let drawn = clock.map_or(0.0, |clock| clock.micros(device));
        if frame >= frames / 4 {
            gpu.push(drawn);
            cpu.push(encoded.as_secs_f64() * 1e6);
        }
    }
    let median = |mut all: Vec<f64>| { all.sort_by(f64::total_cmp); all[all.len() / 2] };
    (median(gpu), median(cpu), format!("{:?}", work.unwrap()))
}
