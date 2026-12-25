//! Group coverage belongs to the finished effect, not its isolated input.
use super::{GpuReplay, ReplayContext};
use crate::{
    device::RenderTarget,
    error::{Error, Result},
    filters::advanced_blend::{AdvancedBlendOp, flush_advanced_layer},
    pipelines::variants::{coverage_must_not_fold, needs_portable},
    pixel_space::RootRect,
    record::{
        clip_chain::{ClipChain, ClipForm},
        clip_slot::ClipSlot,
        command_ir::GroupClip,
        ink::PixelBox,
        instancing::TextureInstance,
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
    pub attachment_to_root: [f64; 6],
    pub scissor: crate::record::command_ir::ScissorRect,
    pub foreground_is_coverage: bool,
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
            attachment_to_root,
            scissor,
            foreground_is_coverage,
        } = spec;
        let unclipped = ClipChain::default();
        let chain = clip.map_or(&unclipped, |clip| &clip.chain);
        let form = match chain.form_through(attachment_to_root) {
            // A clip that holds the group whole cuts none of its pixels.
            ClipForm::Slot
                if chain
                    .slot()
                    .is_some_and(|slot| slot.holds(pixels_of(bounds))) =>
            {
                ClipForm::Scissor
            }
            form => form,
        };
        // Coverage that varies inside a pixel folds into the group's alpha under some modes and
        // reaches the blender as a second source under more (`needs_portable`); of a group whose
        // own alpha is coverage only the first holds. Binary masks instead discard the outside
        // and use fixed-function blending, including on view-only targets.
        let sources = BlendSources::of(ctx.device);
        let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
        let reads_destination = !sources.draws_in_place(mode)
            || (foreground_is_coverage && coverage_must_not_fold(mode))
            || (is_cut && chain.has_antialias() && needs_portable(ctx.device, mode));
        let form = match form {
            ClipForm::Slot if reads_destination => ClipForm::Mask,
            form => form,
        };
        let clipped_to = match form {
            ClipForm::Scissor | ClipForm::Slot => chain.root_pixels()?,
            ClipForm::Unclipped | ClipForm::Mask => None,
        };
        let Some((bounds, uv)) = scissor
            .map(RootRect::bounds)
            .into_iter()
            .chain(clipped_to)
            .try_fold((bounds, uv), |(bounds, uv), cut| cropped(bounds, uv, cut))
            .filter(|(bounds, _)| !bounds.is_empty())
        else {
            return Ok(());
        };
        // Freeze the composite in its attachment coordinate system. A managed
        // resize can leave the recorder's viewport different from this target.
        let previous_uniform_size = std::mem::replace(&mut self.uniform_size, ctx.viewport_size);
        let binding = if form == ClipForm::Mask {
            // A group's chain already holds its inherited scissor (the damage
            // among it) as a leaf, so the chain's own bounds crop this mask.
            self.prepare_clip_binding_with_mapping(
                attachment_to_root,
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
            let table = (form == ClipForm::Slot).then(|| {
                let slot = chain.slot().expect("BUG: a chain of the form Slot has one");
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
}

/// The whole pixels a quad over `bounds` may write.
fn pixels_of(bounds: Rect<f64>) -> PixelBox {
    let edges = [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()];
    PixelBox::from(edges.map(|edge| edge as f32)).rounded_out()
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
