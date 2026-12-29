//! A `Scene3d`'s passes as an owned recording, encoded on the encode worker
//! or on the replaying thread (ADR-0432).
//!
//! The replaying thread prepares everything that needs the painter's state
//! (meshes resident, instances batched and written into the frame buffer,
//! bind groups taken from the cache, the targets of each pass taken,
//! timestamps reserved) and fills a [`Scene3dRecording`] with clones of the
//! handles. [`Scene3dRecording::record`] then encodes the passes in the order
//! they were prepared, creating nothing and reading nothing else: each batch
//! is one `draw_indexed` over its range of the instance buffer (ADR-0434).

use std::ops::Range;

use crate::device::{
    encode_worker::SideRecording,
    encoder::{CountedPass, FrameEncoder},
    timestamps::PassStamp,
};

use super::{
    batches::{InstanceBatcher, SurfaceKind},
    bent::DrawnMesh,
    cutouts::CutoutSampledPipelines,
    passes::{ScenePass, draw_composite},
    pipelines::SidedPipelines,
    shadows::{ShadowPlan, ShadowView, WorldBox},
    uniforms::{MESH_INSTANCE_SIZE, SCENE_UNIFORMS_STRIDE, SHADOW_VIEW_STRIDE},
};

/// A mesh's buffers, cloned from the scene cache for one frame: its own vertices, or those of an instance
/// of it that is bent.
pub(super) struct MeshBuffers {
    pub(super) vertex: wgpu::Buffer,
    /// The bytes of `vertex` that are the mesh's.
    pub(super) vertices: Range<u64>,
    pub(super) index: wgpu::Buffer,
    pub(super) index_count: u32,
}

/// Instances of one mesh and one sidedness drawn into the shadow atlas: cut-outs of one material, or
/// the others whatever their materials.
struct ShadowBatch {
    mesh: MeshBuffers,
    /// Positions in the scene's instance array.
    instances: Range<u32>,
    /// Of cut-outs, their group in [`Scene3dRecording::material_groups`].
    cutout: Option<u32>,
    /// Whether their back faces cast too.
    double_sided: bool,
    /// What the instances of the mesh fill: a view that sees none of it draws none of them.
    bounds: WorldBox,
}

/// Instances of one mesh and one material drawn by the PBR or WBOIT pass.
pub(super) struct MeshBatch {
    pub(super) mesh: MeshBuffers,
    /// The batch's group in [`Scene3dRecording::material_groups`].
    pub(super) material: u32,
    pub(super) double_sided: bool,
    /// Positions in the scene's instance array.
    pub(super) instances: Range<u32>,
    /// How far from the camera the farthest of them is, where their texture may cover a pixel in
    /// part.
    pub(super) distance: Option<f32>,
}

/// A scene with a cut-out is prepared with the pipelines of cut-outs.
const CUTOUTS_BUILT: &str = "BUG: a scene with cut-outs is recorded with their pipelines";

/// What a pass of a recording draws, and with which pipelines.
pub(super) enum SceneDraws {
    /// The meshes' depths into the shadow atlas, from every view of the lights.
    Shadow {
        pipelines: SidedPipelines,
        /// `None` where the scene has no cut-out.
        cutouts: Option<SidedPipelines>,
    },
    /// The lit colour of what is not translucent.
    Opaque {
        pipelines: SidedPipelines,
        /// `None` where the scene has no cut-out.
        cutouts: Option<CutoutSampledPipelines>,
    },
    /// The translucent batches into the accumulation and weight targets,
    /// tested against the opaque batches' depth.
    Translucent { pipeline: wgpu::RenderPipeline },
    /// The accumulated colour over the scene's image.
    Composite {
        pipeline: wgpu::RenderPipeline,
        group: wgpu::BindGroup,
    },
}

/// A pass of a recording: what it draws into, its reserved stamp, its draws.
struct RecordedPass {
    pass: ScenePass,
    stamp: Option<PassStamp>,
    draws: SceneDraws,
}

/// A prepared `Scene3d` whose passes have not been encoded yet. Its vectors
/// keep their capacity from frame to frame: the replay takes a spare one,
/// fills it, and gets it back once it is recorded.
#[derive(Default)]
pub(crate) struct Scene3dRecording {
    /// In the order they run.
    passes: Vec<RecordedPass>,
    /// The frame buffer holding the scene's region.
    pub(super) frame_buffer: Option<wgpu::Buffer>,
    /// The region's first byte: the dynamic offset of the scene uniforms.
    pub(super) scene_offset: u32,
    /// The byte of the region where the instance array starts.
    pub(super) instance_offset: u64,
    pub(super) shadow_group: Option<wgpu::BindGroup>,
    pub(super) scene_group: Option<wgpu::BindGroup>,
    /// One group per distinct material binding, by material index.
    pub(super) material_groups: Vec<wgpu::BindGroup>,
    /// What the lights see, in the order of their matrices in the region.
    shadow_views: Vec<ShadowView>,
    shadow_batches: Vec<ShadowBatch>,
    solid_batches: Vec<MeshBatch>,
    pub(super) cutout_batches: Vec<MeshBatch>,
    /// From the farthest.
    painted_batches: Vec<MeshBatch>,
    pub(super) translucent_batches: Vec<MeshBatch>,
}

