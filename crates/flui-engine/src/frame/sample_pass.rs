//! How a pass on a content target opens, and at which sample count
//! (ADR-0454 §3).
//!
//! A pass whose runs hold tessellated geometry draws at four samples into an
//! attachment of the [`SampleAttachments`](crate::resources::sample_attachments)
//! cache that loads `Clear`, stores `Discard` and resolves into the target's
//! image at the pass's end. A four-sample pass that loads is seeded first:
//! the image is copied into a single-sample pool scratch and drawn into the
//! cleared attachment by a full-attachment triangle. A four-sample pass that
//! clears and draws nothing else ends with a draw that writes no fragment, so
//! no pass resolves without a draw (gfx-rs/wgpu#11415). Every other pass
//! draws at one sample into the image itself. A pass the format or the seed
//! source cannot serve at four samples, or whose attachment the memory
//! ledger's hard limit refuses, draws at one, and `GpuWork::sample_downgrades`
//! counts it.

use crate::{
    frame::{
        RenderTarget,
        encoder::{CountedPass, FrameEncoder},
    },
    pipelines::{
        set::PipelineSet,
        variants::{Samples, StrokeDepth},
    },
    pixel_space::AttachmentOrigin,
    resources::{GpuResources, texture_pool::PooledTexture},
};

/// Size quantum in texels for a partial frame's rect-sized four-sample
/// attachment (ADR-0454 §3).
const PARTIAL_ATTACHMENT_QUANTUM: u32 = 64;

/// Rounds `rect`'s extent up to a multiple of [`PARTIAL_ATTACHMENT_QUANTUM`],
/// clamped to `target_size` so a partial pass never allocates an attachment
/// larger than the target itself (ADR-0454 §3).
pub(crate) fn partial_attachment_size(
    rect: flui_layer::DamageRect,
    target_size: (u32, u32),
) -> (u32, u32) {
    let rect_w = rect.right().saturating_sub(rect.left());
    let rect_h = rect.bottom().saturating_sub(rect.top());
    let width = rect_w
        .max(1)
        .next_multiple_of(PARTIAL_ATTACHMENT_QUANTUM)
        .min(target_size.0.max(1));
    let height = rect_h
        .max(1)
        .next_multiple_of(PARTIAL_ATTACHMENT_QUANTUM)
        .min(target_size.1.max(1));
    (width, height)
}

/// Prepared state of a partial frame's rect-sized four-sample pass
/// (ADR-0454 §3, ADR-0464 §1 & §4).
///
/// The four-sample attachment and its single-sample resolve scratch are sized
/// to `att_size` (`rect` rounded up to 64 px). A first pass on `rect` clears
/// the attachment directly with no seed copy; a later pass seeds only `rect`
/// from the retained image. When the pass ends, [`Self::finish`] copies only
/// `rect`'s texels from the resolve scratch back into the retained image and
/// returns the pool scratches.
pub(crate) struct PartialFourSample {
    attachment: wgpu::TextureView,
    depth_attachment: Option<wgpu::TextureView>,
    stroke_depth: StrokeDepth,
    resolve_scratch: PooledTexture,
    seed: Option<(Seed, PooledTexture)>,
    empty_draw: wgpu::RenderPipeline,
    rect: flui_layer::DamageRect,
    att_size: (u32, u32),
    load: wgpu::LoadOp<wgpu::Color>,
}

impl PartialFourSample {
    pub(crate) const fn att_size(&self) -> (u32, u32) {
        self.att_size
    }

    pub(crate) fn origin(&self) -> AttachmentOrigin {
        AttachmentOrigin::new(i64::from(self.rect.left()), i64::from(self.rect.top()))
    }

