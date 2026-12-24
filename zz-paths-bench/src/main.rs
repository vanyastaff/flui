//! Times a path's fill drawn as tiles at one sample against a lyon mesh at
//! one and at four samples, on every adapter of the machine.
//!
//! `BENCH_ADAPTER=<part of a name>` keeps the adapters whose name holds it,
//! `WGPU_BACKEND` the backends. Nothing is written but standard output.
#![allow(dead_code, clippy::all)]

#[path = "../../crates/flui-engine/src/record"]
mod record {
    pub mod path_tiles;
}

use flui_foundation::geometry::{Point, Rect};
use flui_painting::paint::{Path, PathCommand};
use lyon::path::Path as LyonPath;
use lyon_tessellation::{BuffersBuilder, FillOptions, FillRule, FillTessellator, FillVertex, VertexBuffers};
use record::path_tiles::{PathTiles, TileBinner, TileScale, TileSegment, TileVertex, contours};
use std::time::{Duration, Instant};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const SHEET_WIDTH: u32 = 1024;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const WARM_UP: usize = 10;
const FRAMES: usize = 30;

const TILES_WGSL: &str = include_str!("../../crates/flui-engine/src/shaders/path_tiles.wgsl");

const MESH_WGSL: &str = "
struct Viewport { size: vec2<f32>, root_origin: vec2<f32> }
@group(0) @binding(0) var<uniform> viewport: Viewport;
struct Out { @builtin(position) position: vec4<f32>, @location(0) color: vec4<f32> }
@vertex fn vs_main(@location(0) at: vec2<f32>, @location(3) a: vec4<f32>, @location(4) t: vec2<f32>, @location(5) color: vec4<f32>) -> Out {
    let world = vec2<f32>(a.x * at.x + a.z * at.y + t.x, a.y * at.x + a.w * at.y + t.y);
    var out: Out;
    out.position = vec4<f32>(world.x / viewport.size.x * 2.0 - 1.0, 1.0 - world.y / viewport.size.y * 2.0, 0.0, 1.0);
    out.color = color;
    return out;
}
@fragment fn fs_main(input: Out) -> @location(0) vec4<f32> {
    return vec4<f32>(input.color.rgb * input.color.a, input.color.a);
}
";

/// The tile shader as a module of its own: the clip and the blend assembly
/// the engine adds are stood in for by a premultiplied output.
fn tiles_wgsl(blocks_of_four: bool) -> String {
    let mut body = TILES_WGSL.replace("@group(3)", "@group(2)");
    if blocks_of_four {
        let single = "        for (var piece = input.pieces.x; piece < input.pieces.x + count; piece++) {
            let texel = vec2<u32>(piece & SHEET_WIDTH_MASK, piece >> SHEET_WIDTH_SHIFT);
            let segment = textureLoad(segment_sheet, texel, 0);
            area += segmentArea((segment.xy - corner) * scale, (segment.zw - corner) * scale);
        }";
        let four = "        for (var piece = input.pieces.x; piece < input.pieces.x + count; piece += 4u) {
            let s0 = textureLoad(segment_sheet, vec2<u32>(piece & SHEET_WIDTH_MASK, piece >> SHEET_WIDTH_SHIFT), 0);
            let s1 = textureLoad(segment_sheet, vec2<u32>((piece + 1u) & SHEET_WIDTH_MASK, (piece + 1u) >> SHEET_WIDTH_SHIFT), 0);
            let s2 = textureLoad(segment_sheet, vec2<u32>((piece + 2u) & SHEET_WIDTH_MASK, (piece + 2u) >> SHEET_WIDTH_SHIFT), 0);
            let s3 = textureLoad(segment_sheet, vec2<u32>((piece + 3u) & SHEET_WIDTH_MASK, (piece + 3u) >> SHEET_WIDTH_SHIFT), 0);
            area += segmentArea((s0.xy - corner) * scale, (s0.zw - corner) * scale)
                + segmentArea((s1.xy - corner) * scale, (s1.zw - corner) * scale)
                + segmentArea((s2.xy - corner) * scale, (s2.zw - corner) * scale)
                + segmentArea((s3.xy - corner) * scale, (s3.zw - corner) * scale);
        }";
        assert!(body.contains(single), "the shader's loop changed: update the bench");
        body = body.replace(single, four);
    }
    format!(
        "struct ShadedFragment {{ color: vec4<f32>, coverage: f32 }}\n\
         struct ClipShape {{ pad: vec4<f32> }}\n\
         fn clipAlpha(frag: vec2<f32>, world: vec2<f32>, c: ClipShape) -> f32 {{ return 1.0 + 0.0 * c.pad.x; }}\n\
         {body}\n\
         @fragment fn fs_main(input: VertexOutput) -> @location(0) vec4<f32> {{\n\
             let s = shadeFragment(input);\n\
             let a = s.color.a * s.coverage;\n\
             return vec4<f32>(s.color.rgb * a, a);\n\
         }}\n"
    )
}

