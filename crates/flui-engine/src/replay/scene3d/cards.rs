//! `2D-in-3D` perspective `Mat4` card projection with `Depth32Float` Z-testing
//! and McGuire-Bavoil Weighted Blended Order-Independent Transparency,
//! scheduled through `RenderGraph`.

use std::sync::Arc;

use bytemuck::bytes_of;
use flui_painting::scene3d::{CardScene3d, SurfaceContent};
use smallvec::SmallVec;

use crate::{
    error::Result,
    graph::{CompiledPass, PassKind, TransientTextureDesc},
    replay::GpuReplay,
    replay::pipeline_set::PipelineSet,
    resources::{GpuResources, texture_pool::PooledTexture},
};

use super::{
    DEPTH_FORMAT, IsolatedSurface, SpatialViewport, WBOIT_ACCUM_FORMAT, WBOIT_REVEAL_FORMAT,
    load_material_color_image,
    resources::{AttachmentKey, Scene3dResources},
    uniforms::ProjectiveCardUniforms,
};

impl GpuReplay {
    pub(super) fn render_card_scene3d_to_transient(
        &mut self,
        group: &CardScene3d,
        card_surfaces: &mut [Option<IsolatedSurface>],
        card_surface_indices: &[Option<u16>],
        viewport: SpatialViewport,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> Result<PooledTexture> {
        let (vp_w, vp_h) = viewport.px;
        let logical_size = viewport.logical;
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };
        let cam = group.effective_camera(logical_size.1.max(1.0));
        let vp_mat = cam.view_projection_matrix(aspect);

        // Step 1: Rasterize deduplicated 2D `Picture` / `custom_shader` cards into transient textures.
        let mut rendered_cards =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().rendered_cards);
        rendered_cards.clear();
        for slot in card_surfaces.iter_mut() {
            if let Some(sub) = slot.take() {
                match self.rasterize_isolated_surface(sub, segment_pool.as_deref_mut(), ctx) {
                    Ok(tex) => rendered_cards.push(Some(tex)),
                    Err(err) => {
                        let pool = ctx.resources.layer_texture_pool_mut();
                        for held in rendered_cards.drain(..).flatten() {
                            pool.release(held);
                        }
                        ctx.replay_resources.scene3d_mut().rendered_cards = rendered_cards;
                        return Err(err);
                    }
                }
            } else {
                rendered_cards.push(None);
            }
        }

        let surface_format = ctx.surface_format;
        let crate::replay::ReplayContext {
            device,
            queue,
            pipelines,
            resources,
            replay_resources,
            encoder,
            ..
        } = ctx;
        let device: &Arc<wgpu::Device> = device;
        let queue: &Arc<wgpu::Queue> = queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::device::encoder::FrameEncoder = encoder;

        let Some(pipes_3d) = pipelines.ensure_scene3d(device) else {
            let pool = resources.layer_texture_pool_mut();
            for held in rendered_cards.drain(..).flatten() {
                pool.release(held);
            }
            replay_resources.scene3d_mut().rendered_cards = rendered_cards;
            let fallback_out =
                resources
                    .layer_texture_pool_mut()
                    .acquire(vp_w, vp_h, surface_format);
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI CardScene3d Downlevel Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: fallback_out.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return Ok(fallback_out);
        };

        // Step 2: Build card bind groups and classify into Opaque (Z-write) vs Translucent (WBOIT).
        let card_sampler = self.default_sampler.bind().clone();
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
                .and_then(|s_idx| rendered_cards.get(usize::from(s_idx)))
                .and_then(Option::as_ref);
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

        let has_wboit = !wboit_cards.is_empty();

