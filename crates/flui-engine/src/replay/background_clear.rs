//! A partial frame's clear of its damage to the frame's background
//! (ADR-0469 §2).
//!
//! Each clear is one triangle over the attachment under the damage's
//! scissor, in a pipeline with blending off, so every texel inside the damage
//! takes the clear colour, alpha included, whatever the retained image held
//! there. A fill under `SrcOver` would leave the retained pixels under a
//! transparent background, and `BlendMode::Src` takes the coverage path that
//! needs dual-source blending. For a damage rect whose first pass draws at
//! one sample or draws nothing, the clear draws into the retained image in
//! place in a one-sample pass before that rect's items
//! (`ReplayContext::clear_waiting_rect`, ADR-0464 §4); a damage rect
//! whose first pass opens at four samples clears its rect-sized attachment
//! directly without opening a one-sample clear pass (ADR-0454 §3).

use crate::{
    device::{RenderTarget, samples::Samples},
    pixel_space::AttachmentOrigin,
    replay::ReplayContext,
    resources::uniform_pool::RingBlock,
};

/// The clear's pipeline for one content format, and its bind group layout.
#[derive(Clone)]
pub(crate) struct BackgroundClearPipeline {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
}

impl BackgroundClearPipeline {
    /// Builds the pipeline that writes into a content target of `format`, at
    /// one sample.
    pub(crate) fn new(
        gpu: crate::device::pipeline_device::PipelineDevice<'_>,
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
                    has_dynamic_offset: true,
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
                count: Samples::One.count(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        });
        Self { pipeline, layout }
    }
}

impl ReplayContext<'_> {
    /// Clears the damage rect that still waits for its clear, in a
    /// one-sample pass that loads the rest of `target`'s image, and answers
    /// whether one waited. Called before a pass that loads the rect: one that
    /// opens at four samples over it clears it itself (ADR-0464 §4). Opens no
    /// pass when the rect misses the image.
    pub(super) fn clear_waiting_rect(&mut self, target: RenderTarget<'_>) -> bool {
        let Some(waiting) = self
            .partial_rect
            .as_deref_mut()
            .filter(|partial| partial.needs_clear)
        else {
            return false;
        };
        waiting.needs_clear = false;
        let (rect, clear) = (waiting.rect, waiting.clear);
        let rect = crate::pixel_space::RootRect::new(
            i64::from(rect.left()),
            i64::from(rect.top()),
            rect.right().saturating_sub(rect.left()),
            rect.bottom().saturating_sub(rect.top()),
        );
        let Some(scissor) =
            super::flush::scissor_texels(Some(rect), self.viewport_size, AttachmentOrigin::ROOT)
        else {
            return true;
        };
        let clear_pipeline = self.pipelines.background_clear(self.device);
        // The colour's uniform is allocated outside any pass.
        let binding = self.resources.uniform_pool_mut().alloc_block(
            RingBlock::BackgroundClear,
            bytemuck::bytes_of(&clear.rgba()),
            &clear_pipeline.layout,
        );
        let mut pass = target.begin_single_sample_pass(
            self.encoder,
            "FLUI Background Clear",
            wgpu::LoadOp::Load,
        );
        pass.set_pipeline(&clear_pipeline.pipeline);
        binding.bind(0, &mut pass);
        pass.set_scissor(scissor);
        // One triangle over the attachment.
        pass.draw(0..3, 0..1);
        true
    }
}
