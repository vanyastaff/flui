//! Throwaway: path fills and strokes through the engine's own routes: tiles, triangles of the same cache
//! entries, and the mesh at four samples that `Paint::shares_edges` keeps. Needs routes.patch.
//! `cargo run --release -p flui-engine --features testing,vulkan --example zz_routes -- <scene|all> <frames>`
//! `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` name the adapter. Every scene moves by whole pixels each frame.
#![allow(missing_docs, clippy::all, clippy::pedantic, reason = "throwaway")]
use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, Point, Rect};
use flui_layer::{BoundaryContent, Chunk, Placement, Scene, SceneOp, SceneOwner, SurfaceKey};
use flui_painting::styling::Color;
use flui_painting::{
    Canvas,
    paint::{DashPattern, Paint, Path, PathFillType, StrokeCap, StrokeJoin},
};
use std::sync::Arc;

const SIZE: (u32, u32) = (1920, 1080);

fn star(points: usize, inner: f64) -> Path {
    let mut path = Path::new();
    for i in 0..points * 2 {
        let a = i as f64 / (points * 2) as f64 * std::f64::consts::TAU;
        let r = if i % 2 == 0 { 1.0 } else { inner };
        let p = Point::new(r * a.cos(), r * a.sin());
        if i == 0 {
            path.move_to(p)
        } else {
            path.line_to(p)
        }
    }
    path.close();
    path
}

fn blob() -> Path {
    let mut path = Path::new();
    let p = |x: f64, y: f64| Point::new(x / 80.0, y / 80.0);
    path.move_to(p(-60.0, 0.0));
    path.cubic_to(p(-60.0, -80.0), p(10.0, -70.0), p(20.0, -20.0));
    path.cubic_to(p(30.0, 10.0), p(80.0, -30.0), p(70.0, 30.0));
    path.cubic_to(p(60.0, 90.0), p(-60.0, 80.0), p(-60.0, 0.0));
    path.close();
    path.move_to(p(-20.0, 10.0));
    path.line_to(p(-20.0, 40.0));
    path.line_to(p(15.0, 40.0));
    path.line_to(p(15.0, 10.0));
    path.close();
    path
}

fn ring() -> Path {
    let mut path = Path::circle(Point::new(0.0, 0.0), 1.0);
    path.add_oval(Rect::from_ltrb(-0.6, -0.6, 0.6, 0.6));
    path
}

/// A letter-like outline: a stem and two bowls with their counters.
fn letter() -> Path {
    let mut path = Path::new();
    let p = |x: f64, y: f64| Point::new(x, y);
    path.move_to(p(-0.6, -1.0));
    path.line_to(p(0.1, -1.0));
    path.cubic_to(p(0.7, -1.0), p(0.7, -0.05), p(0.15, -0.05));
    path.cubic_to(p(0.85, -0.05), p(0.85, 1.0), p(0.1, 1.0));
    path.line_to(p(-0.6, 1.0));
    path.close();
    path.move_to(p(-0.3, -0.75));
    path.line_to(p(-0.3, -0.2));
    path.line_to(p(0.0, -0.2));
    path.cubic_to(p(0.3, -0.2), p(0.3, -0.75), p(0.0, -0.75));
    path.close();
    path.move_to(p(-0.3, 0.1));
    path.line_to(p(-0.3, 0.75));
    path.line_to(p(0.05, 0.75));
    path.cubic_to(p(0.4, 0.75), p(0.4, 0.1), p(0.05, 0.1));
    path.close();
    path
}

fn shapes() -> Vec<Path> {
    let mut ring = ring();
    ring.set_fill_type(PathFillType::EvenOdd);
    let arc = Path::arc(Rect::from_ltrb(-1.0, -1.0, 1.0, 1.0), -1.5, 4.2);
    let mut chart = Path::new();
    for i in 0..200 {
        let x = i as f64 / 100.0 - 1.0;
        let p = Point::new(x, 0.3 * (x * 9.0).sin() + 0.08 * (i as f64 * 1.7).sin());
        if i == 0 {
            chart.move_to(p)
        } else {
            chart.line_to(p)
        }
    }
    vec![
        Path::circle(Point::new(0.0, 0.0), 1.0),
        star(5, 0.4),
        star(12, 0.8),
        blob(),
        ring,
        letter(),
        arc,
        chart,
    ]
}

