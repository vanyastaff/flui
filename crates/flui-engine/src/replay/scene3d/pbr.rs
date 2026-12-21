//! `3D-in-2D` Cook-Torrance GGX PBR + directional PCF shadow-map execution
//! with instanced batches and WBOIT translucency, scheduled through
//! `RenderGraph`.

use std::{num::NonZeroU64, sync::Arc};

use bytemuck::bytes_of;
use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{
    DirectionalLight3d, MeshInstance3d, PbrMaterial, Scene3d, SurfaceContent,
};
use smallvec::SmallVec;

use crate::{
    error::Result,
    graph::{CompiledPass, PassKind, TransientTextureDesc},
    replay::GpuReplay,
    replay::pipeline_set::PipelineSet,
    resources::GpuResources,
};

use super::{
    DEPTH_FORMAT, IsolatedSurface, PreparedScene3d, SHADOW_MAP_SIZE, SpatialViewport,
    WBOIT_ACCUM_FORMAT, WBOIT_REVEAL_FORMAT,
    batches::BatchKey,
    bindings::{GroupLayouts, MaterialBinding},
    frame_data::FrameData,
    kept::{ResolvedImage, SceneImageKey},
    load_material_color_image, load_material_image,
    recording::{
        ColorTarget, DepthTarget, MeshBatch, PbrPass, Scene3dPass, ShadowBatch, ShadowPass,
        TimestampSlots, WboitAccumPass, WboitResolvePass,
    },
    resources::{AttachmentKey, MaterialViews, Scene3dResources},
    uniforms::{MESH_INSTANCE_SIZE, MeshInstance, SCENE_UNIFORMS_STRIDE, Scene3dUniforms},
};

