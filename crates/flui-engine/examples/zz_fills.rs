//! Throwaway: fills by image shaders and fragment programs, and shadows, timed on the adapter
//! that `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` name. `zz_fills SCENE_OR_ALL FRAMES`.
//! The page moves by whole pixels each frame, as a scrolled one does.
#![allow(missing_docs, unused, clippy::all, clippy::pedantic, reason = "throwaway")]
use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_foundation::RenderId;
use flui_foundation::geometry::{Offset, RRect, Rect};
use flui_layer::{BoundaryContent, Chunk, Placement, Scene, SceneOp, SceneOwner, SurfaceKey};
use flui_painting::paint::{
    BlendMode, Clip, ClipOp, FilterQuality, FragmentProgram, GainMap, GainMapChannels,
    GainMapMetadata, GainMapPixels, Image, ImagePixels, ImageRange, ImageShader, Paint, Path,
    Shader, TileMode,
};
use flui_painting::{BlurSigma, BoxShadowSide, Canvas, styling::Color};
use std::sync::Arc;

const SIZE: (u32, u32) = (1920, 1080);

const SCENES: [&str; 20] = [
    "nothing",
    "low",
    "shader_low",
    "shader_medium",
    "shader_none",
    "shader_high_up",
    "shader_decal",
    "shader_tiles",
    "shader_gain",
    "shader_straight_low",
    "fill_avatars",
    "fill_program",
    "fill_rows",
    "fill_clip",
    "fill_src",
    "shadow_4",
    "shadow_24",
    "shadow_clip",
    "shadow_24_clip",
    "shadow_inset_clip",
];

/// The cards of a page: 24 of 300 by 240.
fn cells() -> Vec< Rect< f64>> {
    let place = |at: usize| {
        let (column, row) = ((at % 6) as f64, (at / 6) as f64);
        Rect::from_xywh(12.0 + column * 316.0, 12.0 + row * 256.0, 300.0, 240.0)
    };
    (0..24).map(place).collect()
}

fn color(at: usize) -> Color {
    Color::rgb((at * 37 % 200) as u8, (at * 91 % 220) as u8, 160)
}

fn image(side: u32, at: usize) -> Image {
    let texel = |p: usize| if p % 4 == 3 { 255 } else { (p * (at + 3) % 251) as u8 | 1 };
    let pixels: Vec< u8> = (0..side as usize * side as usize * 4).map(texel).collect();
    Image::from_rgba8(side, side, pixels)
}

fn program() -> FragmentProgram {
    let source = "fn flui_fragment(at: vec2f, uv: vec2f) -> vec4f {
        let wave = 0.5 + 0.5 * sin(uv.x * 12.0 + uv.y * 7.0);
        return vec4f(mix(vec3f(0.1, 0.3, 0.9), vec3f(0.9, 0.5, 0.2), wave), 1.0);
    }";
    FragmentProgram::try_new("waves", source, 0).unwrap()
}

/// The fill of a card by an image shader of one kind.
fn tiled(name: &str, at: usize, cell: Rect< f64>) -> Shader {
    let (side, quality) = match name {
        "shader_none" => (512, FilterQuality::None),
        "shader_medium" | "shader_tiles" => (512, FilterQuality::Medium),
        "shader_high_up" => (64, FilterQuality::High),
        _ => (512, FilterQuality::Low),
    };
    let drawn = match name {
        "shader_gain" => {
            let half = side / 2;
            let samples = (0..half * half).map(|p| (p * 7 % 251) as u8).collect();
            let map = GainMapPixels::try_new(half, half, GainMapChannels::One, samples).unwrap();
            let metadata = GainMapMetadata::new(2.0, 0.0).gain_min([-1.0; 3]).gain_max([0.5; 3]);
            let map = GainMap::try_new(map, metadata).unwrap();
            image(side, at).try_with_range(ImageRange::GainMapped(map)).unwrap()
        }
        "shader_straight_low" => {
            let half = |p: usize| (0x3800_u16 + (p * (at + 3) % 1021) as u16).to_le_bytes();
            let halves: Vec< u8> = (0..side as usize * side as usize * 4).flat_map(half).collect();
            Image::try_from_pixels(side, side, halves, ImagePixels::Rgba16Float).unwrap()
        }
        _ => image(side, at),
    };
    let tile = if name == "shader_decal" { TileMode::Decal } else { TileMode::Repeat };
    let scale = match name {
        "shader_tiles" => cell.width() / 8.0 / f64::from(side),
        "shader_high_up" => cell.width() / f64::from(side),
        _ => 1.0,
    };
    let shader = ImageShader::from_image(drawn, tile, tile)
        .with_transform([[scale, 0.0, 0.0], [0.0, scale, 0.0], [0.0, 0.0, 1.0]])
        .with_filter_quality(quality);
    Shader::image(shader)
}