/// Name, columns, rows, radius in pixels, turn in degrees, one shape alone, a scale per copy.
type Row = (
    &'static str,
    usize,
    usize,
    f64,
    f64,
    Option<usize>,
    bool,
    f64,
);
const SCENES: [Row; 31] = [
    ("one_icon_24", 1, 1, 12.0, 0.0, Some(3), false, 0.0),
    ("toolbar_12x24", 12, 1, 12.0, 0.0, None, false, 0.0),
    ("icons_16", 24, 16, 8.0, 0.0, None, false, 0.0),
    ("icons_24", 24, 16, 12.0, 0.0, None, false, 0.0),
    ("icons_24_turned", 24, 16, 12.0, 30.0, None, false, 0.0),
    ("icons_24_distinct", 24, 16, 12.0, 0.0, None, true, 0.0),
    ("icons_32", 24, 16, 16.0, 0.0, None, false, 0.0),
    ("icons_48", 24, 16, 24.0, 0.0, None, false, 0.0),
    ("letters_10", 60, 40, 5.0, 0.0, Some(5), false, 0.0),
    ("letters_14", 60, 40, 7.0, 0.0, Some(5), false, 0.0),
    ("letters_20", 60, 40, 10.0, 0.0, Some(5), false, 0.0),
    ("letters_28", 60, 30, 14.0, 0.0, Some(5), false, 0.0),
    ("letters_40", 40, 24, 20.0, 0.0, Some(5), false, 0.0),
    ("letters_56", 30, 16, 28.0, 0.0, Some(5), false, 0.0),
    ("gears_24", 24, 16, 12.0, 0.0, Some(2), false, 0.0),
    ("blobs_24", 24, 16, 12.0, 0.0, Some(3), false, 0.0),
    ("shapes_100", 16, 9, 50.0, 0.0, None, false, 0.0),
    ("shapes_200", 8, 5, 100.0, 0.0, None, false, 0.0),
    ("shapes_200_turned", 8, 5, 100.0, 17.0, None, false, 0.0),
    ("shapes_900", 3, 2, 450.0, 0.0, None, false, 0.0),
    // Strokes: the last number is the width in pixels, a dashed one is below zero.
    ("s_progress_48", 1, 1, 22.0, 0.0, Some(6), false, 4.0),
    ("s_chart_1", 1, 1, 900.0, 0.0, Some(7), false, 2.0),
    ("s_charts_6", 2, 3, 420.0, 0.0, Some(7), false, 2.0),
    ("s_icons_24", 24, 16, 11.0, 0.0, None, false, 2.0),
    ("s_icons_24_distinct", 24, 16, 11.0, 0.0, None, true, 2.0),
    ("s_circles_40", 24, 16, 20.0, 0.0, Some(0), false, 1.0),
    ("s_letters_20", 60, 40, 10.0, 0.0, Some(5), false, 1.0),
    ("s_shapes_100", 16, 9, 50.0, 0.0, None, false, 3.0),
    ("s_shapes_200", 8, 5, 100.0, 0.0, None, false, 6.0),
    ("s_shapes_900", 3, 2, 450.0, 0.0, None, false, 4.0),
    ("s_dashed_200", 8, 5, 100.0, 0.0, None, false, -3.0),
];

fn canvas_of(row: &Row, shared: bool) -> Canvas {
    let &(_, cols, rows, radius, turn, only, distinct, width) = row;
    let shapes = shapes();
    let mut canvas = Canvas::new();
    for i in 0..cols * rows {
        let (col, line) = (i % cols, i / cols);
        let part = (i as f64 * 0.37).fract();
        let color = Color::rgb((40 + i * 37 % 160) as u8, (60 + i * 91 % 140) as u8, 160);
        canvas.save();
        canvas.translate(
            (col as f64 + 0.5) * f64::from(SIZE.0) / cols as f64 + part,
            (line as f64 + 0.5) * f64::from(SIZE.1) / rows as f64 + part * 0.7,
        );
        canvas.rotate(turn.to_radians());
        let shape = &shapes[only.unwrap_or(i % 6)];
        // The path itself is in pixels, as an application's icon is.
        let grown = if distinct {
            radius * (1.0 + i as f64 * 0.0007)
        } else {
            radius
        };
        let path = shape
            .transform(&flui_foundation::geometry::Matrix4::scaling(
                grown, grown, 1.0,
            ))
            .unwrap();
        let mut paint = if width == 0.0 {
            Paint::fill(color)
        } else {
            Paint::stroke(color, width.abs())
                .with_stroke_cap(StrokeCap::Round)
                .with_stroke_join(StrokeJoin::Round)
        };
        if std::env::var_os("GRAD").is_some() {
            paint = paint.with_shader(flui_painting::paint::Shader::linear_gradient(
                Offset::new(-radius, -radius),
                Offset::new(radius, radius),
                [Color::rgb(220, 60, 40), Color::rgb(40, 90, 230)],
                flui_painting::paint::TileMode::Clamp,
            ));
        }
        if width < 0.0 {
            paint.dash_pattern = Some(DashPattern::new(vec![12.0, 8.0], 0.0));
        }
        canvas.draw_path(&path, &paint.with_shared_edges(shared));
        canvas.restore();
    }
    canvas
}