impl GpuReplay {
    /// Rasterizes the scene's live surfaces and prepares its passes into a
    /// recording, which the caller encodes here or hands to the encode worker
    /// (ADR-0432). The live surfaces go to `Scene3dResources::held_live`.
    ///
    /// A scene whose image the drawing slot keeps prepares nothing and hands
    /// out that image; one rendered under a key the slot's previous walking
    /// frame rendered too renders into an image its cache admits (ADR-0473 §2).
    pub(super) fn prepare_scene3d(
        &mut self,
        scene: &Arc<Scene3d>,
        live_surfaces: &mut [Option<IsolatedSurface>],
        instance_surfaces: &[Option<u16>],
        viewport: SpatialViewport,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> Result<PreparedScene3d> {
        let key = SceneImageKey::of(scene, viewport, ctx.surface_format, self.output_headroom);
        if let Some(key) = &key
            && let Some(view) = ctx
                .replay_resources
                .scene_images_mut()
                .drawing_mut()
                .look_up(key, scene)
        {
            return Ok(PreparedScene3d {
                resolved: ResolvedImage::Kept(view),
                recording: None,
            });
        }
        let (vp_w, vp_h) = viewport.px;
        let logical_size = viewport.logical;
        let clear = scene.clear_color().to_rgba_f32_array();
        let [cr, cg, cb] = if ctx.surface_format.has_srgb_suffix() {
            [
                flui_painting::styling::srgb_to_linear(clear[0].clamp(0.0, 1.0)),
                flui_painting::styling::srgb_to_linear(clear[1].clamp(0.0, 1.0)),
                flui_painting::styling::srgb_to_linear(clear[2].clamp(0.0, 1.0)),
            ]
        } else {
            [clear[0], clear[1], clear[2]]
        };
        let clear_wgpu = wgpu::Color {
            r: f64::from(cr * clear[3]),
            g: f64::from(cg * clear[3]),
            b: f64::from(cb * clear[3]),
            a: f64::from(clear[3]),
        };

        // Step 1: Rasterize deduplicated live 2D `DisplayList` material textures.
        let mut live_textures =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().live_textures);
        live_textures.clear();
        for slot in live_surfaces.iter_mut() {
            if let Some(sub) = slot.take() {
                match self.rasterize_isolated_surface(sub, segment_pool.as_deref_mut(), ctx) {
                    Ok(tex) => live_textures.push(Some(tex)),
                    Err(err) => {
                        let pool = ctx.resources.layer_texture_pool_mut();
                        for held in live_textures.drain(..).flatten() {
                            pool.release(held);
                        }
                        ctx.replay_resources.scene3d_mut().live_textures = live_textures;
                        return Err(err);
                    }
                }
            } else {
                live_textures.push(None);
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
            for held in live_textures.drain(..).flatten() {
                pool.release(held);
            }
            replay_resources.scene3d_mut().live_textures = live_textures;
            let fallback_out =
                resources
                    .layer_texture_pool_mut()
                    .acquire(vp_w, vp_h, surface_format);
            let _clear_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("FLUI Scene3d Downlevel Clear"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: fallback_out.view(),
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_wgpu),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            return Ok(PreparedScene3d {
                resolved: ResolvedImage::Pooled(fallback_out),
                recording: None,
            });
        };

        // Instances past what one region of the frame buffer holds are not
        // drawn; every device holds hundreds of thousands.
        let max_instances = usize::try_from(
            FrameData::max_region(device).saturating_sub(SCENE_UNIFORMS_STRIDE)
                / MESH_INSTANCE_SIZE,
        )
        .unwrap_or(usize::MAX);
        let instances = &scene.instances()[..scene.instances().len().min(max_instances)];
        // Whether the recording draws every instance with every texture its
        // material names: only such an image may be kept.
        let mut complete = instances.len() == scene.instances().len();
        let has_translucent = instances.iter().any(|inst| is_translucent(&inst.material));
        // Translucent instances draw at 4x only where the WBOIT targets
        // multisample too; otherwise the whole scene draws at 1x.
        let msaa_set = pipes_3d
            .pbr_msaa4
            .as_ref()
            .filter(|set| scene.msaa_samples() >= 4 && (!has_translucent || set.wboit.is_some()));
        let samples = if msaa_set.is_some() { 4 } else { 1 };
        let pbr_set = msaa_set.unwrap_or(&pipes_3d.pbr_1x);
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };

        // Step 2: Declare and compile the 3D pass DAG in `RenderGraph`
        // (`Shadow` -> `PBR` -> `WBOIT Accum` -> `WBOIT Resolve`).
        // Only the first 4 lights are uploaded to `SceneUniforms`; scanning past
        // index 3 would encode a 1024x1024 shadow pass that no light samples.
        let shadow_light = scene
            .lights()
            .iter()
            .take(4)
            .enumerate()
            .find(|(_, l)| l.casts_shadows && l.intensity > 0.0);
        let has_shadow = shadow_light.is_some() && !instances.is_empty();

        let (shadow_pass_id, pbr_pass_id, accum_pass_id, resolve_pass_id, scheduled_passes) = {
            let graph = &mut replay_resources.scene3d_mut().graph;
            graph.reset();
            let out_tex = graph.import_texture("Scene3d Resolved Output", true);
            let mut live_graph_ids = SmallVec::<[_; 4]>::new();
            for lt in live_textures.iter().flatten() {
                let _ = lt;
                live_graph_ids.push(graph.import_texture("Live 2D Material Surface", false));
            }
            let mut shadow_pass_id = None;
            let shadow_id = has_shadow.then(|| {
                let sid = graph.create_transient(
                    "Directional Shadow Map",
                    TransientTextureDesc {
                        width: SHADOW_MAP_SIZE,
                        height: SHADOW_MAP_SIZE,
                        format: DEPTH_FORMAT,
                        sample_count: 1,
                    },
                );
                let pid = graph.add_pass("Scene3d Shadow Pass", PassKind::Render3d, |b| {
                    b.write_depth(sid, Some(1.0));
                });
                shadow_pass_id = Some(pid);
                sid
            });
            let depth_id = graph.create_transient(
                "Scene3d Depth",
                TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format: DEPTH_FORMAT,
                    sample_count: samples,
                },
            );
            let pbr_pass_id = if samples == 4 {
                let msaa_id = graph.create_transient(
                    "Scene3d MSAA 4x Color",
                    TransientTextureDesc {
                        width: vp_w,
                        height: vp_h,
                        format: surface_format,
                        sample_count: 4,
                    },
                );
                graph.add_pass("Scene3d PBR MSAA Pass", PassKind::Render3d, |b| {
                    for &gid in &live_graph_ids {
                        b.read(gid);
                    }
                    if let Some(sid) = shadow_id {
                        b.read(sid);
                    }
                    b.write_msaa_color(msaa_id, out_tex, Some(clear_wgpu));
                    b.write_depth(depth_id, Some(1.0));
                })
            } else {
                graph.add_pass("Scene3d PBR 1x Pass", PassKind::Render3d, |b| {
                    for &gid in &live_graph_ids {
                        b.read(gid);
                    }
                    if let Some(sid) = shadow_id {
                        b.read(sid);
                    }
                    b.write_color(out_tex, Some(clear_wgpu));
                    b.write_depth(depth_id, Some(1.0));
                })
            };
            let (mut accum_pass_id, mut resolve_pass_id) = (None, None);
            if has_translucent {
                let wboit_desc = |format, sample_count| TransientTextureDesc {
                    width: vp_w,
                    height: vp_h,
                    format,
                    sample_count,
                };
                let accum = graph
                    .create_transient("Scene3d WBOIT Accum", wboit_desc(WBOIT_ACCUM_FORMAT, 1));
                let reveal = graph
                    .create_transient("Scene3d WBOIT Reveal", wboit_desc(WBOIT_REVEAL_FORMAT, 1));
                let msaa_targets = (samples == 4).then(|| {
                    (
                        graph.create_transient(
                            "Scene3d WBOIT Accum 4x",
                            wboit_desc(WBOIT_ACCUM_FORMAT, 4),
                        ),
                        graph.create_transient(
                            "Scene3d WBOIT Reveal 4x",
                            wboit_desc(WBOIT_REVEAL_FORMAT, 4),
                        ),
                    )
                });
                accum_pass_id = Some(graph.add_pass(
                    "Scene3d WBOIT Accum Pass",
                    PassKind::Render3d,
                    |b| {
                        for &gid in &live_graph_ids {
                            b.read(gid);
                        }
                        if let Some(sid) = shadow_id {
                            b.read(sid);
                        }
                        if let Some((accum_msaa, reveal_msaa)) = msaa_targets {
                            b.write_msaa_color(accum_msaa, accum, Some(wgpu::Color::TRANSPARENT));
                            b.write_msaa_color(reveal_msaa, reveal, Some(wgpu::Color::WHITE));
                        } else {
                            b.write_color(accum, Some(wgpu::Color::TRANSPARENT));
                            b.write_color(reveal, Some(wgpu::Color::WHITE));
                        }
                        // The opaque batches' depth, tested and not written.
                        b.write_depth(depth_id, None);
                    },
                ));
                resolve_pass_id =
                    Some(
                        graph.add_pass("Scene3d WBOIT Resolve Pass", PassKind::Composite, |b| {
                            b.read(accum);
                            b.read(reveal);
                            b.write_color(out_tex, None);
                        }),
                    );
            }
            let schedule = graph
                .compile()
                .expect("BUG: Scene3d RenderGraph is acyclic");
            let passes: SmallVec<[CompiledPass; 4]> = schedule.passes.iter().cloned().collect();
            (
                shadow_pass_id,
                pbr_pass_id,
                accum_pass_id,
                resolve_pass_id,
                passes,
            )
        };

