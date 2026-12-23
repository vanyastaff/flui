//! Pipeline creation for gradients
//!
//! This module provides:
//! - [`GradientPipelines`], the per-blend-mode cache behind the linear, radial
//!   and sweep gradients (plus their shared bind-group layout, stops texture,
//!   and pipeline layout)
//!
//! All of them are specs over [`crate::pipelines::unit_quad::create_unit_quad_pipeline`],
//! the shared unit-quad instanced constructor.

use std::borrow::Cow;

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::device::pipeline_device::PipelineDevice;
use crate::device::samples::{PassDepth, Samples, StrokeDepth};
use crate::pipelines::unit_quad::{QuadPipelineSpec, create_unit_quad_pipeline};
use crate::pipelines::variants::{BlendAssembly, BlendKey, folds_porter_duff};
use crate::shaders::keys::{CoverageShaderSources, GRADIENT_STOP_ROW_BYTES};

/// The rows `stops_bytes` takes in the gradient stop texture, or `None` when
/// they exceed `max_rows`, the device's `max_texture_dimension_2d`.
pub(crate) fn gradient_stop_rows(stops_bytes: usize, max_rows: u32) -> Option<u32> {
    u32::try_from(stops_bytes.div_ceil(GRADIENT_STOP_ROW_BYTES).max(1))
        .ok()
        .filter(|rows| *rows <= max_rows)
}

/// Create bind group layout for gradient stops: the `rgba32float` texture
/// `gradients/stops.wgsl` reads with `textureLoad`, which GLES 3.0 and WebGL2
/// offer in a fragment stage where they offer no storage buffer (ADR-0244 §1).
pub(crate) fn create_gradient_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Gradient Stops Bind Group Layout"),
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
    })
}

/// Create the shared pipeline layout for all gradient pipelines.
///
/// Using the same `PipelineLayout` object ensures bind-group compatibility when
/// switching pipelines within a render pass (a WebGPU requirement), which the
/// per-blend-mode cache switches between constantly.
fn create_gradient_pipeline_layout(
    device: &wgpu::Device,
    viewport_bind_group_layout: &wgpu::BindGroupLayout,
    gradient_bind_group_layout: &wgpu::BindGroupLayout,
    clip_table_bind_group_layout: &wgpu::BindGroupLayout,
) -> wgpu::PipelineLayout {
    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Shared Gradient Pipeline Layout"),
        bind_group_layouts: &[
            Some(viewport_bind_group_layout),
            Some(gradient_bind_group_layout),
            Some(clip_table_bind_group_layout),
        ],
        immediate_size: 0,
    })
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

fn create_clip_and_isolation_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Gradient isolation clip and mapping layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(
                        crate::record::clip_table::CLIP_TABLE_UNIFORM_BYTES,
                    ),
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: std::num::NonZeroU64::new(32),
                },
                count: None,
            },
        ],
    })
}

/// Instanced gradient pipelines across the 3 gradient kinds: `SrcOver` variants
/// are compiled up front, while other Porter-Duff and isolation variants build
/// on demand into `cache` and `isolation_cache`.
#[derive(Clone)]
pub(crate) struct GradientPipelines {
    layout: wgpu::PipelineLayout,
    surface_format: wgpu::TextureFormat,
    /// Whether the device folds [`crate::shaders::keys::FOLDED_MODES`]
    /// into one pipeline (ADR-0456 §2).
    folds: bool,
    cache: FxHashMap<(GradientKind, BlendKey, Samples, PassDepth), wgpu::RenderPipeline>,
    isolation_cache: FxHashMap<(GradientKind, StrokeDepth), wgpu::RenderPipeline>,
    isolation_layout: Option<wgpu::PipelineLayout>,
    isolation_bind_group_layout: Option<wgpu::BindGroupLayout>,
    isolation_viewport_layout: wgpu::BindGroupLayout,
    isolation_stops_layout: wgpu::BindGroupLayout,
}

