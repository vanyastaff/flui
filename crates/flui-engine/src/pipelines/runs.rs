//! The instanced pipelines an ordered pass draws its runs with, at one pass
//! sample count.
//!
//! A pass draws at four samples when its runs hold tessellated geometry, and
//! every run kind in such a pass binds a pipeline of that count (ADR-0454 §1).
//! `PipelineSet` builds the one-sample [`RunPipelines`] with the
//! set and the four-sample one at the head of the deferred warm-up list
//! (ADR-0456 §6), or on the first frame that opens a four-sample pass before
//! the warm-up reaches it.

use crate::device::{
    pipeline_device::PipelineDevice,
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::{
    textures::TextureCompositePipelines,
    unit_quad::{QuadPipelineSpec, create_unit_quad_pipeline},
};

/// The pipeline layouts the run pipelines are built against; every count
/// shares them.
#[derive(Clone)]
pub(crate) struct RunLayouts {
    /// The viewport alone at group 0.
    pub(crate) shape: wgpu::PipelineLayout,
    /// The viewport, an empty group 1 and the clip table at group 2.
    pub(crate) shape_clipped: wgpu::PipelineLayout,
    /// The viewport and the glyph atlas.
    pub(crate) glyph: wgpu::PipelineLayout,
    /// The viewport, the glyph atlas and the clip table.
    pub(crate) glyph_clipped: wgpu::PipelineLayout,
}

/// The run pipelines of one pass sample count.
#[derive(Clone)]
pub(crate) struct RunPipelines {
    pub(crate) rect: wgpu::RenderPipeline,
    pub(crate) rect_unclipped: wgpu::RenderPipeline,
    pub(crate) elliptical_rect: wgpu::RenderPipeline,
    pub(crate) circle: wgpu::RenderPipeline,
    pub(crate) circle_unclipped: wgpu::RenderPipeline,
    pub(crate) arc: wgpu::RenderPipeline,
    pub(crate) shadow: wgpu::RenderPipeline,
    pub(crate) glyph: wgpu::RenderPipeline,
    pub(crate) glyph_unclipped: wgpu::RenderPipeline,
    /// Straight-alpha decoded and external images.
    pub(crate) texture: wgpu::RenderPipeline,
    /// Premultiplied `SrcOver` images: cached chunks, offscreen results.
    pub(crate) texture_premul: wgpu::RenderPipeline,
}

impl RunPipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
        textures: &TextureCompositePipelines,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Self {
        let depth = PassDepth::passthrough(stroke_depth);
        let quad = |layout: &wgpu::PipelineLayout,
                    label: &'static str,
                    source: &'static str,
                    instance_layout: wgpu::VertexBufferLayout<'static>| {
            create_unit_quad_pipeline(
                gpu,
                surface_format,
                layout,
                &QuadPipelineSpec {
                    shader_label: label,
                    pipeline_label: label,
                    shader_source: source,
                    instance_layout,
                    blend: wgpu::BlendState::ALPHA_BLENDING,
                    constants: &[],
                },
                samples,
                depth,
            )
        };
        use crate::record::instancing as instance;
        let rect = quad(
            &layouts.shape_clipped,
            "Instanced Rect Pipeline",
            crate::shaders::RECT_INSTANCED,
            instance::RectInstance::layout(),
        );
        let rect_unclipped = quad(
            &layouts.shape,
            "Instanced Rect Unclipped Pipeline",
            crate::shaders::RECT_INSTANCED_UNCLIPPED,
            instance::RectInstance::layout(),
        );
        let elliptical_rect = quad(
            &layouts.shape_clipped,
            "Instanced Elliptical Rect Pipeline",
            crate::shaders::RECT_ELLIPTICAL,
            instance::EllipticalRectInstance::layout(),
        );
        let circle = quad(
            &layouts.shape_clipped,
            "Instanced Circle Pipeline",
            crate::shaders::CIRCLE_INSTANCED,
            instance::CircleInstance::layout(),
        );
        let circle_unclipped = quad(
            &layouts.shape,
            "Instanced Circle Unclipped Pipeline",
            crate::shaders::CIRCLE_INSTANCED_UNCLIPPED,
            instance::CircleInstance::layout(),
        );
        let arc = quad(
            &layouts.shape_clipped,
            "Instanced Arc Pipeline",
            crate::shaders::ARC_INSTANCED,
            instance::ArcInstance::layout(),
        );
        let shadow = quad(
            &layouts.shape,
            "Shadow Pipeline",
            crate::shaders::SHADOW,
            instance::ShadowInstance::layout(),
        );
        let glyph = quad(
            &layouts.glyph_clipped,
            "Instanced Glyph Pipeline",
            crate::shaders::GLYPH_INSTANCED,
            instance::GlyphInstance::layout(),
        );
        let glyph_unclipped = quad(
            &layouts.glyph,
            "Instanced Glyph Unclipped Pipeline",
            crate::shaders::GLYPH_INSTANCED_UNCLIPPED,
            instance::GlyphInstance::layout(),
        );
        let (texture, texture_premul) =
            textures.instanced_pair(gpu, surface_format, samples, depth);
        Self {
            rect,
            rect_unclipped,
            elliptical_rect,
            circle,
            circle_unclipped,
            arc,
            shadow,
            glyph,
            glyph_unclipped,
            texture,
            texture_premul,
        }
    }
}

/// The seeding draw of a four-sample pass that loads (ADR-0454 §3): a
/// full-attachment triangle that copies the target's image into every
/// sample, built at four samples only, and the draw that writes no fragment,
/// which a four-sample pass that drew nothing else ends with so that it never
/// resolves without a draw (gfx-rs/wgpu#11415).
#[derive(Clone)]
pub(crate) struct SampleSeed {
    /// Group 0: the scratch copy of the image, read with `textureLoad`.
    pub(crate) layout: wgpu::BindGroupLayout,
    pub(crate) pipeline: wgpu::RenderPipeline,
    /// A degenerate triangle with every colour write masked off: it binds no
    /// group and rasterizes no fragment.
    pub(crate) empty_draw: wgpu::RenderPipeline,
}

impl SampleSeed {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        stroke_depth: StrokeDepth,
    ) -> Self {
        let depth = PassDepth::passthrough(stroke_depth);
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Sample Seed Layout"),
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sample Seed Pipeline Layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Sample Seed Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::SAMPLE_SEED.into()),
        });
        let pipeline = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Sample Seed Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth.state(),
            multisample: wgpu::MultisampleState {
                count: Samples::Four.count(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        });
        let empty_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Sample Empty Draw Pipeline Layout"),
            bind_group_layouts: &[],
            immediate_size: 0,
        });
        let empty_draw = gpu.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Sample Empty Draw Pipeline"),
            layout: Some(&empty_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_empty"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_empty"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::empty(),
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: depth.state(),
            multisample: wgpu::MultisampleState {
                count: Samples::Four.count(),
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            multiview_mask: None,
            cache: None,
        });
        Self {
            layout,
            pipeline,
            empty_draw,
        }
    }
}

/// What a four-sample pass binds: its run pipelines and its seeding draw.
#[derive(Clone)]
pub(crate) struct FourSamplePipelines {
    pub(crate) runs: RunPipelines,
    pub(crate) seed: SampleSeed,
}

impl FourSamplePipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
        textures: &TextureCompositePipelines,
        stroke_depth: StrokeDepth,
    ) -> Self {
        Self {
            runs: RunPipelines::new(
                gpu,
                surface_format,
                layouts,
                textures,
                Samples::Four,
                stroke_depth,
            ),
            seed: SampleSeed::new(gpu, surface_format, stroke_depth),
        }
    }
}
