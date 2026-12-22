//! Decoded-image, premultiplied composite and image-isolation pipelines.
//!
//! [`TextureCompositePipelines`] owns the per-`BlendMode` caches for
//! premultiplied texture composition at either pass sample count, filtered
//! decoded-image composition (one sample) and dual-target image
//! source/coverage isolation. The straight and `SrcOver` premultiplied pair
//! of each count is a member of [`super::runs::RunPipelines`]; the shared
//! bind-group layouts sit on `PipelineSet` for split-borrow
//! replay flushes.

use rustc_hash::FxHashMap;

use flui_painting::paint::BlendMode;

use crate::resources::image_range::ImageRangeBinding;

use crate::device::{
    pipeline_device::PipelineDevice,
    samples::{PassDepth, Samples, StrokeDepth},
};
use crate::pipelines::{
    unit_quad::{
        ModuleQuadSpec, QuadPipelineSpec, create_unit_quad_pipeline,
        create_unit_quad_pipeline_from_module, create_unit_quad_pipeline_with_targets,
    },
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

/// On-demand texture composition and coverage-isolation caches owned by a
/// [`PipelineSet`](crate::replay::pipeline_set::PipelineSet).
#[derive(Clone)]
pub(crate) struct TextureCompositePipelines {
    composite_layout: wgpu::PipelineLayout,
    composite_cache: FxHashMap<(BlendMode, Samples, StrokeDepth), wgpu::RenderPipeline>,
    /// The instanced texture shader, kept to build the four-sample base pair.
    texture_shader: wgpu::ShaderModule,
    filtered_layout: Option<wgpu::PipelineLayout>,
    filtered_composite_cache: FxHashMap<BlendMode, wgpu::RenderPipeline>,
    image_isolation: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
    filtered_image_isolation: Option<(wgpu::BindGroupLayout, wgpu::RenderPipeline)>,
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

        let texture_shader_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Instanced Texture Shader"),
            source: wgpu::ShaderSource::Wgsl(crate::shaders::TEXTURE_INSTANCED.into()),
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
                texture_shader: texture_shader_module,
                filtered_layout,
                filtered_composite_cache: FxHashMap::default(),
                image_isolation: None,
                filtered_image_isolation: None,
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

    /// The straight and premultiplied `SrcOver` texture pipelines for a pass
    /// at `samples`: the eager pair is `One`, its `Four` twin is built with
    /// the other four-sample run pipelines (ADR-0454 §1).
    pub(crate) fn instanced_pair(
        &self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        samples: Samples,
        depth: PassDepth,
    ) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
        instanced_texture_pair(
            gpu,
            surface_format,
            &self.composite_layout,
            &self.texture_shader,
            samples,
            depth,
        )
    }

    pub(crate) fn ensure_composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        mode: BlendMode,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) {
        if mode == BlendMode::SrcOver {
            return;
        }
        let layout = &self.composite_layout;
        let shader = &self.texture_shader;
        let depth = PassDepth::passthrough(stroke_depth);
        self.composite_cache
            .entry((mode, samples, stroke_depth))
            .or_insert_with(|| {
                create_instanced_texture_pipeline_from_module(
                    gpu,
                    surface_format,
                    layout,
                    shader,
                    "Texture Composite Pipeline",
                    TextureSourceAlpha::Premultiplied {
                        blend: blend_state_for(mode).expect(
                            "BUG: an image draw with an advanced mode composites through an isolated layer",
                        ),
                        replaces_destination: !mode.keeps_destination_under_transparent_source(),
                    },
                    samples,
                    depth,
                )
            });
    }

    pub(crate) fn composite_for(
        &self,
        mode: BlendMode,
        samples: Samples,
        stroke_depth: StrokeDepth,
    ) -> Option<&wgpu::RenderPipeline> {
        self.composite_cache.get(&(mode, samples, stroke_depth))
    }

    pub(crate) fn filtered_composite(
        &mut self,
        gpu: PipelineDevice<'_>,
        surface_format: wgpu::TextureFormat,
        layouts: TextureLayouts<'_>,
        mode: BlendMode,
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
            .entry(mode)
            .or_insert_with(|| {
                let source = TextureSourceAlpha::Premultiplied {
                    blend: blend_state_for(mode).expect(
                        "BUG: a filtered image with an advanced mode composites through an isolated layer",
                    ),
                    replaces_destination: !mode.keeps_destination_under_transparent_source(),
                };
                create_unit_quad_pipeline(
                    gpu,
                    surface_format,
                    layout_ref,
                    &QuadPipelineSpec {
                        shader_label: "Filtered decoded image",
                        pipeline_label: "Filtered decoded image",
                        shader_source: crate::shaders::TEXTURE_FILTERED,
                        instance_layout: crate::record::instancing::TextureInstance::layout(),
                        blend: source.blend(),
                        constants: source.constants(),
                    },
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
        filtered: bool,
    ) -> &(wgpu::BindGroupLayout, wgpu::RenderPipeline) {
        let slot = if filtered {
            &mut self.filtered_image_isolation
        } else {
            &mut self.image_isolation
        };
        slot.get_or_insert_with(|| {
            create_image_isolation_pair(gpu, surface_format, layouts, filtered)
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn absorb(&mut self, other: Self) {
        let Self {
            composite_layout: _,
            texture_shader: _,
            composite_cache,
            filtered_layout,
            filtered_composite_cache,
            image_isolation,
            filtered_image_isolation,
        } = other;
        if self.image_isolation.is_none() {
            self.image_isolation = image_isolation;
        }
        if self.filtered_image_isolation.is_none() {
            self.filtered_image_isolation = filtered_image_isolation;
        }
        if self.filtered_layout.is_none() {
            self.filtered_layout = filtered_layout;
        }
        for (mode, pipeline) in filtered_composite_cache {
            self.filtered_composite_cache
                .entry(mode)
                .or_insert(pipeline);
        }
        for (key, pipeline) in composite_cache {
            self.composite_cache.entry(key).or_insert(pipeline);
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
    filtered: bool,
) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    let device = gpu.device();
    let mapping = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("Image isolation clip and mapping layout"),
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
    });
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
    let targets = crate::pipelines::variants::isolation_targets(surface_format);
    let pipeline = create_unit_quad_pipeline_with_targets(
        gpu,
        &layout,
        &QuadPipelineSpec {
            shader_label: "Image isolation shader",
            pipeline_label: "Image isolation pipeline",
            shader_source: if filtered {
                crate::shaders::TEXTURE_FILTERED_ISOLATION
            } else {
                crate::shaders::TEXTURE_ISOLATION
            },
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            blend: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            constants: &[("premultiplied_source", 1.0)],
        },
        &targets,
        "vs_isolation",
        Samples::One,
        PassDepth::None,
    );
    (mapping, pipeline)
}

/// Overridable WGSL constant telling `texture_instanced.wgsl` whether source
/// texels carry straight or premultiplied alpha.
const PREMULTIPLIED_SOURCE_OVERRIDE: &str = "premultiplied_source";

/// Overridable WGSL constant telling `texture_instanced.wgsl` that the blend
/// mode replaces the destination under a transparent source so transparent
/// texels must not be discarded.
const REPLACES_DESTINATION_OVERRIDE: &str = "replaces_destination";

/// Pairs a texture pipeline's `BlendState` with the shader override constants
/// required for clip coverage and transparent-texel handling to agree.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TextureSourceAlpha {
    Straight,
    Premultiplied {
        blend: wgpu::BlendState,
        replaces_destination: bool,
    },
}

impl TextureSourceAlpha {
    const fn blend(self) -> wgpu::BlendState {
        match self {
            Self::Straight => wgpu::BlendState::ALPHA_BLENDING,
            Self::Premultiplied { blend, .. } => blend,
        }
    }

    const fn constants(self) -> &'static [(&'static str, f64)] {
        match self {
            Self::Straight => &[],
            Self::Premultiplied {
                replaces_destination: false,
                ..
            } => &[(PREMULTIPLIED_SOURCE_OVERRIDE, 1.0)],
            Self::Premultiplied {
                replaces_destination: true,
                ..
            } => &[
                (PREMULTIPLIED_SOURCE_OVERRIDE, 1.0),
                (REPLACES_DESTINATION_OVERRIDE, 1.0),
            ],
        }
    }
}

/// The straight and premultiplied `SrcOver` instanced texture pipelines at
/// `samples` and `depth`.
fn instanced_texture_pair(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    samples: Samples,
    depth: PassDepth,
) -> (wgpu::RenderPipeline, wgpu::RenderPipeline) {
    let straight = create_instanced_texture_pipeline_from_module(
        gpu,
        surface_format,
        layout,
        shader,
        "Instanced Texture Pipeline",
        TextureSourceAlpha::Straight,
        samples,
        depth,
    );
    let premultiplied = create_instanced_texture_pipeline_from_module(
        gpu,
        surface_format,
        layout,
        shader,
        "Instanced Texture Premultiplied Pipeline",
        TextureSourceAlpha::Premultiplied {
            blend: wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            replaces_destination: false,
        },
        samples,
        depth,
    );
    (straight, premultiplied)
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal texture pipeline builder taking format, layout, module, source alpha, sample count and pass depth"
)]
pub(crate) fn create_instanced_texture_pipeline_from_module(
    gpu: PipelineDevice<'_>,
    surface_format: wgpu::TextureFormat,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    pipeline_label: &str,
    source: TextureSourceAlpha,
    samples: Samples,
    depth: PassDepth,
) -> wgpu::RenderPipeline {
    create_unit_quad_pipeline_from_module(
        gpu,
        surface_format,
        layout,
        source.blend(),
        ModuleQuadSpec {
            shader,
            pipeline_label,
            vertex_entry: "vs_main",
            instance_layout: crate::record::instancing::TextureInstance::layout(),
            constants: source.constants(),
        },
        samples,
        depth,
    )
}