impl GradientPipelines {
    /// Builds the one-sample `SrcOver` pipeline of each kind; every other variant is built
    /// on demand.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        viewport_bind_group_layout: &wgpu::BindGroupLayout,
        gradient_bind_group_layout: &wgpu::BindGroupLayout,
        clip_table_bind_group_layout: &wgpu::BindGroupLayout,
    ) -> Self {
        let device = gpu.device();
        let can_isolate =
            crate::pipelines::variants::validate_portable_coverage_limits(device, surface_format)
                .is_ok();

        let layout = create_gradient_pipeline_layout(
            device,
            viewport_bind_group_layout,
            gradient_bind_group_layout,
            clip_table_bind_group_layout,
        );
        let (isolation_bind_group_layout, isolation_layout) = if can_isolate {
            let bgl = create_clip_and_isolation_bind_group_layout(device);
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Gradient isolation layout"),
                bind_group_layouts: &[
                    Some(viewport_bind_group_layout),
                    Some(gradient_bind_group_layout),
                    Some(&bgl),
                ],
                immediate_size: 0,
            });
            (Some(bgl), Some(pl))
        } else {
            (None, None)
        };

        let mut pipelines = Self {
            layout,
            surface_format,
            folds: folds_porter_duff(device),
            cache: FxHashMap::with_capacity_and_hasher(48, rustc_hash::FxBuildHasher),
            isolation_cache: FxHashMap::with_capacity_and_hasher(4, rustc_hash::FxBuildHasher),
            isolation_layout,
            isolation_bind_group_layout,
            isolation_viewport_layout: viewport_bind_group_layout.clone(),
            isolation_stops_layout: gradient_bind_group_layout.clone(),
        };

        for kind in GradientKind::ALL {
            pipelines.ensure(gpu, kind, BlendMode::SrcOver, Samples::One, PassDepth::None);
        }

        pipelines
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

    /// Ensure the pipeline for `(kind, mode)` at `samples` and `depth` exists.
    pub(crate) fn ensure(
        &mut self,
        gpu: PipelineDevice<'_>,
        kind: GradientKind,
        mode: BlendMode,
        samples: Samples,
        depth: PassDepth,
    ) {
        debug_assert!(
            !mode.is_advanced(),
            "advanced blend mode {mode:?} reached GradientPipelines; advanced \
             gradients must divert to DrawItem::AdvancedShape in dispatch_shader",
        );
        let blend = BlendKey::of_mode(mode, self.folds);
        if self.cache.contains_key(&(kind, blend, samples, depth)) {
            return;
        }
        let pipeline = self.create(gpu, kind, blend, samples, depth);
        self.cache.insert((kind, blend, samples, depth), pipeline);
    }

    /// The pipeline for `(kind, mode)` at `samples` and `depth`.
    pub(crate) fn get(
        &self,
        kind: GradientKind,
        mode: BlendMode,
        samples: Samples,
        depth: PassDepth,
    ) -> &wgpu::RenderPipeline {
        let blend = BlendKey::of_mode(mode, self.folds);
        self.cache
            .get(&(kind, blend, samples, depth))
            .unwrap_or_else(|| {
                panic!(
                    "BUG: no cached {kind:?} gradient pipeline for {mode:?} at {samples:?} ({depth:?}); \
                     call GradientPipelines::ensure before beginning the render pass"
                )
            })
    }

    pub(crate) fn isolation_bind_group_layout(&self) -> &wgpu::BindGroupLayout {
        self.isolation_bind_group_layout
            .as_ref()
            .expect("BUG: gradient isolation layout ensured before binding")
    }

    pub(crate) fn ensure_isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        kind: GradientKind,
        stroke_depth: StrokeDepth,
    ) {
        let device = gpu.device();
        if self.isolation_cache.contains_key(&(kind, stroke_depth)) {
            return;
        }
        if self.isolation_layout.is_none() {
            let bgl = create_clip_and_isolation_bind_group_layout(device);
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Gradient isolation layout"),
                bind_group_layouts: &[
                    Some(&self.isolation_viewport_layout),
                    Some(&self.isolation_stops_layout),
                    Some(&bgl),
                ],
                immediate_size: 0,
            });
            self.isolation_bind_group_layout = Some(bgl);
            self.isolation_layout = Some(pl);
        }
        let pipeline = create_unit_quad_pipeline(
            gpu,
            self.isolation_layout
                .as_ref()
                .expect("BUG: isolation layout created above"),
            &crate::pipelines::variants::isolation_targets(self.surface_format),
            QuadPipelineSpec {
                shader_label: "Gradient isolation shader",
                pipeline_label: "Gradient isolation pipeline",
                shader_source: Cow::Borrowed(kind.shader_sources().isolation),
                vertex_entry: "vs_isolation",
                instance_layout: kind.instance_layout(),
                constants: &[],
            },
            Samples::One,
            PassDepth::single_coverage(stroke_depth).state(),
        );
        self.isolation_cache.insert((kind, stroke_depth), pipeline);
    }

    pub(crate) fn isolation(
        &self,
        kind: GradientKind,
        stroke_depth: StrokeDepth,
    ) -> &wgpu::RenderPipeline {
        self.isolation_cache
            .get(&(kind, stroke_depth))
            .expect("BUG: gradient isolation pipeline ensured before replay")
    }

    /// Takes the pipelines `other` built that this cache has not, `other`
    /// being a clone of this cache a warm-up built further (ADR-0456 §6).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            cache,
            isolation_cache,
            isolation_layout,
            isolation_bind_group_layout,
            // What `new` built, the same objects in both.
            folds: _,
            layout: _,
            surface_format: _,
            isolation_viewport_layout: _,
            isolation_stops_layout: _,
        } = other;
        for (key, pipeline) in cache {
            self.cache.entry(key).or_insert(pipeline);
        }
        for (kind, pipeline) in isolation_cache {
            self.isolation_cache.entry(kind).or_insert(pipeline);
        }
        // A layout made here and one the warm-up made have the same entries,
        // so a pipeline built against either binds groups made against the
        // other.
        if self.isolation_layout.is_none() {
            self.isolation_layout = isolation_layout;
            self.isolation_bind_group_layout = isolation_bind_group_layout;
        }
    }

    fn create(
        &self,
        gpu: PipelineDevice<'_>,
        kind: GradientKind,
        blend: BlendKey,
        samples: Samples,
        depth: PassDepth,
    ) -> wgpu::RenderPipeline {
        let assembly = BlendAssembly::of(blend, &kind.shader_sources(), self.folds);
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
                shader_source: assembly.wgsl,
                vertex_entry: "vs_main",
                instance_layout: kind.instance_layout(),
                constants: assembly.constants,
            },
            samples,
            depth.state(),
        )
    }
}
