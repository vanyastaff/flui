//! Ordered backdrop reads belong to the current attachment, including nested groups.
//!
//! A backdrop filter runs any image filter chain a layer filter runs, over one
//! copy of the backdrop (ADR-0468): the chain is lowered to device passes at
//! record, and its reads and frames are planned in [`plan`] at lowering and
//! replay against the attachment's live backing.
use std::sync::Arc;

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, ImageFilter};
use smallvec::SmallVec;

use super::FramePainter;
use crate::{
    device::domain::PreparedCost,
    error::{Error, Result},
    filters::{blur::blur_ends_reduced, chain},
    frame::RenderTarget,
    graph::{PassTarget, frame::pass_target_sizes},
    pipelines::set::PipelineSet,
    record::clip_chain::ClipOp,
    record::clip_geometry::{ValidatedAffine, ValidatedClip},
    record::command_ir::{BackdropOp, DrawItem, ImageFilterPass, RecordError},
    record::filter_chain,
    replay::GpuReplay,
    resources::GpuResources,
};

mod plan;

pub(crate) use plan::{Draw, Geometry, Plan};

impl FramePainter {
    /// Record a backdrop read at this position, before recording its children.
    pub(crate) fn record_backdrop_filter(
        &mut self,
        bounds: Rect<f64>,
        filter: &ImageFilter,
        blend: BlendMode,
        group: Option<&flui_layer::BackdropGroupKey>,
    ) -> Result<()> {
        self.current_segment.recording_result()?;
        let result = self.record_backdrop_filter_impl(bounds, filter, blend, group);
        if let Err(error) = &result {
            // Recorded where it is raised, as every recording error is: the
            // frame's latch takes a limit, and inside the entry's scope a
            // refusal of the backdrop's own goes to the scope's fault slot
            // and never to the latch (ADR-0463 §1).
            let fault = match error {
                Error::InvalidGeometry(error) => Some(RecordError::Geometry(error.clone())),
                Error::UnsupportedBackdropFilter { reason } => Some(RecordError::Backdrop(reason)),
                Error::PreparedResourceLimit {
                    resource,
                    requested,
                    limit,
                } => Some(RecordError::Limit {
                    resource,
                    requested: *requested,
                    limit: *limit,
                }),
                _ => None,
            };
            if let Some(fault) = fault {
                self.current_segment.budget.record_error(fault);
            }
        }
        result
    }

    fn record_backdrop_filter_impl(
        &mut self,
        bounds: Rect<f64>,
        filter: &ImageFilter,
        blend: BlendMode,
        group: Option<&flui_layer::BackdropGroupKey>,
    ) -> Result<()> {
        let matrix = self.current_transform_matrix().m;
        let affine = ValidatedAffine::try_new(glam::DMat4::from_cols_array(&matrix))?;
        let shape = ValidatedClip::rect(bounds)?;
        let Some(output_bounds) = affine.map_bounds(bounds)? else {
            return Ok(());
        };
        let domain = self
            .filter_desired_output()
            .unwrap_or_else(|_| self.viewport_bounds());
        if output_bounds.is_empty() || !output_bounds.intersects(&domain) {
            return Ok(());
        }
        if !matches!(
            self.surface_format,
            wgpu::TextureFormat::Rgba8Unorm
                | wgpu::TextureFormat::Bgra8Unorm
                | wgpu::TextureFormat::Rgba16Float
        ) {
            return Err(Error::UnsupportedBackdropFilter {
                reason: "a backdrop filter requires RGBA8/BGRA8 Unorm or Rgba16Float",
            });
        }
        // A backdrop's lengths are its layer's, so they map to the device
        // through the transform's linear part (ADR-0468 §1). The rect each
        // step reads is planned at lowering and replay, against the backing.
        let lengths = glam::DMat2::from_cols_array(&[matrix[0], matrix[1], matrix[4], matrix[5]]);
        let mut steps: SmallVec<[ImageFilterPass; 1]> = SmallVec::new();
        filter_chain::lower(filter, lengths, &matrix, &mut steps)
            .map_err(filter_chain::Refusal::into_backdrop_error)?;
        for step in &steps {
            step.support_radius()?;
        }
        let layer_clip_bounds = self.compositor.composite_clip_bounds()?;
        let mut clip = self.captured_group_clip();
        clip.chain = match clip.chain.append_pooled(
            shape,
            affine,
            ClipOp::Intersect,
            true,
            &mut self.current_segment.budget,
            self.state.clip_pool_mut(),
        ) {
            Ok(clips) => clips,
            Err(error) => {
                self.current_segment.budget.record_error(error);
                return self.current_segment.recording_result();
            }
        };
        if !self
            .current_segment
            .budget
            .charge(std::mem::size_of::<BackdropOp>(), 1)
        {
            return self.current_segment.recording_result();
        }
        // Reserve the ordering slot before sealing/mutating the draw stream.
        if self.draw_order.try_reserve(2).is_err() {
            self.current_segment
                .budget
                .release(std::mem::size_of::<BackdropOp>(), 1);
            return Err(Error::PreparedResourceLimit {
                resource: "backdrop ordering allocation",
                requested: usize::MAX,
                limit: 128 * 1024 * 1024,
            });
        }
        let op = BackdropOp {
            attachment_to_root: self.current_segment.attachment_to_root,
            clip,
            scissor: self.state.current_scissor(),
            output_bounds,
            layer_clip_bounds,
            chain: steps,
            blend,
            group: group.cloned(),
            region_pass: self.region_pass,
            stage: None,
        };
        self.finish_current_segment();
        self.draw_order.push(DrawItem::Backdrop(op));
        Ok(())
    }
}

