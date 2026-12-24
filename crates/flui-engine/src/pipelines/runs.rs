//! The instanced pipelines a pass draws its runs with: in the ordered pass, at its sample count
//! and stroke depth, and in the early-Z pass.
//!
//! A pass draws at four samples when its runs hold tessellated geometry, and
//! every run kind in such a pass binds a pipeline of that count (ADR-0454 §1).

use std::borrow::Cow;

use crate::device::{
    pipeline_device::PipelineDevice,
    pipeline_table::{GroupLayout, PipelineLayout},
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::unit_quad::{
    QuadPipelineSpec, blended_target, create_unit_quad_pipeline, opaque_depth_write,
    translucent_depth_test,
};
use crate::record::{effects::LinearGradientInstance, instancing as instance};

/// The pipeline layouts the run pipelines are built against; every count
/// shares them.
#[derive(Clone)]
pub(crate) struct RunLayouts {
    /// The viewport alone at group 0.
    shape: PipelineLayout,
    /// The viewport, an empty group 1 and the clip table at group 2.
    shape_clipped: PipelineLayout,
    /// The viewport and the glyph atlas.
    glyph: PipelineLayout,
    /// The viewport, the glyph atlas and the clip table.
    glyph_clipped: PipelineLayout,
    /// The viewport, the glyph atlas beside the gradient stops and the clip
    /// table.
    glyph_gradient: PipelineLayout,
    /// The viewport and the gradient stops.
    linear_gradient: PipelineLayout,
}

/// The groups the run pipelines bind.
pub(crate) struct RunGroups<'a> {
    pub(crate) viewport: &'a GroupLayout,
    /// The empty group a clipped shape binds where a glyph binds its atlas.
    pub(crate) empty: &'a GroupLayout,
    pub(crate) glyph_atlas: &'a GroupLayout,
    pub(crate) glyph_gradient: &'a GroupLayout,
    pub(crate) gradient_stops: &'a GroupLayout,
    pub(crate) clip_table: &'a GroupLayout,
}

impl RunLayouts {
    pub(crate) fn new(gpu: PipelineDevice<'_>, groups: &RunGroups<'_>) -> Self {
        let RunGroups {
            viewport,
            empty,
            glyph_atlas,
            glyph_gradient,
            gradient_stops,
            clip_table,
        } = *groups;
        Self {
            shape: gpu.pipeline_layout("Instanced Shape Pipeline Layout", &[viewport].map(Some)),
            shape_clipped: gpu.pipeline_layout(
                "Instanced Shape Clipped Pipeline Layout",
                &[viewport, empty, clip_table].map(Some),
            ),
            glyph: gpu.pipeline_layout(
                "Instanced Glyph Pipeline Layout",
                &[viewport, glyph_atlas].map(Some),
            ),
            glyph_clipped: gpu.pipeline_layout(
                "Instanced Glyph Clipped Pipeline Layout",
                &[viewport, glyph_atlas, clip_table].map(Some),
            ),
            glyph_gradient: gpu.pipeline_layout(
                "Instanced Glyph Gradient Pipeline Layout",
                &[viewport, glyph_gradient, clip_table].map(Some),
            ),
            linear_gradient: gpu.pipeline_layout(
                "Linear Gradient Early-Z Pipeline Layout",
                &[viewport, gradient_stops].map(Some),
            ),
        }
    }
}

/// What an ordered pass draws a run of instances with. A run under a clip slot takes the form
/// that reads the clip table, and any other the unclipped one, where the shape has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RunPipeline {
    Rect,
    RectUnclipped,
    EllipticalRect,
    Circle,
    CircleUnclipped,
    Arc,
    Shadow,
    Glyph,
    GlyphUnclipped,
    /// Glyphs some of which are drawn in a gradient (ADR-0509 §5): a run in colours alone
    /// draws through [`Self::Glyph`].
    GlyphGradient,
}

impl RunPipeline {
    /// How many there are.
    pub(crate) const COUNT: usize = 10;

    /// Every one of them, at its own index.
    pub(crate) const ALL: [Self; Self::COUNT] = [
        Self::Rect,
        Self::RectUnclipped,
        Self::EllipticalRect,
        Self::Circle,
        Self::CircleUnclipped,
        Self::Arc,
        Self::Shadow,
        Self::Glyph,
        Self::GlyphUnclipped,
        Self::GlyphGradient,
    ];

