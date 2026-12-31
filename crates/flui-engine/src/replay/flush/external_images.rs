//! The images of a segment whose texture is made outside the texture cache: an application's own, a
//! backdrop, the content of a layer that a step of the frame wrote, and the picture of a 3D scene.

use std::{ops::Range, sync::Arc};

use flui_foundation::geometry::Offset;
use flui_painting::paint::BlendMode;
use rustc_hash::FxHashMap;

use super::{ImageFilters, OpenPass, PreparedImages, scissor_texels};
use crate::{
    device::{
        domain::{PreparedCost, PreparedPermit},
        encoder::FrameEncoder,
    },
    error::Result,
    graph::{FrameGraph, TextureHandle},
    pipelines::{
        external_yuv::{YuvConversionKey, conversion_buffer},
        samplers,
        textures::{ChainedQuadKey, TextureCompositeKey, texture_bind_group},
        variants::BlendKey,
    },
    record::{
        clip_chain::ClipForm,
        command_ir::{DrawSegment, ExternalImage, ExternalSource, ShownBackdrop, ShownContent},
        image_source::QuadFilter,
        instancing::TextureInstance,
        texel_map::TexelMap,
    },
    replay::{GpuReplay, ReplayContext, pipeline_set::PipelineSet, quad, scene3d::ResolvedImage},
    resources::{
        GpuResources,
        external_textures::{ExternalAllocationLease, ExternalSampling, ExternalWeakAllocation},
        texture_cache::TexelRoute,
        texture_pool::PooledTexture,
    },
    shaders::keys::BlendSources,
};

/// A texture made in the frame outside its segments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MadeTexture {
    /// One of the frame graph.
    Graph(TextureHandle),
    /// The picture of a 3D scene ([`ScenePicture`]).
    Scene(ShownContent),
}

/// The picture of a 3D scene, held until the segment that shows it was drawn.
struct ScenePicture {
    content: ShownContent,
    image: ResolvedImage,
    holds: TexelMap,
    /// Whether the segment being flushed shows it.
    is_bound: bool,
}

/// The texture made in the frame an image of the segment being flushed shows.
#[derive(Clone, Copy, Debug)]
struct ShownImage {
    texture: MadeTexture,
    /// The root pixels it holds.
    holds: TexelMap,
    /// Whether a pane of glass bends what it shows, which reads between the texels.
    is_bent: bool,
    /// Whether the quad is mixed with a copy of what is under it.
    reads_beneath: bool,
}

/// What tells apart the bindings of a segment to textures made in the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct MadeKey {
    texture: MadeTexture,
    /// Tiles of either kind may lie in one texture, and a pane that bends its backdrop beside one that
    /// does not.
    between_texels: bool,
    /// Whether the copy of what is under the quads is bound beside it.
    reads_beneath: bool,
}

impl ShownImage {
    fn key(&self) -> MadeKey {
        // A blur that ends a chain leaves its last doubling to this read, and the tile of a wide
        // shadow is coarser than the pixels.
        MadeKey {
            texture: self.texture,
            between_texels: self.is_bent || self.holds.is_reduced(),
            reads_beneath: self.reads_beneath,
        }
    }
}

/// The pipeline a quad that shows a texture made outside its segment is drawn by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuadShader {
    Texels(TexelRoute),
    /// The texels of a texture made in the frame, through several colour filters.
    Chained,
    /// The two planes of a Y'CbCr image.
    Yuv,
    /// A pane of glass over its backdrop.
    Lens,
    /// A texture mixed with a copy of what is under it.
    Reading,
}

/// The binding of an application's texture, kept while its allocation lives.
struct LeasedBinding {
    /// Weak, so that an allocation the application takes back is freed once the GPU is done with it,
    /// and still no other allocation is taken for it.
    allocation: ExternalWeakAllocation,
    binding: wgpu::BindGroup,
    /// What the binding costs the frame in progress, `None` between frames.
    charge: Option<Arc<PreparedPermit>>,
    last_enrolled_epoch: Option<u64>,
}

