//! `2D-in-3D` perspective `Mat4` card projection with `Depth32Float` Z-testing
//! and McGuire-Bavoil Weighted Blended Order-Independent Transparency (`WBOIT`).

use std::sync::Arc;

use bytemuck::bytes_of;
use flui_painting::spatial3d::{Card2dContent, SpatialScene2d};

use crate::{
    error::Result,
    graph::{PassKind, TransientTextureDesc},
    pipelines::set::PipelineSet,
    replay::GpuReplay,
    resources::{GpuResources, texture_pool::PooledTexture},
};

use super::{
    DEPTH_FORMAT, RecordedSubSurface, WBOIT_ACCUM_FORMAT, WBOIT_REVEAL_FORMAT, load_material_image,
    resources::{AttachmentKey, Scene3dResources},
    uniforms::ProjectiveCardUniforms,
};

impl GpuReplay {
    #[expect(
        clippy::too_many_arguments,
        reason = "disjoint borrows of spatial 2D card group, sub-surfaces, pipelines, and GPU resources"
    )]
    pub(super) fn render_spatial_2d_to_transient(
        &mut self,
        group: &SpatialScene2d,
        card_surfaces: &mut [Option<RecordedSubSurface>],
        vp_px: (u32, u32),
        logical_size: (f64, f64),
        surface_format: wgpu::TextureFormat,
        device: &Arc<wgpu::Device>,
        queue: &Arc<wgpu::Queue>,
        pipelines: &mut PipelineSet,
        resources: &mut GpuResources,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<PooledTexture> {
        let (vp_w, vp_h) = vp_px;
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };
        let cam = group.effective_camera(logical_size.1.max(1.0));
        let vp_mat = cam.view_projection_matrix(aspect);

        // Step 1: Rasterize all 2D `Picture` / `custom_shader` cards into transient textures.
        let mut rendered_cards: Vec<Option<PooledTexture>> =
            Vec::with_capacity(card_surfaces.len());
        for slot in card_surfaces.iter_mut() {
            if let Some(sub) = slot.take() {
                let tex = self.rasterize_sub_surface(
                    sub,
                    surface_format,
                    device,
                    queue,
                    pipelines,
                    resources,
                    encoder,
                )?;
                rendered_cards.push(Some(tex));
            } else {
                rendered_cards.push(None);
            }
        }

        let Some(pipes_3d) = pipelines.scene3d.as_ref() else {
            let fallback_out =
                resources
                    .layer_texture_pool_mut()
                    .acquire(vp_w, vp_h, surface_format);
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Spatial2d Downlevel Clear"),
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
        let card_sampler = self.default_sampler.clone();
        let white_fallback = resources
            .scene3d_mut()
            .ensure_fallbacks(device, queue)
            .white_view
            .clone();

        let mut opaque_cards = std::mem::take(&mut resources.scene3d_mut().opaque_cards);
        let mut wboit_cards = std::mem::take(&mut resources.scene3d_mut().wboit_cards);
        opaque_cards.clear();
        wboit_cards.clear();

        let mut loaded_any_image = false;
        for (idx, card) in group.cards().iter().enumerate() {
            let (tex_view, is_premul) = if let Some(ref pooled) = rendered_cards[idx] {
                (pooled.view().clone(), 1.0_f32)
            } else if let Card2dContent::Image(ref img) = card.content {
                loaded_any_image = true;
                let v =
                    load_material_image(resources, img).unwrap_or_else(|| white_fallback.clone());
                (v, 0.0_f32)
            } else {
                (white_fallback.clone(), 1.0_f32)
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
            };
            let slice = resources.uniform_pool_mut().alloc(bytes_of(&card_u));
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
        {
            let graph = &mut resources.scene3d_mut().graph;
            graph.reset();
            let out_tex = graph.import_texture("Spatial2d Output", true);
            let depth_id = graph.create_transient(
                "Spatial2d Depth32Float",
                TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    sample_count: 1,
                },
            );
            graph.add_pass("Spatial2d Opaque Depth Pass", PassKind::Render3d, |b| {
                b.write_color(out_tex, Some(wgpu::Color::TRANSPARENT));
                b.write_depth(depth_id, Some(1.0));
            });
            if has_wboit {
                let accum_id = graph.create_transient(
                    "WBOIT Accum Rgba16Float",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_ACCUM_FORMAT,
                        sample_count: 1,
                    },
                );
                let reveal_id = graph.create_transient(
                    "WBOIT Reveal R8Unorm",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: WBOIT_REVEAL_FORMAT,
                        sample_count: 1,
                    },
                );
                graph.add_pass("Spatial2d WBOIT Accum Pass", PassKind::Render3d, |b| {
                    b.write_color(accum_id, Some(wgpu::Color::TRANSPARENT));
                    b.write_color(
                        reveal_id,
                        Some(wgpu::Color {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: 1.0,
                        }),
                    );
                });
                graph.add_pass("Spatial2d WBOIT Resolve Pass", PassKind::Composite, |b| {
                    b.read(accum_id);
                    b.read(reveal_id);
                    b.write_color(out_tex, None);
                });
            }
            let _schedule = graph
                .compile()
                .expect("BUG: Spatial2d RenderGraph is acyclic");
        }

        let resolved = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);

        // Step 4: Opaque / Z-writing Projective 2D Cards Pass (`Depth32Float`).
        let depth_store = if has_wboit {
            wgpu::StoreOp::Store
        } else {
            wgpu::StoreOp::Discard
        };
        let depth_view = {
            let s3d = resources.scene3d_mut();
            let frame = s3d.current_frame();
            Scene3dResources::ensure_attachment(
                &mut s3d.depth_attachment,
                device,
                "FLUI Spatial2d Depth Attachment",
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
        let ts_opaque = resources
            .pass_profiler_mut()
            .pass_writes("Spatial2d Opaque Depth Pass");

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Spatial2d Opaque Depth Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: resolved.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: depth_store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: ts_opaque,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            for (double_sided, bg) in &opaque_cards {
                pass.set_pipeline(if *double_sided {
                    &pipes_3d.card_opaque_twosided
                } else {
                    &pipes_3d.card_opaque_cull
                });
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..6, 0..1);
            }
        }

        // Step 5: Weighted Blended OIT Accumulation + Resolve Passes.
        if has_wboit {
            let (accum_view, reveal_view) = {
                let s3d = resources.scene3d_mut();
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
                (av, rv)
            };

            let ts_accum = resources
                .pass_profiler_mut()
                .pass_writes("Spatial2d WBOIT Accum Pass");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI Spatial2d WBOIT Accum Pass"),
                    color_attachments: &[
                        Some(wgpu::RenderPassColorAttachment {
                            view: &accum_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                        Some(wgpu::RenderPassColorAttachment {
                            view: &reveal_view,
                            resolve_target: None,
                            depth_slice: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 1.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        }),
                    ],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth_view,
                        depth_ops: Some(wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Discard,
                        }),
                        stencil_ops: None,
                    }),
                    timestamp_writes: ts_accum,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                for (double_sided, bg) in &wboit_cards {
                    pass.set_pipeline(if *double_sided {
                        &pipes_3d.card_wboit_twosided
                    } else {
                        &pipes_3d.card_wboit_cull
                    });
                    pass.set_bind_group(0, bg, &[]);
                    pass.draw(0..6, 0..1);
                }
            }

            let resolve_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("FLUI WBOIT Resolve BG"),
                layout: &pipes_3d.wboit_resolve_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&accum_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&reveal_view),
                    },
                ],
            });
            let ts_res = resources
                .pass_profiler_mut()
                .pass_writes("Spatial2d WBOIT Resolve Pass");
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("FLUI Spatial2d WBOIT Resolve Pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: resolved.view(),
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: ts_res,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&pipes_3d.wboit_resolve_pipeline);
                pass.set_bind_group(0, &resolve_bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }

        opaque_cards.clear();
        wboit_cards.clear();
        {
            let s3d = resources.scene3d_mut();
            s3d.opaque_cards = opaque_cards;
            s3d.wboit_cards = wboit_cards;
        }
        Ok(resolved)
    }
}