// ---------------------------------------------------------------- shapes

fn star(points: usize, inner: f64) -> Path {
    let mut path = Path::new();
    for i in 0..points * 2 {
        let a = i as f64 / (points * 2) as f64 * std::f64::consts::TAU;
        let r = if i % 2 == 0 { 1.0 } else { inner };
        let p = Point::new(r * a.cos(), r * a.sin());
        if i == 0 { path.move_to(p) } else { path.line_to(p) }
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

struct Shape {
    name: &'static str,
    path: Path,
    even_odd: bool,
}

fn shapes() -> Vec<Shape> {
    vec![
        Shape { name: "circle", path: Path::circle(Point::new(0.0, 0.0), 1.0), even_odd: false },
        Shape { name: "star5", path: star(5, 0.4), even_odd: false },
        Shape { name: "gear", path: star(12, 0.8), even_odd: false },
        Shape { name: "blob", path: blob(), even_odd: false },
        Shape { name: "ring", path: ring(), even_odd: true },
        Shape { name: "letter", path: letter(), even_odd: false },
    ]
}

/// One drawing of a shape: its radius in pixels, its turn and where it goes.
#[derive(Clone, Copy)]
struct Placed {
    shape: usize,
    radius: f64,
    turn: f64,
    at: [f64; 2],
    color: [f32; 4],
}

struct Scene {
    name: &'static str,
    placed: Vec<Placed>,
}

fn grid(name: &'static str, cols: usize, rows: usize, radius: f64, turn: f64, only: Option<usize>) -> Scene {
    let mut placed = Vec::new();
    for row in 0..rows {
        for col in 0..cols {
            let i = row * cols + col;
            let fraction = (i as f64 * 0.37).fract();
            placed.push(Placed {
                shape: only.unwrap_or(i % 6),
                radius,
                turn,
                at: [
                    (col as f64 + 0.5) * f64::from(WIDTH) / cols as f64 + fraction,
                    (row as f64 + 0.5) * f64::from(HEIGHT) / rows as f64 + fraction * 0.7,
                ],
                color: [
                    0.2 + 0.6 * (i % 5) as f32 / 4.0,
                    0.3 + 0.5 * (i % 7) as f32 / 6.0,
                    0.9 - 0.6 * (i % 3) as f32 / 2.0,
                    0.85,
                ],
            });
        }
    }
    Scene { name, placed }
}

fn scenes() -> Vec<Scene> {
    vec![
        grid("icons 24 px, 384", 24, 16, 12.0, 0.0, None),
        grid("icons turned 30", 24, 16, 12.0, 30.0, None),
        grid("letters 14 px, 2400", 60, 40, 7.0, 0.0, Some(5)),
        grid("letters 10 px, 9600", 120, 80, 5.0, 0.0, Some(5)),
        grid("shapes 200 px, 40", 8, 5, 100.0, 0.0, None),
        grid("shapes 200 turned", 8, 5, 100.0, 17.0, None),
        grid("shapes 900 px, 6", 3, 2, 450.0, 0.0, None),
    ]
}

fn linear(placed: &Placed) -> [f64; 4] {
    let (s, c) = placed.turn.to_radians().sin_cos();
    [c * placed.radius, s * placed.radius, -s * placed.radius, c * placed.radius]
}

// ---------------------------------------------------------------- geometry

/// What one route draws for a scene: vertices, indices, instances and one
/// indexed draw a distinct shape and size.
#[derive(Default)]
struct Geometry {
    vertices: Vec<u8>,
    vertex_count: usize,
    indices: Vec<u32>,
    instances: Vec<u8>,
    segments: Vec<TileSegment>,
    /// Indices, base vertex, instances.
    draws: Vec<(std::ops::Range<u32>, i32, std::ops::Range<u32>)>,
    /// What preparing the distinct shapes took on one thread.
    prepared_in: Duration,
}

impl Geometry {
    fn bytes(&self) -> usize {
        self.vertices.len() + self.indices.len() * 4 + self.segments.len() * 16
    }
}

/// The distinct (shape, radius) pairs of a scene, each with its placements.
fn distinct(scene: &Scene) -> Vec<((usize, u64), Vec<Placed>)> {
    let mut groups: Vec<((usize, u64), Vec<Placed>)> = Vec::new();
    for placed in &scene.placed {
        let key = (placed.shape, placed.radius.to_bits());
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(*placed),
            None => groups.push((key, vec![*placed])),
        }
    }
    groups
}

fn tiles_geometry(scene: &Scene, shapes: &[Shape], tile: f64, pad_to_four: bool) -> Geometry {
    let mut out = Geometry::default();
    let mut binner = TileBinner::with_tile(tile);
    let mut edges = Vec::new();
    let mut tiles = PathTiles::default();
    for ((shape, _), placed) in distinct(scene) {
        let shape = &shapes[shape];
        let started = Instant::now();
        let scale = TileScale::of(linear(&placed[0])).expect("a scale");
        contours::lay_out(&shape.path, scale, &mut edges).expect("contours");
        binner.bin(&edges, shape.even_odd, &mut tiles).expect("tiles");
        out.prepared_in += started.elapsed();
        if pad_to_four {
            pad(&mut tiles);
        }
        let base_vertex = out.vertex_count as i32;
        let first_index = out.indices.len() as u32;
        let first_instance = (out.instances.len() / 48) as u32;
        let sheet_base = out.segments.len() as u32;
        out.vertices.extend_from_slice(bytemuck::cast_slice::<TileVertex, u8>(&tiles.vertices));
        out.vertex_count += tiles.vertices.len();
        out.indices.extend_from_slice(&tiles.indices);
        out.segments.extend_from_slice(&tiles.segments);
        let units = scale.units();
        for one in &placed {
            let m = linear(one);
            let affine = [
                (m[0] / units) as f32,
                (m[1] / units) as f32,
                (m[2] / units) as f32,
                (m[3] / units) as f32,
                one.at[0] as f32,
                one.at[1] as f32,
            ];
            out.instances.extend_from_slice(bytemuck::cast_slice(&affine));
            out.instances.extend_from_slice(bytemuck::cast_slice(&one.color));
            out.instances.extend_from_slice(bytemuck::cast_slice(&[sheet_base, u32::from(shape.even_odd)]));
        }
        out.draws.push((
            first_index..out.indices.len() as u32,
            base_vertex,
            first_instance..(out.instances.len() / 48) as u32,
        ));
    }
    out
}

/// Gives every tile a count of pieces that four divides, the added ones
/// being points, which cover nothing.
fn pad(tiles: &mut PathTiles) {
    let mut segments = Vec::with_capacity(tiles.segments.len() * 2);
    let mut moved: Vec<(u32, u32, u32)> = Vec::new();
    for vertex in &mut tiles.vertices {
        let count = vertex.count();
        if count == 0 {
            continue;
        }
        let first = match moved.iter().rev().take(8).find(|(old, _, _)| *old == vertex.first) {
            Some(&(_, new, _)) => new,
            None => {
                let new = segments.len() as u32;
                segments.extend_from_slice(&tiles.segments[vertex.first as usize..(vertex.first + count) as usize]);
                while (segments.len() as u32 - new) % 4 != 0 {
                    segments.push(TileSegment { from: [0.0; 2], to: [0.0; 2] });
                }
                moved.push((vertex.first, new, segments.len() as u32 - new));
                new
            }
        };
        let padded = moved.iter().rev().find(|(_, new, _)| *new == first).unwrap().2;
        vertex.first = first;
        vertex.count_and_winding = (vertex.count_and_winding & 0xffff_0000) | padded;
    }
    tiles.segments = segments;
}

fn mesh_geometry(scene: &Scene, shapes: &[Shape]) -> Geometry {
    let mut out = Geometry::default();
    let mut tessellator = FillTessellator::new();
    for ((shape, _), placed) in distinct(scene) {
        let shape = &shapes[shape];
        let started = Instant::now();
        let mut builder = LyonPath::builder();
        let at = |p: Point<f64>| lyon::math::point(p.x as f32, p.y as f32);
        let mut open = false;
        for command in shape.path.commands() {
            match command {
                PathCommand::MoveTo(p) => {
                    if open {
                        builder.end(true);
                    }
                    builder.begin(at(p));
                    open = true;
                }
                PathCommand::LineTo(p) => {
                    builder.line_to(at(p));
                }
                PathCommand::QuadraticTo(c, p) => {
                    builder.quadratic_bezier_to(at(c), at(p));
                }
                PathCommand::CubicTo(a, b, p) => {
                    builder.cubic_bezier_to(at(a), at(b), at(p));
                }
                PathCommand::Close => {
                    builder.end(true);
                    open = false;
                }
            }
        }
        if open {
            builder.end(true);
        }
        let path = builder.build();
        let mut buffers: VertexBuffers<[f32; 2], u32> = VertexBuffers::new();
        // The engine's device tolerance of a tenth of a pixel, in the path's units.
        let options = FillOptions::default()
            .with_fill_rule(if shape.even_odd { FillRule::EvenOdd } else { FillRule::NonZero })
            .with_tolerance((0.1 / placed[0].radius) as f32);
        tessellator
            .tessellate_path(&path, &options, &mut BuffersBuilder::new(&mut buffers, |v: FillVertex<'_>| v.position().to_array()))
            .expect("a mesh");
        out.prepared_in += started.elapsed();
        let base_vertex = out.vertex_count as i32;
        let first_index = out.indices.len() as u32;
        let first_instance = (out.instances.len() / 40) as u32;
        out.vertices.extend_from_slice(bytemuck::cast_slice(&buffers.vertices));
        out.vertex_count += buffers.vertices.len();
        out.indices.extend_from_slice(&buffers.indices);
        for one in &placed {
            let m = linear(one);
            let affine = [m[0] as f32, m[1] as f32, m[2] as f32, m[3] as f32, one.at[0] as f32, one.at[1] as f32];
            out.instances.extend_from_slice(bytemuck::cast_slice(&affine));
            out.instances.extend_from_slice(bytemuck::cast_slice(&one.color));
        }
        out.draws.push((
            first_index..out.indices.len() as u32,
            base_vertex,
            first_instance..(out.instances.len() / 40) as u32,
        ));
    }
    out
}

// ---------------------------------------------------------------- GPU

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    timestamps: bool,
    viewport_layout: wgpu::BindGroupLayout,
    clip_layout: wgpu::BindGroupLayout,
    sheet_layout: wgpu::BindGroupLayout,
}

fn uniform_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn open(adapter: &wgpu::Adapter) -> Gpu {
    let timestamps = adapter.features().contains(wgpu::Features::TIMESTAMP_QUERY);
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: if timestamps { wgpu::Features::TIMESTAMP_QUERY } else { wgpu::Features::empty() },
        ..Default::default()
    }))
    .expect("a device");
    let sheet_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    });
    Gpu {
        viewport_layout: uniform_layout(&device),
        clip_layout: uniform_layout(&device),
        sheet_layout,
        device,
        queue,
        timestamps,
    }
}