    /// Finds or creates the pipeline for a pass at `samples` and `stroke_depth` over an
    /// attachment of `surface_format`.
    pub(crate) fn create(
        self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> wgpu::RenderPipeline {
        let (layout, label, source, instance_layout) = match self {
            Self::Rect => (
                &layouts.shape_clipped,
                "Instanced Rect Pipeline",
                crate::shaders::RECT_INSTANCED,
                instance::RectInstance::layout(),
            ),
            Self::RectUnclipped => (
                &layouts.shape,
                "Instanced Rect Unclipped Pipeline",
                crate::shaders::RECT_INSTANCED_UNCLIPPED,
                instance::RectInstance::layout(),
            ),
            Self::EllipticalRect => (
                &layouts.shape_clipped,
                "Instanced Elliptical Rect Pipeline",
                crate::shaders::RECT_ELLIPTICAL,
                instance::EllipticalRectInstance::layout(),
            ),
            Self::Circle => (
                &layouts.shape_clipped,
                "Instanced Circle Pipeline",
                crate::shaders::CIRCLE_INSTANCED,
                instance::CircleInstance::layout(),
            ),
            Self::CircleUnclipped => (
                &layouts.shape,
                "Instanced Circle Unclipped Pipeline",
                crate::shaders::CIRCLE_INSTANCED_UNCLIPPED,
                instance::CircleInstance::layout(),
            ),
            Self::Arc => (
                &layouts.shape_clipped,
                "Instanced Arc Pipeline",
                crate::shaders::ARC_INSTANCED,
                instance::ArcInstance::layout(),
            ),
            Self::Shadow => (
                &layouts.shape,
                "Shadow Pipeline",
                crate::shaders::SHADOW,
                instance::ShadowInstance::layout(),
            ),
            Self::Glyph => (
                &layouts.glyph_clipped,
                "Instanced Glyph Pipeline",
                crate::shaders::GLYPH_INSTANCED,
                instance::GlyphInstance::layout(),
            ),
            Self::GlyphUnclipped => (
                &layouts.glyph,
                "Instanced Glyph Unclipped Pipeline",
                crate::shaders::GLYPH_INSTANCED_UNCLIPPED,
                instance::GlyphInstance::layout(),
            ),
            Self::GlyphGradient => (
                &layouts.glyph_gradient,
                "Instanced Glyph Gradient Pipeline",
                crate::shaders::GLYPH_GRADIENT,
                instance::GlyphInstance::layout(),
            ),
        };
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
            PassDepth::passthrough(stroke_depth).state(),
        )
    }
}

/// What the early-Z pass draws with, at one sample only (ADR-0454 §1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum EarlyZPipeline {
    /// The opaque rectangles, front to back, which write depth.
    OpaqueRect,
    RoundedRect,
    RoundedRectClipped,
    Circle,
    Glyph,
    GlyphClipped,
    LinearGradient,
    Shadow,
}

impl EarlyZPipeline {
    /// How many there are.
    pub(crate) const COUNT: usize = 8;

    /// Finds or creates the pipeline over an attachment of `surface_format`.
    pub(crate) fn create(
        self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
    ) -> wgpu::RenderPipeline {
        use wgpu::BlendState;

        let (layout, label, source, instance_layout, blend) = match self {
            Self::OpaqueRect => (
                &layouts.shape,
                "Instanced Rect Opaque Early-Z Pipeline",
                crate::shaders::RECT_OPAQUE_Z,
                instance::CompactOpaqueRectInstance::layout(),
                BlendState::REPLACE,
            ),
            Self::RoundedRect => (
                &layouts.shape,
                "Instanced Rounded Rect Early-Z Pipeline",
                crate::shaders::RECT_ROUNDED_Z,
                instance::CompactRoundedRectInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::RoundedRectClipped => (
                &layouts.shape_clipped,
                "Instanced Rounded Rect Clipped Early-Z Pipeline",
                crate::shaders::RECT_ROUNDED_Z_CLIPPED,
                instance::CompactRoundedRectInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::Circle => (
                &layouts.shape,
                "Instanced Circle Compact Early-Z Pipeline",
                crate::shaders::CIRCLE_COMPACT_Z,
                instance::CompactCircleInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::Glyph => (
                &layouts.glyph,
                "Instanced Glyph Compact Early-Z Pipeline",
                crate::shaders::GLYPH_COMPACT_Z,
                instance::CompactGlyphInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::GlyphClipped => (
                &layouts.glyph_clipped,
                "Instanced Glyph Compact Clipped Early-Z Pipeline",
                crate::shaders::GLYPH_COMPACT_Z_CLIPPED,
                instance::CompactGlyphInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::LinearGradient => (
                &layouts.linear_gradient,
                "Linear Gradient Unclipped Early-Z Pipeline",
                crate::shaders::LINEAR_GRADIENT_UNCLIPPED,
                LinearGradientInstance::layout(),
                BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            ),
            Self::Shadow => (
                &layouts.shape,
                "Shadow Early-Z Pipeline",
                crate::shaders::SHADOW,
                instance::ShadowInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
        };
        let depth = if self == Self::OpaqueRect {
            opaque_depth_write()
        } else {
            translucent_depth_test()
        };
        create_unit_quad_pipeline(
            gpu,
            layout,
            &blended_target(surface_format, blend),
            QuadPipelineSpec {
                shader_label: label,
                pipeline_label: label,
                shader_source: Cow::Borrowed(source),
                vertex_entry: "vs_main",
                instance_layout,
                constants: &[],
            },
            Samples::One,
            Some(depth),
        )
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
    pub(crate) layout: GroupLayout,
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
        let layout = gpu.bind_group_layout(
            "Sample Seed Layout",
            &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        );
        let pipeline_layout = gpu.pipeline_layout("Sample Seed Pipeline Layout", &[Some(&layout)]);
        let shader = gpu.shader_module("Sample Seed Shader", crate::shaders::SAMPLE_SEED);
        let pipeline = gpu.render_pipeline(
            &pipeline_layout,
            &wgpu::RenderPipelineDescriptor {
                label: Some("Sample Seed Pipeline"),
                layout: None,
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
            },
        );
        let empty_layout = gpu.pipeline_layout("Sample Empty Draw Pipeline Layout", &[]);
        let empty_draw = gpu.render_pipeline(
            &empty_layout,
            &wgpu::RenderPipelineDescriptor {
                label: Some("Sample Empty Draw Pipeline"),
                layout: None,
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
            },
        );
        Self {
            layout,
            pipeline,
            empty_draw,
        }
    }
}
