//! Throwaway: what a pixel of a gradient costs by how its colour is found.
//! `cargo run --release -p flui-engine --features testing,vulkan --example zz_gradient -- <layers> <frames>`
//! `WGPU_BACKEND` and `WGPU_ADAPTER_NAME` name the adapter.
#![allow(missing_docs, clippy::all, clippy::pedantic, reason = "throwaway")]
use wgpu::util::DeviceExt as _;

const STOPS: &str = include_str!("../src/shaders/gradients/stops.wgsl");
const PARAMETER: &str = include_str!("../src/shaders/gradients/parameter.wgsl");
const HEAD: &str = "
@group(0) @binding(0) var gradient_stops: texture_2d<f32>;
@group(0) @binding(1) var ramp: texture_2d<f32>;
@group(0) @binding(2) var ramp_sampler: sampler;
struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) place: vec2<f32>,
    @location(1) @interpolate(flat) stops: vec4<u32>,
    @location(2) @interpolate(flat) line: vec4<f32>,
    @location(3) @interpolate(flat) c0: vec4<f32>,
    @location(4) @interpolate(flat) c1: vec4<f32>,
    @location(5) @interpolate(flat) low: vec4<f32>,
    @location(6) @interpolate(flat) high: vec4<f32>,
}
@vertex fn vs(@builtin(vertex_index) i: u32) -> Out {
    let at = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    var out: Out;
    out.position = vec4<f32>(at * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    out.place = at * vec2<f32>(1920.0, 1080.0);
    out.stops = vec4<u32>(COUNTu, 0u, ENCODINGu, 0u);
    out.line = vec4<f32>(0.3 / 1920.0, 0.7 / 1080.0, 0.0, 32.0);
    let a = gradientStop(0u);
    let b = gradientStop(1u);
    out.c0 = a.color;
    out.c1 = b.color;
    out.low = vec4<f32>(min(min(a.srgb, b.srgb), vec3<f32>(0.0)), 0.0);
    out.high = vec4<f32>(max(max(a.srgb, b.srgb), vec3<f32>(1.0)), 0.0);
    return out;
}
@fragment fn fs(in: Out) -> @location(0) vec4<f32> {
    let line = linearParameter(in.place, in.line.xyz);
    let t = tiledParameter(line, 1.0, in.stops.w & 3u).x;
    var c: vec4<f32>;
    BODY
    return vec4<f32>(c.rgb * c.a, c.a);
}
";
/// Name, stops, encoding, body.
const WAYS: [(&str, u32, u32, &str); 14] = [
    ("colour", 2, 6, "c = in.c0;"),
    ("exact_oklab_2", 2, 6, "c = interpolateGradientInSpace(t, in.stops.x, in.stops.y, in.stops.z, in.position.xy);"),
    ("knots", 2, 6, "c = ditherGradientColor(knots(t, in.line.w), in.position.xy);"),
    ("knots_branch", 2, 6, "if (in.stops.w < 4u) { c = knots(t, in.line.w); } else { c = decodeGradientColor(interpolateGradientRaw(t, in.stops.x, in.stops.y), in.stops.z); } c = ditherGradientColor(c, in.position.xy);"),
    ("knots_branch_float", 2, 6, "if (in.stops.w < 4u) { c = knots(t, in.line.w); } else { c = decodeGradientColor(interpolateGradientRaw(t, in.stops.x, in.stops.y), in.stops.z); } c = ditherFloat(c, in.position.xy);"),
    ("exact_float", 2, 6, "c = ditherFloat(decodeGradientColor(interpolateGradientRaw(t, in.stops.x, in.stops.y), in.stops.z), in.position.xy);"),
    ("knots_undithered", 2, 6, "c = knots(t, in.line.w);"),
    ("knots_float", 2, 6, "c = ditherFloat(knots(t, in.line.w), in.position.xy);"),
    ("knots_float_max", 2, 6, "c = knots(t, in.line.w); c = vec4<f32>(max(c.rgb + vec3<f32>(offsetFloat(in.position.xy)), vec3<f32>(0.0)), c.a);"),
    ("knots_float_mix", 2, 6, "c = knots(t, in.line.w); c = vec4<f32>(c.rgb + vec3<f32>(offsetFloat(in.position.xy)), c.a);"),
    ("knots_table", 2, 6, "c = knots(t, in.line.w); c = keepSign(c, offsetTable(in.position.xy));"),
    ("knots_texel", 2, 6, "c = knots(t, in.line.w); c = keepSign(c, offsetTexel(in.position.xy));"),
    ("knots_noise", 2, 6, "c = knots(t, in.line.w); c = keepSign(c, (fract(52.9829189 * fract(dot(in.position.xy, vec2<f32>(0.06711056, 0.00583715)))) - 0.5) / 255.0);"),
    ("carried_srgb_float", 2, 4, "c = ditherFloat(mix(in.c0, in.c1, clamp(t, 0.0, 1.0)), in.position.xy);"),
];
const MORE: &str = "
fn knots(t: f32, last: f32) -> vec4<f32> {
    let x = clamp(t, 0.0, 1.0) * last;
    let at = min(floor(x), last - 1.0);
    let i = u32(at) + 512u;
    return mix(gradientStopTexel(i), gradientStopTexel(i + 1u), x - at);
}
fn keepSign(color: vec4<f32>, offset: f32) -> vec4<f32> {
    let dithered = color.rgb + vec3<f32>(offset);
    let kept = select(min(dithered, vec3<f32>(0.0)), max(dithered, vec3<f32>(0.0)), color.rgb >= vec3<f32>(0.0));
    return vec4<f32>(kept, color.a);
}
fn offsetFloat(fragment: vec2<f32>) -> f32 {
    let x = fract(floor(fragment.x * vec3<f32>(1.0, 0.5, 0.25)) * 0.5);
    let y = fract(floor(fragment.y * vec3<f32>(1.0, 0.5, 0.25)) * 0.5);
    return dot(fract(x + 1.5 * y), vec3<f32>(1.0, 0.25, 0.0625) / 255.0) + (0.0078125 - 0.5) / 255.0;
}
fn ditherFloat(color: vec4<f32>, fragment: vec2<f32>) -> vec4<f32> {
    return keepSign(color, offsetFloat(fragment));
}
const ROWS = array<vec2<u32>, 8>(vec2<u32>(671621120u, 705307138u), vec2<u32>(406327344u, 440013362u), vec2<u32>(604253196u, 637939214u), vec2<u32>(338959420u, 372645438u), vec2<u32>(722150147u, 688464129u), vec2<u32>(456856371u, 423170353u), vec2<u32>(654782223u, 621096205u), vec2<u32>(389488447u, 355802429u));
fn offsetTable(fragment: vec2<f32>) -> f32 {
    let x = u32(fragment.x) & 7u;
    let row = ROWS[u32(fragment.y) & 7u];
    let four = select(row.x, row.y, x > 3u);
    return ((f32((four >> ((x & 3u) * 8u)) & 63u) + 0.5) / 64.0 - 0.5) / 255.0;
}
fn offsetTexel(fragment: vec2<f32>) -> f32 {
    let at = vec2<u32>(fragment) & vec2<u32>(7u);
    return textureLoad(gradient_stops, vec2<u32>(at.x + at.y * 8u + 900u, 0u), 0).x;
}
";

fn half(value: f32) -> u16 {
    // Enough for values in 0.0..=1.0.
    if value < 6.2e-5 {
        return (value * 16_777_216.0).round() as u16;
    }
    let bits = value.to_bits();
    ((((bits >> 23) as i32 - 112) << 10) as u32 + ((bits >> 13) & 0x3FF) + ((bits >> 12) & 1)) as u16
}

fn main() {
    let arg = |at: usize, or: u32| std::env::args().nth(at).map_or(or, |a| a.parse().unwrap());
    let (layers, frames) = (arg(1, 4), arg(2, 60));
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter = pollster::block_on(wgpu::util::initialize_adapter_from_env_or_default(
        &instance, None,
    ))
    .unwrap();
    println!("{:?}", adapter.get_info());
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_features: wgpu::Features::TIMESTAMP_QUERY,
        required_limits: adapter.limits(),
        ..Default::default()
    }))
    .unwrap();
    let texture = |format, width, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width, height: if width == 1920 { 1080 } else { 1 }, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    };
    let read = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    let target = texture(wgpu::TextureFormat::Rgba8Unorm, 1920, wgpu::TextureUsages::RENDER_ATTACHMENT);
    let stops = texture(wgpu::TextureFormat::Rgba32Float, 1024, read);
    let ramp = texture(wgpu::TextureFormat::Rgba16Float, 256, read);
    let mut texels = vec![[0.0_f32; 4]; 1024];
    for at in 0..5 {
        let t = at as f32 / 4.0;
        texels[at * 2] = [0.6 + 0.1 * t, 0.2 - 0.25 * t, 0.12 - 0.3 * t, 1.0];
        texels[at * 2 + 1] = [t, 0.8 - 0.6 * t, 0.2 + 0.1 * t, 0.1 + 0.8 * t];
    }
    for at in 0..=32 {
        let t = at as f32 / 32.0;
        texels[512 + at] = [0.8 - 0.6 * t, 0.2 + 0.1 * t, 0.1 + 0.8 * t, 1.0];
    }
    let write = |texture: &wgpu::Texture, bytes: &[u8]| {
        queue.write_texture(
            texture.as_image_copy(),
            bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(bytes.len() as u32), rows_per_image: None },
            texture.size(),
        );
    };
    write(&stops, bytemuck::cast_slice(&texels));
    let baked: Vec<[u16; 4]> = (0..256)
        .map(|at| at as f32 / 255.0)
        .map(|t| [half(0.8 - 0.6 * t), half(0.2 + 0.1 * t), half(0.1 + 0.8 * t), half(1.0)])
        .collect();
    write(&ramp, bytemuck::cast_slice(&baked));
    let sampled = |binding, filterable| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count: None,
    };
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            sampled(0, false),
            sampled(1, true),
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    });
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&stops.create_view(&Default::default())) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&ramp.create_view(&Default::default())) },
            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
        ],
    });
    let pipelines: Vec<_> = WAYS
        .iter()
        .map(|&(name, count, encoding, body)| {
            let head = HEAD
                .replace("COUNT", &count.to_string())
                .replace("ENCODING", &encoding.to_string())
                .replace("BODY", body);
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(name),
                source: wgpu::ShaderSource::Wgsl(format!("{head}{STOPS}{PARAMETER}{MORE}").into()),
            });
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(name),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        })
        .collect();
    let set = device.create_query_set(&wgpu::QuerySetDescriptor { label: None, ty: wgpu::QueryType::Timestamp, count: 2 });
    let zeros = [0_u8; 16];
    let resolved = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &zeros,
        usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
    });
    let back = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let view = target.create_view(&Default::default());
    let mut times = vec![Vec::new(); WAYS.len()];
    for _ in 0..frames {
        for (pipeline, times) in pipelines.iter().zip(&mut times) {
            let mut encoder = device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: None,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: Some(wgpu::RenderPassTimestampWrites {
                        query_set: &set,
                        beginning_of_pass_write_index: Some(0),
                        end_of_pass_write_index: Some(1),
                    }),
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.draw(0..3, 0..layers);
            }
            encoder.resolve_query_set(&set, 0..2, &resolved, 0);
            encoder.copy_buffer_to_buffer(&resolved, 0, &back, 0, 16);
            queue.submit([encoder.finish()]);
            back.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            {
                let view = back.slice(..).get_mapped_range().unwrap();
                let ticks: &[u64] = bytemuck::cast_slice(&view);
                times.push(ticks[1].saturating_sub(ticks[0]) as f64 * f64::from(queue.get_timestamp_period()) / 1000.0);
            }
            back.unmap();
        }
    }
    println!("way: GPU us of one 1920x1080 layer, the median of {frames}");
    for ((name, ..), mut times) in WAYS.iter().zip(times) {
        times.sort_by(f64::total_cmp);
        println!("{name:18} {:8.1}", times[times.len() / 2] / f64::from(layers));
    }
}