impl LeasedBinding {
    /// Has the submission in progress hold the allocation and pay for the binding, once.
    fn enroll(
        &mut self,
        lease: &ExternalAllocationLease,
        resources: &mut GpuResources,
    ) -> Result<()> {
        let epoch = resources.prepared_epoch();
        if self.charge.is_some() && epoch.is_some() && self.last_enrolled_epoch == epoch {
            return Ok(());
        }
        resources.retain_external_lease(lease.clone())?;
        match &self.charge {
            Some(charge) => resources.retain_external_binding_charge(charge)?,
            None => {
                self.charge = Some(resources.reserve_external_binding(PreparedCost::objects(1))?);
            }
        }
        self.last_enrolled_epoch = epoch;
        Ok(())
    }
}

/// The bindings of textures made outside the texture cache.
pub(in crate::replay) struct ExternalImages {
    nearest: wgpu::Sampler,
    linear: wgpu::Sampler,
    /// Reads an application's texture at its first level.
    first_level: wgpu::Sampler,
    /// Those of applications, by the address of their allocation.
    leased: FxHashMap<(usize, ExternalSampling), LeasedBinding>,
    /// The conversion rows of each Y'CbCr matrix and range a frame drew, in a uniform buffer made once
    /// (ADR-0444).
    yuv_conversions: FxHashMap<YuvConversionKey, wgpu::Buffer>,
    /// The textures made in the frame that the segment being flushed shows, in the order of their keys.
    made: Vec<(MadeKey, wgpu::BindGroup)>,
    /// What each image of that segment shows of them.
    shown: Vec<Option<ShownImage>>,
    /// The pictures of 3D scenes no segment has drawn yet.
    scenes: Vec<ScenePicture>,
}

impl ExternalImages {
    pub(in crate::replay) fn new(
        device: &wgpu::Device,
        nearest: wgpu::Sampler,
        linear: wgpu::Sampler,
    ) -> Self {
        Self {
            nearest,
            linear,
            first_level: device.create_sampler(&samplers::EXTERNAL_LINEAR),
            leased: FxHashMap::default(),
            yuv_conversions: FxHashMap::default(),
            made: Vec::new(),
            shown: Vec::new(),
            scenes: Vec::new(),
        }
    }

    /// Drops the bindings of allocations their applications took back.
    pub(in crate::replay) fn drop_unleased(&mut self) {
        self.leased
            .retain(|_, captured| captured.allocation.is_alive());
    }

    /// Drops what only the segment being flushed reads.
    pub(super) fn finish_segment(&mut self) {
        self.made.clear();
        self.shown.clear();
        self.scenes.retain(|scene| !scene.is_bound);
    }

    /// Drops what only the frame reads, and gives back what its bindings cost it.
    pub(in crate::replay) fn finish_frame(&mut self) {
        self.finish_segment();
        self.scenes.clear();
        self.drop_unleased();
        for captured in self.leased.values_mut() {
            captured.charge = None;
            captured.last_enrolled_epoch = None;
        }
    }

    /// Drops the pictures no segment has drawn: the contents of the next submission are numbered afresh.
    pub(in crate::replay) fn begin_submit(&mut self) {
        self.scenes.clear();
        self.drop_unleased();
    }

    /// Drops every binding and the room for them.
    pub(in crate::replay) fn reclaim(&mut self) {
        self.leased = FxHashMap::default();
        self.made = Vec::new();
        self.shown = Vec::new();
        self.scenes = Vec::new();
    }

    #[cfg(all(test, feature = "testing"))]
    pub(in crate::replay) fn capacity(&self) -> usize {
        self.leased.capacity()
            + self.made.capacity()
            + self.shown.capacity()
            + self.scenes.capacity()
    }

    /// Has the segment that shows `content` draw `image`, whose first texel is the root pixel at `corner`.
    pub(in crate::replay) fn bring(
        &mut self,
        content: ShownContent,
        image: ResolvedImage,
        corner: Offset<f64>,
        size: (u32, u32),
    ) {
        self.scenes.push(ScenePicture {
            content,
            image,
            holds: TexelMap {
                corner: [corner.dx, corner.dy],
                texel: [1.0; 2],
                first: [0; 2],
                size,
            },
            is_bound: false,
        });
    }