/// The attachment a backdrop read copies from: single-sample, in the frame
/// format and copyable. A view without its texture cannot back one.
pub(crate) fn backdrop_backing(
    target: RenderTarget<'_>,
    surface_format: wgpu::TextureFormat,
) -> Result<&wgpu::Texture> {
    let backing = target.texture.ok_or(Error::CompositeBackdropUnavailable)?;
    if backing.dimension() != wgpu::TextureDimension::D2
        || backing.depth_or_array_layers() != 1
        || backing.sample_count() != 1
        || backing.format() != surface_format
        || !backing.usage().contains(wgpu::TextureUsages::COPY_SRC)
    {
        return Err(Error::InvalidRenderTarget {
            reason: "backdrop requires a matching single-sample COPY_SRC attachment",
        });
    }
    Ok(backing)
}

impl Draw {
    /// The sizes of the textures each step of `chain` writes after the copy,
    /// in order; the composite reads the last, or the copy when no step
    /// writes.
    pub(crate) fn target_sizes(
        &self,
        chain: &[ImageFilterPass],
    ) -> impl Iterator<Item = (u32, u32)> {
        chain.iter().zip(&self.steps).flat_map(|(pass, step)| {
            pass_target_sizes(pass, step.input.dim, step.output.dim, step.terminal)
        })
    }
}

impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `viewport_size`: the
    /// group snapshot it captures, the one copy of the rect it reads, each
    /// step of its chain and the composite, each into the texture the frame
    /// graph bound to its stage.
    #[expect(
        clippy::too_many_arguments,
        reason = "device, queue, pipelines, resources and encoder are independent borrows of the frame's GPU state that the caller holds as separate locals"
    )]
    pub(crate) fn replay_backdrop(
        &mut self,
        op: &BackdropOp,
        viewport_size: (u32, u32),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let backing = backdrop_backing(target, surface_format);
        let geometry = match Geometry::plan(
            op,
            self.attachment_origin,
            viewport_size,
            backing
                .as_ref()
                .ok()
                .map(|texture| (texture.width(), texture.height())),
            device.limits().max_texture_dimension_2d,
        )? {
            Plan::Skip => return Ok(()),
            Plan::Unbacked => return backing.map(|_| ()),
            Plan::Planned(geometry) => geometry,
        };
        let backing = backing?;
        let attachment_size = (backing.width(), backing.height());
        let (snapshot, steps) = resources.frame_graph().backdrop(op.stage);
        let snapshot = match snapshot {
            Some((step, captures)) if resources.frame_graph().is_scheduled(step) => {
                let snapshot = resources.frame_graph().target(step);
                if captures {
                    capture_snapshot(
                        backing,
                        &snapshot,
                        geometry.snapshot_extent,
                        resources,
                        encoder,
                    )?;
                }
                Some(snapshot)
            }
            Some(_) | None => None,
        };
        let Some(draw) = geometry.draw else {
            return Ok(());
        };
        Self::admit_backdrop(op, &draw, resources)?;
        pipelines.ensure_filters(device);

        let pad = draw
            .read
            .map(|read| read.pad(draw.copy, self.attachment_origin));
        let steps =
            steps.expect("BUG: the frame lowering declares the copy of a backdrop that writes");
        let source = resources.frame_graph().target(steps.copy);
        if pad.is_none_or(|pad| pad.iter().any(|&texels| texels > 0)) {
            // The halo outside the copied rect reads transparent, and all of
            // a copy that reads nothing: the copy's first write clears it
            // before the copy fills the rest.
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Backdrop Resample Halo Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &source.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: source.ops,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        }
        if let (Some(read), Some(pad)) = (draw.read, pad) {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: snapshot
                        .as_ref()
                        .map_or(backing, |snapshot| &snapshot.texture),
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: read.origin.0,
                        y: read.origin.1,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &source.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: pad[0],
                        y: pad[1],
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: read.dimensions.0,
                    height: read.dimensions.1,
                    depth_or_array_layers: 1,
                },
            );
        }
        // Each step reads the texture the one before it wrote, the first the
        // copy, into the targets the lowering declared for it in order.
        let mut current = source;
        let mut next = 0;
        for (pass, step) in op.chain.iter().zip(&draw.steps) {
            let count =
                pass_target_sizes(pass, step.input.dim, step.output.dim, step.terminal).len();
            let targets: SmallVec<[PassTarget; 10]> = {
                let frame_graph = resources.frame_graph();
                frame_graph.backdrop_effect(steps)[next..next + count]
                    .iter()
                    .map(|&step| frame_graph.target(step))
                    .collect()
            };
            next += count;
            if !chain::apply(
                chain::Step {
                    pass,
                    source: &current.view,
                    support: step.support,
                    content_bounds: draw.output,
                    input: step.input,
                    output: step.output,
                    targets: &targets,
                    terminal: step.terminal,
                },
                chain::Gpu {
                    pipelines,
                    resources,
                    device,
                    queue,
                    encoder,
                    viewport_bind_group: &self.viewport_bind_group,
                    clip_table_bind_group: &self.identity_clip_table_bind_group,
                },
            ) {
                // A program pass failed closed: draw nothing for this backdrop
                // (ADR-0467 §3).
                return Ok(());
            }
            if let Some(last) = targets.into_iter().last() {
                current = last;
            }
        }
        // The composite shows the last frame texel for texel over the
        // output, bilinearly where a blur left it reduced.
        let frame = draw.last_frame();
        let foreground_sampling = match (op.chain.last(), draw.steps.last()) {
            (
                Some(ImageFilterPass::Blur {
                    sigma_x,
                    sigma_y,
                    tile_mode,
                }),
                Some(step),
            ) if blur_ends_reduced(
                *sigma_x,
                *sigma_y,
                *tile_mode,
                step.input.dim,
                step.terminal,
            ) =>
            {
                wgpu::FilterMode::Linear
            }
            _ => wgpu::FilterMode::Nearest,
        };
        let output = draw.output;
        let (origin_x, origin_y) = (frame.origin.x as f64, frame.origin.y as f64);
        let size = (f64::from(frame.dim.0), f64::from(frame.dim.1));
        let uv = [
            ((output.left() - origin_x) / size.0) as f32,
            ((output.top() - origin_y) / size.1) as f32,
            ((output.right() - origin_x) / size.0) as f32,
            ((output.bottom() - origin_y) / size.1) as f32,
        ];
        self.composite_group_texture_mapped(
            &current.view,
            crate::replay::GroupCompositeSpec {
                bounds: output,
                uv,
                foreground_sampling,
                opacity: 1.0,
                tint: [1.0; 3],
                mode: op.blend,
                clip: Some(&op.clip),
                attachment_to_root: op.attachment_to_root,
                scissor: op.scissor,
                foreground_is_coverage: false,
            },
            &mut crate::replay::ReplayContext {
                viewport_size: attachment_size,
                surface_format,
                device,
                queue,
                pipelines,
                resources,
                path_cache: None,
                encoder,
            },
            target,
        )
    }

    /// Charges the chain of `draw` to the frame by the model a layer filter's
    /// chain is charged by, with the copy's texture, view, sampler and
    /// binding held beside its passes; its textures are the layer pool's
    /// loans, which the memory ledger counts.
    fn admit_backdrop(op: &BackdropOp, draw: &Draw, resources: &mut GpuResources) -> Result<()> {
        const COPY_OBJECTS: usize = 4;
        let cost = crate::graph::frame::chain_cost(
            op.chain
                .iter()
                .zip(&draw.steps)
                .map(|(pass, step)| (pass, step.input, step.output, step.terminal)),
        )?;
        resources.admit_filter_chain(cost, COPY_OBJECTS)
    }
}

/// Copies the texels `0..extent` of `backing` into a group's `snapshot`,
/// which every later member of the group in the attachment reads in place of
/// the attachment.
fn capture_snapshot(
    backing: &wgpu::Texture,
    snapshot: &PassTarget,
    extent: (u32, u32),
    resources: &mut GpuResources,
    encoder: &mut crate::frame::encoder::FrameEncoder,
) -> Result<()> {
    resources.reserve_prepared(PreparedCost::objects(2))?;
    encoder.copy_texture_to_texture(
        wgpu::TexelCopyTextureInfo {
            texture: backing,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyTextureInfo {
            texture: &snapshot.texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::Extent3d {
            width: extent.0,
            height: extent.1,
            depth_or_array_layers: 1,
        },
    );
    Ok(())
}