#[cfg(test)]
pub(crate) fn premultiplied_source_override_matches_the_shader() {
    for name in [PREMULTIPLIED_SOURCE_OVERRIDE, REPLACES_DESTINATION_OVERRIDE] {
        let declaration = format!("override {name}:");
        assert!(
            crate::shaders::TEXTURE_INSTANCED.contains(&declaration),
            "no `{declaration}` in the instanced texture shader"
        );
    }
}

#[cfg(all(test, feature = "testing"))]
mod tests {
    use flui_painting::paint::BlendMode;

    use crate::device::{
        pipeline_device::PipelineDevice,
        samples::{Samples, StrokeDepth},
    };
    use crate::replay::pipeline_set::PipelineSet;

    #[test]
    fn texture_composite_caches_non_src_over_and_reuses_src_over_base() {
        let device = crate::tests::support::noop_device();
        let mut set = PipelineSet::new(
            PipelineDevice::uncached(&device),
            wgpu::TextureFormat::Rgba8Unorm,
        );

        // `SrcOver` uses the pre-baked one-sample `texture_premul` with zero
        // mid-frame builds; the filtered `SrcOver` composite heads the
        // warm-up's list instead (ADR-0456 §3), so a frame that reaches it
        // first builds it once.
        set.ensure_texture_composite(
            &device,
            BlendMode::SrcOver,
            Samples::One,
            StrokeDepth::Absent,
        );
        assert_eq!(set.take_pipeline_builds(), 0);
        let _ = set.filtered_texture_composite(&device, BlendMode::SrcOver);
        let _ = set.filtered_texture_composite(&device, BlendMode::SrcOver);
        assert_eq!(set.take_pipeline_builds(), 1);
        assert_eq!(
            set.texture_composite_for(BlendMode::SrcOver, Samples::One, StrokeDepth::Absent),
            &set.runs(Samples::One, StrokeDepth::Absent).texture_premul
        );

        // Grow a copy with non-`SrcOver` composites and both isolation pairs.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut grown = set.to_grow();
            grown.ensure_texture_composite(
                &device,
                BlendMode::Plus,
                Samples::One,
                StrokeDepth::Absent,
            );
            assert_eq!(grown.take_pipeline_builds(), 1);
            let plus = grown
                .texture_composite_for(BlendMode::Plus, Samples::One, StrokeDepth::Absent)
                .clone();

            let filtered_plus = grown
                .filtered_texture_composite(&device, BlendMode::Plus)
                .clone();
            assert_eq!(grown.take_pipeline_builds(), 1);

            let iso_plain = grown.image_isolation(&device, false).1.clone();
            assert_eq!(grown.take_pipeline_builds(), 1);
            let iso_filtered = grown.image_isolation(&device, true).1.clone();
            assert_eq!(grown.take_pipeline_builds(), 1);
            assert_ne!(iso_plain, iso_filtered);

            // Absorbing `grown` transfers all 4 built pipelines with zero frame builds.
            let empty_snapshot = set.to_grow();
            set.absorb(grown);
            assert_eq!(set.take_pipeline_builds(), 0);
            set.ensure_texture_composite(
                &device,
                BlendMode::Plus,
                Samples::One,
                StrokeDepth::Absent,
            );
            assert_eq!(
                set.texture_composite_for(BlendMode::Plus, Samples::One, StrokeDepth::Absent),
                &plus
            );
            assert_eq!(
                set.filtered_texture_composite(&device, BlendMode::Plus),
                &filtered_plus
            );
            assert_eq!(set.image_isolation(&device, false).1, iso_plain);
            assert_eq!(set.image_isolation(&device, true).1, iso_filtered);
            assert_eq!(set.take_pipeline_builds(), 0);

            // Absorbing an older/empty snapshot must preserve existing entries
            // rather than overwriting `Some` slots with `None`.
            set.absorb(empty_snapshot);
            set.ensure_texture_composite(
                &device,
                BlendMode::Plus,
                Samples::One,
                StrokeDepth::Absent,
            );
            assert_eq!(
                set.texture_composite_for(BlendMode::Plus, Samples::One, StrokeDepth::Absent),
                &plus
            );
            assert_eq!(
                set.filtered_texture_composite(&device, BlendMode::Plus),
                &filtered_plus
            );
            assert_eq!(set.image_isolation(&device, false).1, iso_plain);
            assert_eq!(set.image_isolation(&device, true).1, iso_filtered);
            assert_eq!(set.take_pipeline_builds(), 0);
        }

        let on_frame = PipelineSet::on_frame(&device, None, wgpu::TextureFormat::Rgba8Unorm);
        // The first set of a device that isolates and filters (ADR-0456 §3).
        assert_eq!(on_frame.take_pipeline_builds(), 24);
    }
}
