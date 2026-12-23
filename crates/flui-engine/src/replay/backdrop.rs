//! Backdrop filter replay on [`GpuReplay`] (ADR-0468, ADR-0458 §3 M11).

use smallvec::SmallVec;

use crate::{
    device::{RenderTarget, domain::PreparedCost, encoder::FrameEncoder},
    error::{Error, Result},
    graph::{PassTarget, frame::pass_target_sizes},
    record::{
        backdrop_plan::{Draw, Geometry, Plan},
        blur_plan::{MAX_PASSES, Texels},
        command_ir::BackdropOp,
    },
    replay::{GpuReplay, ReplayContext, filter_chain as chain},
    resources::GpuResources,
};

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

impl GpuReplay {
    /// Replays `op` onto `target`, an attachment of `ctx.viewport_size`: the
    /// group snapshot it captures, the one copy of the rect it reads, each
    /// step of its chain and the composite, each into the texture the frame
    /// graph bound to its stage.
    pub(crate) fn replay_backdrop(
        &mut self,
        op: &BackdropOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let backing = backdrop_backing(target, ctx.surface_format);
        let max_extent = ctx.device.limits().max_texture_dimension_2d;
        let geometry = match Geometry::plan(
            op,
            self.attachment_origin,
            ctx.viewport_size,
            backing
                .as_ref()
                .ok()
                .map(|texture| (texture.width(), texture.height())),
            max_extent,
        )? {
            Plan::Skip => return Ok(()),
            Plan::Unbacked => return backing.map(|_| ()),
            Plan::Planned(geometry) => geometry,
        };
        let backing = backing?;
        let attachment_size = (backing.width(), backing.height());
        let (snapshot, steps) = ctx.replay_resources.frame_graph().backdrop(op.stage);
        let snapshot = match snapshot {
            Some((step, captures)) if ctx.replay_resources.frame_graph().is_scheduled(step) => {
                let snapshot = ctx.replay_resources.frame_graph().target(step);
                if captures {
                    capture_snapshot(
                        backing,
                        &snapshot,
                        geometry.snapshot_extent,
                        ctx.resources,
                        ctx.encoder,
                    )?;
                }
                Some(snapshot)
            }
            Some(_) | None => None,
        };
        let Some(draw) = geometry.draw else {
            return Ok(());
        };
        Self::admit_backdrop(op, &draw, max_extent, ctx.resources)?;
        ctx.pipelines.ensure_filters(ctx.device);

        let pad = draw
            .read
            .map(|read| read.pad(draw.copy, self.attachment_origin));
        let steps =
            steps.expect("BUG: the frame lowering declares the copy of a backdrop that writes");
        let source = ctx.replay_resources.frame_graph().target(steps.copy);
        if pad.is_none_or(|pad| pad.iter().any(|&texels| texels > 0)) {
            let _clear = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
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
            ctx.encoder.copy_texture_to_texture(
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
        let mut current = source;
        let mut next = 0;
        let mut held = Texels::of(draw.copy);
        for (pass, step) in op.chain.iter().zip(&draw.steps) {
            let count = pass_target_sizes(pass, step, max_extent).len();
            let targets: SmallVec<[PassTarget; MAX_PASSES]> = {
                let frame_graph = ctx.replay_resources.frame_graph();
                frame_graph.backdrop_effect(steps)[next..next + count]
                    .iter()
                    .map(|&step| frame_graph.target(step))
                    .collect()
            };
            next += count;
            let Some(written) = chain::apply(
                chain::Pass {
                    filter: pass,
                    step: *step,
                    source: &current.view,
                    content_bounds: draw.output,
                    targets: &targets,
                },
                chain::Gpu {
                    ctx: ctx.reborrow(),
                    viewport_bind_group: &self.viewport_bind_group,
                },
            ) else {
                return Ok(());
            };
            held = written;
            if let Some(last) = targets.into_iter().last() {
                current = last;
            }
        }
        // A blur that ends the chain leaves its last doubling to this read.
        let foreground_sampling = if held.is_reduced() {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        };
        let output = draw.output;
        let uv = held.uv(output);
        self.composite_group_texture(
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
            &mut ctx.for_attachment(attachment_size),
            target,
        )
    }

    fn admit_backdrop(
        op: &BackdropOp,
        draw: &Draw,
        max_extent: u32,
        resources: &mut GpuResources,
    ) -> Result<()> {
        const COPY_OBJECTS: usize = 4;
        let cost = crate::graph::frame::chain_cost(op.chain.iter().zip(&draw.steps), max_extent)?;
        resources.admit_filter_chain(cost.work, cost.subpasses, COPY_OBJECTS)
    }
}

fn capture_snapshot(
    backing: &wgpu::Texture,
    snapshot: &PassTarget,
    extent: (u32, u32),
    resources: &mut GpuResources,
    encoder: &mut FrameEncoder,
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