        // Step 3: Ensure all mesh buffers, material textures, and mipmaps are resident.
        let mut mat_views = std::mem::take(&mut replay_resources.scene3d_mut().mat_views);
        mat_views.clear();
        for (idx, inst) in instances.iter().enumerate() {
            let (base_view, base_range, is_live_premul) = match &inst.material.base_color_texture {
                Some(SurfaceContent::Image(img)) => {
                    let loaded = load_material_color_image(resources, img);
                    complete &= loaded.is_some();
                    match loaded {
                        Some((view, range)) => (Some(view), range, false),
                        None => (None, None, false),
                    }
                }
                Some(SurfaceContent::Picture { .. } | SurfaceContent::Layer(_)) => (
                    instance_surfaces
                        .get(idx)
                        .and_then(|&slot| slot)
                        .and_then(|s_idx| live_textures.get(usize::from(s_idx)))
                        .and_then(Option::as_ref)
                        .map(|t| t.view().clone()),
                    None,
                    true,
                ),
                None | Some(_) => (None, None, false),
            };
            let mr_view = inst
                .material
                .metallic_roughness_texture
                .as_ref()
                .and_then(|img| load_material_image(resources, img));
            let nrm_view = inst
                .material
                .normal_texture
                .as_ref()
                .and_then(|img| load_material_image(resources, img));
            complete &= inst.material.metallic_roughness_texture.is_none() || mr_view.is_some();
            complete &= inst.material.normal_texture.is_none() || nrm_view.is_some();
            mat_views.push(MaterialViews {
                base: base_view,
                base_range,
                is_live_premul,
                metallic_roughness: mr_view,
                normal: nrm_view,
            });
        }
        // The mipmaps go into the replaying thread's encoder, which the GPU
        // runs before the recording wherever it is encoded (ADR-0432).
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);

        for inst in instances {
            replay_resources
                .scene3d_mut()
                .ensure_mesh(device, &inst.mesh);
        }

        let (white_fallback, mr_fallback, nrm_fallback, dummy_shadow_view, dfg_view) = {
            let fb = replay_resources
                .scene3d_mut()
                .ensure_fallbacks(device, queue);
            (
                fb.white_view.clone(),
                fb.default_mr_view.clone(),
                fb.flat_normal_view.clone(),
                fb.dummy_shadow_view.clone(),
                fb.dfg_view.clone(),
            )
        };
        let shadow_view_for_scene = if has_shadow {
            replay_resources.scene3d_mut().ensure_shadow_map(device)
        } else {
            dummy_shadow_view
        };

        let light_vp = shadow_light.map_or_else(Matrix4::identity, |(_, l)| {
            compute_directional_shadow_vp(scene, l)
        });

        // Step 4: The scene uniforms.
        let vp_mat = scene.camera().view_projection_matrix(aspect);
        let eye = scene.camera().eye;
        let mut light_dirs = [[0.0_f32; 4]; 4];
        let mut light_colors = [[0.0_f32; 4]; 4];
        let active_lights = scene.lights().len().min(4);
        for (i, l) in scene.lights().iter().take(4).enumerate() {
            let [dx, dy, dz] = l.direction;
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
            let uses_shadow = if shadow_light.is_some_and(|(si, _)| si == i) {
                1.0
            } else {
                0.0
            };
            light_dirs[i] = [-dx / len, -dy / len, -dz / len, uses_shadow];
            light_colors[i] = [
                l.color[0] * l.intensity,
                l.color[1] * l.intensity,
                l.color[2] * l.intensity,
                0.0,
            ];
        }
        let output_mode = if surface_format == wgpu::TextureFormat::Rgba16Float {
            2.0
        } else if surface_format.has_srgb_suffix() {
            1.0
        } else {
            0.0
        };
        let (punctual, punctual_count) =
            super::lighting::punctual_uniforms(scene.punctual_lights());
        #[expect(
            clippy::cast_possible_truncation,
            reason = "camera eye uploaded as f32"
        )]
        let scene_u = Scene3dUniforms {
            view_proj: vp_mat.to_cols_array_f32(),
            light_view_proj: light_vp.to_cols_array_f32(),
            camera_pos: [eye[0] as f32, eye[1] as f32, eye[2] as f32, output_mode],
            counts: [
                u32::from(has_shadow),
                u32::try_from(active_lights).expect("BUG: at most four directional lights"),
                punctual_count,
                0,
            ],
            radiance_sh: super::lighting::radiance_uniforms(scene.environment()),
            light_dirs,
            light_colors,
            punctual,
            headroom: [self.output_headroom, 0.0, 0.0, 0.0],
        };
        // Step 5: Batch the instances and write the scene's region of the
        // frame buffer: its uniforms, then its instances in batch order.
        let sdr_range = resources.texture_cache().sdr_range().clone();
        let mut recording = replay_resources
            .scene3d_mut()
            .spare_recordings
            .pop()
            .unwrap_or_default();
        recording.clear();
        let s3d = replay_resources.scene3d_mut();
        let frame = s3d.current_frame();
        let mut batcher = std::mem::take(&mut s3d.batcher);
        batcher.clear();
        for (inst, views) in instances.iter().zip(&mat_views) {
            if !s3d.has_mesh(&inst.mesh.id()) {
                complete = false;
                batcher.skip();
                continue;
            }
            let material = batcher.material(MaterialBinding {
                base: views.base.clone().unwrap_or_else(|| white_fallback.clone()),
                range: views
                    .base_range
                    .clone()
                    .unwrap_or_else(|| sdr_range.clone()),
                metallic_roughness: views
                    .metallic_roughness
                    .clone()
                    .unwrap_or_else(|| mr_fallback.clone()),
                normal: views.normal.clone().unwrap_or_else(|| nrm_fallback.clone()),
            });
            let translucent = is_translucent(&inst.material);
            batcher.push(BatchKey {
                mesh: inst.mesh.id(),
                translucent,
                material,
                double_sided: inst.material.double_sided && !translucent,
            });
        }
        let placed = batcher.arrange();
        let mut region = std::mem::take(&mut s3d.region_bytes);
        region.clear();
        region.extend_from_slice(bytes_of(&scene_u));
        region.resize(
            region_index(SCENE_UNIFORMS_STRIDE + u64::from(placed) * MESH_INSTANCE_SIZE),
            0,
        );
        for (idx, (inst, views)) in instances.iter().zip(&mat_views).enumerate() {
            let Some(position) = batcher.place(idx) else {
                continue;
            };
            let at = region_index(SCENE_UNIFORMS_STRIDE + u64::from(position) * MESH_INSTANCE_SIZE);
            let surface_samples_linear = ctx.surface_format.has_srgb_suffix()
                || matches!(ctx.surface_format, wgpu::TextureFormat::Rgba16Float);
            region[at..at + std::mem::size_of::<MeshInstance>()].copy_from_slice(bytes_of(
                &mesh_instance(inst, views, surface_samples_linear),
            ));
        }
        let written = s3d.frame_data.write(device, queue, &region);
        recording.scene_offset = u32::try_from(written.offset)
            .expect("BUG: the frame buffer is at most u32::MAX bytes, so a region offset fits");
        recording.instance_offset = written.offset + SCENE_UNIFORMS_STRIDE;

        // Step 6: Take the bind groups from the cache and fill the batches.
        let layouts = GroupLayouts {
            shadow: &pipes_3d.shadow_bgl,
            scene: &pipes_3d.pbr_scene_bgl,
            material: &pipes_3d.pbr_material_bgl,
            wboit_resolve: &pipes_3d.wboit_resolve_bgl,
            shadow_sampler: &s3d.shadow_sampler,
            material_sampler: &s3d.linear_repeat_sampler,
            dfg_sampler: &s3d.clamp_linear_sampler,
        };
        if has_shadow {
            recording.shadow_group =
                Some(s3d.bind_groups.shadow(device, &layouts, &written.buffer));
        }
        recording.scene_group = Some(s3d.bind_groups.scene(
            device,
            &layouts,
            &written.buffer,
            &shadow_view_for_scene,
            &dfg_view,
        ));
        for material in batcher.materials() {
            recording
                .material_groups
                .push(s3d.bind_groups.material(device, &layouts, material, frame));
        }
        let mut shadow_mesh: Option<NonZeroU64> = None;
        for (key, positions) in batcher.batches() {
            let mesh_buffers = || {
                s3d.mesh_buffers(&key.mesh)
                    .expect("BUG: a batched mesh was resident when it was batched")
            };
            if has_shadow {
                // A mesh's batches are adjacent, so its instances form one run.
                if shadow_mesh == Some(key.mesh) {
                    if let Some(last) = recording.shadow_batches.last_mut() {
                        last.instances.end = positions.end;
                    }
                } else {
                    recording.shadow_batches.push(ShadowBatch {
                        mesh: mesh_buffers(),
                        instances: positions.clone(),
                    });
                    shadow_mesh = Some(key.mesh);
                }
            }
            let batch = MeshBatch {
                mesh: mesh_buffers(),
                material: key.material,
                double_sided: key.double_sided,
                instances: positions,
            };
            if key.translucent {
                recording.translucent_batches.push(batch);
            } else {
                recording.opaque_batches.push(batch);
            }
        }
        recording.frame_buffer = Some(written.buffer);
        s3d.batcher = batcher;
        s3d.region_bytes = region;

        // Step 7: The attachments, then the passes in the compiled schedule's order.
        let admitted = key.filter(|_| complete).and_then(|key| {
            replay_resources
                .scene_images_mut()
                .drawing_mut()
                .rendered(device, key, scene)
        });
        let resolved = match admitted {
            Some(view) => ResolvedImage::Kept(view),
            None => ResolvedImage::Pooled(resources.layer_texture_pool_mut().acquire(
                vp_w,
                vp_h,
                surface_format,
            )),
        };
        let (depth_view, msaa_view, wboit_views) = {
            let s3d = replay_resources.scene3d_mut();
            let frame = s3d.current_frame();
            let attachment = |slot: &mut super::resources::AttachmentCache,
                              label: &'static str,
                              format: wgpu::TextureFormat,
                              samples: u32,
                              bindable: bool| {
                Scene3dResources::ensure_attachment(
                    slot,
                    device,
                    label,
                    AttachmentKey {
                        width: vp_w,
                        height: vp_h,
                        format,
                        samples,
                    },
                    bindable,
                    frame,
                )
                .clone()
            };
            let depth_view = attachment(
                &mut s3d.depth_attachment,
                "FLUI Scene3d Depth Attachment",
                DEPTH_FORMAT,
                samples,
                false,
            );
            let msaa_view = (samples == 4).then(|| {
                attachment(
                    &mut s3d.msaa_color,
                    "FLUI Scene3d MSAA 4x Attachment",
                    surface_format,
                    4,
                    false,
                )
            });
            let wboit_views = has_translucent.then(|| {
                let accum = attachment(
                    &mut s3d.wboit_accum,
                    "FLUI WBOIT Accum Attachment",
                    WBOIT_ACCUM_FORMAT,
                    1,
                    true,
                );
                let reveal = attachment(
                    &mut s3d.wboit_reveal,
                    "FLUI WBOIT Reveal Attachment",
                    WBOIT_REVEAL_FORMAT,
                    1,
                    true,
                );
                let msaa = (samples == 4).then(|| {
                    (
                        attachment(
                            &mut s3d.wboit_accum_msaa,
                            "FLUI WBOIT Accum 4x Attachment",
                            WBOIT_ACCUM_FORMAT,
                            4,
                            false,
                        ),
                        attachment(
                            &mut s3d.wboit_reveal_msaa,
                            "FLUI WBOIT Reveal 4x Attachment",
                            WBOIT_REVEAL_FORMAT,
                            4,
                            false,
                        ),
                    )
                });
                let layouts = GroupLayouts {
                    shadow: &pipes_3d.shadow_bgl,
                    scene: &pipes_3d.pbr_scene_bgl,
                    material: &pipes_3d.pbr_material_bgl,
                    wboit_resolve: &pipes_3d.wboit_resolve_bgl,
                    shadow_sampler: &s3d.shadow_sampler,
                    material_sampler: &s3d.linear_repeat_sampler,
                    dfg_sampler: &s3d.clamp_linear_sampler,
                };
                let group = s3d
                    .bind_groups
                    .wboit_resolve(device, &layouts, &accum, &reveal);
                WboitViews {
                    accum,
                    reveal,
                    msaa,
                    group,
                }
            });
            (depth_view, msaa_view, wboit_views)
        };

        for compiled_pass in &scheduled_passes {
            let timestamps = TimestampSlots::from_writes(
                resources.pass_scopes_mut().pass_writes(compiled_pass.label),
            );
            let depth_target = || {
                let decl = compiled_pass
                    .depth_attachment
                    .expect("BUG: a scene's 3D pass declares a depth attachment");
                wgpu::Operations {
                    load: decl.load,
                    store: decl.store,
                }
            };
            let color_ops = |index: usize| {
                let decl = compiled_pass.color_attachments[index];
                wgpu::Operations {
                    load: decl.load,
                    store: decl.store,
                }
            };
            if Some(compiled_pass.id) == shadow_pass_id {
                recording.passes.push(Scene3dPass::Shadow(ShadowPass {
                    label: compiled_pass.label,
                    depth: DepthTarget {
                        view: shadow_view_for_scene.clone(),
                        ops: depth_target(),
                    },
                    pipeline: pipes_3d.shadow_pipeline.clone(),
                    timestamps,
                }));
            } else if compiled_pass.id == pbr_pass_id {
                let (view, resolve) = match &msaa_view {
                    Some(msaa) => (msaa.clone(), Some(resolved.view().clone())),
                    None => (resolved.view().clone(), None),
                };
                recording.passes.push(Scene3dPass::Pbr(Box::new(PbrPass {
                    label: compiled_pass.label,
                    color: ColorTarget {
                        view,
                        resolve,
                        ops: color_ops(0),
                    },
                    depth: DepthTarget {
                        view: depth_view.clone(),
                        ops: depth_target(),
                    },
                    cull: pbr_set.cull.clone(),
                    twosided: pbr_set.twosided.clone(),
                    timestamps,
                })));
            } else if Some(compiled_pass.id) == accum_pass_id {
                let views = wboit_views
                    .as_ref()
                    .expect("BUG: the WBOIT views exist when the accum pass does");
                let target = |single: &wgpu::TextureView,
                              multi: Option<&wgpu::TextureView>,
                              ops| match multi {
                    Some(multi) => ColorTarget {
                        view: multi.clone(),
                        resolve: Some(single.clone()),
                        ops,
                    },
                    None => ColorTarget {
                        view: single.clone(),
                        resolve: None,
                        ops,
                    },
                };
                recording
                    .passes
                    .push(Scene3dPass::WboitAccum(Box::new(WboitAccumPass {
                        label: compiled_pass.label,
                        accum: target(
                            &views.accum,
                            views.msaa.as_ref().map(|(accum, _)| accum),
                            color_ops(0),
                        ),
                        reveal: target(
                            &views.reveal,
                            views.msaa.as_ref().map(|(_, reveal)| reveal),
                            color_ops(1),
                        ),
                        depth: DepthTarget {
                            view: depth_view.clone(),
                            ops: depth_target(),
                        },
                        pipeline: pbr_set.wboit.clone().expect(
                            "BUG: a scene with translucent instances draws at a sample count with a WBOIT pipeline",
                        ),
                        timestamps,
                    })));
            } else if Some(compiled_pass.id) == resolve_pass_id {
                let views = wboit_views
                    .as_ref()
                    .expect("BUG: the WBOIT views exist when the resolve pass does");
                recording
                    .passes
                    .push(Scene3dPass::WboitResolve(Box::new(WboitResolvePass {
                        label: compiled_pass.label,
                        color: ColorTarget {
                            view: resolved.view().clone(),
                            resolve: None,
                            ops: color_ops(0),
                        },
                        pipeline: pipes_3d.wboit_resolve_pipeline.clone(),
                        group: views.group.clone(),
                        timestamps,
                    })));
            }
        }

        mat_views.clear();
        {
            // The live surfaces stay out of the pool until the recording that
            // samples them is ordered in the frame (ADR-0432).
            let s3d = replay_resources.scene3d_mut();
            s3d.held_live.extend(live_textures.drain(..).flatten());
            s3d.mat_views = mat_views;
            s3d.live_textures = live_textures;
        }
        #[cfg(all(test, feature = "testing"))]
        {
            replay_resources.scene3d_mut().passes_prepared += recording.passes.len() as u64;
        }
        Ok(PreparedScene3d {
            resolved,
            recording: Some(recording),
        })
    }
}

