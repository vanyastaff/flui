//! A partial frame's clear of its damage to the frame's background
//! (ADR-0469 §2).
//!
//! Each clear is one triangle over the attachment under the damage's
//! scissor, in a pipeline with blending off, so every texel inside the damage
//! takes the clear colour, alpha included, whatever the retained image held
//! there. A fill under `SrcOver` would leave the retained pixels under a
//! transparent background, and `BlendMode::Src` takes the coverage path that
//! needs dual-source blending. The clears are drawn in the pass that seeds
//! the 4x target from the retained image (`GpuReplay::seed_msaa`), so a
//! partial frame opens no pass for them.

use crate::{
    frame::encoder::CountedPass,
    pipelines::{set::PipelineSet, variants::Samples},
    pixel_space::TexelRect,
    record::command_ir::BackgroundClearOp,
    replay::GpuReplay,
    resources::GpuResources,
};

/// The clear's pipeline for one content format, and its bind group layout.
#[derive(Clone)]
pub(crate) struct BackgroundClearPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl BackgroundClearPipeline {
    /// Builds the pipeline that writes into a content target of `format`, at
    /// the content targets' four samples.
    pub(crate) fn new(
        gpu: crate::pipelines::PipelineDevice<'_>,
        format: wgpu::TextureFormat,
    ) -> Self {
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Background Clear Bind Group Layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(std::mem::size_of::<[f32; 4]>() as u64),
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Background Clear Shader"),
            source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(
                crate::shaders::BACKGROUND_CLEAR,
            )),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Background Clear Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Background Clear Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    // Blending off: the clear replaces, it never composites.
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: Samples::Four.count(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }
}

/// A frame's clears, ready to draw in the pass that opens its 4x target: the
/// pipeline and, per clear, its scissor in attachment texels and the bind
/// group of its colour. Prepared before the pass opens, since a colour's
/// uniform is allocated outside any pass.
pub(crate) struct PreparedClears {
    pipeline: Option<wgpu::RenderPipeline>,
    draws: Vec<(TexelRect, wgpu::BindGroup)>,
}

impl PreparedClears {
    /// No clear to draw.
    pub(crate) const NONE: Self = Self {
        pipeline: None,
        draws: Vec::new(),
    };

    /// Whether there is no clear to draw.
    pub(crate) fn is_empty(&self) -> bool {
        self.draws.is_empty()
    }

    /// Draws every clear into `pass`, each a triangle over the attachment
    /// under its own scissor, after whatever the pass drew before.
    pub(crate) fn draw(&self, pass: &mut CountedPass<'_>) {
        let Some(pipeline) = &self.pipeline else {
            return;
        };
        pass.set_pipeline(pipeline);
        for (scissor, bind_group) in &self.draws {
            pass.set_bind_group(0, bind_group, &[]);
            pass.set_scissor(*scissor);
            pass.draw(0..3, 0..1);
        }
    }
}

impl GpuReplay {
    /// Prepares `clears` for an attachment of `size` at the replay's
    /// attachment origin: a clear whose scissor misses the attachment is
    /// dropped, and the pipeline is taken from `pipelines` only when one is
    /// drawn.
    pub(crate) fn prepare_background_clears(
        &self,
        device: &wgpu::Device,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        size: (u32, u32),
        clears: &[BackgroundClearOp],
    ) -> PreparedClears {
        let mut prepared = PreparedClears::NONE;
        for clear in clears {
            let Some(scissor) =
                super::flush::scissor_texels(clear.scissor, size, self.attachment_origin)
            else {
                continue;
            };
            let pipeline = pipelines.background_clear(device);
            let uniform = resources
                .uniform_pool_mut()
                .alloc(bytemuck::bytes_of(&clear.color));
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Background Clear Bind Group"),
                layout: &pipeline.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_binding_resource(),
                }],
            });
            prepared
                .pipeline
                .get_or_insert_with(|| pipeline.pipeline.clone());
            prepared.draws.push((scissor, bind_group));
        }
        prepared
    }
}