fn draw(name: &str, canvas: &mut Canvas) {
    let round = |cell, radius| RRect::from_rect_circular(cell, radius);
    let filled = |shader| Paint::fill(Color::RED).with_shader(shader);
    let program = program();
    if name == "nothing" {
        canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 1.0, 1.0), &Paint::fill(Color::RED));
        return;
    }
    // A list of people: a picture or a program's badge in a circle, and a bar beside it.
    if name == "fill_avatars" || name == "fill_rows" {
        let pictures: Vec< Image> = (0..24).map(|at| image(64, at)).collect();
        for at in 0..192 {
            let (column, row) = ((at % 8) as f64, (at / 8) as f64);
            let cell = Rect::from_xywh(8.0 + column * 238.0, 8.0 + row * 44.0, 36.0, 36.0);
            let shader = if name == "fill_rows" {
                Shader::fragment(program.shader())
            } else {
                let picture = pictures[at % 24].clone();
                let picture = ImageShader::from_image(picture, TileMode::Clamp, TileMode::Clamp);
                Shader::image(picture.with_transform([
                    [36.0 / 64.0, 0.0, cell.left()],
                    [0.0, 36.0 / 64.0, cell.top()],
                    [0.0, 0.0, 1.0],
                ]))
            };
            canvas.draw_rrect(round(cell, 18.0), &filled(shader));
            let bar = Rect::from_xywh(cell.right() + 8.0, cell.top() + 14.0, 150.0, 8.0);
            canvas.draw_rrect(round(bar, 4.0), &Paint::fill(color(at)));
        }
        return;
    }
    for (at, cell) in cells().into_iter().enumerate() {
        canvas.save();
        if name.ends_with("_clip") {
            canvas.clip_rrect_with(round(cell, 24.0), ClipOp::Intersect, Clip::AntiAlias);
        }
        let mut cast = |inner: f64, side, sigma| {
            let sigma = BlurSigma::try_new(sigma).unwrap();
            let card = round(cell.expand(-inner), 16.0);
            canvas.draw_box_shadow(card, side, Offset::new(0.0, 4.0), sigma, Color::BLACK);
        };
        match name {
            "low" => {
                let paint = Paint::default().with_filter_quality(FilterQuality::Low);
                canvas.draw_image(image(512, at), cell, Some(&paint));
            }
            "fill_program" => canvas.draw_rect(cell, &filled(Shader::fragment(program.shader()))),
            "fill_src" => {
                let mut paint = filled(tiled(name, at, cell));
                paint.blend_mode = BlendMode::Src;
                canvas.draw_rrect(round(cell, 16.0), &paint);
            }
            "shadow_4" | "shadow_24" => {
                let elevation = if name == "shadow_4" { 4.0 } else { 24.0 };
                canvas.draw_shadow(&Path::from_rrect(round(cell, 16.0)), Color::BLACK, elevation);
            }
            "shadow_clip" => cast(20.0, BoxShadowSide::Outer, 4.0),
            "shadow_24_clip" => cast(20.0, BoxShadowSide::Outer, 24.0),
            "shadow_inset_clip" => cast(0.0, BoxShadowSide::Inset { spread: 2.0 }, 6.0),
            _ => canvas.draw_rect(cell, &filled(tiled(name, at, cell))),
        }
        canvas.restore();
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

fn main() {
    let which = std::env::args().nth(1).unwrap_or("all".into());
    let frames: usize = std::env::args().nth(2).map_or(24, |a| a.parse().unwrap());
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let found = wgpu::util::initialize_adapter_from_env_or_default(&instance, None);
    let adapter = pollster::block_on(found).unwrap();
    println!("{:?}", adapter.get_info());
    let stamps = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let has_stamps = adapter.features().contains(stamps);
    let asked = wgpu::Features::DUAL_SOURCE_BLENDING
        | wgpu::Features::TEXTURE_FORMAT_16BIT_NORM
        | stamps;
    let request = adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: adapter.features() & asked,
        required_limits: adapter.limits(),
        ..Default::default()
    });
    let (device, queue) = pollster::block_on(request).unwrap();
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
    println!("scene                GPU us  frame us  CPU us  passes draws masks groups textures");
    for name in SCENES.into_iter().filter(|name| which == "all" || which == *name) {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            format,
            SIZE,
        );
        let (mut back, mut canvas) = (Canvas::new(), Canvas::new());
        let whole = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
        back.draw_rect(whole, &Paint::fill(Color::rgb(238, 240, 244)));
        draw(name, &mut canvas);
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let page = writer.mint_node();
        for (node, id, list) in [(page, 3, canvas.finish()), (root, 2, back.finish())] {
            let version = writer.next_content_version().unwrap();
            let mut content = BoundaryContent::builder();
            content.chunk(Arc::new(Chunk::new(RenderId::new(id), 0, version, list)));
            if node == root {
                content.slot(page);
            }
            writer.push(SceneOp::Publish { node, content: Arc::new(content.finish()) });
        }
        let surface = SurfaceKey {
            size: SIZE,
            generation: flui_foundation::SurfaceGeneration::ZERO,
        };
        owner.apply(surface).unwrap();
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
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
            let mut encoder = FrameEncoder::new(&device, None);
            painter.render_to_texture(&target, &mut encoder).unwrap();
            work = Some(encoder.work());
            let commands = encoder.finish();
            let encoded = start.elapsed();
            let first = clock.as_ref().map(|clock| clock.stamp(&device, 0));
            let last = clock.as_ref().map(|clock| clock.stamp(&device, 1));
            queue.submit(first.into_iter().chain(commands).chain(last));
            painter.finish_frame();
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            let done = start.elapsed();
            let _ = owner.completed(Some(scene.version().id()));
            let gpu = clock.as_ref().map_or(0.0, |clock| clock.micros(&device));
            if frame >= frames / 4 {
                times[0].push(gpu);
                times[1].push(done.as_secs_f64() * 1e6);
                times[2].push(encoded.as_secs_f64() * 1e6);
            }
        }
        let [gpu, frame, cpu] = times.map(|mut all| {
            all.sort_by(f64::total_cmp);
            all[all.len() / 2]
        });
        let work = work.unwrap();
        println!(
            "{name:18} {gpu:8.0}  {frame:8.0}  {cpu:6.0}  {:6} {:5} {:5} {:6} {:8}",
            work.render_passes,
            work.draws,
            work.clip_masks,
            work.bind_group_creations,
            work.texture_creations,
        );
    }
}
