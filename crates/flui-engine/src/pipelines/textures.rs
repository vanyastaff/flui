//! The pipelines that draw a texture over an affine quad: images, layers and
//! external textures, and an image kept apart from its clip coverage.
//!
//! Every texture shader writes a premultiplied colour, so a pipeline is told apart
//! by its blend, its pass and the [`TexelRoute`] its texels are read by.

use rustc_hash::FxHashMap;

use crate::{resources::image_range::ImageRangeBinding, resources::texture_cache::TexelRoute};

use crate::device::{
    pipeline_device::PipelineDevice,
    pipeline_table::{GroupLayout, PipelineLayout},
    samples::{DepthUse, PassDepth, Samples},
};
use crate::pipelines::{
    unit_quad::{QuadPipelineSpec, create_unit_quad_pipeline},
    variants::{BlendAssembly, BlendKey},
};
use crate::shaders::keys::CoverageShaderSources;

/// What tells apart the pipelines that composite a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TextureCompositeKey {
    pub(crate) blend: BlendKey,
    pub(crate) route: TexelRoute,
    /// Whether a colour filter follows the read ([`ImageSourceFilter`](crate::record::image_source::ImageSourceFilter)).
    pub(crate) filtered: bool,
    pub(crate) samples: Samples,
    pub(crate) depth_use: DepthUse,
}

