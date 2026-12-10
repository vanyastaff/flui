//! `3D-in-2D` Cook-Torrance GGX PBR + directional PCF shadow-map execution,
//! scheduled through `RenderGraph`.

use std::sync::Arc;

use bytemuck::bytes_of;
use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{DirectionalLight3d, Scene3d, SurfaceContent};
use smallvec::SmallVec;

use crate::{
    error::Result,
    graph::{CompiledPass, PassKind, TransientTextureDesc},
    pipelines::set::PipelineSet,
    replay::GpuReplay,
    resources::{GpuResources, uniform_pool::push_run_element},
};

use super::{
    DEPTH_FORMAT, IsolatedSurface, PreparedScene3d, SHADOW_MAP_SIZE, SpatialViewport,
    load_material_image,
    recording::{
        MaterialBinding, PbrDraw, PbrPass, PbrPipelines, Scene3dPass, ShadowDraw, ShadowPass,
        TimestampSlots,
    },
    resources::{AttachmentKey, MaterialViews, Scene3dResources},
    uniforms::{Instance3dUniforms, Scene3dUniforms, ShadowUniforms},
};

impl GpuReplay {
    /// Rasterizes the scene's live surfaces and prepares its passes into a
    /// recording, which the caller encodes here or hands to the encode worker
    /// (ADR-0432). The live surfaces go to `Scene3dResources::held_live`.
    pub(super) fn prepare_scene3d(
        &mut self,
        scene: &Scene3d,
        live_surfaces: &mut [Option<IsolatedSurface>],
        instance_surfaces: &[Option<u16>],
        viewport: SpatialViewport,
        mut segment_pool: Option<&mut crate::record::batches::SegmentPool>,
        ctx: &mut crate::replay::ReplayContext<'_>,
    ) -> Result<PreparedScene3d> {
        let (vp_w, vp_h) = viewport.px;
        let logical_size = viewport.logical;
        let clear = scene.clear_color().to_rgba_f32_array();
        let clear_wgpu = wgpu::Color {
            r: f64::from(clear[0] * clear[3]),
            g: f64::from(clear[1] * clear[3]),
            b: f64::from(clear[2] * clear[3]),
            a: f64::from(clear[3]),
        };

        // Step 1: Rasterize deduplicated live 2D `DisplayList` material textures.
        let mut live_textures = std::mem::take(&mut ctx.resources.scene3d_mut().live_textures);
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
                        ctx.resources.scene3d_mut().live_textures = live_textures;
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
            encoder,
            ..
        } = ctx;
        let device: &Arc<wgpu::Device> = device;
        let queue: &Arc<wgpu::Queue> = queue;
        let pipelines: &mut PipelineSet = pipelines;
        let resources: &mut GpuResources = resources;
        let encoder: &mut crate::frame::encoder::FrameEncoder = encoder;

