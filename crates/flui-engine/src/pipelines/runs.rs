//! The instanced pipelines a pass draws its runs with: in the ordered pass, at its sample count
//! and stroke depth, and in the early-Z pass.
//!
//! A pass draws at four samples when its runs hold tessellated geometry, and
//! every run kind in such a pass binds a pipeline of that count (ADR-0454 §1).

use crate::device::{
    pipeline_descriptor::{PipelineDescriptor, Stage},
    pipeline_device::PipelineDevice,
    pipeline_table::{GroupLayout, PipelineLayout},
    samples::{DepthUse, PassDepth, Samples},
};
use crate::pipelines::unit_quad::{
    QuadPipelineSpec, blended_target, create_unit_quad_pipeline, opaque_depth_write,
};
use crate::record::{
    effects::LinearGradientInstance,
    glyph_quad::{CompactGlyphInstance, GlyphInstance},
    instancing as instance,
};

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

/// How glyphs some of which take the stripes of the display are blended: the second source is
/// the part of the destination each channel replaces (`include/fragment_stripes.wgsl`).
const STRIPES_BLENDING: wgpu::BlendState = {
    const OVER: wgpu::BlendComponent = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::Src1,
        dst_factor: wgpu::BlendFactor::OneMinusSrc1,
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: OVER,
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrc1Alpha,
            ..OVER
        },
    }
};

/// What an ordered pass draws a run of instances with. A run under a clip slot takes the form
/// that reads the clip table, and any other the unclipped one, where the shape has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RunPipeline {
    Rect,
    RectUnclipped,
    EllipticalRect,
    Arc,
    Shadow,
    ShadowUnclipped,
    Glyph,
    GlyphUnclipped,
    /// Glyphs that a map of their own places: every glyph of a page that turns or zooms.
    PlacedGlyph,
    PlacedGlyphUnclipped,
    /// Glyphs some of which are drawn in a gradient (ADR-0509 §5): a run in colours alone
    /// draws through [`Self::PlacedGlyph`].
    GlyphGradient,
    /// The five above in a segment where a glyph takes the stripes of the display
    /// (ADR-0528 §3).
    GlyphStripes,
    GlyphUnclippedStripes,
    PlacedGlyphStripes,
    PlacedGlyphUnclippedStripes,
    GlyphGradientStripes,
}

impl RunPipeline {
    /// How many there are.
    pub(crate) const COUNT: usize = 16;

    /// Every one of them, at its own index.
    pub(crate) const ALL: [Self; Self::COUNT] = [
        Self::Rect,
        Self::RectUnclipped,
        Self::EllipticalRect,
        Self::Arc,
        Self::Shadow,
        Self::ShadowUnclipped,
        Self::Glyph,
        Self::GlyphUnclipped,
        Self::PlacedGlyph,
        Self::PlacedGlyphUnclipped,
        Self::GlyphGradient,
        Self::GlyphStripes,
        Self::GlyphUnclippedStripes,
        Self::PlacedGlyphStripes,
        Self::PlacedGlyphUnclippedStripes,
        Self::GlyphGradientStripes,
    ];

    /// What draws the glyphs of a run whose segment holds some that take stripes.
    pub(crate) const fn in_stripes(self) -> Self {
        match self {
            Self::Glyph => Self::GlyphStripes,
            Self::GlyphUnclipped => Self::GlyphUnclippedStripes,
            Self::PlacedGlyph => Self::PlacedGlyphStripes,
            Self::PlacedGlyphUnclipped => Self::PlacedGlyphUnclippedStripes,
            Self::GlyphGradient => Self::GlyphGradientStripes,
            _ => self,
        }
    }

    /// Whether it is one of [`Self::in_stripes`].
    pub(crate) const fn takes_stripes(self) -> bool {
        matches!(
            self,
            Self::GlyphStripes
                | Self::GlyphUnclippedStripes
                | Self::PlacedGlyphStripes
                | Self::PlacedGlyphUnclippedStripes
                | Self::GlyphGradientStripes
        )
    }

