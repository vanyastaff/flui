//! Backdrop filter replay on [`GpuReplay`] (ADR-0468, ADR-0458 §3 M11).

use smallvec::SmallVec;

use crate::{
    device::RenderTarget,
    error::{Error, Result},
    filters::blur::{BlurEncoder, apply_blurs},
    graph::{
        PassTarget,
        frame::{BackdropRun, StageId, chain_cost, pass_target_sizes},
    },
    record::{
        backdrop_plan::{Attachment, Geometry, Plan},
        blur_plan::{MAX_PASSES, Texels},
        command_ir::{BackdropOp, ExternalSource},
    },
    replay::{GpuReplay, ReplayContext, filter_chain as chain},
};

/// The device objects the copy of a backdrop takes.
const COPY_OBJECTS: usize = 4;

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
    /// runs whose backdrop it captures, each the copy of what it reads and
    /// the steps of its chain into the textures the frame graph bound to
    /// them, then the part of a run that `op` shows.
    pub(crate) fn replay_backdrop(
        &mut self,
        op: &BackdropOp,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let backing = backdrop_backing(target, ctx.surface_format);
        let Some(stage) = op.stage else {
            return self.skip_backdrop(op, ctx, backing);
        };
        let backing = backing?;
        let (makes, blurs, shows) = ctx.replay_resources.frame_graph().backdrop(stage);
        if !makes.is_empty() {
            let mut runs = ctx.replay_resources.frame_graph_mut().lend_backdrops();
            let made = &mut runs[makes.start as usize..makes.end as usize];
            let filtered = self.filter_backdrops(made, blurs, ctx, backing);
            let graph = ctx.replay_resources.frame_graph_mut();
            graph.return_backdrops(runs);
            filtered?;
        }
        let Some(shown) = shows else {
            return Ok(());
        };
        let graph = ctx.replay_resources.frame_graph();
        let Some((filtered, held)) = graph.shown(&ExternalSource::Backdrop(shown)) else {
            return Ok(());
        };
        let filtered = graph.target(filtered);
        if let (Some(lens), Some(reads)) = (&op.lens, shown.reads) {
            return self.composite_pane(
                (&filtered.view, held),
                lens,
                (shown.output, reads),
                (&op.clip, op.scissor),
                &mut ctx.for_attachment((backing.width(), backing.height())),
                target,
            );
        }
        // A blur that ends the chain leaves its last doubling to this read.
        let foreground_sampling = if held.is_reduced() {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        };
        self.composite_group_texture(
            &filtered.view,
            crate::replay::GroupCompositeSpec {
                bounds: shown.output,
                uv: held.uv(shown.output),
                foreground_sampling,
                opacity: 1.0,
                tint: [1.0; 3],
                mode: op.blend,
                clip: Some(&op.clip),
                scissor: op.scissor,
                foreground_is_coverage: false,
                never_clamps: false,
            },
            &mut ctx.for_attachment((backing.width(), backing.height())),
            target,
        )
    }

    /// Answers for a read the frame lowering declared nothing for: it shows
    /// nothing, or this is why it cannot be drawn.
    fn skip_backdrop(
        &self,
        op: &BackdropOp,
        ctx: &ReplayContext<'_>,
        backing: Result<&wgpu::Texture>,
    ) -> Result<()> {
        let size = |texture: &&wgpu::Texture| (texture.width(), texture.height());
        let attachment = Attachment {
            origin: self.attachment_origin,
            size: ctx.viewport_size,
            backing: backing.as_ref().ok().map(size),
            max_extent: ctx.device.limits().max_texture_dimension_2d,
        };
        match Geometry::plan(op, attachment)? {
            Plan::Skip => Ok(()),
            Plan::Unbacked => backing.map(|_| ()),
            Plan::Planned(_) => unreachable!("BUG: the frame lowering stages what it can plan"),
        }
    }

    /// Copies what each of `runs` reads of `backing` and encodes its chain. The first of them are blurred
    /// together by the passes of `blurs`, where there are any, before a later one copies: their textures
    /// may be its own then.
    fn filter_backdrops(
        &self,
        runs: &mut [BackdropRun],
        blurs: Option<StageId>,
        ctx: &mut ReplayContext<'_>,
        backing: &wgpu::Texture,
    ) -> Result<()> {
        let shares = runs.iter().take_while(|run| run.shares_its_blur()).count();
        let (together, apart) = runs.split_at_mut(shares);
        for run in together {
            self.copy_backdrop(run, ctx, backing)?;
        }
        if blurs.is_some() {
            let ReplayContext {
                pipelines,
                resources,
                replay_resources,
                device,
                encoder,
                ..
            } = ctx.reborrow();
            apply_blurs(
                replay_resources.frame_graph(),
                blurs,
                BlurEncoder {
                    pipeline: pipelines.filters(device).blur(),
                    uniform_pool: resources.uniform_pool_mut(),
                    device,
                    encoder,
                },
            );
        }
        for run in apart {
            let source = self.copy_backdrop(run, ctx, backing)?;
            run.holds = self.filter_backdrop(run, source, ctx).map(Texels::map);
        }
        Ok(())
    }

    /// Copies what `run` reads of `backing` into its texture, and answers that.
    fn copy_backdrop(
        &self,
        run: &BackdropRun,
        ctx: &mut ReplayContext<'_>,
        backing: &wgpu::Texture,
    ) -> Result<PassTarget> {
        let max_extent = ctx.device.limits().max_texture_dimension_2d;
        let graph = ctx.replay_resources.frame_graph();
        let BackdropRun { chain, draw, .. } = run;
        let source = graph.target(graph.backdrop_steps(run).0);
        let cost = chain_cost(chain.iter().zip(&draw.steps), max_extent)?;
        ctx.resources
            .admit_filter_chain(cost.work, cost.subpasses, COPY_OBJECTS)?;

        let pad = draw
            .read
            .map(|read| read.pad(draw.copy, self.attachment_origin));
        if pad.is_none_or(|pad| pad.iter().any(|&texels| texels > 0)) {
            let _clear = ctx.encoder.begin_render_pass(
                "FLUI Backdrop Resample Halo Clear",
                &wgpu::RenderPassDescriptor {
                    label: None,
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
                },
            );
        }
        if let (Some(read), Some(pad)) = (draw.read, pad) {
            ctx.encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: backing,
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
        Ok(source)
    }

    /// Encodes the steps of the chain of `run` over `source`, its copy, and answers the texels the last of
    /// them holds, `None` where it failed closed.
    fn filter_backdrop(
        &self,
        run: &BackdropRun,
        source: PassTarget,
        ctx: &mut ReplayContext<'_>,
    ) -> Option<Texels> {
        let max_extent = ctx.device.limits().max_texture_dimension_2d;
        let BackdropRun { chain, draw, .. } = run;
        let graph = ctx.replay_resources.frame_graph();
        let effect = graph.backdrop_steps(run).1;
        let targets: SmallVec<[PassTarget; MAX_PASSES]> =
            effect.iter().map(|&step| graph.target(step)).collect();
        let mut current = source;
        let mut next = 0;
        let mut held = Texels::of(draw.copy);
        for (pass, step) in chain.iter().zip(&draw.steps) {
            let count = pass_target_sizes(pass, step, max_extent).len();
            let targets = &targets[next..next + count];
            next += count;
            held = chain::apply(
                chain::Pass {
                    filter: pass,
                    step: *step,
                    source: &current.view,
                    content_bounds: draw.output,
                    targets,
                },
                chain::Gpu {
                    ctx: ctx.reborrow(),
                    viewport_bind_group: &self.viewport_bind_group,
                },
            )?;
            if let Some(last) = targets.last() {
                current = last.clone();
            }
        }
        Some(held)
    }
}