        let Some(pipes_3d) = pipelines.ensure_scene3d(device) else {
            let pool = resources.layer_texture_pool_mut();
            for held in live_textures.drain(..).flatten() {
                pool.release(held);
            }
            resources.scene3d_mut().live_textures = live_textures;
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
                resolved: fallback_out,
                recording: None,
            });
        };

        let samples = if scene.msaa_samples() >= 4 && pipes_3d.pbr_msaa4.is_some() {
            4
        } else {
            1
        };
        let aspect = if logical_size.1 > 1e-4 {
            logical_size.0 / logical_size.1
        } else {
            f64::from(vp_w) / f64::from(vp_h)
        };

        // Step 2: Declare and compile the 3D pass DAG in `RenderGraph` (`Shadow` -> `PBR`).
        let shadow_light = scene
            .lights()
            .iter()
            .enumerate()
            .find(|(_, l)| l.casts_shadows && l.intensity > 0.0);
        let has_shadow = shadow_light.is_some() && !scene.instances().is_empty();

        let (shadow_pass_id, pbr_pass_id, scheduled_passes) = {
            let graph = &mut resources.scene3d_mut().graph;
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
            let schedule = graph
                .compile()
                .expect("BUG: Scene3d RenderGraph is acyclic");
            let passes: SmallVec<[CompiledPass; 2]> = schedule.passes.iter().cloned().collect();
            (shadow_pass_id, pbr_pass_id, passes)
        };

        // Step 3: Ensure all mesh buffers, material textures, and mipmaps are resident.
        let mut mat_views = std::mem::take(&mut resources.scene3d_mut().mat_views);
        mat_views.clear();
        for (idx, inst) in scene.instances().iter().enumerate() {
            let (base_view, is_live_premul) = match &inst.material.base_color_texture {
                Some(SurfaceContent::Image(img)) => (load_material_image(resources, img), false),
                Some(SurfaceContent::Picture { .. }) => (
                    instance_surfaces
                        .get(idx)
                        .and_then(|&slot| slot)
                        .and_then(|s_idx| live_textures.get(usize::from(s_idx)))
                        .and_then(Option::as_ref)
                        .map(|t| t.view().clone()),
                    true,
                ),
                None | Some(_) => (None, false),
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
            mat_views.push(MaterialViews {
                base: base_view,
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

        for inst in scene.instances() {
            resources.scene3d_mut().ensure_mesh(device, &inst.mesh);
        }

        let (white_fallback, mr_fallback, nrm_fallback, dummy_shadow_view) = {
            let fb = resources.scene3d_mut().ensure_fallbacks(device, queue);
            (
                fb.white_view.clone(),
                fb.default_mr_view.clone(),
                fb.flat_normal_view.clone(),
                fb.dummy_shadow_view.clone(),
            )
        };
        let shadow_view_for_scene = if has_shadow {
            resources.scene3d_mut().ensure_shadow_map(device)
        } else {
            dummy_shadow_view
        };

        let light_vp = shadow_light.map_or_else(Matrix4::identity, |(_, l)| {
            compute_directional_shadow_vp(scene, l)
        });

        let mut recording = resources
            .scene3d_mut()
            .spare_recordings
            .pop()
            .unwrap_or_default();
        recording.clear();
        // Each kind of uniform is written as one run: one queue write per
        // kind, where a write per instance costs wgpu a staging buffer each.
        let mut uniform_run = std::mem::take(&mut resources.scene3d_mut().uniform_run);
        uniform_run.clear();
        if has_shadow {
            for inst in scene.instances() {
                let u = ShadowUniforms {
                    light_view_proj: light_vp.to_cols_array_f32(),
                    model: inst.transform.to_cols_array_f32(),
                };
                let uniform_offset = push_run_element(&mut uniform_run, bytes_of(&u));
                if let Some(mesh) = resources.scene3d().mesh_buffers(&inst.mesh.id()) {
                    recording.shadow_draws.push(ShadowDraw {
                        mesh,
                        uniform_offset,
                    });
                }
            }
        }
        if !uniform_run.is_empty() {
            recording.shadow_uniforms = Some(resources.uniform_pool_mut().alloc(&uniform_run));
            uniform_run.clear();
        }

        // Step 4: Write the scene and per-instance PBR uniforms.
        let vp_mat = scene.camera().view_projection_matrix(aspect);
        let eye = scene.camera().eye;
        let env = scene.environment();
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
        } else if surface_format.is_srgb() {
            1.0
        } else {
            0.0
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "camera eye uploaded as f32"
        )]
        let scene_u = Scene3dUniforms {
            view_proj: vp_mat.to_cols_array_f32(),
            light_view_proj: light_vp.to_cols_array_f32(),
            camera_pos: [eye[0] as f32, eye[1] as f32, eye[2] as f32, output_mode],
            env_sky: [
                env.sky_color[0] * env.intensity,
                env.sky_color[1] * env.intensity,
                env.sky_color[2] * env.intensity,
                if has_shadow { 1.0 } else { 0.0 },
            ],
            env_ground: [
                env.ground_color[0] * env.intensity,
                env.ground_color[1] * env.intensity,
                env.ground_color[2] * env.intensity,
                active_lights as f32,
            ],
            light_dirs,
            light_colors,
        };
        let scene_uniforms = resources.uniform_pool_mut().alloc(bytes_of(&scene_u));

        let mut blend_order = std::mem::take(&mut resources.scene3d_mut().blend_order);
        blend_order.clear();
        for (idx, inst) in scene.instances().iter().enumerate() {
            let MaterialViews {
                base: ref base_v,
                is_live_premul,
                metallic_roughness: ref mr_v,
                normal: ref nrm_v,
            } = mat_views[idx];
            let normal_cols = normal_matrix_cols(&inst.transform);
            let base_tex_mode = if is_live_premul {
                2.0
            } else if base_v.is_some() {
                1.0
            } else {
                0.0
            };
            let inst_u = Instance3dUniforms {
                model: inst.transform.to_cols_array_f32(),
                normal_col0: normal_cols[0],
                normal_col1: normal_cols[1],
                normal_col2: normal_cols[2],
                base_color: inst.material.base_color,
                pbr_params: [
                    inst.material.metallic,
                    inst.material.roughness,
                    if nrm_v.is_some() { 1.0 } else { 0.0 },
                    base_tex_mode,
                ],
                emissive: [
                    inst.material.emissive[0],
                    inst.material.emissive[1],
                    inst.material.emissive[2],
                    if mr_v.is_some() { 1.0 } else { 0.0 },
                ],
            };
            let uniform_offset = push_run_element(&mut uniform_run, bytes_of(&inst_u));
            let Some(mesh) = resources.scene3d().mesh_buffers(&inst.mesh.id()) else {
                continue;
            };
            let binding = MaterialBinding {
                base: base_v.clone().unwrap_or_else(|| white_fallback.clone()),
                metallic_roughness: mr_v.clone().unwrap_or_else(|| mr_fallback.clone()),
                normal: nrm_v.clone().unwrap_or_else(|| nrm_fallback.clone()),
            };
            // Instances that bind the same views share a bind group.
            let next = recording.materials.len();
            let material = *recording
                .material_index
                .entry(binding.clone())
                .or_insert(next);
            if material == next {
                recording.materials.push(binding);
            }
            let draw = PbrDraw {
                mesh,
                double_sided: inst.material.double_sided,
                uniform_offset,
                material,
            };
            if inst.material.alpha_blend || inst.material.base_color[3] < 0.999 {
                let c = inst.transform.transform_point3([0.0, 0.0, 0.0]);
                let d2 =
                    (c[0] - eye[0]).powi(2) + (c[1] - eye[1]).powi(2) + (c[2] - eye[2]).powi(2);
                blend_order.push((d2, recording.blend_draws.len()));
                recording.blend_draws.push(draw);
            } else {
                recording.opaque_draws.push(draw);
            }
        }
        if !uniform_run.is_empty() {
            recording.instance_uniforms = Some(resources.uniform_pool_mut().alloc(&uniform_run));
            uniform_run.clear();
        }
        // Back to front: the permutation is applied in place, so the draws
        // keep their vector and its capacity.
        blend_order.sort_by(|a, b| b.0.total_cmp(&a.0));
        apply_blend_order(&blend_order, &mut recording.blend_draws);

        // Step 5: Fill the passes in the compiled schedule's order.
        let resolved = resources
            .layer_texture_pool_mut()
            .acquire(vp_w, vp_h, surface_format);
        let shadow_sampler = resources.scene3d().shadow_sampler.clone();
        let material_sampler = resources.scene3d().linear_repeat_sampler.clone();

        for compiled_pass in &scheduled_passes {
            if Some(compiled_pass.id) == shadow_pass_id {
                let depth_att = compiled_pass
                    .depth_attachment
                    .expect("BUG: shadow pass declares depth attachment");
                let timestamps = TimestampSlots::from_writes(
                    resources
                        .pass_profiler_mut()
                        .pass_writes(compiled_pass.label),
                );
                recording.passes.push(Scene3dPass::Shadow(ShadowPass {
                    label: compiled_pass.label,
                    depth: shadow_view_for_scene.clone(),
                    depth_ops: wgpu::Operations {
                        load: depth_att.load,
                        store: depth_att.store,
                    },
                    pipeline: pipes_3d.shadow_pipeline.clone(),
                    layout: pipes_3d.shadow_bgl.clone(),
                    timestamps,
                }));
            } else if compiled_pass.id == pbr_pass_id {
                let color_decl = compiled_pass.color_attachments[0];
                let depth_decl = compiled_pass
                    .depth_attachment
                    .expect("BUG: PBR pass declares depth attachment");
                let timestamps = TimestampSlots::from_writes(
                    resources
                        .pass_profiler_mut()
                        .pass_writes(compiled_pass.label),
                );
                let s3d = resources.scene3d_mut();
                let frame = s3d.current_frame();
                let depth_view = Scene3dResources::ensure_attachment(
                    &mut s3d.depth_attachment,
                    device,
                    "FLUI Scene3d Depth Attachment",
                    AttachmentKey {
                        width: vp_w,
                        height: vp_h,
                        format: DEPTH_FORMAT,
                        samples,
                    },
                    false,
                    frame,
                )
                .clone();
                let msaa_view = color_decl.resolve_target.map(|_| {
                    Scene3dResources::ensure_attachment(
                        &mut s3d.msaa_color,
                        device,
                        "FLUI Scene3d MSAA 4x Attachment",
                        AttachmentKey {
                            width: vp_w,
                            height: vp_h,
                            format: surface_format,
                            samples: 4,
                        },
                        false,
                        frame,
                    )
                    .clone()
                });
                let (color, resolve) = match msaa_view {
                    Some(msaa) => (msaa, Some(resolved.view().clone())),
                    None => (resolved.view().clone(), None),
                };
                let pipelines = match pipes_3d.pbr_msaa4.as_ref().filter(|_| samples == 4) {
                    Some(msaa) => PbrPipelines {
                        cull: msaa.cull.clone(),
                        twosided: msaa.twosided.clone(),
                        blend: msaa.blend.clone(),
                    },
                    None => PbrPipelines {
                        cull: pipes_3d.pbr_1x_cull.clone(),
                        twosided: pipes_3d.pbr_1x_twosided.clone(),
                        blend: pipes_3d.pbr_1x_blend.clone(),
                    },
                };
                recording.passes.push(Scene3dPass::Pbr(Box::new(PbrPass {
                    label: compiled_pass.label,
                    color,
                    resolve,
                    color_ops: wgpu::Operations {
                        load: color_decl.load,
                        store: color_decl.store,
                    },
                    depth: depth_view,
                    depth_ops: wgpu::Operations {
                        load: depth_decl.load,
                        store: depth_decl.store,
                    },
                    pipelines,
                    scene_layout: pipes_3d.pbr_scene_bgl.clone(),
                    scene_uniforms: scene_uniforms.clone(),
                    shadow_view: shadow_view_for_scene.clone(),
                    shadow_sampler: shadow_sampler.clone(),
                    instance_layout: pipes_3d.pbr_inst_bgl.clone(),
                    material_sampler: material_sampler.clone(),
                    timestamps,
                })));
            }
        }

        mat_views.clear();
        blend_order.clear();
        {
            // The live surfaces stay out of the pool until the recording that
            // samples them is ordered in the frame (ADR-0432).
            let s3d = resources.scene3d_mut();
            s3d.held_live.extend(live_textures.drain(..).flatten());
            s3d.mat_views = mat_views;
            s3d.blend_order = blend_order;
            s3d.uniform_run = uniform_run;
            s3d.live_textures = live_textures;
        }
        Ok(PreparedScene3d {
            resolved,
            recording: Some(recording),
        })
    }
}

/// Reorders `draws` so the draw at `order[i].1` comes `i`-th, in place.
fn apply_blend_order(order: &[(f64, usize)], draws: &mut [PbrDraw]) {
    for i in 0..order.len() {
        // Positions before `i` are final; the draw `order[i]` names was
        // moved by one of their swaps to where its own entry points.
        let mut source = order[i].1;
        while source < i {
            source = order[source].1;
        }
        draws.swap(i, source);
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