    /// Opens the rect-sized four-sample render pass resolving into
    /// `self.resolve_scratch`, issuing the seeding draw first when loading.
    pub(crate) fn open_pass<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        label: &str,
    ) -> CountedPass<'e> {
        let clear = match self.load {
            wgpu::LoadOp::Clear(color) => color,
            wgpu::LoadOp::Load | wgpu::LoadOp::DontCare(_) => wgpu::Color::TRANSPARENT,
        };
        let depth_stencil_attachment =
            self.depth_attachment
                .as_ref()
                .map(|view| wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                });
        let mut pass = encoder.begin_multisample_pass(
            &wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.attachment,
                    resolve_target: Some(self.resolve_scratch.view()),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
            self.empty_draw.clone(),
            self.stroke_depth,
        );
        if let Some((seed, _)) = &self.seed {
            pass.set_pipeline(&seed.pipeline);
            pass.set_bind_group(0, &seed.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        pass
    }

    /// Copies only `self.rect`'s texels from the resolve scratch into
    /// `retained` and releases the pool scratches.
    pub(crate) fn finish(
        self,
        retained: &wgpu::Texture,
        encoder: &mut FrameEncoder,
        resources: &mut GpuResources,
    ) {
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo {
                texture: self.resolve_scratch.texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyTextureInfo {
                texture: retained,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: self.rect.left(),
                    y: self.rect.top(),
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::Extent3d {
                width: self.rect.right().saturating_sub(self.rect.left()),
                height: self.rect.bottom().saturating_sub(self.rect.top()),
                depth_or_array_layers: 1,
            },
        );
        self.release_scratches(resources);
    }

    /// Releases the pool scratches when an error aborts before the pass runs.
    pub(crate) fn abort(self, resources: &mut GpuResources) {
        self.release_scratches(resources);
    }

    fn release_scratches(self, resources: &mut GpuResources) {
        let pool = resources.layer_texture_pool_mut();
        if let Some((_, seed_scratch)) = self.seed {
            pool.release(seed_scratch);
        }
        pool.release(self.resolve_scratch);
    }
}

/// Whether the runs a pass will draw hold tessellated geometry: a non-empty
/// `DrawRun::Tess` run or a gradient run that carries a mesh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TessellatedEdges {
    /// The pass draws no tessellated edge, and opens at one sample.
    Absent,
    /// The pass draws a tessellated edge, and opens at four samples unless
    /// downgraded.
    Present,
}

impl TessellatedEdges {
    /// `Present` when `present` holds.
    pub(crate) const fn from_present(present: bool) -> Self {
        if present { Self::Present } else { Self::Absent }
    }
}

/// The GPU state a pass opener reads beside the encoder: the device, the
/// pipelines of the target's format and the resources that own the
/// attachment cache and the texture pool.
pub(crate) struct PassGpu<'a> {
    pub(crate) device: &'a wgpu::Device,
    pub(crate) pipelines: &'a mut PipelineSet,
    pub(crate) resources: &'a mut GpuResources,
}

/// Why a pass with tessellated geometry draws at one sample.
#[derive(Clone, Copy, Debug)]
enum Downgrade {
    /// The working format lacks `MULTISAMPLE_X4` or `MULTISAMPLE_RESOLVE`.
    Format,
    /// The pass loads and the target has no texture it can copy from.
    SeedSource,
    /// The memory ledger's hard limit refuses the attachment's bytes
    /// (ADR-0461 §3).
    HardLimit,
}

/// What a pass with tessellated geometry opens on.
enum FourSample {
    /// Four samples are served.
    Granted(Granted),
    /// Four samples cannot be served, for this reason.
    Downgraded(Downgrade),
}

/// The attachment of a four-sample pass and the draws it opens or ends with.
struct Granted {
    attachment: wgpu::TextureView,
    depth_attachment: Option<wgpu::TextureView>,
    stroke_depth: StrokeDepth,
    /// The seeding draw, when the pass loads.
    seed: Option<Seed>,
    /// The draw that writes no fragment, issued at the pass's end when the
    /// pass drew nothing else.
    empty_draw: wgpu::RenderPipeline,
}

/// The attachment flags a format needs for a four-sample pass that resolves.
const FOUR_SAMPLE_RESOLVE: wgpu::TextureFormatFeatureFlags =
    wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4
        .union(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);

/// Whether a pass at `format` can draw at four samples and resolve, from the
/// features wgpu guarantees on a device with `features`.
pub(crate) fn serves_four_samples(format: wgpu::TextureFormat, features: wgpu::Features) -> bool {
    format
        .guaranteed_format_features(features)
        .flags
        .contains(FOUR_SAMPLE_RESOLVE)
}