    /// Binds the textures `images` show, and enrolls those of applications in the submission in
    /// progress; a quad that reads what is under it reads it in `beneath`.
    fn bind(
        &mut self,
        images: &[ExternalImage],
        beneath: Option<&PooledTexture>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        self.drop_unleased();
        self.finish_segment();
        for image in images {
            let shown = if let ExternalSource::Application(lease, sampling) = &image.texture {
                self.bind_leased(lease, *sampling, ctx)?;
                None
            } else {
                self.bind_made(image, beneath, ctx)?
            };
            self.shown.push(shown);
        }
        Ok(())
    }

    /// Binds the texture made in the frame that `image` shows; `None` where it made none.
    fn bind_made(
        &mut self,
        image: &ExternalImage,
        beneath: Option<&PooledTexture>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<ShownImage>> {
        let graph: &FrameGraph = ctx.replay_resources.frame_graph();
        let scene = match &image.texture {
            ExternalSource::Content(content, _) => {
                (self.scenes.iter()).position(|scene| scene.content == *content)
            }
            _ => None,
        };
        let target;
        let made = if let Some(at) = scene {
            self.scenes[at].is_bound = true;
            let scene = &self.scenes[at];
            let texture = MadeTexture::Scene(scene.content);
            Some((texture, scene.image.view(), scene.holds))
        } else if let Some((step, holds)) = graph.shown(&image.texture) {
            target = graph.target(step);
            Some((MadeTexture::Graph(step.texture()), &target.view, holds))
        } else {
            None
        };
        let Some((texture, view, holds)) = made else {
            return Ok(None);
        };
        let shown = ShownImage {
            texture,
            holds,
            is_bent: matches!(&image.texture, ExternalSource::Backdrop(shown) if shown.reads.is_some()),
            reads_beneath: image.reads_beneath,
        };
        if let Err(place) = self.place_of(shown) {
            let key = shown.key();
            let sampler = if key.between_texels {
                &self.linear
            } else {
                &self.nearest
            };
            ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
            ctx.encoder.count_bind_group_creations(1);
            let sdr = ctx.resources.texture_cache().sdr_range();
            let range = match beneath {
                Some(copy) if key.reads_beneath => &sdr.with_map(copy.view()),
                _ => sdr,
            };
            let binding = texture_bind_group(
                ctx.device,
                &ctx.pipelines.texture_bind_group_layout,
                "Beneath Segment Binding",
                (sampler, view),
                range,
            );
            self.made.insert(place, (key, binding));
        }
        Ok(Some(shown))
    }

    /// Where the binding of `shown` stands, or is to, among those of the segment.
    fn place_of(&self, shown: ShownImage) -> std::result::Result<usize, usize> {
        (self.made).binary_search_by_key(&shown.key(), |(made, _)| *made)
    }

    /// Enrolls the allocation of an application `lease` holds, binding it where it is not bound yet.
    fn bind_leased(
        &mut self,
        lease: &ExternalAllocationLease,
        sampling: ExternalSampling,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        let ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx.reborrow();
        let key = (lease.allocation_key(), sampling);
        if let Some(captured) = self.leased.get_mut(&key)
            && captured.allocation.matches(lease)
        {
            return captured.enroll(lease, resources);
        }
        resources.retain_external_lease(lease.clone())?;
        let charge = resources.reserve_external_binding(PreparedCost::objects(1))?;
        self.leased.try_reserve(1).map_err(|source| {
            crate::error::Error::PreparedResourceAllocation {
                resource: "external binding cache",
                source,
            }
        })?;
        let captured = LeasedBinding {
            allocation: lease.downgrade(),
            binding: self.binding_of(lease, sampling, (device, pipelines), resources, encoder),
            charge: Some(charge),
            last_enrolled_epoch: resources.prepared_epoch(),
        };
        self.leased.insert(key, captured);
        Ok(())
    }

    /// Binds the planes of `lease`.
    fn binding_of(
        &mut self,
        lease: &ExternalAllocationLease,
        sampling: ExternalSampling,
        (device, pipelines): (&wgpu::Device, &PipelineSet),
        resources: &GpuResources,
        encoder: &mut FrameEncoder,
    ) -> wgpu::BindGroup {
        let sampler = match sampling {
            ExternalSampling::Nearest => &self.nearest,
            ExternalSampling::Linear => &self.first_level,
        };
        encoder.count_bind_group_creations(1);
        let Some((chroma, conversion)) = lease.chroma() else {
            return texture_bind_group(
                device,
                &pipelines.texture_bind_group_layout,
                "Captured External Texture Binding",
                (sampler, lease.view()),
                resources.texture_cache().sdr_range(),
            );
        };
        // Filled where it is created and kept for the replay's life: a frame of video writes no
        // conversion to the queue.
        let rows = (self.yuv_conversions)
            .entry(conversion)
            .or_insert_with(|| conversion_buffer(device, conversion));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Captured External YUV Binding"),
            layout: &pipelines.yuv_planes_bind_group_layout,
            entries: &[
                entry(0, wgpu::BindingResource::Sampler(sampler)),
                entry(1, wgpu::BindingResource::TextureView(lease.view())),
                entry(2, wgpu::BindingResource::TextureView(chroma)),
                entry(3, rows.as_entire_binding()),
            ],
        })
    }

    /// How the texels of `image`, the one at `at` in the segment, are read, and through what; `None`
    /// for one that shows nothing.
    fn read_through(
        &self,
        at: usize,
        image: &ExternalImage,
    ) -> Option<(QuadShader, &wgpu::BindGroup)> {
        if let ExternalSource::Application(lease, sampling) = &image.texture {
            let captured = self.leased.get(&(lease.allocation_key(), *sampling));
            let captured = captured.expect("BUG: external binding was inserted");
            let shader = match lease.chroma() {
                None => QuadShader::Texels(lease.descriptor().alpha.route()),
                Some(_) => QuadShader::Yuv,
            };
            return Some((shader, &captured.binding));
        }
        let shown = self.shown[at]?;
        let place = self.place_of(shown).ok()?;
        let shader = if shown.is_bent {
            QuadShader::Lens
        } else if shown.reads_beneath {
            QuadShader::Reading
        } else if matches!(image.filter, Some(QuadFilter::Chain(_))) {
            QuadShader::Chained
        } else {
            QuadShader::Texels(TexelRoute::Sampled)
        };
        Some((shader, &self.made[place].1))
    }
}

