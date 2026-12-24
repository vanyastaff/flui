//! The instanced pipelines an ordered pass draws its runs with, at one pass
//! sample count.
//!
//! A pass draws at four samples when its runs hold tessellated geometry, and
//! every run kind in such a pass binds a pipeline of that count (ADR-0454 §1).
//! `PipelineSet` builds the one-sample [`RunPipelines`] with the
//! set and the four-sample one at the head of the deferred warm-up list
//! (ADR-0456 §6), or on the first frame that opens a four-sample pass before
//! the warm-up reaches it.

use std::borrow::Cow;

use crate::device::{
    pipeline_device::PipelineDevice,
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::{
    build_pool::{BuildPool, Builders},
    textures::TextureCompositePipelines,
    unit_quad::{QuadPipelineSpec, blended_target, create_unit_quad_pipeline},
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
    /// The viewport, the glyph atlas beside the gradient stops and the clip
    /// table.
    pub(crate) glyph_gradient: wgpu::PipelineLayout,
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
    /// Images, layers and external textures under `SrcOver` whose texels the sampler
    /// interpolates.
    pub(crate) texture: wgpu::RenderPipeline,
}

impl RunPipelines {
    /// The run pipelines, built one after another on the calling thread.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
        textures: &TextureCompositePipelines,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Self {
        BuildPool::scope(Builders::ALONE, |pool| {
            Self::start(
                pool,
                gpu,
                surface_format,
                layouts,
                textures,
                samples,
                stroke_depth,
            )()
        })
        .expect("BUG: nothing stops the calling thread's own builds")
    }

    /// Hands every run pipeline to `pool`, the longest to compile first, and answers with the
    /// wait for them: `None` when the pool was stopped before the last had started.
    pub(crate) fn start<'pool, 'scope, 'env>(
        pool: &'pool BuildPool<'scope, 'env>,
        gpu: PipelineDevice<'scope>,
        surface_format: wgpu::TextureFormat,
        layouts: &'scope RunLayouts,
        textures: &'scope TextureCompositePipelines,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> impl FnOnce() -> Option<Self> + use<'pool, 'scope, 'env> {
        let depth = PassDepth::passthrough(stroke_depth);
        let quad = |layout: &'scope wgpu::PipelineLayout,
                    label: &'static str,
                    source: &'static str,
                    instance_layout: wgpu::VertexBufferLayout<'static>| {
            pool.start(move || {
                create_unit_quad_pipeline(
                    gpu,
                    layout,
                    &blended_target(surface_format, wgpu::BlendState::ALPHA_BLENDING),
                    QuadPipelineSpec {
                        shader_label: label,
                        pipeline_label: label,
                        shader_source: Cow::Borrowed(source),
                        vertex_entry: "vs_main",
                        instance_layout,
                        constants: &[],
                    },
                    samples,
                    depth.state(),
                )
            })
        };
        use crate::record::instancing as instance;
        let texture =
            pool.start(move || textures.sampled_src_over(gpu, surface_format, samples, depth));
        let shadow = quad(
            &layouts.shape,
            "Shadow Pipeline",
            crate::shaders::SHADOW,
            instance::ShadowInstance::layout(),
        );
        let elliptical_rect = quad(
            &layouts.shape_clipped,
            "Instanced Elliptical Rect Pipeline",
            crate::shaders::RECT_ELLIPTICAL,
            instance::EllipticalRectInstance::layout(),
        );
        let arc = quad(
            &layouts.shape_clipped,
            "Instanced Arc Pipeline",
            crate::shaders::ARC_INSTANCED,
            instance::ArcInstance::layout(),
        );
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
        move || {
            Some(Self {
                rect: rect.wait()?,
                rect_unclipped: rect_unclipped.wait()?,
                elliptical_rect: elliptical_rect.wait()?,
                circle: circle.wait()?,
                circle_unclipped: circle_unclipped.wait()?,
                arc: arc.wait()?,
                shadow: shadow.wait()?,
                glyph: glyph.wait()?,
                glyph_unclipped: glyph_unclipped.wait()?,
                texture: texture.wait()?,
            })
        }
    }
}

/// The pipeline of a run of glyphs some of which are drawn in a gradient
/// (ADR-0509 §5): built by the warm-up, or by the first frame that draws one,
/// since a run in colours alone draws through [`RunPipelines::glyph`].
pub(crate) fn glyph_gradient_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layouts: &RunLayouts,
    samples: Samples,
    stroke_depth: StrokeDepth,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        &layouts.glyph_gradient,
        &blended_target(surface_format, wgpu::BlendState::ALPHA_BLENDING),
        QuadPipelineSpec {
            shader_label: "Instanced Glyph Gradient Pipeline",
            pipeline_label: "Instanced Glyph Gradient Pipeline",
            shader_source: Cow::Borrowed(crate::shaders::GLYPH_GRADIENT),
            vertex_entry: "vs_main",
            instance_layout: crate::record::instancing::GlyphInstance::layout(),
            constants: &[],
        },
        samples,
        PassDepth::passthrough(stroke_depth).state(),
    )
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
        let shader = gpu.shader_module("Sample Seed Shader", crate::shaders::SAMPLE_SEED);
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
