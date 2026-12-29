//! The pass that lays the interface's texture over a target of the application's.

#![expect(
    clippy::disallowed_methods,
    reason = "the pass is the application's: it is recorded into its encoder, its errors go to its handler, and the painter keeps the one pipeline of each format"
)]

use flui_engine::wgpu;

/// The pipeline of each format the application composites onto, and the binding of the texture
/// composited last.
pub(super) struct Compositor {
    device: wgpu::Device,
    shader: wgpu::ShaderModule,
    bindings: wgpu::BindGroupLayout,
    layout: wgpu::PipelineLayout,
    sampler: wgpu::Sampler,
    /// An application has one or two.
    pipelines: Vec<(wgpu::TextureFormat, wgpu::RenderPipeline)>,
    bound: Option<(wgpu::TextureView, wgpu::BindGroup)>,
}

impl Compositor {
    pub(super) fn new(device: wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("composite.wgsl"));
        let bindings = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("flui-embed composite"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("flui-embed composite"),
            bind_group_layouts: &[Some(&bindings)],
            immediate_size: 0,
        });
        // Clamped at the edges, and exact where the target has the interface's size: each pixel
        // then samples the middle of its own.
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("flui-embed composite"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            device,
            shader,
            bindings,
            layout,
            sampler,
            pipelines: Vec::new(),
            bound: None,
        }
    }

    /// Lets the binding of the texture composited last go where `standing` is another: it would keep
    /// one the engine replaced until the next pass, which may not come.
    pub(super) fn keep_only(&mut self, standing: Option<&wgpu::TextureView>) {
        if self.bound.as_ref().map(|(of, _)| of) != standing {
            self.bound = None;
        }
    }

    /// The texture a binding is kept of.
    #[cfg(feature = "testing")]
    pub(super) fn bound(&self) -> Option<&wgpu::TextureView> {
        self.bound.as_ref().map(|(of, _)| of)
    }

    /// Records the pass that blends `texture` over the whole of `target`, a view in `format`.
    /// Light is blended with light and an encoded colour with encoded ones, as the target's own are.
    pub(super) fn composite(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::TextureView,
        target: &wgpu::TextureView,
        format: wgpu::TextureFormat,
    ) {
        let pipeline = self.pipeline(format);
        let Self {
            device,
            bindings,
            sampler,
            pipelines,
            bound,
            ..
        } = self;
        let binding = match bound {
            Some((of, binding)) if of == texture => binding,
            _ => {
                let made = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("flui-embed composite"),
                    layout: bindings,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(texture),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(sampler),
                        },
                    ],
                });
                &mut bound.insert((texture.clone(), made)).1
            }
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("flui-embed composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..wgpu::RenderPassDescriptor::default()
        });
        pass.set_pipeline(&pipelines[pipeline].1);
        pass.set_bind_group(0, &*binding, &[]);
        pass.draw(0..3, 0..1);
    }

    /// Where the pipeline of `format` is, built on its first use.
    fn pipeline(&mut self, format: wgpu::TextureFormat) -> usize {
        if let Some(at) = self.pipelines.iter().position(|(of, _)| *of == format) {
            return at;
        }
        let pipeline = self
            .device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("flui-embed composite"),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module: &self.shader,
                    entry_point: Some("vertex"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.shader,
                    entry_point: Some(if stores_light(format) {
                        "light"
                    } else {
                        "encoded"
                    }),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.push((format, pipeline));
        self.pipelines.len() - 1
    }
}

/// Whether a pass gives a target of `format` light, which it stores or encodes itself, and not
/// colours encoded already.
fn stores_light(format: wgpu::TextureFormat) -> bool {
    use wgpu::TextureFormat as F;
    format.has_srgb_suffix()
        || matches!(
            format,
            F::Rgba16Float | F::Rgba32Float | F::Rg11b10Ufloat | F::Rgb9e5Ufloat
        )
}
