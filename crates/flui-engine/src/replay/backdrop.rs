//! Backdrop filter replay on [`GpuReplay`] (ADR-0468, ADR-0458 §3 M11).

use std::sync::Arc;

use smallvec::SmallVec;

use crate::{
    device::{RenderTarget, domain::PreparedCost, encoder::FrameEncoder},
    error::{Error, Result},
    filters::blur::blur_ends_reduced,
    graph::{PassTarget, frame::pass_target_sizes},
    record::{
        backdrop_plan::{Draw, Geometry, Plan},
        command_ir::{BackdropOp, ImageFilterPass},
    },
    replay::{GpuReplay, filter_chain as chain, pipeline_set::PipelineSet},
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
        replay_resources: &mut crate::replay::ReplayResources,
        encoder: &mut FrameEncoder,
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
        let (snapshot, steps) = replay_resources.frame_graph().backdrop(op.stage);
        let snapshot = match snapshot {
            Some((step, captures)) if replay_resources.frame_graph().is_scheduled(step) => {
                let snapshot = replay_resources.frame_graph().target(step);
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
        let source = replay_resources.frame_graph().target(steps.copy);
        if pad.is_none_or(|pad| pad.iter().any(|&texels| texels > 0)) {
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
        let mut current = source;
        let mut next = 0;
        for (pass, step) in op.chain.iter().zip(&draw.steps) {
            let count =
                pass_target_sizes(pass, step.input.dim, step.output.dim, step.terminal).len();
            let targets: SmallVec<[PassTarget; 10]> = {
                let frame_graph = replay_resources.frame_graph();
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
                    replay_resources,
                    device,
                    queue,
                    encoder,
                    viewport_bind_group: &self.viewport_bind_group,
                    clip_table_bind_group: &self.identity_clip_table_bind_group,
                },
            ) {
                return Ok(());
            }
            if let Some(last) = targets.into_iter().last() {
                current = last;
            }
        }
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
                replay_resources,
                path_cache: None,
                encoder,
            },
            target,
        )
    }

    fn admit_backdrop(op: &BackdropOp, draw: &Draw, resources: &mut GpuResources) -> Result<()> {
        const COPY_OBJECTS: usize = 4;
        let cost = crate::graph::frame::chain_cost(
            op.chain
                .iter()
                .zip(&draw.steps)
                .map(|(pass, step)| (pass, step.input, step.output, step.terminal)),
        )?;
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
