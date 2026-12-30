//! `3D-in-2D` Cook-Torrance GGX PBR scenes with shadows,
//! instanced batches and WBOIT translucency, prepared into a recording.

use std::sync::Arc;

use flui_painting::scene3d::{AlphaMode, Scene3d};

use crate::{
    device::{encoder::FrameEncoder, samples::Samples},
    error::Result,
    replay::{GpuReplay, ReplayContext},
    resources::{mipmap::PendingMipmaps, texture_pool::PooledTexture},
};

use super::{
    IsolatedSurface, PreparedScene3d, SpatialViewport,
    bindings::{GroupLayouts, SceneBinding, SceneSamplers},
    cleared_image,
    cutouts::CutoutSampledPipelines,
    instances::{SceneInstances, drawn_instances, instances_at},
    kept::{ResolvedImage, SceneImageKey},
    lighting::scene_uniforms,
    passes::{ScenePass, SceneShape, SceneTargets},
    pipelines::{MeshSampledPipelines, Scene3dPipelines},
    recording::{Scene3dRecording, SceneDraws},
    resources::Scene3dResources,
    shadows::ShadowPlan,
    visibility::surfaces_seen,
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

        let seen = surfaces_seen(
            scene,
            instance_surfaces,
            live_surfaces.len(),
            viewport.aspect(),
        );
        let levels_of = |index: usize, size| seen[index].then(|| surface_levels(size));
        let mut live_textures =
            std::mem::take(&mut ctx.replay_resources.scene3d_mut().live_textures);
        let prepared = self
            .rasterize_live_surfaces(live_surfaces, levels_of, &mut live_textures, ctx)
            .map(|()| {
                self.prepare_scene3d_passes(
                    scene,
                    instance_surfaces,
                    &mut live_textures,
                    viewport,
                    key,
                    ctx,
                )
            });
        live_textures.clear();
        ctx.replay_resources.scene3d_mut().live_textures = live_textures;
        prepared
    }

    /// Prepares the passes of `scene`, whose materials show `live_textures`:
    /// they stay out of the pool until the recording that samples them is
    /// ordered in the frame (ADR-0432). `key` names the image a slot may keep.
    // Kept a function: CI's `size` job looks for its name in the counter (ADR-0594).
    #[inline(never)]
    fn prepare_scene3d_passes(
        &self,
        scene: &Arc<Scene3d>,
        instance_surfaces: &[Option<u16>],
        live_textures: &mut Vec<Option<PooledTexture>>,
        viewport: SpatialViewport,
        key: Option<SceneImageKey>,
        ctx: &mut ReplayContext<'_>,
    ) -> PreparedScene3d {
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
        let drawn = drawn_instances(scene, device);
        let has_cutouts =
            (drawn.iter()).any(|inst| matches!(inst.material.alpha_mode, AlphaMode::Cutout { .. }));
        let pipes_3d = if has_cutouts {
            pipelines.ensure_scene3d_cutouts(device)
        } else {
            pipelines.ensure_scene3d(device)
        };
        let Some(pipes_3d) = pipes_3d else {
            return PreparedScene3d {
                resolved: ResolvedImage::Pooled(cleared_image(
                    "FLUI Scene3d Downlevel Clear",
                    viewport.px,
                    surface_format,
                    clear,
                    resources,
                    encoder,
                )),
                recording: None,
            };
        };
        let scenes = replay_resources.scene3d_mut();

        // Whether the recording draws every instance with every texture its
        // material names at the samples the scene asks for and the device has:
        // only such an image may be kept.
        let mut complete = drawn.len() == scene.instances().len();

        // The textures and buffers the draws name. The mipmaps go into the
        // replaying thread's encoder, which the GPU runs before the recording
        // wherever it is encoded (ADR-0432).
        let mut instances = std::mem::take(&mut scenes.instances);
        complete &= instances.resolve(drawn, instance_surfaces, live_textures, resources);
        resources
            .texture_cache_mut()
            .encode_pending_mipmaps(encoder);
        for surface in live_textures.iter().flatten() {
            let texture = surface.texture();
            resources.texture_cache().mipmaps().encode_with(
                &pipes_3d.surface_levels,
                device,
                encoder,
                &PendingMipmaps {
                    texture: texture.clone(),
                    image: [texture.width(), texture.height()],
                    levels: texture.mip_level_count(),
                    straight: false,
                    cutoff: None,
                },
            );
        }
        for inst in drawn {
            scenes.ensure_mesh(device, &inst.mesh);
        }
        complete &= scenes.bent.bend(drawn, device, queue);
        let fallbacks = scenes.ensure_fallbacks(device, queue).clone();
        let mut shadows = std::mem::take(&mut scenes.shadows);
        shadows.plan(scene, drawn);
        let atlas = (shadows.atlas()).map(|size| scenes.ensure_shadow_atlas(device, size));
        let environment = (scene.environment().reflection.as_ref())
            .map(|map| scenes.ensure_environment(device, queue, map));

        let sdr_range = resources.texture_cache().sdr_range();
        let view = scene.camera().view_matrix();
        complete &= instances.arrange(drawn, &fallbacks, sdr_range, &view, |mesh| {
            scenes.has_mesh(mesh)
        });
        let region = instances.region(
            &scene_uniforms(
                scene,
                shadows.lights(),
                viewport.aspect(),
                surface_format,
                self.output_headroom,
            ),
            shadows.views(),
            drawn,
            surface_format.has_srgb_suffix()
                || matches!(surface_format, wgpu::TextureFormat::Rgba16Float),
        );
        let region = scenes.frame_data.write(device, queue, region);

        let gpu = SceneGpu {
            device,
            pipelines: pipes_3d,
        };
        let mut recording = scenes.spare_recordings.pop().unwrap_or_default();
        recording.clear();
        fill_recording(
            &mut recording,
            &instances,
            SceneInputs {
                shadows: &shadows,
                binding: SceneBinding {
                    buffer: region.buffer,
                    shadow: atlas.clone().unwrap_or(fallbacks.no_shadow),
                    environment: environment.unwrap_or(fallbacks.no_environment),
                },
                offset: region.offset,
                dfg: &fallbacks.dfg,
            },
            &gpu,
            scenes,
        );
        instances.release();
        scenes.instances = instances;
        scenes.shadows = shadows;

        let translucent = !recording.translucent_batches.is_empty();
        let four = four_sample_pipelines(scene, translucent, pipes_3d);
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
        let is_four = targets.samples() == Samples::Four;
        let (label, pipelines) = match four.filter(|_| is_four) {
            Some(four) => ("Scene3d PBR MSAA Pass", four),
            None => ("Scene3d PBR 1x Pass", &pipes_3d.meshes.one_sample),
        };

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
        let cutouts = pipes_3d.cutouts.as_ref().filter(|_| has_cutouts);
        if let Some(atlas) = atlas {
            let pipelines = pipes_3d.shadow.pipelines.clone();
            let cutouts = cutouts.map(|cutouts| cutouts.shadow.clone());
            recording.push_pass(
                ScenePass::shadow("Scene3d Shadow Pass", atlas),
                SceneDraws::Shadow { pipelines, cutouts },
                encoder,
            );
        }
        let draw = MeshDraw {
            label,
            pipelines,
            cutouts: cutouts.map(|cutouts| match &cutouts.four_samples {
                Some(four) if is_four => four,
                _ => &cutouts.one_sample,
            }),
            image: resolved.view(),
            clear,
        };
        push_mesh_passes(&mut recording, &targets, &draw, &gpu, scenes, encoder);

        scenes.held_live.extend(live_textures.drain(..).flatten());
        #[cfg(all(test, feature = "testing"))]
        {
            scenes.passes_prepared += recording.pass_count() as u64;
        }
        PreparedScene3d {
            resolved,
            recording: Some(recording),
        }
    }
}

