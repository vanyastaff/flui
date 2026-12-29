//! Group coverage belongs to the finished effect, not its isolated input.
use super::{GpuReplay, ReplayContext};
use crate::{
    device::RenderTarget,
    error::{Error, Result},
    filters::advanced_blend::{AdvancedBlendOp, flush_advanced_layer},
    pipelines::variants::needs_portable,
    pixel_space::RootRect,
    record::{
        clip_chain::{ClipChain, ClipForm},
        clip_slot::ClipSlot,
        command_ir::{GroupClip, ScissorRect},
        instancing::TextureInstance,
        lens::PaneLens,
        texel_map::TexelMap,
        texel_read::TexelRead,
    },
    resources::uniform_pool::RingBlock,
    shaders::keys::BlendSources,
};
use flui_foundation::geometry::Rect;
use flui_painting::paint::BlendMode;

/// Geometry, sampling, tint, blend mode, and clip parameters for compositing
/// an offscreen group texture onto a target.
#[derive(Clone, Copy)]
pub(crate) struct GroupCompositeSpec<'a> {
    pub bounds: Rect<f64>,
    pub uv: [f32; 4],
    pub foreground_sampling: wgpu::FilterMode,
    pub opacity: f32,
    pub tint: [f32; 3],
    pub mode: BlendMode,
    pub clip: Option<&'a GroupClip>,
    pub scissor: crate::record::command_ir::ScissorRect,
    pub foreground_is_coverage: bool,
    /// Whether the sum of a `Plus` stays in range, so that its coverage folds into the source.
    pub never_clamps: bool,
}