    /// Whether a pass with occluders draws all of these letters from instances of its own
    /// ([`EarlyZPipeline`]), so that no draw of one asks for this pipeline.
    pub(crate) const fn is_compact_among_occluders(self) -> bool {
        matches!(self, Self::GlyphUnclipped | Self::GlyphUnclippedStripes)
    }

    /// Finds or creates the pipeline for a pass at `samples` and `depth_use` over an
    /// attachment of `surface_format`.
    pub(crate) fn create(
        self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
        samples: Samples,
        depth_use: DepthUse,
    ) -> wgpu::RenderPipeline {
        let (layout, label, shader_source, instance_layout) = match self {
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
            Self::Arc => (
                &layouts.shape_clipped,
                "Instanced Arc Pipeline",
                crate::shaders::ARC_INSTANCED,
                instance::ArcInstance::layout(),
            ),
            Self::Shadow => (
                &layouts.shape_clipped,
                "Shadow Pipeline",
                crate::shaders::SHADOW,
                instance::ShadowInstance::layout(),
            ),
            Self::ShadowUnclipped => (
                &layouts.shape,
                "Shadow Unclipped Pipeline",
                crate::shaders::SHADOW_UNCLIPPED,
                instance::ShadowInstance::layout(),
            ),
            Self::Glyph => (
                &layouts.glyph_clipped,
                "Instanced Glyph Pipeline",
                crate::shaders::GLYPH_INSTANCED,
                GlyphInstance::layout(),
            ),
            Self::GlyphUnclipped => (
                &layouts.glyph,
                "Instanced Glyph Unclipped Pipeline",
                crate::shaders::GLYPH_INSTANCED_UNCLIPPED,
                GlyphInstance::layout(),
            ),
            Self::PlacedGlyph => (
                &layouts.glyph_clipped,
                "Placed Glyph Pipeline",
                crate::shaders::GLYPH_PLACED,
                instance::PlacedGlyphInstance::layout(),
            ),
            Self::PlacedGlyphUnclipped => (
                &layouts.glyph,
                "Placed Glyph Unclipped Pipeline",
                crate::shaders::GLYPH_PLACED_UNCLIPPED,
                instance::PlacedGlyphInstance::layout(),
            ),
            Self::GlyphGradient => (
                &layouts.glyph_gradient,
                "Instanced Glyph Gradient Pipeline",
                crate::shaders::GLYPH_GRADIENT,
                instance::PlacedGlyphInstance::layout(),
            ),
            Self::GlyphStripes => (
                &layouts.glyph_clipped,
                "Instanced Glyph Stripes Pipeline",
                crate::shaders::GLYPH_INSTANCED_STRIPES,
                GlyphInstance::layout(),
            ),
            Self::GlyphUnclippedStripes => (
                &layouts.glyph,
                "Instanced Glyph Unclipped Stripes Pipeline",
                crate::shaders::GLYPH_INSTANCED_UNCLIPPED_STRIPES,
                GlyphInstance::layout(),
            ),
            Self::PlacedGlyphStripes => (
                &layouts.glyph_clipped,
                "Placed Glyph Stripes Pipeline",
                crate::shaders::GLYPH_PLACED_STRIPES,
                instance::PlacedGlyphInstance::layout(),
            ),
            Self::PlacedGlyphUnclippedStripes => (
                &layouts.glyph,
                "Placed Glyph Unclipped Stripes Pipeline",
                crate::shaders::GLYPH_PLACED_UNCLIPPED_STRIPES,
                instance::PlacedGlyphInstance::layout(),
            ),
            Self::GlyphGradientStripes => (
                &layouts.glyph_gradient,
                "Instanced Glyph Gradient Stripes Pipeline",
                crate::shaders::GLYPH_GRADIENT_STRIPES,
                instance::PlacedGlyphInstance::layout(),
            ),
        };
        let blend = if self.takes_stripes() {
            STRIPES_BLENDING
        } else {
            wgpu::BlendState::ALPHA_BLENDING
        };
        create_unit_quad_pipeline(
            gpu,
            layout,
            &blended_target(surface_format, blend),
            QuadPipelineSpec {
                shader_label: label,
                pipeline_label: label,
                shader_source,
                vertex_entry: "vs_main",
                fragment_entry: "fs_main",
                instance_layout,
                constants: &[],
            },
            samples,
            PassDepth::passthrough(depth_use).state(),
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
    Glyph,
    GlyphClipped,
    LinearGradient,
    Shadow,
    /// [`Self::Glyph`] and [`Self::GlyphClipped`] in a segment where a glyph takes the stripes
    /// of the display (ADR-0528 §3).
    GlyphStripes,
    GlyphClippedStripes,
}

impl EarlyZPipeline {
    /// How many there are.
    pub(crate) const COUNT: usize = 9;

    /// Finds or creates the pipeline over an attachment of `surface_format`.
    pub(crate) fn create(
        self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: &RunLayouts,
    ) -> wgpu::RenderPipeline {
        use wgpu::BlendState;

        let (layout, label, shader_source, instance_layout, blend) = match self {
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
            Self::Glyph => (
                &layouts.glyph,
                "Instanced Glyph Compact Early-Z Pipeline",
                crate::shaders::GLYPH_COMPACT_Z,
                CompactGlyphInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::GlyphClipped => (
                &layouts.glyph_clipped,
                "Instanced Glyph Compact Clipped Early-Z Pipeline",
                crate::shaders::GLYPH_COMPACT_Z_CLIPPED,
                CompactGlyphInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
            Self::GlyphStripes => (
                &layouts.glyph,
                "Instanced Glyph Compact Early-Z Stripes Pipeline",
                crate::shaders::GLYPH_COMPACT_Z_STRIPES,
                CompactGlyphInstance::layout(),
                STRIPES_BLENDING,
            ),
            Self::GlyphClippedStripes => (
                &layouts.glyph_clipped,
                "Instanced Glyph Compact Clipped Early-Z Stripes Pipeline",
                crate::shaders::GLYPH_COMPACT_Z_CLIPPED_STRIPES,
                CompactGlyphInstance::layout(),
                STRIPES_BLENDING,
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
                crate::shaders::SHADOW_UNCLIPPED,
                instance::ShadowInstance::layout(),
                BlendState::ALPHA_BLENDING,
            ),
        };
        let depth = if self == Self::OpaqueRect {
            opaque_depth_write()
        } else {
            PassDepth::Tested
                .state()
                .expect("a tested depth has a state")
        };
        create_unit_quad_pipeline(
            gpu,
            layout,
            &blended_target(surface_format, blend),
            QuadPipelineSpec {
                shader_label: label,
                pipeline_label: label,
                shader_source,
                vertex_entry: "vs_main",
                fragment_entry: "fs_main",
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
        depth_use: DepthUse,
    ) -> Self {
        let depth = PassDepth::passthrough(depth_use);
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
        let shader = gpu.shader("Sample Seed Shader", crate::shaders::SAMPLE_SEED);
        let pipeline = gpu.render_pipeline(
            &pipeline_layout,
            &PipelineDescriptor {
                label: "Sample Seed Pipeline",
                vertex: Stage::new(&shader, "vs_main"),
                buffers: &[],
                fragment: Some((
                    Stage::new(&shader, "fs_main"),
                    &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                )),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth.state(),
                multisample: wgpu::MultisampleState {
                    count: Samples::Four.count(),
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
            },
        );
        let empty_layout = gpu.pipeline_layout("Sample Empty Draw Pipeline Layout", &[]);
        let empty_draw = gpu.render_pipeline(
            &empty_layout,
            &PipelineDescriptor {
                label: "Sample Empty Draw Pipeline",
                vertex: Stage::new(&shader, "vs_empty"),
                buffers: &[],
                fragment: Some((
                    Stage::new(&shader, "fs_empty"),
                    &[Some(wgpu::ColorTargetState {
                        format: surface_format,
                        blend: None,
                        write_mask: wgpu::ColorWrites::empty(),
                    })],
                )),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth.state(),
                multisample: wgpu::MultisampleState {
                    count: Samples::Four.count(),
                    mask: !0,
                    alpha_to_coverage_enabled: false,
                },
            },
        );
        Self {
            layout,
            pipeline,
            empty_draw,
        }
    }
}