fn main() {
    let which = std::env::args().nth(1).unwrap_or("all".into());
    let frames: usize = std::env::args().nth(2).map_or(120, |a| a.parse().unwrap());
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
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
        size: wgpu::Extent3d {
            width: SIZE.0,
            height: SIZE.1,
            depth_or_array_layers: 1,
        },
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

    println!(
        "scene: GPU us, frame us, CPU us of tiles | triangles | mesh, and what the engine chose"
    );
    for row in &SCENES {
        if which == "all" || which == row.0 {
            // The two routes in turn, twice over, so a clock that moves meets both.
            let mut both = [None, None, None];
            for _ in 0..2 {
                for at in 0..3 {
                    let (shared, triangles) = (at == 2, [Some(false), Some(true), None][at]);
                    let now = run(
                        row,
                        shared,
                        triangles,
                        frames,
                        &device,
                        &queue,
                        &target,
                        format,
                        clock.as_ref(),
                    );
                    let best: &mut Option<([f64; 3], String, &'static str)> = &mut both[at];
                    if best.as_ref().is_none_or(|best| now.0[0] < best.0[0]) {
                        *best = Some(now);
                    }
                }
            }
            let own = run(
                row,
                false,
                None,
                4,
                &device,
                &queue,
                &target,
                format,
                clock.as_ref(),
            );
            let [tiles, three, mesh] = both.map(Option::unwrap);
            println!(
                "{:20} {:7.1} {:6.0} {:5.0} | {:7.1} {:6.0} {:5.0} | {:7.1} {:6.0} {:5.0} | {}",
                row.0,
                tiles.0[0],
                tiles.0[1],
                tiles.0[2],
                three.0[0],
                three.0[1],
                three.0[2],
                mesh.0[0],
                mesh.0[1],
                mesh.0[2],
                own.2,
            );
            println!(
                "    tiles {}\n    three {}\n    mesh  {}",
                tiles.1, three.1, mesh.1
            );
        }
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
    row: &Row,
    shared: bool,
    triangles: Option<bool>,
    frames: usize,
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    target: &wgpu::Texture,
    format: wgpu::TextureFormat,
    clock: Option<&Clock>,
) -> ([f64; 3], String, &'static str) {
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(device), Arc::clone(queue), format, SIZE);
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    let mut back = Canvas::new();
    back.draw_rect(whole, &Paint::fill(Color::rgb(238, 240, 244)));
    let canvas = canvas_of(row, shared);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let page = writer.mint_node();
    let mut own = BoundaryContent::builder();
    let version = writer.next_content_version().unwrap();
    own.chunk(Arc::new(Chunk::new(
        RenderId::new(3),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(SceneOp::Publish {
        node: page,
        content: Arc::new(own.finish()),
    });
    let version = writer.next_content_version().unwrap();
    let mut top = BoundaryContent::builder();
    top.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        version,
        back.finish(),
    )));
    top.slot(page);
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(top.finish()),
    });
    let surface = SurfaceKey {
        size: SIZE,
        generation: flui_foundation::SurfaceGeneration::ZERO,
    };
    owner.apply(surface).unwrap();
    let (mut gpu, mut whole_frame, mut cpu) = (Vec::new(), Vec::new(), Vec::new());
    let mut work = None;
    for frame in 0..frames {
        let mut writer = owner.writer();
        let placement = Placement::try_new(Offset::new(0.0, (frame % 8) as f64)).unwrap();
        writer.push(SceneOp::Place {
            node: page,
            placement,
        });
        owner.apply(surface).unwrap();
        let scene = Scene::from_version(owner.current().clone());
        let start = std::time::Instant::now();
        painter.zz_route(triangles);
        painter.begin_frame().unwrap();
        record_scene_version(&mut painter, scene.version()).unwrap();
        let mut enc = FrameEncoder::new(device, None);
        painter.render_to_texture(target, &mut enc).unwrap();
        work = Some(enc.work());
        let frame_commands = enc.finish();
        let encoded = start.elapsed();
        let first = clock.map(|clock| clock.stamp(device, 0));
        let last = clock.map(|clock| clock.stamp(device, 1));
        queue.submit(first.into_iter().chain(frame_commands).chain(last));
        painter.finish_frame();
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let done = start.elapsed();
        let _ = owner.completed(Some(scene.version().id()));
        let drawn = clock.map_or(0.0, |clock| clock.micros(device));
        if frame >= frames / 4 {
            gpu.push(drawn);
            whole_frame.push(done.as_secs_f64() * 1e6);
            cpu.push(encoded.as_secs_f64() * 1e6);
        }
    }
    let median = |mut all: Vec<f64>| {
        all.sort_by(f64::total_cmp);
        all[all.len() / 2]
    };
    let work = work.unwrap();
    (
        [median(gpu), median(whole_frame), median(cpu)],
        format!("{work:?}"),
        painter.zz_drew(),
    )
}