/// What tells apart the pipelines of a quad that applies several colour filters to a texture made in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ChainedQuadKey {
    pub(crate) blend: BlendKey,
    pub(crate) samples: Samples,
    pub(crate) depth_use: DepthUse,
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
    /// As [`Self::filtered_layout`], for several filters.
    chained_layout: Option<PipelineLayout>,
    chained_cache: FxHashMap<ChainedQuadKey, wgpu::RenderPipeline>,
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
    pub(crate) quad_filters: GroupLayout,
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
            quad_filters,
        } = &layouts;
        let composite_layout = gpu.pipeline_layout(
            "Instanced Texture Pipeline Layout",
            &[viewport, texture, clip_table].map(Some),
        );
        let can_filter_image =
            crate::record::image_source::ImageSourceFilter::can_build_pipelines(gpu.device());
        let with_filters = |label, filters| {
            can_filter_image.then(|| {
                gpu.pipeline_layout(label, &[viewport, texture, clip_table, filters].map(Some))
            })
        };
        let filtered_layout = with_filters("Filtered decoded image", image_filter);
        let chained_layout = with_filters("Quad through several filters", quad_filters);
        Self {
            surface_format,
            layouts,
            composite_layout,
            composite_cache: FxHashMap::default(),
            filtered_layout,
            chained_layout,
            chained_cache: FxHashMap::default(),
            isolation_cache: FxHashMap::default(),
        }
    }

    /// The pipeline that composites a texture as `key` says.
    pub(crate) fn composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: TextureCompositeKey,
    ) -> &wgpu::RenderPipeline {
        let layout = if key.filtered {
            self.filtered_layout.as_ref().expect(
                "BUG: an image filter reaches its pipeline only where the device can build it",
            )
        } else {
            &self.composite_layout
        };
        self.composite_cache.entry(key).or_insert_with(|| {
            create_instanced_texture_pipeline(
                gpu,
                self.surface_format,
                layout,
                &BlendAssembly::of(
                    key.blend,
                    shader_sources(key.route, key.filtered),
                    self.surface_format,
                ),
                "Texture Composite Pipeline",
                key.samples,
                PassDepth::passthrough(key.depth_use),
            )
        })
    }

    /// The pipeline of a quad that applies several colour filters, as `key` says.
    pub(crate) fn chained(
        &mut self,
        gpu: PipelineDevice<'_>,
        key: ChainedQuadKey,
    ) -> &wgpu::RenderPipeline {
        let layout = self.chained_layout.as_ref().expect(
            "BUG: the filters of a quad reach their pipeline only where the device can build it",
        );
        self.chained_cache.entry(key).or_insert_with(|| {
            create_instanced_texture_pipeline(
                gpu,
                self.surface_format,
                layout,
                &BlendAssembly::of(
                    key.blend,
                    &crate::shaders::TEXTURE_SAMPLED_CHAINED,
                    self.surface_format,
                ),
                "Chained Quad Pipeline",
                key.samples,
                PassDepth::passthrough(key.depth_use),
            )
        })
    }

    /// The pipeline that draws a pane of glass over what it bends.
    pub(crate) fn lens(
        &self,
        gpu: PipelineDevice<'_>,
        samples: Samples,
        depth_use: DepthUse,
    ) -> wgpu::RenderPipeline {
        create_instanced_texture_pipeline(
            gpu,
            self.surface_format,
            &self.composite_layout,
            &BlendAssembly {
                shader: crate::shaders::TEXTURE_LENS,
                blend_state: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                entry_point: "fs_main",
                constants: &[],
            },
            "Glass Lens Pipeline",
            samples,
            PassDepth::passthrough(depth_use),
        )
    }

    /// The pipeline that mixes a quad with a copy of what is under it.
    pub(crate) fn reading(
        &self,
        gpu: PipelineDevice<'_>,
        samples: Samples,
        depth_use: DepthUse,
    ) -> wgpu::RenderPipeline {
        create_instanced_texture_pipeline(
            gpu,
            self.surface_format,
            &self.composite_layout,
            &BlendAssembly {
                shader: crate::shaders::TEXTURE_READING,
                blend_state: None,
                entry_point: "fs_main",
                constants: crate::shaders::clamp_plus_constant(self.surface_format),
            },
            "Reading Quad Pipeline",
            samples,
            PassDepth::passthrough(depth_use),
        )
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
    let shader = shader_sources(route, filtered)
        .isolation
        .expect("BUG: every texture shader has its isolation assembly");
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

/// A pipeline of `layout` drawing [`TextureInstance`]s by `assembly`.
///
/// [`TextureInstance`]: crate::record::instancing::TextureInstance
pub(crate) fn create_instanced_texture_pipeline(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &PipelineLayout,
    assembly: &BlendAssembly,
    pipeline_label: &str,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline(
        gpu,
        layout,
        &[Some(wgpu::ColorTargetState {
            format: surface_format,
            blend: assembly.blend_state,
            write_mask: wgpu::ColorWrites::ALL,
        })],
        QuadPipelineSpec {
            shader_label: pipeline_label,
            pipeline_label,
            shader_source: assembly.shader,
            vertex_entry: "vs_main",
            fragment_entry: assembly.entry_point,
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            constants: assembly.constants,
        },
        samples,
        depth.state(),
    )
}

/// The shader that reads its texels by `route`, with a colour filter where `filtered`.
const fn shader_sources(route: TexelRoute, filtered: bool) -> &'static CoverageShaderSources {
    match (route, filtered) {
        (TexelRoute::Sampled, false) => &crate::shaders::TEXTURE_SAMPLED,
        (TexelRoute::Sampled, true) => &crate::shaders::TEXTURE_SAMPLED_FILTERED,
        (TexelRoute::Walked, false) => &crate::shaders::TEXTURE_WALKED,
        (TexelRoute::Walked, true) => &crate::shaders::TEXTURE_WALKED_FILTERED,
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;

    use super::TextureCompositeKey;
    use crate::device::samples::{DepthUse, Samples};
    use crate::pipelines::variants::BlendKey;
    use crate::resources::texture_cache::TexelRoute;

    /// A one-sample composite by `blend` over texels read by `route`, through a colour filter where `filtered`.
    const fn composite(blend: BlendKey, route: TexelRoute, filtered: bool) -> TextureCompositeKey {
        TextureCompositeKey {
            blend,
            route,
            filtered,
            samples: Samples::One,
            depth_use: DepthUse::Absent,
        }
    }

    const ROUTES: [TexelRoute; 2] = [TexelRoute::Sampled, TexelRoute::Walked];

    /// Red-check: leave the route out of the key of the isolation cache, and a count or a
    /// comparison fails.
    /// ```diff
    /// src/pipelines/textures.rs
    /// -            .entry((route, filtered))
    /// +            .entry((TexelRoute::Sampled, filtered))
    /// ```
    #[test]
    fn a_texture_pipeline_is_built_once_for_each_blend_and_route() {
        let device = crate::tests::support::noop_device();
        let mut set = crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8Unorm);
        let mut built = Vec::new();
        for blend in [BlendMode::SrcOver, BlendMode::Plus].map(BlendKey::Fixed) {
            for route in ROUTES {
                for key in [false, true].map(|filtered| composite(blend, route, filtered)) {
                    for builds in [1, 0] {
                        let _ = set.texture_composite(&device, key);
                        assert_eq!(set.take_pipeline_builds(), builds, "{key:?}");
                    }
                    built.push(set.texture_composite(&device, key).clone());
                }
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
