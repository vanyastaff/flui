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
//! draws at one sample into the image itself. A pass the format, the seed
//! source or the attachment cache cannot serve at four samples draws at one,
//! and `GpuWork::sample_downgrades` counts it.

use crate::{
    frame::{
        RenderTarget,
        encoder::{CountedPass, FrameEncoder},
    },
    pipelines::set::PipelineSet,
    resources::GpuResources,
};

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
    /// The attachment cache cannot hold the attachment.
    AttachmentCache,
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
    /// the seed source and the attachment cache, and `GpuWork` counts it. The
    /// pass's pipelines are looked up with [`CountedPass::samples`].
    ///
    /// # Errors
    ///
    /// The prepared budget's refusal of a seed scratch the texture pool has
    /// to create: every error of `GpuResources::reserve_prepared`, as for
    /// every other prepared resource. Over the budget is
    /// [`Error::PreparedResourceLimit`] and an overflow
    /// [`Error::PreparedResourceOverflow`], which drop the frame; submitted
    /// work still holding the budget is [`Error::GpuBackpressure`], which the
    /// next frame retries; a closing or lost device is
    /// [`Error::GpuUnavailable`]. A refusal is not a downgrade: a one-sample
    /// draw into a retained target would keep its aliased edges once the
    /// budget frees.
    ///
    /// [`Error::PreparedResourceLimit`]: crate::error::Error::PreparedResourceLimit
    /// [`Error::PreparedResourceOverflow`]: crate::error::Error::PreparedResourceOverflow
    /// [`Error::GpuBackpressure`]: crate::error::Error::GpuBackpressure
    /// [`Error::GpuUnavailable`]: crate::error::Error::GpuUnavailable
    pub(crate) fn begin_pass<'e>(
        &self,
        encoder: &'e mut FrameEncoder,
        gpu: PassGpu<'_>,
        label: &str,
        edges: TessellatedEdges,
        load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<CountedPass<'e>> {
        if edges == TessellatedEdges::Present {
            match self.four_sample_attachment(encoder, gpu, load)? {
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
        Ok(self.begin_single_sample_pass(encoder, label, load))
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
    /// served. The seed scratch is reserved against the prepared budget only
    /// once the attachment is granted, and only when the pool creates it:
    /// the budget charges a creation, and a texture already in the pool,
    /// whichever user created it, is outside the budget, as the pool is
    /// (`device/domain.rs`).
    fn four_sample_attachment(
        &self,
        encoder: &mut FrameEncoder,
        gpu: PassGpu<'_>,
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
        let attachment = match resources
            .sample_attachments_mut()
            .take(width, height, format)
        {
            Ok(attachment) => attachment,
            Err(refused) => {
                tracing::debug!(
                    requested = refused.requested,
                    held = refused.held,
                    "the multisample attachment cache refused an attachment"
                );
                return Ok(FourSample::Downgraded(Downgrade::AttachmentCache));
            }
        };
        if let Some(source) = seed_source
            && !resources.layer_texture_pool_mut().holds_idle(
                source.width(),
                source.height(),
                source.format(),
            )
        {
            let bytes = u64::from(source.width())
                .saturating_mul(u64::from(source.height()))
                .saturating_mul(u64::from(
                    source.format().block_copy_size(None).unwrap_or(4),
                ));
            resources.reserve_prepared(crate::device::domain::PreparedCost {
                gpu_bytes: usize::try_from(bytes).unwrap_or(usize::MAX),
                cpu_bytes: 0,
                objects: 2,
            })?;
        }
        pipelines.ensure_four_sample(device);
        let four = pipelines.four_sample();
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
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
            granted.empty_draw,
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
