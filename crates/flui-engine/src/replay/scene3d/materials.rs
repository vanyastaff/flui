//! What the materials of a `Scene3d` resolve to: the textures each instance
//! samples, the group its batch binds and its per-instance vertex data.

use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{MeshInstance3d, PbrMaterial, SurfaceContent};

use crate::resources::{GpuResources, image_range::ImageRangeBinding, texture_pool::PooledTexture};

use super::{
    bindings::MaterialBinding, load_material_color_image, load_material_image,
    resources::FallbackTextures, uniforms::MeshInstance,
};

/// The textures of one instance's material, `None` where it names none or its
/// image did not load.
pub(super) struct MaterialViews {
    base: Option<wgpu::TextureView>,
    base_range: Option<ImageRangeBinding>,
    is_live_premul: bool,
    metallic_roughness: Option<wgpu::TextureView>,
    normal: Option<wgpu::TextureView>,
}

impl MaterialViews {
    /// What the material binds: its own textures, and the stand-ins that leave
    /// its factors as they are for those it lacks.
    pub(super) fn binding(
        &self,
        fallbacks: &FallbackTextures,
        sdr_range: &ImageRangeBinding,
    ) -> MaterialBinding {
        let or = |view: &Option<wgpu::TextureView>, fallback: &wgpu::TextureView| {
            view.as_ref().unwrap_or(fallback).clone()
        };
        MaterialBinding {
            base: or(&self.base, &fallbacks.white_view),
            range: self.base_range.as_ref().unwrap_or(sdr_range).clone(),
            metallic_roughness: or(&self.metallic_roughness, &fallbacks.default_mr_view),
            normal: or(&self.normal, &fallbacks.flat_normal_view),
        }
    }
}

/// Resolves the material of each of `instances` into `views`; answers whether
/// every image they name loaded. A live surface is the one of `live_textures`
/// its instance names in `instance_surfaces`.
pub(super) fn resolve_materials(
    instances: &[MeshInstance3d],
    instance_surfaces: &[Option<u16>],
    live_textures: &[PooledTexture],
    resources: &mut GpuResources,
    views: &mut Vec<MaterialViews>,
) -> bool {
    let mut complete = true;
    views.clear();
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
        views.push(MaterialViews {
            base: base_view,
            base_range,
            is_live_premul,
            metallic_roughness: mr_view,
            normal: nrm_view,
        });
    }
    complete
}

/// Whether an instance of `material` composites through WBOIT: it blends,
/// or its base colour is not opaque.
pub(super) fn is_translucent(material: &PbrMaterial) -> bool {
    material.alpha_blend || material.base_color[3] < 0.999
}

/// The per-instance vertex data of `inst`, whose material resolved to `views`.
pub(super) fn mesh_instance(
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
