//! Pipeline creation for gradients
//!
//! This module provides:
//! - [`GradientPipelines`], the per-blend-mode cache behind the linear, radial
//!   and sweep gradients (plus their shared bind-group layout, stops texture,
//!   and pipeline layout)
//!
//! All of them are specs over [`crate::pipelines::unit_quad::create_unit_quad_pipeline`],
//! the shared unit-quad instanced constructor.

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::device::pipeline_device::PipelineDevice;
use crate::device::pipeline_table::{GroupLayout, PipelineLayout};
use crate::device::samples::{PassDepth, Samples, StrokeDepth};
use crate::pipelines::unit_quad::{QuadPipelineSpec, create_unit_quad_pipeline};
use crate::pipelines::variants::{BlendAssembly, BlendKey};
use crate::shaders::keys::{BlendSources, CoverageShaderSources, GRADIENT_STOP_ROW_BYTES};

/// The rows `stops_bytes` takes in the gradient stop texture, or `None` when
/// they exceed `max_rows`, the device's `max_texture_dimension_2d`.
pub(crate) fn gradient_stop_rows(stops_bytes: usize, max_rows: u32) -> Option<u32> {
    u32::try_from(stops_bytes.div_ceil(GRADIENT_STOP_ROW_BYTES).max(1))
        .ok()
        .filter(|rows| *rows <= max_rows)
}

/// The bind group layout for gradient stops: the `rgba32float` texture
/// `gradients/stops.wgsl` reads with `textureLoad`, which GLES 3.0 and WebGL2
/// offer in a fragment stage where they offer no storage buffer (ADR-0244 §1).
pub(crate) fn gradient_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    gpu.bind_group_layout(
        "Gradient Stops Bind Group Layout",
        &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        }],
    )
}

/// Which of the three instanced gradient shaders a draw uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GradientKind {
    /// Colour interpolated along a line.
    Linear,
    /// Colour interpolated with distance from a centre.
    Radial,
    /// Colour interpolated with angle about a centre.
    Sweep,
}

impl GradientKind {
    pub(crate) const ALL: [Self; 3] = [Self::Linear, Self::Radial, Self::Sweep];

    /// The folded, dual-source and isolation assemblies of this kind's shader.
    fn shader_sources(self) -> CoverageShaderSources {
        match self {
            Self::Linear => crate::shaders::LINEAR_GRADIENT,
            Self::Radial => crate::shaders::RADIAL_GRADIENT,
            Self::Sweep => crate::shaders::SWEEP_GRADIENT,
        }
    }

    /// This kind's per-instance vertex layout.
    fn instance_layout(self) -> wgpu::VertexBufferLayout<'static> {
        match self {
            Self::Linear => crate::record::instancing::LinearGradientInstance::layout(),
            Self::Radial => crate::record::instancing::RadialGradientInstance::layout(),
            Self::Sweep => crate::record::instancing::SweepGradientInstance::layout(),
        }
    }

    /// Static pipeline label without heap formatting.
    fn pipeline_label(self) -> &'static str {
        match self {
            Self::Linear => "Linear Gradient Pipeline",
            Self::Radial => "Radial Gradient Pipeline",
            Self::Sweep => "Sweep Gradient Pipeline",
        }
    }
}

/// Instanced gradient pipelines across the 3 gradient kinds, each found the first time a frame
/// or the warm-up asks for it.
#[derive(Clone)]
pub(crate) struct GradientPipelines {
    layout: PipelineLayout,
    surface_format: wgpu::TextureFormat,
    /// How many colours the device's blender takes, which says what modes share a pipeline.
    sources: BlendSources,
    cache: FxHashMap<(GradientKind, BlendKey, Samples, PassDepth), wgpu::RenderPipeline>,
    isolation_cache: FxHashMap<(GradientKind, Samples, StrokeDepth), wgpu::RenderPipeline>,
    isolation_layout: PipelineLayout,
    isolation_bind_group_layout: GroupLayout,
}

impl GradientPipelines {
    /// The layouts, and no pipeline yet.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport: &GroupLayout,
        gradient: &GroupLayout,
        clip_table: &GroupLayout,
    ) -> Self {
        let isolation_bind_group_layout =
            crate::pipelines::variants::isolation_bind_group_layout(gpu);
        Self {
            layout: gpu.pipeline_layout(
                "Shared Gradient Pipeline Layout",
                &[viewport, gradient, clip_table].map(Some),
            ),
            surface_format,
            sources: BlendSources::of(gpu.device()),
            cache: FxHashMap::default(),
            isolation_cache: FxHashMap::default(),
            isolation_layout: gpu.pipeline_layout(
                "Gradient isolation layout",
                &[viewport, gradient, &isolation_bind_group_layout].map(Some),
            ),
            isolation_bind_group_layout,
        }
    }

    /// How many pipelines of `kind` this cache holds, the isolation
    /// pipeline apart.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn built(&self, kind: GradientKind) -> usize {
        self.cache
            .keys()
            .filter(|(built, _, _, _)| *built == kind)
            .count()
    }

    /// The pipeline for `(kind, mode)` at `samples` and `depth`.
    pub(crate) fn find(
        &mut self,
        gpu: PipelineDevice<'_>,
        kind: GradientKind,
        mode: BlendMode,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        debug_assert!(
            self.sources.draws_in_place(mode),
            "{mode:?}, which this device does not draw in place, reached GradientPipelines; such \
             gradients must divert to DrawItem::AdvancedShape in dispatch_shader",
        );
        let blend = BlendKey::of_mode(mode, self.sources);
        self.cache
            .entry((kind, blend, samples, depth))
            .or_insert_with(|| {
                let assembly =
                    BlendAssembly::of(blend, &kind.shader_sources(), self.surface_format);
                create_unit_quad_pipeline(
                    gpu,
                    &self.layout,
                    &[Some(wgpu::ColorTargetState {
                        format: self.surface_format,
                        blend: assembly.blend_state,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    QuadPipelineSpec {
                        shader_label: kind.pipeline_label(),
                        pipeline_label: kind.pipeline_label(),
                        shader_source: assembly.shader,
                        vertex_entry: "vs_main",
                        fragment_entry: assembly.entry_point,
                        instance_layout: kind.instance_layout(),
                        constants: &[],
                    },
                    samples,
                    depth.state(),
                )
            })
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        &self.isolation_bind_group_layout
    }

    /// The pipeline that draws a gradient of `kind` into the isolation pair of a pass at
    /// `samples`, with or without single-coverage `Depth16Unorm` (ADR-0454 §4, ADR-0481 §4).
    pub(crate) fn isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        kind: GradientKind,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> &wgpu::RenderPipeline {
        self.isolation_cache
            .entry((kind, samples, stroke_depth))
            .or_insert_with(|| {
                create_unit_quad_pipeline(
                    gpu,
                    &self.isolation_layout,
                    &crate::pipelines::variants::isolation_targets(self.surface_format),
                    QuadPipelineSpec {
                        shader_label: "Gradient isolation shader",
                        pipeline_label: "Gradient isolation pipeline",
                        shader_source: kind
                            .shader_sources()
                            .isolation
                            .expect("BUG: a gradient box has an isolation assembly"),
                        vertex_entry: "vs_isolation",
                        fragment_entry: "fs_main",
                        instance_layout: kind.instance_layout(),
                        constants: &[],
                    },
                    samples,
                    PassDepth::single_coverage(stroke_depth).state(),
                )
            })
    }
}