impl Scene3dRecording {
    /// Drops the handles it holds, keeping the vectors' capacity.
    pub(super) fn clear(&mut self) {
        self.passes.clear();
        self.frame_buffer = None;
        self.scene_offset = 0;
        self.instance_offset = 0;
        self.shadow_group = None;
        self.scene_group = None;
        self.material_groups.clear();
        self.shadow_views.clear();
        self.shadow_batches.clear();
        self.solid_batches.clear();
        self.cutout_batches.clear();
        self.painted_batches.clear();
        self.translucent_batches.clear();
    }

    /// Adds `pass`, which draws `draws` after the passes added before it.
    /// `encoder` reserves its stamp, so the passes of a frame are timed in the
    /// order they run whichever encoder records them.
    pub(super) fn push_pass(
        &mut self,
        pass: ScenePass,
        draws: SceneDraws,
        encoder: &mut FrameEncoder,
    ) {
        let stamp = encoder.reserve_pass(pass.label());
        self.passes.push(RecordedPass { pass, stamp, draws });
    }

    /// Fills the batches from what `batcher` arranged, with the buffers
    /// `mesh_buffers` finds for a mesh; the shadow batches too where `shadows` has
    /// views.
    pub(super) fn fill_batches(
        &mut self,
        batcher: &InstanceBatcher,
        shadows: &ShadowPlan,
        mesh_buffers: impl Fn(DrawnMesh) -> MeshBuffers,
    ) {
        self.shadow_views.extend_from_slice(shadows.views());
        let mut shadow_run = None;
        for (key, positions, distance) in batcher.batches() {
            if !self.shadow_views.is_empty() {
                // The batches of a mesh that are not cut-outs are adjacent, so those of one
                // sidedness that meet form a run.
                let cutout = (key.kind == SurfaceKind::Cutout).then_some(key.material);
                let run = (key.mesh, key.double_sided, cutout);
                match self.shadow_batches.last_mut() {
                    Some(last) if shadow_run == Some(run) => {
                        last.instances.end = positions.end;
                    }
                    _ => self.shadow_batches.push(ShadowBatch {
                        mesh: mesh_buffers(key.mesh),
                        instances: positions.clone(),
                        bounds: shadows.bounds_of(key.mesh),
                        double_sided: key.double_sided,
                        cutout,
                    }),
                }
                shadow_run = Some(run);
            }
            let batches = match key.kind {
                SurfaceKind::Solid => &mut self.solid_batches,
                SurfaceKind::Cutout => &mut self.cutout_batches,
                SurfaceKind::Painted => &mut self.painted_batches,
                SurfaceKind::Translucent => &mut self.translucent_batches,
            };
            batches.push(MeshBatch {
                mesh: mesh_buffers(key.mesh),
                material: key.material,
                double_sided: key.double_sided,
                instances: positions,
                distance,
            });
        }
        // A painted surface writes depth where its texture covers a pixel in part, so what is behind
        // it is drawn before it: the others, then its kind from the farthest.
        self.painted_batches.sort_unstable_by(|a, b| {
            let distance = |batch: &MeshBatch| batch.distance.unwrap_or(f32::INFINITY);
            (distance(b).total_cmp(&distance(a))).then(a.instances.start.cmp(&b.instances.start))
        });
    }

    /// The passes prepared so far.
    #[cfg(all(test, feature = "testing"))]
    pub(super) fn pass_count(&self) -> usize {
        self.passes.len()
    }

    /// Draws what each light sees into its tiles, one after another.
    fn draw_shadow(
        &self,
        render: &mut CountedPass<'_>,
        pipelines: &SidedPipelines,
        cutouts: Option<&SidedPipelines>,
    ) {
        let (Some(buffer), Some(group)) = (&self.frame_buffer, &self.shadow_group) else {
            return;
        };
        let mut bound_pipeline = None;
        let mut bound_material = None;
        let mut offset = u64::from(self.scene_offset) + SCENE_UNIFORMS_STRIDE;
        for view in &self.shadow_views {
            let mut seen = (self.shadow_batches.iter())
                .filter(|batch| view.may_show(&batch.bounds))
                .peekable();
            if seen.peek().is_some() {
                render.set_viewport_tile(view.tile.origin, view.tile.side);
                let offset = u32::try_from(offset)
                    .expect("BUG: the frame buffer is at most u32::MAX bytes, so an offset fits");
                render.set_bind_group(0, group, &[offset]);
            }
            for batch in seen {
                let of_kind = match batch.cutout {
                    None => pipelines,
                    Some(_) => cutouts.expect(CUTOUTS_BUILT),
                };
                let pipeline = of_kind.of(batch.double_sided);
                if bound_pipeline != Some(pipeline) {
                    render.set_pipeline(pipeline);
                    bound_pipeline = Some(pipeline);
                }
                if let Some(material) = batch.cutout.filter(|_| bound_material != batch.cutout) {
                    render.set_bind_group(1, &self.material_groups[material as usize], &[]);
                    bound_material = batch.cutout;
                }
                self.draw(render, buffer, &batch.mesh, &batch.instances);
            }
            offset += SHADOW_VIEW_STRIDE;
        }
    }