const PREMULTIPLIED_OVER: wgpu::BlendState = wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING;

/// A pipeline of one route and how long the device took to make it.
fn pipeline(gpu: &Gpu, wgsl: &str, tiles: bool, samples: u32) -> (wgpu::RenderPipeline, Duration) {
    let started = Instant::now();
    let layouts: Vec<Option<&wgpu::BindGroupLayout>> = if tiles {
        vec![Some(&gpu.viewport_layout), Some(&gpu.clip_layout), Some(&gpu.sheet_layout)]
    } else {
        vec![Some(&gpu.viewport_layout)]
    };
    let layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    let module = gpu.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(wgsl.into()),
    });
    let tile_vertex = wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Uint32x2];
    let tile_draw = wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x2, 5 => Float32x4, 6 => Uint32x2];
    let mesh_vertex = wgpu::vertex_attr_array![0 => Float32x2];
    let mesh_draw = wgpu::vertex_attr_array![3 => Float32x4, 4 => Float32x2, 5 => Float32x4];
    let (vertex, vertex_stride, draw, draw_stride): (&[wgpu::VertexAttribute], u64, &[wgpu::VertexAttribute], u64) =
        if tiles { (&tile_vertex, 24, &tile_draw, 48) } else { (&mesh_vertex, 8, &mesh_draw, 40) };
    let made = gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs_main"),
            buffers: &[
                Some(wgpu::VertexBufferLayout {
                    array_stride: vertex_stride,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: vertex,
                }),
                Some(wgpu::VertexBufferLayout {
                    array_stride: draw_stride,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: draw,
                }),
            ],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: FORMAT,
                blend: Some(PREMULTIPLIED_OVER),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState { count: samples, mask: !0, alpha_to_coverage_enabled: false },
        multiview_mask: None,
        cache: None,
    });
    (made, started.elapsed())
}