/// The quad of `image`, which reads the part of the texture `shown` that holds what it shows.
fn placed_instance(image: &ExternalImage, shown: Option<ShownImage>) -> TextureInstance {
    let mut instance = image.instance;
    let Some(shown) = shown else {
        return instance;
    };
    match &image.texture {
        ExternalSource::Application(..) => {}
        ExternalSource::Content(_, output) => instance.src_uv = shown.holds.uv(*output),
        ExternalSource::Backdrop(ShownBackdrop { output, reads, .. }) => {
            instance.src_uv = shown.holds.uv(*output);
            if let Some(reads) = reads {
                instance.near = shown.holds.middles_of(*reads);
            }
        }
    }
    instance
}

impl GpuReplay {
    /// Binds the textures the external images of `segment` show, and uploads their quads in one buffer,
    /// for its runs to draw.
    pub(super) fn prepare_segment_external_images(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<PreparedImages>> {
        let images = &segment.external_images;
        if images.is_empty() {
            return Ok(None);
        }
        // What can be refused comes first, so that a refusal leaves no quad in the shared batch.
        if self.filter_attachment_depth != 0 {
            // Inside the input of a filter the work of colour filters counts against the frame's, as that of
            // the filter does.
            let work = images.iter().filter_map(|image| {
                let stages = image.filter.as_ref()?.stages();
                Some(stages.saturating_mul(image.instance.area() as usize))
            });
            (ctx.resources).admit_effect_work(work.fold(0, usize::saturating_add))?;
        }
        let beneath = self.make_room_beneath(segment, ctx)?;
        self.external_images.bind(images, beneath.as_ref(), ctx)?;
        let filters =
            ImageFilters::upload(images.iter().map(|image| image.filter.as_ref()), |filter| {
                let pipelines = &ctx.pipelines;
                let layouts = [
                    &pipelines.image_filter_layout,
                    &pipelines.quad_filters_layout,
                ];
                filter.upload(ctx.device, layouts.map(|layout| &**layout), ctx.resources)
            })?;

        self.texture_batch.clear();
        for (image, shown) in images.iter().zip(&self.external_images.shown) {
            let _ = self.texture_batch.add(placed_instance(image, *shown));
        }
        self.point_into_copies(segment, ctx.viewport_size);
        let instance_buffer = (ctx.resources.buffer_pool_mut())
            .acquire_vertex_buffer_with_belt(
                ctx.device,
                ctx.encoder.untallied(),
                "External Texture Instance Buffer",
                self.texture_batch.as_bytes(),
            )
            .clone();
        self.texture_batch.clear();
        Ok(Some(PreparedImages {
            instance_buffer,
            filters,
            beneath,
        }))
    }

    /// Draws the images `range` of `segment`, those side by side that are read alike in one call.
    pub(super) fn replay_external_images_in_pass(
        &self,
        segment: &DrawSegment,
        prepared: &PreparedImages,
        range: Range<usize>,
        form: ClipForm,
        open: &mut OpenPass<'_, '_>,
    ) {
        let OpenPass {
            pass,
            size,
            device,
            pipelines,
            ..
        } = open;
        let sources = BlendSources::of(device);
        // What the images of one call have in common.
        let state = |at: usize| {
            let image = &segment.external_images[at];
            // One pipeline mixes by every mode with a copy.
            let blend = if image.reads_beneath {
                BlendKey::Fixed(BlendMode::SrcOver)
            } else {
                BlendKey::of_draw(image.blend, form, sources)
            };
            (
                self.external_images.read_through(at, image),
                blend,
                image.filter.as_ref(),
                image.scissor,
            )
        };
        let mut active_pipeline = None;
        let mut active_binding = None;
        let mut active_scissor = None;
        let mut active_filter = None;

        let mut first = range.start;
        while first < range.end {
            let shared = state(first);
            let end = (first + 1..range.end)
                .find(|&next| state(next) != shared)
                .unwrap_or(range.end);
            let (read, blend, filter, scissor) = shared;
            let scissor = scissor_texels(scissor, *size, self.attachment_origin);
            if let (Some(scissor), Some((shader, binding))) = (scissor, read) {
                let pipeline = (shader, filter.is_some(), blend);
                if active_pipeline != Some(pipeline) {
                    let (samples, depth_use) = (pass.samples(), pass.depth_use());
                    pass.set_pipeline(match shader {
                        QuadShader::Texels(route) => pipelines.texture_composite(
                            device,
                            TextureCompositeKey {
                                blend,
                                route,
                                filtered: filter.is_some(),
                                samples,
                                depth_use,
                            },
                        ),
                        QuadShader::Chained => pipelines.chained_quad(
                            device,
                            ChainedQuadKey {
                                blend,
                                samples,
                                depth_use,
                            },
                        ),
                        QuadShader::Yuv => pipelines.external_yuv(device, samples, depth_use),
                        QuadShader::Lens => pipelines.lens(device, samples, depth_use),
                        QuadShader::Reading => pipelines.reading(device, samples, depth_use),
                    });
                    active_pipeline = Some(pipeline);
                }
                if filter.is_some()
                    && active_filter != filter
                    && let Some(binding) = prepared.filters.of(first)
                {
                    binding.bind(3, pass);
                    active_filter = filter;
                }
                if active_binding != Some(binding) {
                    pass.set_bind_group(1, binding, &[]);
                    active_binding = Some(binding);
                }
                if active_scissor != Some(scissor) {
                    pass.set_scissor(scissor);
                    active_scissor = Some(scissor);
                }
                pass.draw_indexed(quad::QUAD, 0, first as u32..end as u32);
            }
            first = end;
        }
    }
}
