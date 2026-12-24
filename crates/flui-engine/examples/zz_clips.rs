//! Throwaway: draws under rounded clips beside the same draws under none, timed on the adapter
//! `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` name, to find what costs the GPU most.
//! `cargo run --release --features testing --example zz_clips -- <scene|all> <frames>`
//! Every scene moves by whole pixels each frame, as a scrolled page does.
#![allow(missing_docs, clippy::all, clippy::pedantic, reason = "throwaway")]
use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_foundation::{RenderId, TextDirection};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, Placement, Scene, SceneOp, SceneOwner,
    SurfaceKey,
};
use flui_painting::parley_text::ParagraphSpec;
use flui_painting::styling::Color;
use flui_painting::{
    Canvas, FontCollection, TextContext,
    paint::{BlendMode, Clip, ClipOp, Image, ImageFilter, Paint, Path, Shader, TileMode},
};
use std::sync::Arc;

const SIZE: (u32, u32) = (1920, 1080);

/// The cells of a page: 24 cards of 300 by 240.
fn cells() -> impl Iterator<Item = (usize, Rect<f64>)> {
    (0..24).map(|at| {
        let (column, row) = ((at % 6) as f64, (at / 6) as f64);
        (at, Rect::from_xywh(12.0 + column * 316.0, 12.0 + row * 256.0, 300.0, 240.0))
    })
}

fn color(at: usize) -> Color {
    Color::rgb((at * 37 % 200) as u8, (at * 91 % 220) as u8, 160)
}

fn star(within: Rect<f64>, points: usize) -> Path {
    let (cx, cy) = (within.left() + within.width() / 2.0, within.top() + within.height() / 2.0);
    let mut path = Path::new();
    for at in 0..points * 2 {
        let angle = at as f64 * std::f64::consts::PI / points as f64;
        let reach = within.height() / if at % 2 == 0 { 2.0 } else { 4.0 };
        let to = Point::new(cx + reach * angle.cos(), cy + reach * angle.sin());
        if at == 0 {
            path.move_to(to);
        } else {
            path.line_to(to);
        }
    }
    path.close();
    path
}


const SCENES: [&str; 17] = [
    "nothing", "cards", "cards_clip", "pictures", "pictures_clip", "avatars", "avatars_clip", "page",
    "page_clip", "gradients", "gradients_clip", "shadows", "shadows_clip", "boxes", "boxes_clip",
    "turned_clip", "nested_clip",
];

