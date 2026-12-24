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
    out.line = vec4<f32>(0.3 / 1920.0, 0.7 / 1080.0, 0.0, 0.0);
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
const WAYS: [(&str, u32, u32, &str); 9] = [
    ("colour", 2, 6, "c = in.c0;"),
    ("exact_oklab_2", 2, 6, "c = interpolateGradientInSpace(t, in.stops.x, in.stops.y, in.stops.z, in.position.xy);"),
    ("exact_oklab_5", 5, 6, "c = interpolateGradientInSpace(t, in.stops.x, in.stops.y, in.stops.z, in.position.xy);"),
    ("exact_srgb_2", 2, 4, "c = interpolateGradientInSpace(t, in.stops.x, in.stops.y, in.stops.z, in.position.xy);"),
    ("exact_no_dither", 2, 6, "c = decodeGradientColor(interpolateGradientRaw(t, in.stops.x, in.stops.y), in.stops.z);"),
    ("carried_oklab_2", 2, 6, "c = ditherGradientColor(decodeGradientColor(GradientMix(mix(in.c0, in.c1, clamp(t, 0.0, 1.0)), in.low.xyz, in.high.xyz), in.stops.z), in.position.xy);"),
    ("ramp_two_loads", 2, 6, "let x = clamp(t, 0.0, 1.0) * 255.0; let i = min(u32(x), 254u); let a = textureLoad(ramp, vec2<u32>(i, 0u), 0); let b = textureLoad(ramp, vec2<u32>(i + 1u, 0u), 0); c = ditherGradientColor(mix(a, b, x - f32(i)), in.position.xy);"),
    ("ramp_sampled", 2, 6, "c = ditherGradientColor(textureSampleLevel(ramp, ramp_sampler, vec2<f32>((clamp(t, 0.0, 1.0) * 255.0 + 0.5) / 256.0, 0.5), 0.0), in.position.xy);"),
    ("ramp_no_dither", 2, 6, "c = textureSampleLevel(ramp, ramp_sampler, vec2<f32>((clamp(t, 0.0, 1.0) * 255.0 + 0.5) / 256.0, 0.5), 0.0);"),
];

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
                source: wgpu::ShaderSource::Wgsl(format!("{head}{STOPS}{PARAMETER}").into()),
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
