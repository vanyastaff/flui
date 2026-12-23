//! The pipelines that draw a texture over an affine quad: images, layers and
//! external textures, and an image kept apart from its clip coverage.
//!
//! Every texture shader writes a premultiplied colour, so a pipeline is told apart
//! by its blend mode, its pass and the [`TexelRoute`] its texels are read by.
//! [`TextureCompositePipelines`] owns the caches; the `SrcOver` pipeline of
//! textures the sampler interpolates is a member of [`super::runs::RunPipelines`]
//! and the shared bind-group layouts sit on `PipelineSet`, for split-borrow
//! replay flushes.

use std::borrow::Cow;

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::{resources::image_range::ImageRangeBinding, resources::texture_cache::TexelRoute};

use crate::device::{
    pipeline_device::PipelineDevice,
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::{
    unit_quad::{QuadPipelineSpec, blended_target, create_unit_quad_pipeline},
    variants::blend_state_for,
};

/// Eagerly built base texture pipelines and bind-group layouts stored directly
/// on `PipelineSet`.
pub(crate) struct TextureBasePipelines {
    pub(crate) texture_bind_group_layout: wgpu::BindGroupLayout,
    pub(crate) image_filter_layout: wgpu::BindGroupLayout,
}

/// Shared bind-group layouts borrowed when building on-demand filtered or
/// isolated image pipelines.
#[derive(Clone, Copy)]
pub(crate) struct TextureLayouts<'a> {
    pub(crate) viewport: &'a wgpu::BindGroupLayout,
    pub(crate) texture: &'a wgpu::BindGroupLayout,
    pub(crate) clip_table: &'a wgpu::BindGroupLayout,
    pub(crate) image_filter: &'a wgpu::BindGroupLayout,
}

/// What tells apart the pipelines that composite a texture with no colour filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TextureCompositeKey {
    pub(crate) mode: BlendMode,
    pub(crate) route: TexelRoute,
    pub(crate) samples: Samples,
    pub(crate) stroke_depth: StrokeDepth,
}

impl TextureCompositeKey {
    /// Whether this is the pipeline [`super::runs::RunPipelines`] holds: `SrcOver` of a
    /// texture the sampler interpolates.
    pub(crate) fn is_run_pipeline(&self) -> bool {
        self.mode == BlendMode::SrcOver && self.route == TexelRoute::Sampled
    }
}