fn main() {
    let which = std::env::args().nth(1).unwrap_or("all".into());
    let frames: usize = std::env::args().nth(2).map_or(120, |a| a.parse().unwrap());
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
    println!("scene            GPU us  frame us  CPU us  passes draws masks upload");
    for name in SCENES {
        if which == "all" || which == name {
            run(name, frames, &device, &queue, &target, format, clock.as_ref());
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
    name: &str,
    frames: usize,
    device: &Arc<wgpu::Device>,
    queue: &Arc<wgpu::Queue>,
    target: &wgpu::Texture,
    format: wgpu::TextureFormat,
    clock: Option<&Clock>,
) {
    let mut painter =
        FramePainter::with_shared_device(Arc::clone(device), Arc::clone(queue), format, SIZE);
    let mut text = TextContext::new(&FontCollection::new());
    let mut line = |canvas: &mut Canvas, s: String, x: f64, y: f64| {
        let spans = [(s, None)];
        let shaped = text
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                default_style: None,
                font_size: 14.0,
                max_width: Some(1900.0),
                min_width: 0.0,
                text_align: flui_painting::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: flui_painting::typography::TextOverflow::Visible,
                max_height: None,
            })
            .unwrap()
            .to_shaped();
        canvas.draw_paragraph(&Arc::new(shaped), Offset::new(x, y), Color::BLACK);
    };
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    let words = "the quick brown fox jumps over the lazy dog and runs away from it ";
    let image = |side: u32, at: usize| {
        let pixels = (0..side as usize * side as usize * 4).map(|p| (p * (at + 3) % 251) as u8 | 1);
        Image::from_rgba8(side, side, pixels.collect::<Vec<_>>())
    };
    let mut back = Canvas::new();
    back.draw_rect(whole, &Paint::fill(Color::rgb(238, 240, 244)));
    if name.starts_with("backdrop") {
        for (at, cell) in cells() {
            back.draw_rect(cell, &Paint::fill(color(at)));
        }
    }
    let mut canvas = Canvas::new();
    let round = |cell, radius| RRect::from_rect_circular(cell, radius);
    let (kind, clipped) = name.strip_suffix("_clip").map_or((name, false), |kind| (kind, true));
    let clip = |canvas: &mut Canvas, shape: RRect| {
        canvas.save();
        if clipped {
            canvas.clip_rrect_with(shape, ClipOp::Intersect, Clip::AntiAlias);
        }
    };
    let faces: Vec<Image> = (0..8).map(|at| image(64, at)).collect();
    let mut card = |canvas: &mut Canvas, cell: Rect<f64>| {
        canvas.draw_rect(cell, &Paint::fill(Color::WHITE));
        for row in 0..11 {
            line(canvas, words[..36].into(), cell.left() + 6.0, cell.top() + 4.0 + row as f64 * 21.0);
        }
    };
    match kind {
        "nothing" => canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 1.0, 1.0), &Paint::fill(Color::RED)),
        "avatars" => {
            for at in 0..192 {
                let (column, row) = ((at % 16) as f64, (at / 16) as f64);
                let cell = Rect::from_xywh(8.0 + column * 118.0, 8.0 + row * 88.0, 80.0, 80.0);
                clip(&mut canvas, round(cell, 40.0));
                canvas.draw_image(faces[at % 8].clone(), cell, None);
                canvas.restore();
            }
        }
        "page" => {
            clip(&mut canvas, round(Rect::from_xywh(8.0, 8.0, 1904.0, 1040.0), 28.0));
            canvas.draw_rect(whole, &Paint::fill(Color::WHITE));
            for (at, cell) in cells() {
                canvas.draw_rect(cell, &Paint::fill(color(at)));
                card(&mut canvas, Rect::from_xywh(cell.left() + 20.0, cell.top() + 20.0, 260.0, 200.0));
            }
            canvas.restore();
        }
        "boxes" => {
            clip(&mut canvas, round(Rect::from_xywh(8.0, 8.0, 1904.0, 1040.0), 28.0));
            for at in 0..1200 {
                let (column, row) = ((at % 48) as f64, (at / 48) as f64);
                let cell = Rect::from_xywh(4.0 + column * 40.0, 4.0 + row * 42.0, 37.0, 39.0);
                canvas.draw_rrect(round(cell, 6.0), &Paint::fill(color(at)));
            }
            canvas.restore();
        }
        _ => {
            for (at, cell) in cells() {
                match kind {
                    "cards" => {
                        clip(&mut canvas, round(cell, 16.0));
                        card(&mut canvas, cell);
                    }
                    "pictures" => {
                        clip(&mut canvas, round(cell, 16.0));
                        canvas.draw_image(faces[at % 8].clone(), cell, None);
                    }
                    "gradients" => {
                        clip(&mut canvas, round(cell, 16.0));
                        canvas.draw_rect(cell, &Paint::fill(Color::RED).with_shader(Shader::linear_gradient(
                            Offset::new(cell.left(), cell.top()), Offset::new(cell.right(), cell.bottom()),
                            [color(at), Color::WHITE, color(at + 5)], TileMode::Clamp)));
                    }
                    "shadows" => {
                        clip(&mut canvas, round(cell, 16.0));
                        let box_of = Rect::from_xywh(cell.left() + 20.0, cell.top() + 20.0, 260.0, 200.0);
                        canvas.draw_shadow(&Path::from_rrect(round(box_of, 16.0)), Color::BLACK, 4.0);
                    }
                    "turned" => {
                        canvas.save();
                        canvas.translate(cell.left() + 150.0, cell.top() + 120.0);
                        canvas.rotate(0.2);
                        let cell = Rect::from_xywh(-130.0, -90.0, 260.0, 180.0);
                        clip(&mut canvas, round(cell, 24.0));
                        canvas.draw_image(faces[at % 8].clone(), cell, None);
                        canvas.restore();
                    }
                    "nested" => {
                        clip(&mut canvas, round(cell, 16.0));
                        let inner = Rect::from_xywh(cell.left() + 8.0, cell.top() - 8.0, 260.0, 200.0);
                        canvas.clip_rrect_with(round(inner, 40.0), ClipOp::Intersect, Clip::AntiAlias);
                        canvas.draw_image(faces[at % 8].clone(), cell, None);
                    }
                    other => panic!("no scene {other}"),
                }
                canvas.restore();
            }
        }
    }
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let page = writer.mint_node();
    let mut own = BoundaryContent::builder();
    let version = writer.next_content_version().unwrap();
    let blur = match name {
        "backdrop_8" | "layer_blur_8" => Some(8.0),
        "backdrop_30" => Some(30.0),
        _ => None,
    };
    if name.starts_with("backdrop") {
        for (at, cell) in cells() {
            let filter = ImageFilter::blur(blur.unwrap());
            own.push_effect(BackdropFilterLayer::new(filter, BlendMode::SrcOver, cell), RenderId::new(3), at as u32 + 1);
            own.pop_effect();
        }
    } else if name == "layer_blur_8" {
        own.push_effect(flui_layer::ImageFilterLayer::new(ImageFilter::blur(8.0)), RenderId::new(3), 1);
        own.chunk(Arc::new(Chunk::new(RenderId::new(3), 0, version, canvas.finish())));
        own.pop_effect();
    } else {
        own.chunk(Arc::new(Chunk::new(RenderId::new(3), 0, version, canvas.finish())));
    }
    writer.push(SceneOp::Publish { node: page, content: Arc::new(own.finish()) });
    let version = writer.next_content_version().unwrap();
    let mut top = BoundaryContent::builder();
    top.chunk(Arc::new(Chunk::new(RenderId::new(2), 0, version, back.finish())));
    top.slot(page);
    writer.push(SceneOp::Publish { node: root, content: Arc::new(top.finish()) });
    let surface = SurfaceKey { size: SIZE, generation: flui_foundation::SurfaceGeneration::ZERO };
    owner.apply(surface).unwrap();
    let (mut gpu, mut whole_frame, mut cpu) = (Vec::new(), Vec::new(), Vec::new());
    let mut work = None;
    for frame in 0..frames {
        let mut writer = owner.writer();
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
    println!(
        "{name:16} {:6.0}  {:8.0}  {:6.0}  {work:?}",
        median(gpu),
        median(whole_frame),
        median(cpu),
    );
}
