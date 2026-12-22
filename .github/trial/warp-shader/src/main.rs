//! Times a WGSL clip mask's pipeline and its first and second draw.
use std::time::{Duration, Instant};
use wgpu::*;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle_from_env());
    for path in &args {
        let source = std::fs::read_to_string(path).expect("read the shader");
        for (kind, paths, curves) in [("rect", 0.0, 0.0), ("curves", 0.0, 1.0), ("general", 1.0, 1.0)] {
            // A device of its own: nothing compiled before is found again.
            let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions::default())).expect("adapter");
            let (device, queue) = pollster::block_on(adapter.request_device(&DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() })).expect("device");
            let name = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().into_owned();
            let started = Instant::now();
            let module = device.create_shader_module(ShaderModuleDescriptor { label: None, source: ShaderSource::Wgsl(source.clone().into()) });
            let constants = [("HAS_PATHS", paths), ("HAS_CURVES", curves)];
            let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
                label: None,
                layout: None,
                vertex: VertexState { module: &module, entry_point: Some("vs_main"), buffers: &[], compilation_options: Default::default() },
                fragment: Some(FragmentState {
                    module: &module,
                    entry_point: Some("fs_main"),
                    targets: &[Some(TextureFormat::R8Unorm.into())],
                    compilation_options: PipelineCompilationOptions { constants: &constants, ..Default::default() },
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            });
            let compiled = started.elapsed();
            let buffer = |size: u64, data: &[u8]| {
                let buffer = device.create_buffer(&BufferDescriptor { label: None, size, usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST, mapped_at_creation: false });
                queue.write_buffer(&buffer, 0, data);
                buffer
            };
            let floats = |values: &[f32]| values.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
            // One node: a rounded rect, or a path of four edges.
            let mut node = floats(&[8.3, 8.3, 48.0, 48.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0, 6.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
            let shape: u32 = if paths > 0.0 { 3 } else if curves > 0.0 { 1 } else { 0 };
            for word in [shape, 0, 0, 0, 0, 4, 0, 0] { node.extend(u32::to_le_bytes(word)); }
            let edges = floats(&[8.3, 8.3, 56.3, 8.3, 56.3, 8.3, 56.3, 56.3, 56.3, 56.3, 8.3, 56.3, 8.3, 56.3, 8.3, 8.3]);
            let mut mapping = floats(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
            for word in [64u32, 64, 1, 64, 0, 0, 0, 0, 0, 0, 0, 0] { mapping.extend(word.to_le_bytes()); }
            let buffers = [buffer(64 * 112, &node), buffer(512 * 16, &edges), buffer(80, &mapping)];
            let layout = pipeline.get_bind_group_layout(0);
            let used: Vec<u32> = vec![0, 1, 2];
            let group = |used: &[u32]| device.create_bind_group(&BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &used.iter().map(|&i| BindGroupEntry { binding: i, resource: buffers[i as usize].as_entire_binding() }).collect::<Vec<_>>(),
            });
            let bind = group(&used);
            let target = device.create_texture(&TextureDescriptor {
                label: None, size: Extent3d { width: 64, height: 64, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1,
                dimension: TextureDimension::D2, format: TextureFormat::R8Unorm, usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC, view_formats: &[], texture_binding_view_dimension: None,
            });
            let view = target.create_view(&Default::default());
            let mut draws = Vec::new();
            let mut covered = 0u32;
            for _ in 0..2 {
                let started = Instant::now();
                let mut encoder = device.create_command_encoder(&Default::default());
                {
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        color_attachments: &[Some(RenderPassColorAttachment { view: &view, depth_slice: None, resolve_target: None, ops: Operations { load: LoadOp::Clear(Color::BLACK), store: StoreOp::Store } })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.draw(0..3, 0..1);
                }
                let staging = device.create_buffer(&BufferDescriptor { label: None, size: 256 * 64, usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST, mapped_at_creation: false });
                encoder.copy_texture_to_buffer(target.as_image_copy(), TexelCopyBufferInfo { buffer: &staging, layout: TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(256), rows_per_image: None } }, target.size());
                queue.submit([encoder.finish()]);
                staging.slice(..).map_async(MapMode::Read, |mapped| mapped.expect("map"));
                let polled = device.poll(PollType::Wait { submission_index: None, timeout: Some(Duration::from_secs(150)) });
                draws.push(match &polled { Ok(_) => format!("{:?}", started.elapsed()), Err(error) => format!("{error} after {:?}", started.elapsed()) });
                if polled.is_ok() { covered = staging.slice(..).get_mapped_range().expect("mapped").iter().map(|&b| u32::from(b)).sum::<u32>() / 255; } else { break; }
            }
            println!("{:<28} {name:<24} {kind:<8} pipeline {compiled:>12.3?}  draws {draws:?}  covered {covered}", adapter.get_info().name);
        }
    }
}
