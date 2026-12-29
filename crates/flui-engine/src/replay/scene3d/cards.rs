//! `2D-in-3D` perspective `Mat4` card projection with `Depth32Float` Z-testing
//! and McGuire-Bavoil Weighted Blended Order-Independent Transparency,
//! in the passes of [`SceneTargets`].

use bytemuck::bytes_of;
use flui_painting::scene3d::{CardScene3d, SurfaceContent};

use crate::{
    device::{domain::PreparedCost, encoder::CountedPass, samples::Samples},
    error::Result,
    record::{card_window::CardView, spatial::CardDraw},
    replay::{GpuReplay, ReplayContext},
    resources::texture_pool::PooledTexture,
};

use super::{
    IsolatedSurface, SpatialViewport,
    bindings::GroupLayouts,
    cleared_image, load_color_texture,
    passes::{SceneShape, SceneTargets, draw_composite},
    pipelines::SidedPipelines,
    uniforms::ProjectiveCardUniforms,
};

impl GpuReplay {
    pub(super) fn render_card_scene3d_to_transient(
        &mut self,
        group: &CardScene3d,
        card_surfaces: &[IsolatedSurface],
        cards: &[CardDraw],
        viewport: SpatialViewport,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<PooledTexture> {
        // Its uniform and its group of five.
        ctx.resources
            .reserve_prepared(PreparedCost::objects(2 * cards.len()))?;

        let (vp_w, vp_h) = viewport.px;
        let vp_mat = CardView::of(group, viewport.logical, viewport.px).clip_from_world;

        // Step 1: Rasterize deduplicated 2D `Picture` / `custom_shader` cards into transient textures.
        let mut rendered_cards =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().rendered_cards);
        if let Err(error) =
            self.rasterize_live_surfaces(card_surfaces, |_, _| Some(1), &mut rendered_cards, ctx)
        {
            rendered_cards.clear();
            ctx.replay_resources.scene3d_mut().rendered_cards = rendered_cards;
            return Err(error);
        }

        let ReplayContext {
            surface_format,
            device,
            queue,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = ctx.reborrow();

        let Some(pipes_3d) = pipelines.ensure_scene3d(device) else {
            rendered_cards.clear();
            replay_resources.scene3d_mut().rendered_cards = rendered_cards;
            return Ok(cleared_image(
                "FLUI CardScene3d Downlevel Clear",
                viewport.px,
                surface_format,
                wgpu::Color::TRANSPARENT,
                resources,
                encoder,
            ));
        };

        // Step 2: Build card bind groups and classify into Opaque (Z-write) vs Translucent (WBOIT).
        let card_sampler = self.linear_sampler.clone();
        let white_fallback = replay_resources
            .scene3d_mut()
            .ensure_fallbacks(device, queue)
            .white
            .clone();

        let mut opaque_cards = std::mem::take(&mut replay_resources.scene3d_mut().opaque_cards);
        let mut wboit_cards = std::mem::take(&mut replay_resources.scene3d_mut().wboit_cards);
        opaque_cards.clear();
        wboit_cards.clear();

        let mut loaded_any_image = false;
        let sdr_range = resources.texture_cache().sdr_range().clone();
        for draw in cards {
            let card = &group.cards()[draw.card as usize];
            let rendered_slot = draw
                .surface
                .and_then(|index| rendered_cards.get(usize::from(index))?.as_ref());
            let (tex_view, tex_range, is_premul) = if let Some(pooled) = rendered_slot {
                (pooled.view().clone(), None, 1.0_f32)
            } else if let SurfaceContent::Image(ref img) = card.content {
                loaded_any_image = true;
                match load_color_texture(resources, img) {
                    Some(texture) => {
                        let is_premul = if texture.is_premultiplied { 1.0 } else { 0.0 };
                        (texture.view, texture.range, is_premul)
                    }
                    None => (white_fallback.clone(), None, 1.0),
                }
            } else {
                (white_fallback.clone(), None, 1.0_f32)
            };

            let mvp = vp_mat * card.transform;
            #[expect(
                clippy::cast_possible_truncation,
                reason = "card extents narrowed to f32 for GPU"
            )]
            let card_u = ProjectiveCardUniforms {
                mvp: mvp.to_cols_array_f32(),
                card_params: [
                    (card.width * 0.5) as f32,
                    (card.height * 0.5) as f32,
                    card.opacity,
                    is_premul,
                ],
                headroom: [self.output_headroom, 0.0, 0.0, 0.0],
                texture_uv: draw.uv,
            };
            let slice = resources.uniform_pool_mut().alloc(bytes_of(&card_u));
            let [range_map, range_params] = tex_range.as_ref().unwrap_or(&sdr_range).entries();
            resources.count_bind_group_creation();
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Projective Card BG"),
                layout: &pipes_3d.cards.group,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: slice.as_binding_resource(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&card_sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::TextureView(&tex_view),
                    },
                    range_map,
                    range_params,
                ],
            });
            if group.uses_wboit() && card.opacity < 0.999 {
                wboit_cards.push((card.double_sided, bg));
            } else {
                opaque_cards.push((card.double_sided, bg));
            }
        }
        if loaded_any_image {
            resources
                .texture_cache_mut()
                .encode_pending_mipmaps(encoder);
        }

        // Step 3: The targets, then the passes in the order they run.
        let image = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);
        let scenes = replay_resources.scene3d_mut();
        let targets = SceneTargets::take(
            SceneShape {
                px: viewport.px,
                format: surface_format,
                samples: Samples::One,
                translucent: !wboit_cards.is_empty(),
            },
            device,
            resources,
            scenes,
            encoder,
        );
        let opaque = targets.opaque(
            "CardScene3d Opaque Depth Pass",
            image.view(),
            wgpu::Color::TRANSPARENT,
        );
        draw_cards(
            &mut opaque.begin(encoder),
            &opaque_cards,
            &pipes_3d.cards.opaque,
        );
        if let Some(translucent) = targets.translucent() {
            draw_cards(
                &mut translucent
                    .accumulation("CardScene3d WBOIT Accum Pass")
                    .begin(encoder),
                &wboit_cards,
                &pipes_3d.cards.translucent,
            );
            let layouts = GroupLayouts {
                pipelines: pipes_3d,
                samplers: &scenes.samplers,
            };
            let (composite, sampled) =
                translucent.composite("CardScene3d WBOIT Resolve Pass", image.view());
            let group = scenes.bind_groups.wboit_resolve(device, &layouts, sampled);
            draw_composite(
                &mut composite.begin(encoder),
                &pipes_3d.composite.pipeline,
                &group,
            );
        }

        opaque_cards.clear();
        wboit_cards.clear();
        rendered_cards.clear();
        scenes.opaque_cards = opaque_cards;
        scenes.wboit_cards = wboit_cards;
        scenes.rendered_cards = rendered_cards;
        Ok(image)
    }
}

/// Draws `cards`, each a quad of its own bind group, with the pipeline of its
/// sidedness.
fn draw_cards(
    pass: &mut CountedPass<'_>,
    cards: &[(bool, wgpu::BindGroup)],
    pipelines: &SidedPipelines,
) {
    let mut bound = None;
    for (double_sided, group) in cards {
        if bound != Some(*double_sided) {
            pass.set_pipeline(pipelines.of(*double_sided));
            bound = Some(*double_sided);
        }
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..6, 0..1);
    }
}