/// On-demand texture composition and coverage-isolation caches owned by a
/// [`PipelineSet`](crate::replay::pipeline_set::PipelineSet).
#[derive(Clone)]
pub(crate) struct TextureCompositePipelines {
    composite_layout: wgpu::PipelineLayout,
    composite_cache: FxHashMap<TextureCompositeKey, wgpu::RenderPipeline>,
    filtered_layout: Option<wgpu::PipelineLayout>,
    filtered_composite_cache: FxHashMap<(BlendMode, TexelRoute), wgpu::RenderPipeline>,
    /// Keyed by the route and whether a colour filter follows.
    isolation_cache: FxHashMap<(TexelRoute, bool), (wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
}

impl TextureCompositePipelines {
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        viewport_layout: &wgpu::BindGroupLayout,
        clip_table_layout: &wgpu::BindGroupLayout,
    ) -> (Self, TextureBasePipelines) {
        let device = gpu.device();
        let texture_bind_group_layout = create_texture_bind_group_layout(device);
        let composite_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Instanced Texture Pipeline Layout"),
            bind_group_layouts: &[
                Some(viewport_layout),
                Some(&texture_bind_group_layout),
                Some(clip_table_layout),
            ],
            immediate_size: 0,
        });

        let image_filter_layout = crate::record::image_source::layout(device);
        let can_filter_image =
            crate::record::image_source::ImageSourceFilter::can_build_pipelines(device);
        // Its `SrcOver` pipeline, the costliest of a format's pipelines to
        // compile, is an entry at the head of the deferred warm-up list and
        // not part of the set a first frame waits for (ADR-0456 §3).
        let filtered_layout = can_filter_image.then(|| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Filtered decoded image"),
                bind_group_layouts: &[
                    Some(viewport_layout),
                    Some(&texture_bind_group_layout),
                    Some(clip_table_layout),
                    Some(&image_filter_layout),
                ],
                immediate_size: 0,
            })
        });

        (
            Self {
                composite_layout,
                composite_cache: FxHashMap::default(),
                filtered_layout,
                filtered_composite_cache: FxHashMap::default(),
                isolation_cache: FxHashMap::default(),
            },
            TextureBasePipelines {
                texture_bind_group_layout,
                image_filter_layout,
            },
        )
    }

    pub(crate) const fn can_filter_image(&self) -> bool {
        self.filtered_layout.is_some()
    }

    /// The `SrcOver` pipeline of textures the sampler interpolates, for a pass at `samples`:
    /// the `One` pipeline is in the first set, its `Four` twin is built with the other
    /// four-sample run pipelines (ADR-0454 §1).
    pub(crate) fn sampled_src_over(
        &self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samples: Samples,
        depth: PassDepth,
    ) -> wgpu::RenderPipeline {
        create_instanced_texture_pipeline(
            gpu,
            surface_format,
            &self.composite_layout,
            crate::shaders::TEXTURE_SAMPLED,
            "Sampled Texture Pipeline",
            BlendMode::SrcOver,
            samples,
            depth,
        )
    }

    pub(crate) fn ensure_composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        key: TextureCompositeKey,
    ) {
        if key.is_run_pipeline() {
            return;
        }
        let layout = &self.composite_layout;
        self.composite_cache.entry(key).or_insert_with(|| {
            create_instanced_texture_pipeline(
                gpu,
                surface_format,
                layout,
                match key.route {
                    TexelRoute::Sampled => crate::shaders::TEXTURE_SAMPLED,
                    TexelRoute::Walked => crate::shaders::TEXTURE_WALKED,
                },
                "Texture Composite Pipeline",
                key.mode,
                key.samples,
                PassDepth::passthrough(key.stroke_depth),
            )
        });
    }

    pub(crate) fn composite_for(&self, key: TextureCompositeKey) -> Option<&wgpu::RenderPipeline> {
        self.composite_cache.get(&key)
    }

    pub(crate) fn filtered_composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: TextureLayouts<'_>,
        mode: BlendMode,
        route: TexelRoute,
    ) -> &wgpu::RenderPipeline {
        let device = gpu.device();
        let layout = self.filtered_layout.get_or_insert_with(|| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Filtered decoded image"),
                bind_group_layouts: &[
                    Some(layouts.viewport),
                    Some(layouts.texture),
                    Some(layouts.clip_table),
                    Some(layouts.image_filter),
                ],
                immediate_size: 0,
            })
        });
        let layout_ref = &*layout;
        self.filtered_composite_cache
            .entry((mode, route))
            .or_insert_with(|| {
                create_instanced_texture_pipeline(
                    gpu,
                    surface_format,
                    layout_ref,
                    match route {
                        TexelRoute::Sampled => crate::shaders::TEXTURE_SAMPLED_FILTERED,
                        TexelRoute::Walked => crate::shaders::TEXTURE_WALKED_FILTERED,
                    },
                    "Filtered decoded image",
                    mode,
                    Samples::One,
                    PassDepth::None,
                )
            })
    }

    pub(crate) fn image_isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: TextureLayouts<'_>,
        route: TexelRoute,
        filtered: bool,
    ) -> &(wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        self.isolation_cache
            .entry((route, filtered))
            .or_insert_with(|| {
                create_image_isolation_pair(gpu, surface_format, layouts, route, filtered)
            })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            composite_layout: _,
            composite_cache,
            filtered_layout,
            filtered_composite_cache,
            isolation_cache,
        } = other;
        if self.filtered_layout.is_none() {
            self.filtered_layout = filtered_layout;
        }
        for (key, pipeline) in filtered_composite_cache {
            self.filtered_composite_cache.entry(key).or_insert(pipeline);
        }
        for (key, pipeline) in composite_cache {
            self.composite_cache.entry(key).or_insert(pipeline);
        }
        for (key, pipeline) in isolation_cache {
            self.isolation_cache.entry(key).or_insert(pipeline);
        }
    }
}

