//! The pipelines that draw a texture over an affine quad: images, layers and
//! external textures, and an image kept apart from its clip coverage.
//!
//! Every texture shader writes a premultiplied colour, so a pipeline is told apart
//! by its blend mode, its pass and the [`TexelRoute`] its texels are read by.

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::{resources::image_range::ImageRangeBinding, resources::texture_cache::TexelRoute};

use crate::device::{
    pipeline_device::PipelineDevice,
    pipeline_table::{GroupLayout, PipelineLayout},
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::{
    unit_quad::{QuadPipelineSpec, blended_target, create_unit_quad_pipeline},
    variants::{blend_state_for, folded_entry_point},
};
use crate::shaders::ShaderText;

/// What tells apart the pipelines that composite a texture with no colour filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TextureCompositeKey {
    pub(crate) mode: BlendMode,
    pub(crate) route: TexelRoute,
    pub(crate) samples: Samples,
    pub(crate) stroke_depth: StrokeDepth,
}

/// The texture composition and coverage-isolation pipelines of a
/// [`PipelineSet`](crate::replay::pipeline_set::PipelineSet), each found the first time a frame
/// or the warm-up asks for it.
#[derive(Clone)]
pub(crate) struct TextureCompositePipelines {
    surface_format: wgpu::TextureFormat,
    layouts: TextureLayouts,
    composite_layout: PipelineLayout,
    composite_cache: FxHashMap<TextureCompositeKey, wgpu::RenderPipeline>,
    /// `None` on a device that binds no fourth group.
    filtered_layout: Option<PipelineLayout>,
    filtered_composite_cache: FxHashMap<(BlendMode, TexelRoute), wgpu::RenderPipeline>,
    /// Keyed by the route and whether a colour filter follows.
    isolation_cache: FxHashMap<(TexelRoute, bool), (GroupLayout, wgpu::RenderPipeline)>,
}

/// The bind-group layouts of the texture pipelines, in the order of their groups.
#[derive(Clone)]
pub(crate) struct TextureLayouts {
    pub(crate) viewport: GroupLayout,
    pub(crate) texture: GroupLayout,
    pub(crate) clip_table: GroupLayout,
    pub(crate) image_filter: GroupLayout,
}

impl TextureCompositePipelines {
    /// The layouts, and no pipeline yet.
    pub(crate) fn new(
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: TextureLayouts,
    ) -> Self {
        let TextureLayouts {
            viewport,
            texture,
            clip_table,
            image_filter,
        } = &layouts;
        let composite_layout = gpu.pipeline_layout(
            "Instanced Texture Pipeline Layout",
            &[viewport, texture, clip_table].map(Some),
        );
        let can_filter_image =
            crate::record::image_source::ImageSourceFilter::can_build_pipelines(gpu.device());
        let filtered_layout = can_filter_image.then(|| {
            gpu.pipeline_layout(
                "Filtered decoded image",
                &[viewport, texture, clip_table, image_filter].map(Some),
            )
        });
        Self {
            surface_format,
            layouts,
            composite_layout,
            composite_cache: FxHashMap::default(),
            filtered_layout,
            filtered_composite_cache: FxHashMap::default(),
            isolation_cache: FxHashMap::default(),
        }
    }