fn buffer(gpu: &Gpu, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (bytes.len().max(16) as u64).next_multiple_of(4),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    gpu.queue.write_buffer(&buffer, 0, bytes);
    buffer
}

fn target(gpu: &Gpu, samples: u32) -> wgpu::TextureView {
    gpu.device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: WIDTH, height: HEIGHT, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The median GPU time of one frame of `geometry`, in microseconds: by the
/// pass's timestamps where the adapter has them, and by the clock from
/// submit to idle.
fn time(gpu: &Gpu, pipeline: &wgpu::RenderPipeline, geometry: &Geometry, tiles: bool, samples: u32) -> (Option<f64>, f64) {
    let viewport = buffer(gpu, bytemuck::cast_slice(&[WIDTH as f32, HEIGHT as f32, 0.0, 0.0]), wgpu::BufferUsages::UNIFORM);
    let clip = buffer(gpu, bytemuck::cast_slice(&[0f32; 4]), wgpu::BufferUsages::UNIFORM);
    let group = |layout: &wgpu::BindGroupLayout, resource: wgpu::BindingResource<'_>| {
        gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource }],
        })
    };
    let mut groups = vec![group(&gpu.viewport_layout, viewport.as_entire_binding())];
    if tiles {
        let rows = (geometry.segments.len() as u32).div_ceil(SHEET_WIDTH).max(1);
        let mut texels = vec![0f32; (rows * SHEET_WIDTH * 4) as usize];
        for (texel, segment) in texels.chunks_exact_mut(4).zip(&geometry.segments) {
            texel.copy_from_slice(&[segment.from[0], segment.from[1], segment.to[0], segment.to[1]]);
        }
        let extent = wgpu::Extent3d { width: SHEET_WIDTH, height: rows, depth_or_array_layers: 1 };
        let sheet = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba32Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        gpu.queue.write_texture(
            sheet.as_image_copy(),
            bytemuck::cast_slice(&texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SHEET_WIDTH * 16), rows_per_image: None },
            extent,
        );
        groups.push(group(&gpu.clip_layout, clip.as_entire_binding()));
        groups.push(group(
            &gpu.sheet_layout,
            wgpu::BindingResource::TextureView(&sheet.create_view(&wgpu::TextureViewDescriptor::default())),
        ));
    }
    let vertices = buffer(gpu, &geometry.vertices, wgpu::BufferUsages::VERTEX);
    let indices = buffer(gpu, bytemuck::cast_slice(&geometry.indices), wgpu::BufferUsages::INDEX);
    let instances = buffer(gpu, &geometry.instances, wgpu::BufferUsages::VERTEX);

    let single = target(gpu, 1);
    let many = (samples > 1).then(|| target(gpu, samples));
    let queries = gpu.timestamps.then(|| {
        gpu.device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: 2 })
    });
    let resolved = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let read = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let period = f64::from(gpu.queue.get_timestamp_period());
    let wait = || {
        gpu.device.poll(wgpu::wgt::PollType::Wait { submission_index: None, timeout: None }).expect("the device answers");
    };

    let (mut by_queries, mut by_clock) = (Vec::new(), Vec::new());
    for frame in 0..WARM_UP + FRAMES {
        let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: many.as_ref().unwrap_or(&single),
                    depth_slice: None,
                    resolve_target: many.as_ref().map(|_| &single),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::WHITE),
                        store: if many.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store },
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: queries.as_ref().map(|query_set| wgpu::RenderPassTimestampWrites {
                    query_set,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                }),
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            for (index, group) in groups.iter().enumerate() {
                pass.set_bind_group(index as u32, group, &[]);
            }
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_vertex_buffer(1, instances.slice(..));
            pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
            for (range, base_vertex, placed) in &geometry.draws {
                pass.draw_indexed(range.clone(), *base_vertex, placed.clone());
            }
        }
        if let Some(queries) = &queries {
            encoder.resolve_query_set(queries, 0..2, &resolved, 0);
            encoder.copy_buffer_to_buffer(&resolved, 0, &read, 0, 16);
        }
        let started = Instant::now();
        gpu.queue.submit([encoder.finish()]);
        wait();
        let clock = started.elapsed().as_secs_f64() * 1e6;
        let mut ticks = None;
        if queries.is_some() {
            read.slice(..).map_async(wgpu::MapMode::Read, |r| r.expect("a mapped buffer"));
            wait();
            {
                let bytes = read.slice(..).get_mapped_range().expect("a mapped range");
                let stamps: &[u64] = bytemuck::cast_slice(&bytes);
                ticks = Some(stamps[1].wrapping_sub(stamps[0]) as f64 * period / 1e3);
            }
            read.unmap();
        }
        if frame >= WARM_UP {
            by_clock.push(clock);
            if let Some(ticks) = ticks {
                by_queries.push(ticks);
            }
        }
    }
    let median = |list: &mut Vec<f64>| {
        list.sort_by(f64::total_cmp);
        list[list.len() / 2]
    };
    ((!by_queries.is_empty()).then(|| median(&mut by_queries)), median(&mut by_clock))
}

