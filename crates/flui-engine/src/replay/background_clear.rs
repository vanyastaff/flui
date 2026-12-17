//! A partial frame's clear of its damage to the frame's background
//! (ADR-0469 §2).
//!
//! The clear is a pass of its own: one triangle over the attachment, the
//! damage's scissor, and a pipeline with blending off, so every texel inside
//! the damage takes the clear colour, alpha included, whatever the retained
//! image held there. A fill under `SrcOver` would leave the retained pixels
//! under a transparent background, and `BlendMode::Src` takes the coverage
//! path that needs dual-source blending.

use crate::{
    frame::RenderTarget,
    pipelines::variants::Samples,
    record::command_ir::BackgroundClearOp,
    replay::{GpuReplay, ReplayContext},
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

impl GpuReplay {
    /// Writes `op`'s colour over every texel of its scissor in `target`.
    pub(crate) fn replay_background_clear(
        &self,
        op: &BackgroundClearOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) {
        let Some(scissor) =
            super::flush::scissor_texels(op.scissor, ctx.viewport_size, self.attachment_origin)
        else {
            return;
        };
        let ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = &mut *ctx;
        let device = *device;
        let pipeline = pipelines.background_clear(device).clone();
        let uniform = resources
            .uniform_pool_mut()
            .alloc(bytemuck::bytes_of(&op.color));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Background Clear Bind Group"),
            layout: &pipeline.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_binding_resource(),
            }],
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("FLUI Background Clear Pass"),
            color_attachments: &[Some(target.color_attachment(wgpu::LoadOp::Load))],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&pipeline.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_scissor(scissor);
        pass.draw(0..3, 0..1);
    }
}