        // Step 3: Compile declarative `RenderGraph` (`Opaque Z-Buffer` -> `WBOIT Accum` -> `WBOIT Resolve`).
        let (opaque_pass_id, accum_pass_id, resolve_pass_id, scheduled_passes) = {
            let graph = &mut replay_resources.scene3d_mut().graph;
            graph.reset();
            let out_tex = graph.import_texture("CardScene3d Output", true);
            let depth_id = graph.create_transient(
                "CardScene3d Depth32Float",
                TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    sample_count: 1,
                },
            );
            let opaque_id =
                graph.add_pass("CardScene3d Opaque Depth Pass", PassKind::Render3d, |b| {
                    b.write_color(out_tex, Some(wgpu::Color::TRANSPARENT));
                    b.write_depth(depth_id, Some(1.0));
                });
            let (mut accum_id_opt, mut resolve_id_opt) = (None, None);
            if has_wboit {
                let accum_tex = graph.create_transient(
                    "WBOIT Accum Rgba16Float",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_ACCUM_FORMAT,
                        sample_count: 1,
                    },
                );
                let reveal_tex = graph.create_transient(
                    "WBOIT Reveal R8Unorm",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_REVEAL_FORMAT,
                        sample_count: 1,
                    },
                );
                accum_id_opt =
                    Some(
                        graph.add_pass("CardScene3d WBOIT Accum Pass", PassKind::Render3d, |b| {
                            b.write_color(accum_tex, Some(wgpu::Color::TRANSPARENT));
                            b.write_color(
                                reveal_tex,
                                Some(wgpu::Color {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 1.0,
                                }),
                            );
                            b.write_depth(depth_id, None);
                        }),
                    );
                resolve_id_opt = Some(graph.add_pass(
                    "CardScene3d WBOIT Resolve Pass",
                    PassKind::Composite,
                    |b| {
                        b.read(accum_tex);
                        b.read(reveal_tex);
                        b.write_color(out_tex, None);
                    },
                ));
            }
            let schedule = graph
                .compile()
                .expect("BUG: CardScene3d RenderGraph is acyclic");
            let passes: SmallVec<[CompiledPass; 3]> = schedule.passes.iter().cloned().collect();
            (opaque_id, accum_id_opt, resolve_id_opt, passes)
        };

        let resolved = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);
        let depth_view = {
            let s3d = replay_resources.scene3d_mut();
            let frame = s3d.current_frame();
            Scene3dResources::ensure_attachment(
                &mut s3d.depth_attachment,
                device,
                "FLUI CardScene3d Depth Attachment",
                AttachmentKey {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    samples: 1,
                },
                false,
                frame,
            )
            .clone()
        };
        let wboit_views = has_wboit.then(|| {
            let s3d = replay_resources.scene3d_mut();
            let frame = s3d.current_frame();
            let av = Scene3dResources::ensure_attachment(
                &mut s3d.wboit_accum,
                device,
                "FLUI WBOIT Accum Attachment",
                AttachmentKey {
                    width: vp_w,
                    height: vp_h,
                    format: WBOIT_ACCUM_FORMAT,
                    samples: 1,
                },
                true,
                frame,
            )
            .clone();
            let rv = Scene3dResources::ensure_attachment(
                &mut s3d.wboit_reveal,
                device,
                "FLUI WBOIT Reveal Attachment",
                AttachmentKey {
                    width: vp_w,
                    height: vp_h,
                    format: WBOIT_REVEAL_FORMAT,
                    samples: 1,
                },
                true,
                frame,
            )
            .clone();
            let layouts = super::bindings::GroupLayouts {
                shadow: &pipes_3d.shadow_bgl,
                scene: &pipes_3d.pbr_scene_bgl,
                material: &pipes_3d.pbr_material_bgl,
                wboit_resolve: &pipes_3d.wboit_resolve_bgl,
                shadow_sampler: &s3d.shadow_sampler,
                material_sampler: &s3d.linear_repeat_sampler,
                dfg_sampler: &s3d.clamp_linear_sampler,
            };
            let resolve_bg = s3d.bind_groups.wboit_resolve(device, &layouts, &av, &rv);
            (av, rv, resolve_bg)
        });

        // Step 4: Execute all passes strictly from the compiled `RenderGraph` schedule.
        for compiled_pass in &scheduled_passes {
            if compiled_pass.id == opaque_pass_id {
                let color_decl = compiled_pass.color_attachments[0];
                let depth_decl = compiled_pass
                    .depth_attachment
                    .expect("BUG: opaque card pass declares depth attachment");
                let ts = resources.pass_scopes_mut().pass_writes(compiled_pass.label);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(compiled_pass.label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolved.view(),
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: color_decl.load,
                            store: color_decl.store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: depth_decl.load,
                            store: depth_decl.store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: ts,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let mut active_double_sided = None;
                for (double_sided, bg) in &opaque_cards {
                    if active_double_sided != Some(*double_sided) {
                        pass.set_pipeline(if *double_sided {
                            &pipes_3d.card_opaque_twosided
                        } else {
                            &pipes_3d.card_opaque_cull
                        });
                        active_double_sided = Some(*double_sided);
                    }
                    pass.set_bind_group(0, bg, &[]);
                    pass.draw(0..6, 0..1);
                }
            } else if Some(compiled_pass.id) == accum_pass_id {
                let (ref accum_view, ref reveal_view, _) = *wboit_views
                    .as_ref()
                    .expect("BUG: WBOIT views allocated when accum pass exists");
                let accum_decl = compiled_pass.color_attachments[0];
                let reveal_decl = compiled_pass.color_attachments[1];
                let depth_decl = compiled_pass
                    .depth_attachment
                    .expect("BUG: WBOIT accum pass declares depth attachment");
                let ts = resources.pass_scopes_mut().pass_writes(compiled_pass.label);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(compiled_pass.label),
                    color_attachments: &[
                        Some(wgpu::RenderPassColorAttachment {
                            view: accum_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: accum_decl.load,
                                store: accum_decl.store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: reveal_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: reveal_decl.load,
                                store: reveal_decl.store,
                            },
                        }),
                    ],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: depth_decl.load,
                            store: depth_decl.store,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: ts,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let mut active_double_sided = None;
                for (double_sided, bg) in &wboit_cards {
                    if active_double_sided != Some(*double_sided) {
                        pass.set_pipeline(if *double_sided {
                            &pipes_3d.card_wboit_twosided
                        } else {
                            &pipes_3d.card_wboit_cull
                        });
                        active_double_sided = Some(*double_sided);
                    }
                    pass.set_bind_group(0, bg, &[]);
                    pass.draw(0..6, 0..1);
                }
            } else if Some(compiled_pass.id) == resolve_pass_id {
                let (_, _, ref resolve_bg) = *wboit_views
                    .as_ref()
                    .expect("BUG: WBOIT views allocated when resolve pass exists");
                let color_decl = compiled_pass.color_attachments[0];
                let ts = resources.pass_scopes_mut().pass_writes(compiled_pass.label);
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(compiled_pass.label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolved.view(),
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: color_decl.load,
                            store: color_decl.store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: ts,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipes_3d.wboit_resolve_pipeline);
                pass.set_bind_group(0, resolve_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        opaque_cards.clear();
        wboit_cards.clear();
        {
            let pool = resources.layer_texture_pool_mut();
            for held in rendered_cards.drain(..).flatten() {
                pool.release(held);
            }
        }
        {
            let s3d = replay_resources.scene3d_mut();
            s3d.opaque_cards = opaque_cards;
            s3d.wboit_cards = wboit_cards;
            s3d.rendered_cards = rendered_cards;
        }
        Ok(resolved)
    }
}