const TILE_SIDES: [f64; 3] = [16.0, 8.0, 4.0];

fn main() {
    let shapes = shapes();
    let scenes = scenes();
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let wanted = std::env::var("BENCH_ADAPTER").ok();
    let adapters = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()));

    println!("## What each route holds and prepares (one thread, the first time a shape and size is seen)\n");
    println!("Tiles of 16, 8 and 4 units a side: vertices, pieces, bytes, us. Mesh: vertices, triangles, bytes, us.\n");
    println!("| Scene | Shapes | Tiles 16 | Tiles 8 | Tiles 4 | Mesh |");
    println!("|---|---|---|---|---|---|");
    for scene in &scenes {
        let mut row = format!("| {} | {} |", scene.name, distinct(scene).len());
        for side in TILE_SIDES {
            // The second preparation: the first pays for the allocations.
            let _ = tiles_geometry(scene, &shapes, side, false);
            let tiles = tiles_geometry(scene, &shapes, side, false);
            row += &format!(
                " {} / {} / {} / {:.0} |",
                tiles.vertex_count,
                tiles.segments.len(),
                tiles.bytes(),
                tiles.prepared_in.as_secs_f64() * 1e6
            );
        }
        let _ = mesh_geometry(scene, &shapes);
        let mesh = mesh_geometry(scene, &shapes);
        println!(
            "{row} {} / {} / {} / {:.0} |",
            mesh.vertex_count,
            mesh.indices.len() / 3,
            mesh.bytes(),
            mesh.prepared_in.as_secs_f64() * 1e6
        );
    }

    for adapter in adapters {
        let info = adapter.get_info();
        if wanted.as_ref().is_some_and(|part| !info.name.to_lowercase().contains(&part.to_lowercase())) {
            continue;
        }
        let gpu = open(&adapter);
        println!(
            "\n## {} ({:?}, {:?}), {}x{}, {}\n",
            info.name,
            info.backend,
            info.device_type,
            WIDTH,
            HEIGHT,
            if gpu.timestamps { "pass timestamps" } else { "no timestamps: clock only" }
        );
        let (tiles_pipeline, tiles_made) = pipeline(&gpu, &tiles_wgsl(false), true, 1);
        let (four_pipeline, four_made) = pipeline(&gpu, &tiles_wgsl(true), true, 1);
        let (mesh_pipeline, mesh_made) = pipeline(&gpu, MESH_WGSL, false, 1);
        let (mesh4_pipeline, mesh4_made) = pipeline(&gpu, MESH_WGSL, false, 4);
        println!(
            "Pipelines made in, ms: tiles {:.1}, tiles in fours {:.1}, mesh {:.1}, mesh at four samples {:.1}\n",
            tiles_made.as_secs_f64() * 1e3,
            four_made.as_secs_f64() * 1e3,
            mesh_made.as_secs_f64() * 1e3,
            mesh4_made.as_secs_f64() * 1e3
        );
        println!("GPU time of the pass, us, median of {FRAMES} frames (by timestamps / by the clock from submit to idle)\n");
        println!("| Scene | Tiles 16 | Tiles 8 | Tiles 4 | Tiles 4 in fours | Mesh, 1 sample (no AA) | Mesh, 4 samples and resolve |");
        println!("|---|---|---|---|---|---|---|");
        let cell = |(queries, clock): (Option<f64>, f64)| match queries {
            Some(queries) => format!("{queries:.0} / {clock:.0}"),
            None => format!("{clock:.0}"),
        };
        for scene in &scenes {
            let mut row = format!("| {} |", scene.name);
            for side in TILE_SIDES {
                let tiles = tiles_geometry(scene, &shapes, side, false);
                row += &format!(" {} |", cell(time(&gpu, &tiles_pipeline, &tiles, true, 1)));
            }
            let fours = tiles_geometry(scene, &shapes, 4.0, true);
            let mesh = mesh_geometry(scene, &shapes);
            println!(
                "{row} {} | {} | {} |",
                cell(time(&gpu, &four_pipeline, &fours, true, 1)),
                cell(time(&gpu, &mesh_pipeline, &mesh, false, 1)),
                cell(time(&gpu, &mesh4_pipeline, &mesh, false, 4)),
            );
        }
    }
}