/// The WBOIT targets of a scene with translucent instances: the
/// single-sampled targets the resolve pass reads, the 4x targets that
/// resolve into them in a multisampled scene, and the resolve group.
struct WboitViews {
    accum: wgpu::TextureView,
    reveal: wgpu::TextureView,
    msaa: Option<(wgpu::TextureView, wgpu::TextureView)>,
    group: wgpu::BindGroup,
}

/// Whether an instance of `material` composites through WBOIT: it blends,
/// or its base colour is not opaque.
fn is_translucent(material: &PbrMaterial) -> bool {
    material.alpha_blend || material.base_color[3] < 0.999
}

/// A byte position in a region, which is bounded by `FrameData::max_region`.
fn region_index(bytes: u64) -> usize {
    usize::try_from(bytes).expect("BUG: a region is bounded by the buffer size limit")
}

/// The per-instance vertex data of `inst`, whose material resolved to `views`.
fn mesh_instance(
    inst: &MeshInstance3d,
    views: &MaterialViews,
    surface_samples_linear: bool,
) -> MeshInstance {
    let normal_cols = normal_matrix_cols(&inst.transform);
    let base_tex_mode = if views.is_live_premul {
        if surface_samples_linear { 3.0 } else { 2.0 }
    } else if views.base.is_some() {
        1.0
    } else {
        0.0
    };
    MeshInstance {
        model: inst.transform.to_cols_array_f32(),
        normal_col0: normal_cols[0],
        normal_col1: normal_cols[1],
        normal_col2: normal_cols[2],
        base_color: inst.material.base_color,
        pbr_params: [
            inst.material.metallic,
            inst.material.roughness,
            if views.normal.is_some() { 1.0 } else { 0.0 },
            base_tex_mode,
        ],
        emissive: [
            inst.material.emissive[0],
            inst.material.emissive[1],
            inst.material.emissive[2],
            if views.metallic_roughness.is_some() {
                1.0
            } else {
                0.0
            },
        ],
    }
}

