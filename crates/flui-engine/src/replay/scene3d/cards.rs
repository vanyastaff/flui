//! `2D-in-3D` perspective `Mat4` card projection with `Depth32Float` Z-testing
//! and McGuire-Bavoil Weighted Blended Order-Independent Transparency,
//! in the passes of [`SceneTargets`].

use bytemuck::bytes_of;
use flui_painting::scene3d::{CardScene3d, SurfaceContent};

use crate::{
    device::{domain::PreparedCost, encoder::CountedPass, samples::Samples},
    error::Result,
    replay::{GpuReplay, ReplayContext},
    resources::texture_pool::PooledTexture,
};

use super::{
    IsolatedSurface, SpatialViewport,
    bindings::GroupLayouts,
    cleared_image, load_material_color_image,
    passes::{ScenePass, SceneShape, SceneTargets, draw_composite},
    uniforms::ProjectiveCardUniforms,
};

impl GpuReplay {
    pub(super) fn render_card_scene3d_to_transient(
        &mut self,
        group: &CardScene3d,
        card_surfaces: &[IsolatedSurface],
        card_surface_indices: &[Option<u16>],
        viewport: SpatialViewport,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<PooledTexture> {
        // Its uniform and its group of five.
        ctx.resources
            .reserve_prepared(PreparedCost::objects(2 * group.cards().len()))?;

        let (vp_w, vp_h) = viewport.px;
        let camera = group.effective_camera(viewport.logical.1.max(1.0));
        let vp_mat = camera.view_projection_matrix(viewport.aspect());

        // Step 1: Rasterize deduplicated 2D `Picture` / `custom_shader` cards into transient textures.
        let mut rendered_cards =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().rendered_cards);
        if let Err(error) = self.rasterize_live_surfaces(card_surfaces, &mut rendered_cards, ctx) {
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
            .white_view
            .clone();

        let mut opaque_cards = std::mem::take(&mut replay_resources.scene3d_mut().opaque_cards);
        let mut wboit_cards = std::mem::take(&mut replay_resources.scene3d_mut().wboit_cards);
        opaque_cards.clear();
        wboit_cards.clear();

        let mut loaded_any_image = false;
        let sdr_range = resources.texture_cache().sdr_range().clone();
        for (idx, card) in group.cards().iter().enumerate() {
            let rendered_slot = card_surface_indices
                .get(idx)
                .and_then(|&s| s)
                .and_then(|s_idx| rendered_cards.get(usize::from(s_idx)));
            let (tex_view, tex_range, is_premul) = if let Some(pooled) = rendered_slot {
                (pooled.view().clone(), None, 1.0_f32)
            } else if let SurfaceContent::Image(ref img) = card.content {
                loaded_any_image = true;
                let (v, range) = load_material_color_image(resources, img)
                    .unwrap_or_else(|| (white_fallback.clone(), None));
                (v, range, 0.0_f32)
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
            };
            let slice = resources.uniform_pool_mut().alloc(bytes_of(&card_u));
            let [range_map, range_params] = tex_range.as_ref().unwrap_or(&sdr_range).entries();
            resources.count_bind_group_creation();
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI Projective Card BG"),
                layout: &pipes_3d.card_bgl,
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
            &pipes_3d.card_opaque_cull,
            &pipes_3d.card_opaque_twosided,
        );
        if let Some(translucent) = targets.translucent() {
            draw_cards(
                &mut translucent
                    .accumulation("CardScene3d WBOIT Accum Pass")
                    .begin(encoder),
                &wboit_cards,
                &pipes_3d.card_wboit_cull,
                &pipes_3d.card_wboit_twosided,
            );
            let layouts = GroupLayouts {
                pipelines: pipes_3d,
                samplers: &scenes.samplers,
            };
            let group =
                scenes
                    .bind_groups
                    .wboit_resolve(device, &layouts, translucent.accumulated());
            draw_composite(
                &mut ScenePass::composite("CardScene3d WBOIT Resolve Pass", image.view())
                    .begin(encoder),
                &pipes_3d.wboit_resolve_pipeline,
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
    cull: &wgpu::RenderPipeline,
    twosided: &wgpu::RenderPipeline,
) {
    let mut bound = None;
    for (double_sided, group) in cards {
        if bound != Some(*double_sided) {
            pass.set_pipeline(if *double_sided { twosided } else { cull });
            bound = Some(*double_sided);
        }
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..6, 0..1);
    }
}