    /// The pipeline that composites a texture as `key` says.
    pub(crate) fn composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: TextureCompositeKey,
    ) -> &wgpu::RenderPipeline {
        self.composite_cache.entry(key).or_insert_with(|| {
            create_instanced_texture_pipeline(
                gpu,
                self.surface_format,
                &self.composite_layout,
                match key.route {
                    TexelRoute::Sampled => crate::shaders::TEXTURE_SAMPLED,
                    TexelRoute::Walked => crate::shaders::TEXTURE_WALKED,
                },
                "Texture Composite Pipeline",
                key.mode,
                key.samples,
                PassDepth::passthrough(key.stroke_depth),
            )
        })
    }

    /// The pipeline that draws a decoded image through a colour filter.
    pub(crate) fn filtered_composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        mode: BlendMode,
        route: TexelRoute,
    ) -> &wgpu::RenderPipeline {
        let layout = self
            .filtered_layout
            .as_ref()
            .expect("BUG: an image filter reaches its pipeline only where the device can build it");
        self.filtered_composite_cache
            .entry((mode, route))
            .or_insert_with(|| {
                create_instanced_texture_pipeline(
                    gpu,
                    self.surface_format,
                    layout,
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

    /// The pipeline that draws a decoded image into the isolation pair, with the layout of its
    /// mapping.
    pub(crate) fn image_isolation(
        &mut self,
        gpu: PipelineDevice<'_>,
        route: TexelRoute,
        filtered: bool,
    ) -> &(GroupLayout, wgpu::RenderPipeline) {
        self.isolation_cache
            .entry((route, filtered))
            .or_insert_with(|| {
                create_image_isolation_pair(
                    gpu,
                    self.surface_format,
                    &self.layouts,
                    route,
                    filtered,
                )
            })
    }
}

/// Group 1 of the texture pipelines: the sampler, the texture and, at bindings
/// 3 and 4, its image's range ([`ImageRangeBinding`]).
pub(crate) fn texture_bind_group_layout(gpu: PipelineDevice<'_>) -> GroupLayout {
    let [map, range] = ImageRangeBinding::layout_entries();
    gpu.bind_group_layout(
        "Texture Bind Group Layout",
        &[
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
    )
}

/// The bind group of `view` at group 1 of a texture pipeline, read through
/// `sampler`, with `range` its image's (the texture cache's SDR range for any
/// other texture).
pub(crate) fn texture_bind_group(
    device: &wgpu::Device,
    layout: &GroupLayout,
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
    layouts: &TextureLayouts,
    route: TexelRoute,
    filtered: bool,
) -> (GroupLayout, wgpu::RenderPipeline) {
    let shader = match (route, filtered) {
        (TexelRoute::Sampled, false) => crate::shaders::TEXTURE_SAMPLED_ISOLATION,
        (TexelRoute::Sampled, true) => crate::shaders::TEXTURE_SAMPLED_FILTERED_ISOLATION,
        (TexelRoute::Walked, false) => crate::shaders::TEXTURE_WALKED_ISOLATION,
        (TexelRoute::Walked, true) => crate::shaders::TEXTURE_WALKED_FILTERED_ISOLATION,
    };
    let mapping = crate::pipelines::variants::isolation_bind_group_layout(gpu);
    let groups = [
        &layouts.viewport,
        &layouts.texture,
        &mapping,
        &layouts.image_filter,
    ]
    .map(Some);
    let layout = gpu.pipeline_layout(
        "Image source and coverage isolation",
        &groups[..if filtered { 4 } else { 3 }],
    );
    let pipeline = create_unit_quad_pipeline(
        gpu,
        &layout,
        &crate::pipelines::variants::isolation_targets(surface_format),
        QuadPipelineSpec {
            shader_label: "Image isolation shader",
            pipeline_label: "Image isolation pipeline",
            shader_source: shader,
            vertex_entry: "vs_isolation",
            fragment_entry: "fs_main",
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
    layout: &PipelineLayout,
    shader_source: ShaderText,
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
            shader_source,
            vertex_entry: "vs_main",
            fragment_entry: folded_entry_point(mode, surface_format),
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
    use crate::device::samples::{Samples, StrokeDepth};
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

    /// Red-check: leave the route out of the key of a cache, and a count or a comparison fails.
    #[test]
    fn a_texture_pipeline_is_built_once_for_each_mode_and_route() {
        let device = crate::tests::support::noop_device();
        let mut set = crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut built = Vec::new();
        for mode in [BlendMode::SrcOver, BlendMode::Plus] {
            for route in ROUTES {
                let key = composite(mode, route);
                for builds in [1, 0] {
                    let _ = set.texture_composite(&device, key);
                    assert_eq!(set.take_pipeline_builds(), builds, "{key:?}");
                    let _ = set.filtered_texture_composite(&device, mode, route);
                    assert_eq!(set.take_pipeline_builds(), builds, "filtered {key:?}");
                }
                built.push(set.texture_composite(&device, key).clone());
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
    }
}