/// Group 1 of the texture pipelines: the sampler, the texture and, at bindings
/// 3 and 4, its image's range ([`ImageRangeBinding`]).
fn create_texture_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let [map, range] = ImageRangeBinding::layout_entries();
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Texture Bind Group Layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            map,
            range,
        ],
    })
}

/// The bind group of `view` at group 1 of a texture pipeline, read through
/// `sampler`, with `range` its image's (the texture cache's SDR range for any
/// other texture).
pub(crate) fn texture_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    label: &str,
    (sampler, view): (&wgpu::Sampler, &wgpu::TextureView),
    range: &ImageRangeBinding,
) -> wgpu::BindGroup {
    let [map, uniform] = range.entries();
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            },
            map,
            uniform,
        ],
    })
}

fn create_image_isolation_pair(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layouts: TextureLayouts<'_>,
    route: TexelRoute,
    filtered: bool,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let device = gpu.device();
    let shader = match (route, filtered) {
        (TexelRoute::Sampled, false) => crate::shaders::TEXTURE_SAMPLED_ISOLATION,
        (TexelRoute::Sampled, true) => crate::shaders::TEXTURE_SAMPLED_FILTERED_ISOLATION,
        (TexelRoute::Walked, false) => crate::shaders::TEXTURE_WALKED_ISOLATION,
        (TexelRoute::Walked, true) => crate::shaders::TEXTURE_WALKED_FILTERED_ISOLATION,
    };
    let mapping = crate::pipelines::variants::create_isolation_bind_group_layout(device);
    let bind_group_layouts = [
        Some(layouts.viewport),
        Some(layouts.texture),
        Some(&mapping),
        Some(layouts.image_filter),
    ];
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("Image source and coverage isolation"),
        bind_group_layouts: &bind_group_layouts[..if filtered { 4 } else { 3 }],
        immediate_size: 0,
    });
    let pipeline = create_unit_quad_pipeline(
        gpu,
        &layout,
        &crate::pipelines::variants::isolation_targets(surface_format),
        QuadPipelineSpec {
            shader_label: "Image isolation shader",
            pipeline_label: "Image isolation pipeline",
            shader_source: Cow::Borrowed(shader),
            vertex_entry: "vs_isolation",
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            constants: &[],
        },
        Samples::One,
        None,
    );
    (mapping, pipeline)
}

