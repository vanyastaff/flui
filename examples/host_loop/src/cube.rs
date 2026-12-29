//! The application's own scene.

#![expect(
    clippy::disallowed_methods,
    reason = "the scene is the application's, which draws with wgpu itself and has no engine to ask"
)]

use flui_embed::wgpu;
use flui_foundation::geometry::Size;

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// A texture of `size` that is drawn into, and used as `usage` says too.
pub(crate) fn attachment(
    label: &'static str,
    size: Size<i32>,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.width.unsigned_abs(),
            height: size.height.unsigned_abs(),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

/// The cube, and what draws it.
#[derive(Debug)]
pub(crate) struct Cube {
    size: Size<i32>,
    pipeline: wgpu::RenderPipeline,
    bindings: wgpu::BindGroupLayout,
    scene: wgpu::Buffer,
    sampler: wgpu::Sampler,
    depth: wgpu::TextureView,
    /// On the face while the interface has drawn nothing.
    blank: wgpu::TextureView,
    /// The picture on the face, and its binding.
    bound: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl Cube {
    pub(crate) fn new(device: &wgpu::Device, size: Size<i32>) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("cube.wgsl"));
        let entry = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        };
        let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cube"),
            entries: &[
                entry(
                    0,
                    wgpu::ShaderStages::VERTEX,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cube"),
            bind_group_layouts: &[Some(&bindings)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("cube"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState {
                cull_mode: Some(wgpu::Face::Back),
                ..wgpu::PrimitiveState::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(crate::FORMAT.into())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let view = |descriptor: &wgpu::TextureDescriptor<'_>| {
            device
                .create_texture(descriptor)
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        Self {
            size,
            pipeline,
            bindings,
            scene: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("cube"),
                size: 64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..wgpu::SamplerDescriptor::default()
            }),
            depth: view(&attachment(
                "cube depth",
                size,
                DEPTH,
                wgpu::TextureUsages::empty(),
            )),
            // wgpu gives a new texture cleared to nothing.
            blank: view(&attachment(
                "blank",
                Size::new(1, 1),
                crate::FORMAT,
                wgpu::TextureUsages::TEXTURE_BINDING,
            )),
            bound: None,
        }
    }

    pub(crate) fn size(&self) -> Size<i32> {
        self.size
    }

    /// Draws the cube turned by `angle` over the whole of `target`, `picture` on its first face.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        angle: f32,
        picture: Option<&wgpu::TextureView>,
    ) {
        let bytes: Vec<u8> = (view_of(angle, self.size).iter())
            .flat_map(|number| number.to_ne_bytes())
            .collect();
        queue.write_buffer(&self.scene, 0, &bytes);

        // The interface's texture is another one after a resize and a replaced device.
        let picture = picture.unwrap_or(&self.blank);
        if !matches!(&self.bound, Some((of, _)) if of == picture) {
            let made = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cube"),
                layout: &self.bindings,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: self.scene.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(picture),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                ],
            });
            self.bound = Some((picture.clone(), made));
        }
        let bound = self.bound.as_ref().map(|(_, bound)| bound);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cube"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.02,
                        g: 0.025,
                        b: 0.04,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, bound, &[]);
        pass.draw(0..36, 0..1);
    }
}

/// Where the corners of a cube turned by `angle` land on a picture of `size`, column by column: a
/// camera five units before it, that looks down a little.
fn view_of(angle: f32, size: Size<i32>) -> [f32; 16] {
    let (near, far, away) = (0.5_f32, 20.0_f32, 5.0_f32);
    let focus = 1.0 / 0.45_f32.tan();
    #[expect(
        clippy::cast_precision_loss,
        reason = "a side of a picture is far below what an f32 holds whole"
    )]
    let across = focus * size.height as f32 / size.width as f32;
    let deep = far / (near - far);
    let (turn_sin, turn_cos) = angle.sin_cos();
    let (tilt_sin, tilt_cos) = 0.45_f32.sin_cos();
    // The turn about the vertical, then the tilt, then the camera's distance.
    let corner = |x: f32, y: f32, z: f32, w: f32| {
        let (x, z) = (x * turn_cos + z * turn_sin, z * turn_cos - x * turn_sin);
        let (y, z) = (y * tilt_cos - z * tilt_sin, y * tilt_sin + z * tilt_cos);
        let z = z - away * w;
        [across * x, focus * y, deep * z + deep * near * w, -z]
    };
    let columns = [
        corner(1.0, 0.0, 0.0, 0.0),
        corner(0.0, 1.0, 0.0, 0.0),
        corner(0.0, 0.0, 1.0, 0.0),
        corner(0.0, 0.0, 0.0, 1.0),
    ];
    std::array::from_fn(|at| columns[at / 4][at % 4])
}
