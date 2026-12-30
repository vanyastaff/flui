//! The instances of a `Scene3d` on their way into the frame buffer: the textures their materials
//! name, the batches they draw in, and the bytes of the scene's region.

use bytemuck::bytes_of;
use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{AlphaMode, MeshInstance3d, PbrMaterial, Scene3d};

use crate::resources::{GpuResources, image_range::ImageRangeBinding, texture_pool::PooledTexture};

use super::{
    batches::{BatchKey, InstanceBatcher, SurfaceKind},
    bent::DrawnMesh,
    frame_data::FrameData,
    materials::{MaterialViews, mesh_instance, resolve_materials},
    resources::FallbackTextures,
    shadows::{MAX_SHADOW_VIEWS, ShadowView},
    uniforms::{
        MESH_INSTANCE_SIZE, MeshInstance, SCENE_UNIFORMS_STRIDE, SHADOW_VIEW_STRIDE,
        Scene3dUniforms,
    },
};

/// The instances of `scene` one region of the frame buffer holds. Those past
/// them are not drawn; every device holds hundreds of thousands.
pub(super) fn drawn_instances<'s>(
    scene: &'s Scene3d,
    device: &wgpu::Device,
) -> &'s [MeshInstance3d] {
    let bytes = FrameData::max_region(device).saturating_sub(instances_at(MAX_SHADOW_VIEWS));
    let most = usize::try_from(bytes / MESH_INSTANCE_SIZE).unwrap_or(usize::MAX);
    &scene.instances()[..scene.instances().len().min(most)]
}

/// The instances of the scene being prepared. `Scene3dResources` keeps one from scene to scene for
/// the capacity of its vectors.
#[derive(Default)]
pub(super) struct SceneInstances {
    /// What the material of each instance resolved to.
    materials: Vec<MaterialViews>,
    batcher: InstanceBatcher,
    /// The scene's uniforms, the views of its shadows, then its instances in batch order.
    region: Vec<u8>,
    /// How many instances the batches hold.
    placed: u32,
}

impl SceneInstances {
    /// Resolves the material of each of `instances`, as [`resolve_materials`] does; answers
    /// whether every image they name loaded.
    pub(super) fn resolve(
        &mut self,
        instances: &[MeshInstance3d],
        instance_surfaces: &[Option<u16>],
        live_textures: &[Option<PooledTexture>],
        resources: &mut GpuResources,
    ) -> bool {
        resolve_materials(
            instances,
            instance_surfaces,
            live_textures,
            resources,
            &mut self.materials,
        )
    }

    /// Puts each of `instances`, the ones resolved, into a batch; answers whether all of them are
    /// in one. An instance whose mesh is not resident is in none. `view` takes the world to the
    /// space of the camera.
    pub(super) fn arrange(
        &mut self,
        instances: &[MeshInstance3d],
        fallbacks: &FallbackTextures,
        sdr_range: &ImageRangeBinding,
        view: &Matrix4,
        is_resident: impl Fn(DrawnMesh) -> bool,
    ) -> bool {
        let mut complete = true;
        self.batcher.clear();
        for (index, (inst, material)) in instances.iter().zip(&self.materials).enumerate() {
            let mesh = DrawnMesh::of(index, inst);
            if !is_resident(mesh) {
                complete = false;
                self.batcher.skip();
                continue;
            }
            let is_painted = material.may_be_translucent() || inst.mesh.has_translucent_colors();
            let kind = surface_kind(&inst.material, is_painted);
            let distance = (kind == SurfaceKind::Painted).then(|| distance_from_camera(view, inst));
            let material =
                (self.batcher).material(material.binding(&inst.material, fallbacks, sdr_range));
            self.batcher.push(
                BatchKey {
                    mesh,
                    kind,
                    material,
                    double_sided: inst.material.double_sided && kind != SurfaceKind::Translucent,
                },
                distance,
            );
        }
        self.placed = self.batcher.arrange();
        complete
    }