impl GpuReplay {
    /// Composites `texture` onto `target`, an attachment of
    /// `ctx.viewport_size`, as `spec` places, blends and clips it.
    pub(crate) fn composite_group_texture(
        &mut self,
        texture: &wgpu::TextureView,
        spec: GroupCompositeSpec<'_>,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let GroupCompositeSpec {
            bounds,
            uv,
            foreground_sampling,
            opacity,
            tint,
            mode,
            clip,
            scissor,
            foreground_is_coverage,
            never_clamps,
        } = spec;
        let unclipped = ClipChain::default();
        let chain = clip.map_or(&unclipped, |clip| &clip.chain);
        let Some((bounds, uv)) = scissor
            .map(RootRect::bounds)
            .into_iter()
            .chain(chain.root_pixels()?)
            .try_fold((bounds, uv), |(bounds, uv), cut| cropped(bounds, uv, cut))
            .filter(|(bounds, _)| !bounds.is_empty())
        else {
            return Ok(());
        };
        let (form, slot) = chain.cut_over(bounds);
        // Coverage that varies inside a pixel folds into the group's alpha under some modes and
        // reaches the blender as a second source under more (`needs_portable`); of a group whose
        // own alpha is coverage only the first holds. Binary masks instead discard the outside
        // and use fixed-function blending, including on view-only targets.
        let sources = BlendSources::of(ctx.device);
        let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
        let reads_destination = !sources.draws_in_place(mode)
<<<<<<< r48
            || (foreground_is_coverage && crate::shaders::keys::coverage_must_not_fold(mode))
=======
            || (foreground_is_coverage && coverage_must_not_fold(mode))
>>>>>>> origin/main
            || (is_cut
                && chain.has_antialias()
                && !never_clamps
                && needs_portable(ctx.device, mode));
        let form = match form {
            ClipForm::Slot if reads_destination => ClipForm::Mask,
            form => form,
        };
        // Freeze the composite in its attachment coordinate system. A managed
        // resize can leave the recorder's viewport different from this target.
        let previous_uniform_size = std::mem::replace(&mut self.uniform_size, ctx.viewport_size);
        let binding = if form == ClipForm::Mask {
            // A group's chain already holds its inherited scissor (the damage
            // among it) as a leaf, so the chain's own bounds crop this mask.
            self.prepare_clip_binding(
                chain,
                super::clip::MaskFootprint::from_scissor(
                    None,
                    ctx.viewport_size,
                    self.attachment_origin,
                ),
                ctx,
            )
        } else {
            self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        };
        self.uniform_size = previous_uniform_size;
        self.viewport_bind_group = binding?;
        let composite_result = if reads_destination {
            (|| -> Result<()> {
                let Some(destination) = target.texture else {
                    return Err(Error::CompositeBackdropUnavailable);
                };
                self.admit_filter_composite(ctx.viewport_size, ctx.resources)?;
                // The copy of the destination is a loan of the layer pool,
                // which the memory ledger counts.
                ctx.resources
                    .reserve_prepared(crate::device::domain::PreparedCost::objects(2))?;
                let op = AdvancedBlendOp {
                    foreground: texture,
                    foreground_sampling,
                    mode,
                    device_bounds: bounds,
                    opacity,
                    tint,
                    src_uv_min: [uv[0], uv[1]],
                    src_uv_max: [uv[2], uv[3]],
                    foreground_is_coverage,
                };
                flush_advanced_layer(
                    op,
                    destination,
                    target,
                    ctx.surface_format,
                    ctx.viewport_size,
                    ctx.pipelines.filters(ctx.device).advanced_blend(),
                    ctx.resources,
                    ctx.device,
                    ctx.encoder,
                    Some(&self.viewport_bind_group),
                    self.attachment_origin,
                );
                Ok(())
            })()
        } else {
            let o = opacity.clamp(0.0, 1.0);
            let table = slot.filter(|_| form == ClipForm::Slot).map(|slot| {
                ctx.resources.uniform_pool_mut().alloc_block(
                    RingBlock::ClipTable,
                    bytemuck::bytes_of(&[ClipSlot::NONE, slot]),
                    &ctx.pipelines.clip_table_bind_group_layout,
                )
            });
            let instance =
                TextureInstance::new(bounds, uv, [tint[0] * o, tint[1] * o, tint[2] * o, o])
                    .with_read(TexelRead::WHOLE.blended(mode))
                    .with_clip_id(u32::from(table.is_some()));
            let _ = self.texture_batch.add(instance);
            self.flush_texture_batch_premultiplied_with_mode_and_clip(
                crate::replay::TextureBatchDraw {
                    mode,
                    target,
                    texture_view: texture,
                    range: None,
                    route: crate::resources::texture_cache::TexelRoute::Sampled,
                    sampling: foreground_sampling,
                    scissor,
                    bends: false,
                },
                table.as_ref(),
                ctx,
            )
        };
        if form == ClipForm::Mask
            && let Ok(unclipped_bg) =
                self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        {
            self.viewport_bind_group = unclipped_bg;
        }
        composite_result
    }

    /// Draws a pane of glass that bends the part `reads` of the root pixels `held` holds in
    /// `texture` over its pixels `output` of `target`, in a pass of its own: where a mask cuts it, or
    /// no segment follows it.
    pub(crate) fn composite_pane(
        &mut self,
        (texture, held): (&wgpu::TextureView, TexelMap),
        lens: &PaneLens,
        (output, reads): (Rect<f64>, Rect<f64>),
        (clip, scissor): (&GroupClip, ScissorRect),
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let chain = &clip.chain;
        let Some(bounds) = (scissor.map(RootRect::bounds).into_iter())
            .chain(chain.root_pixels()?)
            .try_fold(output, |bounds, cut| bounds.intersect(&cut))
            .filter(|bounds| !bounds.is_empty())
        else {
            return Ok(());
        };
        let (form, slot) = chain.cut_over(bounds);
        let is_masked = form == ClipForm::Mask;
        let previous_uniform_size = std::mem::replace(&mut self.uniform_size, ctx.viewport_size);
        let binding = if is_masked {
            let footprint = super::clip::MaskFootprint::from_scissor(
                None,
                ctx.viewport_size,
                self.attachment_origin,
            );
            self.prepare_clip_binding(chain, footprint, ctx)
        } else {
            self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        };
        self.uniform_size = previous_uniform_size;
        self.viewport_bind_group = binding?;
        // The pane is the entry after the shape that cuts it, no clip where none does.
        let cut = slot.unwrap_or(ClipSlot::NONE);
        let table = ctx.resources.uniform_pool_mut().alloc_block(
            RingBlock::ClipTable,
            bytemuck::bytes_of(&[ClipSlot::NONE, cut, lens.shape]),
            &ctx.pipelines.clip_table_bind_group_layout,
        );
        let mut instance = TextureInstance::new(bounds, held.uv(bounds), [1.0; 4])
            .with_read(TexelRead::WHOLE.blended(BlendMode::SrcOver))
            .with_clip_id(u32::from(slot.is_some()));
        instance.near = held.middles_of(reads);
        let _ = self.texture_batch.add(lens.on(instance, 2));
        let drawn = self.flush_texture_batch_premultiplied_with_mode_and_clip(
            crate::replay::TextureBatchDraw {
                mode: BlendMode::SrcOver,
                target,
                texture_view: texture,
                range: None,
                route: crate::resources::texture_cache::TexelRoute::Sampled,
                sampling: wgpu::FilterMode::Linear,
                scissor,
                bends: true,
            },
            Some(&table),
            ctx,
        );
        if is_masked
            && let Ok(unclipped) =
                self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        {
            self.viewport_bind_group = unclipped;
        }
        drawn
    }
}

/// The part of a quad over `bounds` showing `uv` that lies in `cut`, `None`
/// where there is none.
fn cropped(bounds: Rect<f64>, uv: [f32; 4], cut: Rect<f64>) -> Option<(Rect<f64>, [f32; 4])> {
    let part = bounds.intersect(&cut).filter(|part| !part.is_empty())?;
    let [left, top, right, bottom] = uv;
    let across = |x: f64| left + (right - left) * ((x - bounds.left()) / bounds.width()) as f32;
    let down = |y: f64| top + (bottom - top) * ((y - bounds.top()) / bounds.height()) as f32;
    Some((
        part,
        [
            across(part.left()),
            down(part.top()),
            across(part.right()),
            down(part.bottom()),
        ],
    ))
}