/// The most levels of a live surface: the last is a thirty-second of its sides.
const MOST_SURFACE_LEVELS: u32 = 6;

/// How many levels a live surface of `size` texels has: down to a texel on its shorter side.
fn surface_levels((width, height): (u32, u32)) -> u32 {
    (width.min(height).max(1).ilog2() + 1).min(MOST_SURFACE_LEVELS)
}

/// What every step that binds needs of the device.
struct SceneGpu<'a> {
    device: &'a wgpu::Device,
    pipelines: &'a Scene3dPipelines,
}

impl<'a> SceneGpu<'a> {
    fn layouts(&self, samplers: &'a SceneSamplers) -> GroupLayouts<'a> {
        GroupLayouts {
            pipelines: self.pipelines,
            samplers,
        }
    }
}

/// What the draws of a scene read beside their materials.
struct SceneInputs<'a> {
    binding: SceneBinding,
    /// Where the scene's region starts in the binding's buffer.
    offset: u64,
    /// The shadows drawn into the atlas of the binding.
    shadows: &'a ShadowPlan,
    dfg: &'a wgpu::TextureView,
}

/// Fills `recording` with the batches of `instances`, whose bytes are in the region of `inputs`,
/// and with the groups they bind.
fn fill_recording(
    recording: &mut Scene3dRecording,
    instances: &SceneInstances,
    inputs: SceneInputs<'_>,
    gpu: &SceneGpu<'_>,
    scenes: &mut Scene3dResources,
) {
    let SceneInputs {
        binding,
        offset,
        shadows,
        dfg,
    } = inputs;
    recording.scene_offset = u32::try_from(offset)
        .expect("BUG: the frame buffer is at most u32::MAX bytes, so a region offset fits");
    recording.instance_offset = offset + instances_at(shadows.views().len());
    let layouts = gpu.layouts(&scenes.samplers);
    let groups = &mut scenes.bind_groups;
    recording.shadow_group =
        (shadows.atlas()).map(|_| groups.shadow(gpu.device, &layouts, &binding.buffer));
    recording.scene_group =
        Some(groups.scene(gpu.device, &layouts, &binding, dfg, scenes.current_frame));
    let batcher = instances.batcher();
    for material in batcher.materials() {
        let group = groups.material(gpu.device, &layouts, material, scenes.current_frame);
        recording.material_groups.push(group);
    }
    recording.fill_batches(batcher, shadows, |mesh| {
        scenes
            .mesh_buffers(mesh)
            .expect("BUG: a batched mesh was resident when it was batched")
    });
    recording.frame_buffer = Some(binding.buffer);
}