    /// Draws what is solid, the cut-outs, then what is painted over them.
    fn draw_opaque(
        &self,
        render: &mut CountedPass<'_>,
        pipelines: &SidedPipelines,
        cutouts: Option<&CutoutSampledPipelines>,
    ) {
        self.draw_batches(render, &self.solid_batches, |batch| {
            pipelines.of(batch.double_sided)
        });
        if !self.cutout_batches.is_empty() {
            let cutouts = cutouts.expect(CUTOUTS_BUILT);
            for of_step in cutouts.depth.iter().chain([&cutouts.light]) {
                self.draw_batches(render, &self.cutout_batches, |batch| {
                    of_step.of(batch.double_sided)
                });
            }
        }
        self.draw_batches(render, &self.painted_batches, |batch| {
            pipelines.of(batch.double_sided)
        });
    }

    /// Binds the scene group where `batches` has one, then draws each, setting a pipeline or a
    /// material group only where it differs from the batch before.
    fn draw_batches<'p>(
        &self,
        render: &mut CountedPass<'_>,
        batches: &[MeshBatch],
        pipeline_of: impl Fn(&MeshBatch) -> &'p wgpu::RenderPipeline,
    ) {
        let (Some(buffer), Some(scene_group)) = (&self.frame_buffer, &self.scene_group) else {
            return;
        };
        if batches.is_empty() {
            return;
        }
        render.set_bind_group(0, scene_group, &[self.scene_offset]);
        let mut bound_pipeline: Option<&wgpu::RenderPipeline> = None;
        let mut bound_material: Option<u32> = None;
        for batch in batches {
            let pipeline = pipeline_of(batch);
            if bound_pipeline != Some(pipeline) {
                render.set_pipeline(pipeline);
                bound_pipeline = Some(pipeline);
            }
            if bound_material != Some(batch.material) {
                render.set_bind_group(1, &self.material_groups[batch.material as usize], &[]);
                bound_material = Some(batch.material);
            }
            self.draw(render, buffer, &batch.mesh, &batch.instances);
        }
    }

    /// One `draw_indexed` of `mesh` over the instances at `positions`: the
    /// instance buffer is bound from the first of them, so the draw's
    /// instance range starts at zero on every backend.
    fn draw(
        &self,
        render: &mut CountedPass<'_>,
        buffer: &wgpu::Buffer,
        mesh: &MeshBuffers,
        positions: &Range<u32>,
    ) {
        let start = self.instance_offset + u64::from(positions.start) * MESH_INSTANCE_SIZE;
        let end = self.instance_offset + u64::from(positions.end) * MESH_INSTANCE_SIZE;
        render.set_vertex_buffer(0, mesh.vertex.slice(mesh.vertices.clone()));
        render.set_vertex_buffer(1, buffer.slice(start..end));
        render.set_index_buffer(mesh.index.slice(..), wgpu::IndexFormat::Uint32);
        render.draw_indexed(0..mesh.index_count, 0, 0..positions.end - positions.start);
    }
}

impl SideRecording for Scene3dRecording {
    fn record(&mut self, _device: &wgpu::Device, encoder: &mut FrameEncoder) {
        let passes = std::mem::take(&mut self.passes);
        encoder.with_debug_group("FLUI 3D Scene Passes", |encoder| {
            for RecordedPass { pass, stamp, draws } in &passes {
                let mut render = pass.begin_reserved(stamp.clone(), encoder);
                match draws {
                    SceneDraws::Shadow { pipelines, cutouts } => {
                        self.draw_shadow(&mut render, pipelines, cutouts.as_ref());
                    }
                    SceneDraws::Opaque { pipelines, cutouts } => {
                        self.draw_opaque(&mut render, pipelines, cutouts.as_ref());
                    }
                    SceneDraws::Translucent { pipeline } => {
                        self.draw_batches(&mut render, &self.translucent_batches, |_| pipeline);
                    }
                    SceneDraws::Composite { pipeline, group } => {
                        draw_composite(&mut render, pipeline, group);
                    }
                }
            }
        });
        self.passes = passes;
        self.clear();
    }
}