impl RenderTarget<'_> {
    /// Opens a pass on this target. `edges` says whether the runs it will
    /// draw hold tessellated geometry; the count follows from it, the format,
    /// the seed source and the memory ledger, and `GpuWork` counts it. The
    /// pass's pipelines are looked up with [`CountedPass::samples`].
    ///
    /// # Errors
    ///
    /// The refusal of a seed scratch the texture pool has to create
    /// (`GpuResources::admit_seed_scratch`): past the memory ledger's hard
    /// limit or the device's prepared objects is
    /// [`Error::PreparedResourceLimit`] and an overflow
    /// [`Error::PreparedResourceOverflow`], which drop the frame; submitted
    /// work still holding the device's objects is [`Error::GpuBackpressure`],
    /// which the next frame retries; a closing or lost device is
    /// [`Error::GpuUnavailable`]. A refusal is not a downgrade: a one-sample
    /// draw into a retained target would keep its aliased edges once the
    /// memory frees.
    ///
    /// [`Error::PreparedResourceLimit`]: crate::error::Error::PreparedResourceLimit
    /// [`Error::PreparedResourceOverflow`]: crate::error::Error::PreparedResourceOverflow
    /// [`Error::GpuBackpressure`]: crate::error::Error::GpuBackpressure
    /// [`Error::GpuUnavailable`]: crate::error::Error::GpuUnavailable
    pub(crate) fn begin_pass<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        mut gpu: PassGpu<'_>,
        label: &str,
        edges: TessellatedEdges,
        stroke_depth: StrokeDepth,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<CountedPass<'e>> {
        if edges == TessellatedEdges::Present {
            match self.four_sample_attachment(encoder, &mut gpu, stroke_depth, load)? {
                FourSample::Granted(granted) => {
                    return Ok(Self::open_four_sample_pass(
                        encoder, label, granted, self.view, load,
                    ));
                }
                FourSample::Downgraded(reason) => {
                    encoder.count_sample_downgrade();
                    tracing::debug!(
                        ?reason,
                        label,
                        "a pass with tessellated geometry draws at one sample"
                    );
                }
            }
        }
        Ok(self.begin_single_sample_pass_with_depth(
            encoder,
            gpu.resources,
            label,
            load,
            stroke_depth,
        ))
    }

    /// Prepares a partial frame's rect-sized four-sample pass (ADR-0454 §3,
    /// ADR-0464 §1 & §4, ADR-0481 §3), or returns `Ok(None)` and counts a
    /// sample downgrade when four samples cannot be served.
    pub(crate) fn prepare_partial_four_sample(
        &self,
        encoder: &mut FrameEncoder,
        gpu: PassGpu<'_>,
        label: &str,
        rect: flui_layer::DamageRect,
        stroke_depth: StrokeDepth,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<Option<PartialFourSample>> {
        let PassGpu {
            device,
            pipelines,
            resources,
        } = gpu;
        let format = pipelines.surface_format();
        if !serves_four_samples(format, device.features()) {
            encoder.count_sample_downgrade();
            tracing::debug!(
                reason = ?Downgrade::Format,
                label,
                "a partial pass with tessellated geometry draws at one sample"
            );
            return Ok(None);
        }
        let needed_usage = if matches!(load, wgpu::LoadOp::Load) {
            wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST
        } else {
            wgpu::TextureUsages::COPY_DST
        };
        let Some(retained) = self
            .texture
            .filter(|texture| texture.usage().contains(needed_usage))
        else {
            encoder.count_sample_downgrade();
            tracing::debug!(
                reason = ?Downgrade::SeedSource,
                label,
                "a partial pass with tessellated geometry draws at one sample"
            );
            return Ok(None);
        };
        let att_size = partial_attachment_size(rect, (retained.width(), retained.height()));
        let (attachment, depth_attachment) = match stroke_depth {
            StrokeDepth::Present => match resources.take_sample_attachment_pair(
                att_size.0,
                att_size.1,
                format,
                Samples::Four,
            ) {
                Ok((color, depth)) => (color, Some(depth)),
                Err(refused) => {
                    encoder.count_sample_downgrade();
                    tracing::debug!(
                        reason = ?Downgrade::HardLimit,
                        requested = refused.requested,
                        limit = refused.limit,
                        label,
                        "the memory ledger's hard limit refused a partial multisample colour+depth pair"
                    );
                    return Ok(None);
                }
            },
            StrokeDepth::Absent => {
                match resources.take_sample_attachment(
                    att_size.0,
                    att_size.1,
                    format,
                    Samples::Four,
                ) {
                    Ok(attachment) => (attachment, None),
                    Err(refused) => {
                        encoder.count_sample_downgrade();
                        tracing::debug!(
                            reason = ?Downgrade::HardLimit,
                            requested = refused.requested,
                            limit = refused.limit,
                            label,
                            "the memory ledger's hard limit refused a partial multisample attachment"
                        );
                        return Ok(None);
                    }
                }
            }
        };
        resources.admit_seed_scratch(att_size.0, att_size.1, retained.format())?;
        let resolve_scratch =
            resources
                .layer_texture_pool_mut()
                .acquire(att_size.0, att_size.1, retained.format());
        let seed_scratch = if matches!(load, wgpu::LoadOp::Load) {
            if let Err(err) =
                resources.admit_seed_scratch(att_size.0, att_size.1, retained.format())
            {
                resources.layer_texture_pool_mut().release(resolve_scratch);
                return Err(err);
            }
            let scratch = resources.layer_texture_pool_mut().acquire(
                att_size.0,
                att_size.1,
                retained.format(),
            );
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: retained,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: rect.left(),
                        y: rect.top(),
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: scratch.texture(),
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: rect.right().saturating_sub(rect.left()),
                    height: rect.bottom().saturating_sub(rect.top()),
                    depth_or_array_layers: 1,
                },
            );
            Some(scratch)
        } else {
            None
        };
        pipelines.ensure_four_sample_for(device, stroke_depth);
        let four = pipelines.four_sample_for(stroke_depth);
        let seed = seed_scratch.map(|scratch| {
            encoder.count_bind_group_creations(1);
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Partial Sample Seed"),
                layout: &four.seed.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scratch.view()),
                }],
            });
            (
                Seed {
                    pipeline: four.seed.pipeline.clone(),
                    bind_group,
                },
                scratch,
            )
        });
        Ok(Some(PartialFourSample {
            attachment,
            depth_attachment,
            stroke_depth,
            resolve_scratch,
            seed,
            empty_draw: four.seed.empty_draw.clone(),
            rect,
            att_size,
            load,
        }))
    }

    /// Opens a one-sample pass on this target, attaching a transient
    /// single-sample `Depth16Unorm` buffer when `stroke_depth` is `Present`
    /// and the memory ledger admits it (ADR-0481 §3). If the ledger refuses
    /// the depth attachment, opens at `StrokeDepth::Absent` instead of
    /// dropping the frame.
    pub(crate) fn begin_single_sample_pass_with_depth<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        resources: &mut GpuResources,
        label: &str,
        load: wgpu::LoadOp<wgpu::Color>,
        stroke_depth: StrokeDepth,
    ) -> CountedPass<'e> {
        if stroke_depth == StrokeDepth::Present {
            let image = self.view.texture();
            let (width, height) = (image.width(), image.height());
            match resources.take_sample_attachment(
                width,
                height,
                wgpu::TextureFormat::Depth16Unorm,
                Samples::One,
            ) {
                Ok(depth_view) => {
                    return encoder.begin_stroke_depth_pass(&wgpu::RenderPassDescriptor {
                        label: Some(label),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: self.view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: &depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(0.0),
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        }),
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                }
                Err(refused) => {
                    tracing::debug!(
                        requested = refused.requested,
                        limit = refused.limit,
                        label,
                        "the memory ledger's hard limit refused a one-sample stroke depth attachment"
                    );
                }
            }
        }
        self.begin_single_sample_pass(encoder, label, load)
    }

    /// Opens a one-sample pass on this target: the image is its attachment,
    /// loaded with `load` and stored. A pass that draws no tessellated
    /// geometry (a clear, a composite, an image, a filter's output) opens
    /// here directly; [`Self::begin_pass`] opens here when its runs hold none
    /// or four samples cannot be served.
    pub(crate) fn begin_single_sample_pass<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        label: &str,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> CountedPass<'e> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: self.view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// The four-sample attachment of a pass on this target and the seed it
    /// draws first when the pass loads, or the reason four samples cannot be
    /// served. The seed scratch is admitted only once the attachment is
    /// granted, and only when the pool creates it: the ledger already counts
    /// a texture the pool holds, whichever user created it.
    fn four_sample_attachment(
        &self,
        encoder: &mut FrameEncoder,
        gpu: &mut PassGpu<'_>,
        stroke_depth: StrokeDepth,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<FourSample> {
        let PassGpu {
            device,
            pipelines,
            resources,
        } = gpu;
        let format = pipelines.surface_format();
        if !serves_four_samples(format, device.features()) {
            return Ok(FourSample::Downgraded(Downgrade::Format));
        }
        let image = self.view.texture();
        let (width, height) = (image.width(), image.height());
        let seed_source = match load {
            wgpu::LoadOp::Load => {
                let Some(source) = self
                    .texture
                    .filter(|texture| texture.usage().contains(wgpu::TextureUsages::COPY_SRC))
                else {
                    return Ok(FourSample::Downgraded(Downgrade::SeedSource));
                };
                Some(source)
            }
            wgpu::LoadOp::Clear(_) | wgpu::LoadOp::DontCare(_) => None,
        };
        let (attachment, depth_attachment) = match stroke_depth {
            StrokeDepth::Present => {
                match resources.take_sample_attachment_pair(width, height, format, Samples::Four) {
                    Ok((color, depth)) => (color, Some(depth)),
                    Err(refused) => {
                        tracing::debug!(
                            requested = refused.requested,
                            limit = refused.limit,
                            "the memory ledger's hard limit refused a multisample colour+depth pair"
                        );
                        return Ok(FourSample::Downgraded(Downgrade::HardLimit));
                    }
                }
            }
            StrokeDepth::Absent => {
                match resources.take_sample_attachment(width, height, format, Samples::Four) {
                    Ok(attachment) => (attachment, None),
                    Err(refused) => {
                        tracing::debug!(
                            requested = refused.requested,
                            limit = refused.limit,
                            "the memory ledger's hard limit refused a multisample attachment"
                        );
                        return Ok(FourSample::Downgraded(Downgrade::HardLimit));
                    }
                }
            }
        };
        if let Some(source) = seed_source {
            resources.admit_seed_scratch(source.width(), source.height(), source.format())?;
        }
        pipelines.ensure_four_sample_for(device, stroke_depth);
        let four = pipelines.four_sample_for(stroke_depth);
        let seed = seed_source.map(|source| {
            let scratch = resources.layer_texture_pool_mut().acquire(
                source.width(),
                source.height(),
                source.format(),
            );
            encoder.copy_texture_to_texture(
                source.as_image_copy(),
                scratch.texture().as_image_copy(),
                wgpu::Extent3d {
                    width: source.width(),
                    height: source.height(),
                    depth_or_array_layers: 1,
                },
            );
            encoder.count_bind_group_creations(1);
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Sample Seed"),
                layout: &four.seed.layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(scratch.view()),
                }],
            });
            let seed = Seed {
                pipeline: four.seed.pipeline.clone(),
                bind_group,
            };
            // The copy and the seeding draw are encoded before any later pass
            // that takes the scratch from the pool again, so it is free now.
            resources.layer_texture_pool_mut().release(scratch);
            seed
        });
        Ok(FourSample::Granted(Granted {
            attachment,
            depth_attachment,
            stroke_depth,
            seed,
            empty_draw: four.seed.empty_draw.clone(),
        }))
    }

    fn open_four_sample_pass<'e>(
        encoder: &'e mut FrameEncoder,
        label: &str,
        granted: Granted,
        image: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> CountedPass<'e> {
        let clear = match load {
            wgpu::LoadOp::Clear(color) => color,
            wgpu::LoadOp::Load | wgpu::LoadOp::DontCare(_) => wgpu::Color::TRANSPARENT,
        };
        let depth_stencil_attachment =
            granted
                .depth_attachment
                .as_ref()
                .map(|view| wgpu::RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(0.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                });
        let mut pass = encoder.begin_multisample_pass(
            &wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &granted.attachment,
                    resolve_target: Some(image),
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
            granted.empty_draw,
            granted.stroke_depth,
        );
        if let Some(seed) = granted.seed {
            pass.set_pipeline(&seed.pipeline);
            pass.set_bind_group(0, &seed.bind_group, &[]);
            pass.draw(0..3, 0..1);
        }
        pass
    }
}

/// The seeding draw of a four-sample pass that loads.
struct Seed {
    pipeline: wgpu::RenderPipeline,
    bind_group: wgpu::BindGroup,
}
