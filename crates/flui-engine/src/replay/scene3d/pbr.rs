//! `3D-in-2D` Cook-Torrance GGX PBR scenes with a directional PCF shadow map,
//! instanced batches and WBOIT translucency, prepared into a recording.

use std::sync::Arc;

use bytemuck::bytes_of;
use flui_painting::scene3d::{MeshInstance3d, Scene3d};

use crate::{
    device::samples::Samples,
    error::Result,
    replay::{GpuReplay, ReplayContext},
};

use super::{
    IsolatedSurface, PreparedScene3d, SpatialViewport,
    batches::BatchKey,
    bindings::GroupLayouts,
    cleared_image,
    frame_data::FrameData,
    kept::{ResolvedImage, SceneImageKey},
    lighting::{scene_uniforms, shadow_light},
    materials::{is_translucent, mesh_instance, resolve_materials},
    passes::{ScenePass, SceneShape, SceneTargets},
    recording::SceneDraws,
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
        live_surfaces: &[IsolatedSurface],
        instance_surfaces: &[Option<u16>],
        viewport: SpatialViewport,
        ctx: &mut ReplayContext<'_>,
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

        // The live 2D surfaces its materials show.
        let mut live_textures =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().live_textures);
        if let Err(error) = self.rasterize_live_surfaces(live_surfaces, &mut live_textures, ctx) {
            live_textures.clear();
            ctx.replay_resources.scene3d_mut().live_textures = live_textures;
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
        let clear = clear_color(scene, surface_format);
        let scenes = replay_resources.scene3d_mut();
        let Some(pipes_3d) = pipelines.ensure_scene3d(device) else {
            live_textures.clear();
            scenes.live_textures = live_textures;
            return Ok(PreparedScene3d {
                resolved: ResolvedImage::Pooled(cleared_image(
                    "FLUI Scene3d Downlevel Clear",
                    viewport.px,
                    surface_format,
                    clear,
                    resources,
                    encoder,
                )),
                recording: None,
            });
        };

        let instances = drawn_instances(scene, device);
        let shadow_light = shadow_light(scene).filter(|_| !instances.is_empty());
        // Whether the recording draws every instance with every texture its
        // material names at the samples the scene asks for: only such an
        // image may be kept.
        let mut complete = instances.len() == scene.instances().len();

        // The textures and buffers the draws name. The mipmaps go into the
        // replaying thread's encoder, which the GPU runs before the recording
        // wherever it is encoded (ADR-0432).
        let mut materials = std::mem::take(&mut scenes.materials);
        complete &= resolve_materials(
            instances,
            instance_surfaces,
            &live_textures,
            resources,
            &mut materials,
        );
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);
        for inst in instances {
            scenes.ensure_mesh(device, &inst.mesh);
        }
        let fallbacks = scenes.ensure_fallbacks(device, queue).clone();
        let shadow_map = shadow_light.map(|_| scenes.ensure_shadow_map(device));

        // The instances in batches, and the scene's region of the frame
        // buffer: its uniforms, then its instances in batch order.
        let sdr_range = resources.texture_cache().sdr_range();
        let mut batcher = std::mem::take(&mut scenes.batcher);
        batcher.clear();
        for (inst, material) in instances.iter().zip(&materials) {
            if !scenes.has_mesh(&inst.mesh.id()) {
                complete = false;
                batcher.skip();
                continue;
            }
            let translucent = is_translucent(&inst.material);
            let material = batcher.material(material.binding(&fallbacks, sdr_range));
            batcher.push(BatchKey {
                mesh: inst.mesh.id(),
                translucent,
                material,
                double_sided: inst.material.double_sided && !translucent,
            });
        }
        let placed = batcher.arrange();
        let samples_linear = surface_format.has_srgb_suffix()
            || matches!(surface_format, wgpu::TextureFormat::Rgba16Float);
        let mut region = std::mem::take(&mut scenes.region_bytes);
        fill_region(
            &mut region,
            &scene_uniforms(
                scene,
                shadow_light,
                viewport.aspect(),
                surface_format,
                self.output_headroom,
            ),
            placed,
            instances
                .iter()
                .zip(&materials)
                .enumerate()
                .filter_map(|(index, (inst, material))| {
                    let position = batcher.place(index)?;
                    Some((position, mesh_instance(inst, material, samples_linear)))
                }),
        );
        let written = scenes.frame_data.write(device, queue, &region);

        // The recording's bind groups and draws.
        let mut recording = scenes.spare_recordings.pop().unwrap_or_default();
        recording.clear();
        recording.scene_offset = u32::try_from(written.offset)
            .expect("BUG: the frame buffer is at most u32::MAX bytes, so a region offset fits");
        recording.instance_offset = written.offset + SCENE_UNIFORMS_STRIDE;
        let layouts = GroupLayouts {
            pipelines: pipes_3d,
            samplers: &scenes.samplers,
        };
        let groups = &mut scenes.bind_groups;
        recording.shadow_group = shadow_map
            .as_ref()
            .map(|_| groups.shadow(device, &layouts, &written.buffer));
        recording.scene_group = Some(groups.scene(
            device,
            &layouts,
            &written.buffer,
            shadow_map.as_ref().unwrap_or(&fallbacks.dummy_shadow_view),
            &fallbacks.dfg_view,
        ));
        for material in batcher.materials() {
            recording.material_groups.push(groups.material(
                device,
                &layouts,
                material,
                scenes.current_frame,
            ));
        }
        recording.fill_batches(&batcher, shadow_map.is_some(), |mesh| {
            scenes
                .mesh_buffers(mesh)
                .expect("BUG: a batched mesh was resident when it was batched")
        });
        recording.frame_buffer = Some(written.buffer);

        // The targets. Translucent instances draw at four samples only where
        // the WBOIT targets have four too; otherwise the whole scene draws at
        // one.
        let translucent = !recording.translucent_batches.is_empty();
        let four = pipes_3d
            .pbr_msaa4
            .as_ref()
            .filter(|set| scene.msaa_samples() >= 4 && (!translucent || set.wboit.is_some()));
        let asked = if four.is_some() {
            Samples::Four
        } else {
            Samples::One
        };
        let targets = SceneTargets::take(
            SceneShape {
                px: viewport.px,
                format: surface_format,
                samples: asked,
                translucent,
            },
            device,
            resources,
            scenes,
            encoder,
        );
        complete &= targets.samples() == asked;
        let (label, draw) = match four.filter(|_| targets.samples() == Samples::Four) {
            Some(four) => ("Scene3d PBR MSAA Pass", four),
            None => ("Scene3d PBR 1x Pass", &pipes_3d.pbr_1x),
        };

        // The passes, in the order they run.
        let kept = key.filter(|_| complete).and_then(|key| {
            replay_resources
                .scene_images_mut()
                .drawing_mut()
                .rendered(device, key, scene)
        });
        let (width, height) = viewport.px;
        let resolved = match kept {
            Some(view) => ResolvedImage::Kept(view),
            None => ResolvedImage::Pooled(resources.layer_texture_pool_mut().acquire(
                width,
                height,
                surface_format,
            )),
        };
        let scenes = replay_resources.scene3d_mut();
        if let Some(map) = shadow_map {
            let pipeline = pipes_3d.shadow_pipeline.clone();
            recording.push_pass(
                ScenePass::shadow("Scene3d Shadow Pass", map),
                SceneDraws::Shadow { pipeline },
                encoder,
            );
        }
        recording.push_pass(
            targets.opaque(label, resolved.view(), clear),
            SceneDraws::Opaque {
                cull: draw.cull.clone(),
                twosided: draw.twosided.clone(),
            },
            encoder,
        );
        if let Some(translucent) = targets.translucent() {
            let pipeline = draw.wboit.clone().expect(
                "BUG: a scene with translucent instances draws at a sample count with a WBOIT pipeline",
            );
            recording.push_pass(
                translucent.accumulation("Scene3d WBOIT Accum Pass"),
                SceneDraws::Translucent { pipeline },
                encoder,
            );
            let layouts = GroupLayouts {
                pipelines: pipes_3d,
                samplers: &scenes.samplers,
            };
            recording.push_pass(
                ScenePass::composite("Scene3d WBOIT Resolve Pass", resolved.view()),
                SceneDraws::Composite {
                    pipeline: pipes_3d.wboit_resolve_pipeline.clone(),
                    group: scenes.bind_groups.wboit_resolve(
                        device,
                        &layouts,
                        translucent.accumulated(),
                    ),
                },
                encoder,
            );
        }

        // The live surfaces stay out of the pool until the recording that
        // samples them is ordered in the frame (ADR-0432).
        scenes.held_live.append(&mut live_textures);
        scenes.live_textures = live_textures;
        materials.clear();
        scenes.materials = materials;
        scenes.batcher = batcher;
        scenes.region_bytes = region;
        #[cfg(all(test, feature = "testing"))]
        {
            scenes.passes_prepared += recording.pass_count() as u64;
        }
        Ok(PreparedScene3d {
            resolved,
            recording: Some(recording),
        })
    }
}

