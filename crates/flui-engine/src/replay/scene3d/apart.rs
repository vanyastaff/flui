//! The picture of a 3D scene that no segment shows: one that is turned, or lies between whole pixels, is
//! resampled in a pass of its own.

use flui_painting::paint::BlendMode;

use crate::{
    device::{
        RenderTarget,
        domain::PreparedCost,
        samples::{DepthUse, Samples},
    },
    error::Result,
    pipelines::textures::{TextureCompositeKey, texture_bind_group},
    record::{
        clip_chain::{ClipChain, ClipForm},
        clip_slot::ClipSlot,
        ink::{PixelBox, quad_corners_aabb},
        instancing::TextureInstance,
        spatial::SpatialOp,
    },
    replay::{GpuReplay, ReplayContext, clip::MaskFootprint, flush::set_clamped_scissor, quad},
    resources::{texture_cache::TexelRoute, uniform_pool::RingBlock},
    shaders::keys::BlendSources,
};
use flui_foundation::geometry::Rect;

impl GpuReplay {
    /// Draws `picture`, what `op` makes, onto `target`, an attachment of `ctx.viewport_size`.
    pub(super) fn draw_picture_apart(
        &mut self,
        op: &SpatialOp,
        picture: &wgpu::TextureView,
        ctx: &mut ReplayContext<'_>,
        target: RenderTarget<'_>,
    ) -> Result<()> {
        let unclipped = ClipChain::default();
        let chain = op.clip.as_ref().map_or(&unclipped, |clip| &clip.chain);
        let whole = Rect::from_xywh(0.0, 0.0, 1.0, 1.0);
        let [left, top, x_across, x_down] = op.origin_and_x;
        let instance = TextureInstance::new(whole, [0.0, 0.0, 1.0, 1.0], [1.0; 4]).with_quad(
            [left, top],
            [x_across, x_down],
            op.axis_y,
        );
        let Some(bounds) = quad_corners_aabb(instance.corners()) else {
            return Ok(());
        };
        let mut shown = PixelBox::from(bounds).within(op.scissor);
        if let Some(held) = chain.root_pixels()? {
            shown = shown.cut_to(PixelBox::of(held));
        }
        let Some(bounds) = shown.rounded_out().rect() else {
            return Ok(());
        };
        let scissor = shown.scissor();
        let (form, slot) = chain.cut_over(bounds);
        // The viewport of the recorder may be of another size while a window is resized.
        let outer_size = std::mem::replace(&mut self.uniform_size, ctx.viewport_size);
        let binding = if form == ClipForm::Mask {
            let footprint =
                MaskFootprint::from_scissor(scissor, ctx.viewport_size, self.attachment_origin);
            self.prepare_clip_binding(chain, footprint, ctx)
        } else {
            self.prepare_unclipped_binding(ctx.device, ctx.pipelines, ctx.resources)
        };
        self.uniform_size = outer_size;
        let binding = binding?;
        ctx.resources.reserve_prepared(PreparedCost::objects(1))?;

        let table = slot.filter(|_| form == ClipForm::Slot).map(|slot| {
            ctx.resources.uniform_pool_mut().alloc_block(
                RingBlock::ClipTable,
                bytemuck::bytes_of(&[ClipSlot::NONE, slot]),
                &ctx.pipelines.clip_table_bind_group_layout,
            )
        });
        let instance = instance.with_clip_id(u32::from(table.is_some()));
        let instances = (ctx.resources.buffer_pool_mut())
            .acquire_vertex_buffer_with_belt(
                ctx.device,
                ctx.encoder.untallied(),
                "Scene Picture Instance Buffer",
                bytemuck::bytes_of(&instance),
            )
            .clone();
        ctx.encoder.count_bind_group_creations(1);
        let textures = texture_bind_group(
            ctx.device,
            &ctx.pipelines.texture_bind_group_layout,
            "Scene Picture Bind Group",
            (&self.linear_sampler, picture),
            ctx.resources.texture_cache().sdr_range(),
        );
        let sources = BlendSources::of(ctx.device);
        let key = TextureCompositeKey {
            blend: crate::pipelines::variants::BlendKey::of_mode(BlendMode::SrcOver, sources),
            route: TexelRoute::Sampled,
            filtered: false,
            samples: Samples::One,
            depth_use: DepthUse::Absent,
        };
        let pipeline = ctx.pipelines.texture_composite(ctx.device, key);
        let mut pass =
            target.begin_single_sample_pass(ctx.encoder, "Scene Picture", wgpu::LoadOp::Load);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &binding, &[]);
        pass.set_bind_group(1, &textures, &[]);
        match &table {
            Some(table) => table.bind(2, &mut pass),
            None => pass.set_bind_group(2, &self.identity_clip_table_bind_group, &[0]),
        }
        self.quads.bind(&mut pass);
        pass.set_vertex_buffer(1, instances.slice(..));
        if set_clamped_scissor(
            &mut pass,
            scissor,
            ctx.viewport_size,
            self.attachment_origin,
        ) {
            pass.draw_indexed(quad::QUAD, 0, 0..1);
        }
        Ok(())
    }
}