/// A pipeline of `layout` drawing [`TextureInstance`]s with `shader`, whose output is
/// premultiplied, blended by `mode`.
///
/// [`TextureInstance`]: crate::record::instancing::TextureInstance
#[expect(
    clippy::too_many_arguments,
    reason = "internal texture pipeline builder taking format, layout, source text, blend mode, sample count and pass depth"
)]
pub(crate) fn create_instanced_texture_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader_source: &'static str,
    pipeline_label: &str,
    mode: BlendMode,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    let blend = blend_state_for(mode)
        .expect("BUG: a texture with an advanced mode composites through an isolated layer");
    create_unit_quad_pipeline(
        gpu,
        layout,
        &blended_target(surface_format, blend),
        QuadPipelineSpec {
            shader_label: pipeline_label,
            pipeline_label,
            shader_source: Cow::Borrowed(shader_source),
            vertex_entry: "vs_main",
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            constants: &[],
        },
        samples,
        depth.state(),
    )
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::TextureCompositeKey;
    use crate::device::{
        pipeline_device::PipelineSource,
        samples::{Samples, StrokeDepth},
    };
    use crate::replay::pipeline_set::PipelineSet;
    use crate::resources::texture_cache::TexelRoute;

    /// A one-sample composite of `mode` over texels read by `route`.
    const fn composite(mode: BlendMode, route: TexelRoute) -> TextureCompositeKey {
        TextureCompositeKey {
            mode,
            route,
            samples: Samples::One,
            stroke_depth: StrokeDepth::Absent,
        }
    }

    const ROUTES: [TexelRoute; 2] = [TexelRoute::Sampled, TexelRoute::Walked];

    /// Only `SrcOver` over texels the sampler interpolates is in the set a first frame waits
    /// for; every other composite is built once, on its first use.
    ///
    /// Red-check: leave the route out of `TextureCompositeKey::is_run_pipeline` or out of the
    /// key of a cache, and a count or a comparison fails.
    #[test]
    fn a_texture_pipeline_is_built_once_for_each_mode_and_route() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::new(
            PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let mut built = Vec::new();
        for mode in [BlendMode::SrcOver, BlendMode::Plus] {
            for route in ROUTES {
                let key = composite(mode, route);
                let first_set = key.is_run_pipeline();
                assert_eq!(
                    first_set,
                    (mode, route) == (BlendMode::SrcOver, TexelRoute::Sampled)
                );
                for builds in [u32::from(!first_set), 0] {
                    set.ensure_texture_composite(&device, key);
                    assert_eq!(set.take_pipeline_builds(), builds, "{key:?}");
                }
                built.push(set.texture_composite_for(key).clone());
                // The filtered `SrcOver` composite heads the warm-up's list instead
                // (ADR-0456 §3), so a frame that reaches it first builds it.
                for builds in [1, 0] {
                    let _ = set.filtered_texture_composite(&device, mode, route);
                    assert_eq!(set.take_pipeline_builds(), builds, "filtered {key:?}");
                }
                built.push(set.filtered_texture_composite(&device, mode, route).clone());
            }
        }
        for route in ROUTES {
            for filtered in [false, true] {
                for builds in [1, 0] {
                    let _ = set.image_isolation(&device, route, filtered);
                    assert_eq!(set.take_pipeline_builds(), builds, "{route:?} {filtered}");
                }
                built.push(set.image_isolation(&device, route, filtered).1.clone());
            }
        }
        for (index, pipeline) in built.iter().enumerate() {
            assert!(!built[..index].contains(pipeline), "pipeline {index}");
        }
        assert_eq!(
            built[0],
            set.runs(Samples::One, StrokeDepth::Absent).texture
        );
    }

    /// A set takes every texture pipeline a copy of it built, and an older copy that holds
    /// none takes nothing away.
    ///
    /// Red-check: leave a cache out of `TextureCompositePipelines::absorb`.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_set_absorbs_the_texture_pipelines_a_copy_of_it_built() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::new(
            PipelineSource::default().ahead(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        let every = |set: &mut PipelineSet| {
            let mut pipelines = Vec::new();
            for route in ROUTES {
                let key = composite(BlendMode::Plus, route);
                set.ensure_texture_composite(&device, key);
                pipelines.push(set.texture_composite_for(key).clone());
                pipelines.push(
                    set.filtered_texture_composite(&device, BlendMode::Plus, route)
                        .clone(),
                );
                pipelines.push(set.image_isolation(&device, route, false).1.clone());
                pipelines.push(set.image_isolation(&device, route, true).1.clone());
            }
            pipelines
        };
        let empty = set.to_grow();
        let mut grown = set.to_grow();
        let built = every(&mut grown);
        assert_eq!(grown.take_pipeline_builds(), 8);
        for other in [grown, empty] {
            set.absorb(other);
            assert_eq!(every(&mut set), built);
            assert_eq!(set.take_pipeline_builds(), 0);
        }
    }

    #[test]
    fn a_set_built_on_a_frame_reports_its_first_pipelines() {
        let device = crate::tests::support::noop_device();
        let on_frame = PipelineSet::on_frame(
            &device,
            &PipelineSource::default(),
            wgpu::TextureFormat::Rgba8Unorm,
        );
        // The first set of a device that isolates and filters (ADR-0456 §3).
        assert_eq!(on_frame.take_pipeline_builds(), 23);
    }
}