/// The four-sample pipelines where `scene` asks for them and the device has every one it draws
/// with: translucent instances draw at four samples only where the WBOIT targets have four too,
/// and otherwise the whole scene draws at one.
fn four_sample_pipelines<'p>(
    scene: &Scene3d,
    translucent: bool,
    pipelines: &'p Scene3dPipelines,
) -> Option<&'p MeshSampledPipelines> {
    (pipelines.meshes.four_samples.as_ref())
        .filter(|four| scene.msaa_samples() >= 4 && (!translucent || four.translucent.is_some()))
}

/// How the meshes of a scene draw into its image.
struct MeshDraw<'a> {
    /// The label of the opaque pass.
    label: &'static str,
    /// Those of the samples the targets have.
    pipelines: &'a MeshSampledPipelines,
    /// `None` where the scene has no cut-out.
    cutouts: Option<&'a CutoutSampledPipelines>,
    image: &'a wgpu::TextureView,
    clear: wgpu::Color,
}

/// Adds the opaque pass, then the accumulation and the composite of what is translucent.
fn push_mesh_passes(
    recording: &mut Scene3dRecording,
    targets: &SceneTargets,
    draw: &MeshDraw<'_>,
    gpu: &SceneGpu<'_>,
    scenes: &mut Scene3dResources,
    encoder: &mut FrameEncoder,
) {
    recording.push_pass(
        targets.opaque(draw.label, draw.image, draw.clear),
        SceneDraws::Opaque {
            pipelines: draw.pipelines.opaque.clone(),
            cutouts: draw.cutouts.cloned(),
        },
        encoder,
    );
    let Some(translucent) = targets.translucent() else {
        return;
    };
    let pipeline = draw.pipelines.translucent.clone().expect(
        "BUG: a scene with translucent instances draws at a sample count with a WBOIT pipeline",
    );
    recording.push_pass(
        translucent.accumulation("Scene3d WBOIT Accum Pass"),
        SceneDraws::Translucent { pipeline },
        encoder,
    );
    let (composite, sampled) = translucent.composite("Scene3d WBOIT Resolve Pass", draw.image);
    let layouts = gpu.layouts(&scenes.samplers);
    let group = (scenes.bind_groups).wboit_resolve(gpu.device, &layouts, sampled);
    recording.push_pass(
        composite,
        SceneDraws::Composite {
            pipeline: gpu.pipelines.composite.pipeline.clone(),
            group,
        },
        encoder,
    );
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