/// The scene's clear colour as the attachment of `format` holds it:
/// premultiplied, and linear where the format encodes sRGB.
fn clear_color(scene: &Scene3d, format: wgpu::TextureFormat) -> wgpu::Color {
    let [r, g, b, a] = scene.clear_color().to_rgba_f32_array();
    let [r, g, b] = if format.has_srgb_suffix() {
        [r, g, b].map(|c| flui_painting::styling::srgb_to_linear(c.clamp(0.0, 1.0)))
    } else {
        [r, g, b]
    };
    wgpu::Color {
        r: f64::from(r * a),
        g: f64::from(g * a),
        b: f64::from(b * a),
        a: f64::from(a),
    }
}

/// The instances of `scene` one region of the frame buffer holds. Those past
/// them are not drawn; every device holds hundreds of thousands.
fn drawn_instances<'s>(scene: &'s Scene3d, device: &wgpu::Device) -> &'s [MeshInstance3d] {
    let bytes = FrameData::max_region(device).saturating_sub(SCENE_UNIFORMS_STRIDE);
    let most = usize::try_from(bytes / MESH_INSTANCE_SIZE).unwrap_or(usize::MAX);
    &scene.instances()[..scene.instances().len().min(most)]
}

/// Fills `region` with `uniforms` and, after them, `count` instances, each at
/// the position it comes with.
fn fill_region(
    region: &mut Vec<u8>,
    uniforms: &Scene3dUniforms,
    count: u32,
    instances: impl Iterator<Item = (u32, MeshInstance)>,
) {
    let start = |position: u32| {
        usize::try_from(SCENE_UNIFORMS_STRIDE + u64::from(position) * MESH_INSTANCE_SIZE)
            .expect("BUG: a region is bounded by the buffer size limit")
    };
    region.clear();
    region.extend_from_slice(bytes_of(uniforms));
    region.resize(start(count), 0);
    for (position, instance) in instances {
        region[start(position)..start(position + 1)].copy_from_slice(bytes_of(&instance));
    }
}