fn normal_matrix_cols(model: &Matrix4) -> [[f32; 4]; 3] {
    if let Some(inv) = model.try_inverse() {
        let t = inv.transpose().to_cols_array_f32();
        [
            [t[0], t[1], t[2], 0.0],
            [t[4], t[5], t[6], 0.0],
            [t[8], t[9], t[10], 0.0],
        ]
    } else {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ]
    }
}

fn compute_directional_shadow_vp(scene: &Scene3d, light: &DirectionalLight3d) -> Matrix4 {
    let mut bmin = [f64::INFINITY; 3];
    let mut bmax = [f64::NEG_INFINITY; 3];
    for inst in scene.instances() {
        let (lmin, lmax) = inst.mesh.bounds();
        for &lx in &[lmin[0], lmax[0]] {
            for &ly in &[lmin[1], lmax[1]] {
                for &lz in &[lmin[2], lmax[2]] {
                    let w = inst.transform.transform_point3([
                        f64::from(lx),
                        f64::from(ly),
                        f64::from(lz),
                    ]);
                    for k in 0..3 {
                        bmin[k] = bmin[k].min(w[k]);
                        bmax[k] = bmax[k].max(w[k]);
                    }
                }
            }
        }
    }
    if !bmin[0].is_finite() {
        return Matrix4::identity();
    }
    let center = [
        f64::midpoint(bmin[0], bmax[0]),
        f64::midpoint(bmin[1], bmax[1]),
        f64::midpoint(bmin[2], bmax[2]),
    ];
    let dx = bmax[0] - bmin[0];
    let dy = bmax[1] - bmin[1];
    let dz = bmax[2] - bmin[2];
    let radius = (0.5 * (dx * dx + dy * dy + dz * dz).sqrt()).max(1.0);

    let [ldx, ldy, ldz] = [
        f64::from(light.direction[0]),
        f64::from(light.direction[1]),
        f64::from(light.direction[2]),
    ];
    let llen = (ldx * ldx + ldy * ldy + ldz * ldz).sqrt().max(1e-6);
    let dir = [ldx / llen, ldy / llen, ldz / llen];
    let eye = [
        center[0] - dir[0] * radius * 2.5,
        center[1] - dir[1] * radius * 2.5,
        center[2] - dir[2] * radius * 2.5,
    ];
    let up = if dir[1].abs() < 0.98 {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    let view = Matrix4::look_at_rh(eye, center, up);
    let proj =
        Matrix4::orthographic_rh(-radius, radius, -radius, radius, radius * 0.1, radius * 5.0);
    proj * view
}
