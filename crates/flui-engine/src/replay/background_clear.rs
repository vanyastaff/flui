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
//! (`GpuReplay::draw_background_clear_for_rect`, ADR-0464 §4); a damage rect
//! whose first pass opens at four samples clears its rect-sized attachment
//! directly without opening a one-sample clear pass (ADR-0454 §3).

use std::sync::Arc;

use crate::{
    device::{
        RenderTarget,
        encoder::{CountedPass, FrameEncoder},
        samples::Samples,
    },
    pixel_space::{AttachmentOrigin, TexelRect},
    record::command_ir::BackgroundClearOp,
    replay::GpuReplay,
    replay::pipeline_set::PipelineSet,
    resources::{
        GpuResources,
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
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

/// A frame's clears, ready to draw in their pass: the pipeline and, per
/// clear, its scissor in attachment texels and the bind group of its colour.
/// Prepared before the pass opens, since a colour's uniform is allocated
/// outside any pass.
pub(crate) struct PreparedClears {
    pipeline: Option<wgpu::RenderPipeline>,
    draws: Vec<(TexelRect, DynamicUniformBinding)>,
}

impl PreparedClears {
    /// No clear to draw.
    pub(crate) const NONE: Self = Self {
        pipeline: None,
        draws: Vec::new(),
    };

    /// Draws every clear into `pass`, each a triangle over the attachment
    /// under its own scissor, after whatever the pass drew before.
    pub(crate) fn draw(&self, pass: &mut CountedPass<'_>) {
        let Some(pipeline) = &self.pipeline else {
            return;
        };
        pass.set_pipeline(pipeline);
        for (scissor, binding) in &self.draws {
            binding.bind(0, pass);
            pass.set_scissor(*scissor);
            pass.draw(0..3, 0..1);
        }
    }
}

impl GpuReplay {
    /// Draws one damage rect's background clear into `target`'s image in a
    /// one-sample pass that loads it: called only for a damage rect whose first
    /// pass draws at one sample or draws nothing (ADR-0464 §4).
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's state that the painter holds apart"
    )]
    pub(crate) fn draw_background_clear_for_rect(
        &mut self,
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        size: (u32, u32),
        encoder: &mut FrameEncoder,
        target: RenderTarget<'_>,
        rect: flui_layer::DamageRect,
        clear: crate::device::clear::ClearColor,
    ) {
        let op = BackgroundClearOp {
            scissor: Some(crate::pixel_space::RootRect::new(
                i64::from(rect.left()),
                i64::from(rect.top()),
                rect.right().saturating_sub(rect.left()),
                rect.bottom().saturating_sub(rect.top()),
            )),
            color: clear.rgba(),
        };
        self.draw_background_clears(device, pipelines, resources, size, encoder, target, &[op]);
    }

    /// Draws `clears` into `target`'s image, of `size`, in a one-sample pass
    /// of their own that loads it: the first pass of a partial frame, before
    /// any item. Opens no pass when every clear misses the image.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, pipelines, resources and encoder are independent borrows of the frame's state that the painter holds apart"
    )]
    pub(crate) fn draw_background_clears(
        &mut self,
        device: &Arc<wgpu::Device>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        size: (u32, u32),
        encoder: &mut FrameEncoder,
        target: RenderTarget<'_>,
        clears: &[BackgroundClearOp],
    ) {
        let origin = std::mem::replace(&mut self.attachment_origin, AttachmentOrigin::ROOT);
        let prepared = self.prepare_background_clears(device, pipelines, resources, size, clears);
        self.attachment_origin = origin;
        if prepared.pipeline.is_none() {
            return;
        }
        let mut pass =
            target.begin_single_sample_pass(encoder, "FLUI Background Clear", wgpu::LoadOp::Load);
        prepared.draw(&mut pass);
    }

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
            let binding = resources.uniform_pool_mut().alloc_block(
                RingBlock::BackgroundClear,
                bytemuck::bytes_of(&clear.color),
                &pipeline.layout,
            );
            prepared
                .pipeline
                .get_or_insert_with(|| pipeline.pipeline.clone());
            prepared.draws.push((scissor, binding));
        }
        prepared
    }
}