    /// The bytes of the scene's region: `uniforms`, `shadow_views`, then `instances` in the order
    /// [`Self::arrange`] gave them. `samples_linear` is whether a surface drawn in this frame
    /// samples as linear light.
    pub(super) fn region(
        &mut self,
        uniforms: &Scene3dUniforms,
        shadow_views: &[ShadowView],
        instances: &[MeshInstance3d],
        samples_linear: bool,
    ) -> &[u8] {
        let Self {
            materials,
            batcher,
            region,
            placed,
        } = self;
        let places = instances.iter().zip(&*materials).enumerate().filter_map(
            |(index, (inst, material))| {
                let position = batcher.position(index)?;
                Some((position, mesh_instance(inst, material, samples_linear)))
            },
        );
        fill_region(region, uniforms, shadow_views, *placed, places);
        region
    }

    /// The batches and the materials they bind.
    pub(super) fn batcher(&self) -> &InstanceBatcher {
        &self.batcher
    }

    /// Drops the textures it holds.
    pub(super) fn release(&mut self) {
        self.materials.clear();
        self.batcher.clear();
    }
}

/// How an instance of `material` is drawn, `is_painted` where its texture or its vertices may not be opaque.
fn surface_kind(material: &PbrMaterial, is_painted: bool) -> SurfaceKind {
    match material.alpha_mode {
        _ if material.is_translucent() => SurfaceKind::Translucent,
        AlphaMode::Cutout { .. } => SurfaceKind::Cutout,
        AlphaMode::Opaque => SurfaceKind::Solid,
        _ if is_painted => SurfaceKind::Painted,
        _ => SurfaceKind::Solid,
    }
}

/// How far along the camera's sight the middle of `instance`'s mesh is.
fn distance_from_camera(view: &Matrix4, instance: &MeshInstance3d) -> f32 {
    let (low, high) = instance.bounds();
    let middle = [0, 1, 2].map(|axis| f64::midpoint(f64::from(low[axis]), f64::from(high[axis])));
    let [_, _, z] = (*view * instance.transform).transform_point3(middle);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "orders draws: a distance past f32 is infinite, the farthest"
    )]
    let distance = -z as f32;
    distance
}

/// Where the instances start in a region whose shadow pass draws `shadow_views` views.
pub(super) fn instances_at(shadow_views: usize) -> u64 {
    SCENE_UNIFORMS_STRIDE + shadow_views as u64 * SHADOW_VIEW_STRIDE
}

/// Fills `region` with `uniforms`, `shadow_views` and `count` instances, each at
/// the position it comes with.
fn fill_region(
    region: &mut Vec<u8>,
    uniforms: &Scene3dUniforms,
    shadow_views: &[ShadowView],
    count: u32,
    instances: impl Iterator<Item = (u32, MeshInstance)>,
) {
    let first = instances_at(shadow_views.len());
    let start = |position: u32| {
        usize::try_from(first + u64::from(position) * MESH_INSTANCE_SIZE)
            .expect("BUG: a region is bounded by the buffer size limit")
    };
    region.clear();
    region.extend_from_slice(bytes_of(uniforms));
    region.resize(start(count), 0);
    for (index, view) in shadow_views.iter().enumerate() {
        let at =
            usize::try_from(instances_at(index)).expect("BUG: a view lies before the instances");
        let matrix = view.view_proj.to_cols_array_f32();
        region[at..at + size_of_val(&matrix)].copy_from_slice(bytes_of(&matrix));
    }
    for (position, instance) in instances {
        region[start(position)..start(position + 1)].copy_from_slice(bytes_of(&instance));
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::scene3d::{Camera3d, Mesh3d, PbrMaterial, Vertex3d};

    use super::*;

    /// The distance is that of the middle of the mesh, not of its origin, along the camera's sight,
    /// whichever way that points.
    #[test]
    fn the_distance_of_an_instance_is_that_of_its_middle_along_the_sight() {
        let corner =
            |x, y| Vertex3d::new([x, y, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0], [0.0; 2]);
        let mesh = Mesh3d::try_new(
            vec![corner(2.0, 0.0), corner(4.0, 0.0), corner(4.0, 1.0)],
            vec![0, 1, 2],
        )
        .expect("a triangle");
        let instance = MeshInstance3d::new(
            mesh,
            PbrMaterial::default(),
            Matrix4::translation(1.0, 0.0, 7.0),
        );
        let along_x = Camera3d::perspective([10.0, 0.5, 7.0], [0.0, 0.5, 7.0], 0.6);
        let distance = distance_from_camera(&along_x.view_matrix(), &instance);
        assert!((distance - 6.0).abs() < 1e-5, "{distance}");
    }
}
