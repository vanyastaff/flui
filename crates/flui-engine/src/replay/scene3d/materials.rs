//! What the materials of a `Scene3d` resolve to: the textures each instance
//! samples, the group its batch binds and its per-instance vertex data.

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{AlphaMode, MeshInstance3d, SurfaceContent},
};

use crate::resources::{GpuResources, image_range::ImageRangeBinding, texture_pool::PooledTexture};

use super::{
    bindings::MaterialBinding, load_color_texture, load_data_texture, resources::FallbackTextures,
    uniforms::MeshInstance,
};

/// What the texels of a material's base colour are.
#[derive(Clone, Copy)]
enum BaseTexels {
    /// The material names no texture, or its image did not load.
    White,
    /// An image whose colours are not multiplied by their alpha.
    StraightImage,
    /// An image whose colours are multiplied by their alpha, or opaque.
    PremultipliedImage,
    /// A live 2D surface, premultiplied.
    Surface,
}

impl BaseTexels {
    /// The mode `pbr.wgsl` reads in `pbr_params.w`, where a sampler decodes a live surface's
    /// texels to linear light if `surface_samples_linear`.
    const fn mode(self, surface_samples_linear: bool) -> f32 {
        match self {
            Self::White => 0.0,
            Self::StraightImage => 1.0,
            Self::Surface if surface_samples_linear => 3.0,
            Self::PremultipliedImage | Self::Surface => 2.0,
        }
    }
}

/// The textures of one instance's material, `None` where it names none or its
/// image did not load.
pub(super) struct MaterialViews {
    base: Option<wgpu::TextureView>,
    base_range: Option<ImageRangeBinding>,
    base_texels: BaseTexels,
    metallic_roughness: Option<wgpu::TextureView>,
    normal: Option<wgpu::TextureView>,
    emissive: Option<wgpu::TextureView>,
    occlusion: Option<wgpu::TextureView>,
}

impl MaterialViews {
    /// Whether a texel of the material's base colour may cover a pixel in part, though the
    /// material does not blend: every texture may, for none states its alpha.
    pub(super) const fn may_be_translucent(&self) -> bool {
        self.base.is_some()
    }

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
            base: or(&self.base, &fallbacks.white),
            range: self.base_range.as_ref().unwrap_or(sdr_range).clone(),
            metallic_roughness: or(&self.metallic_roughness, &fallbacks.metallic_roughness),
            normal: or(&self.normal, &fallbacks.flat_normal),
            emissive: or(&self.emissive, &fallbacks.white),
            occlusion: or(&self.occlusion, &fallbacks.white),
        }
    }
}

/// Resolves the material of each of `instances` into `views`; answers whether
/// every image they name loaded. A live surface is the one of `live_textures`
/// its instance names in `instance_surfaces`.
pub(super) fn resolve_materials(
    instances: &[MeshInstance3d],
    instance_surfaces: &[Option<u16>],
    live_textures: &[Option<PooledTexture>],
    resources: &mut GpuResources,
    views: &mut Vec<MaterialViews>,
) -> bool {
    let mut complete = true;
    views.clear();
    for (idx, inst) in instances.iter().enumerate() {
        let (base_view, base_range, base_texels) = match &inst.material.base_color_texture {
            Some(SurfaceContent::Image(img)) => {
                let loaded =
                    load_color_texture(resources, img, hides_colour(inst.material.alpha_mode));
                complete &= loaded.is_some();
                match loaded {
                    Some(texture) if texture.is_premultiplied => (
                        Some(texture.view),
                        texture.range,
                        BaseTexels::PremultipliedImage,
                    ),
                    Some(texture) => (Some(texture.view), texture.range, BaseTexels::StraightImage),
                    None => (None, None, BaseTexels::White),
                }
            }
            Some(SurfaceContent::Picture { .. } | SurfaceContent::Layer(_)) => (
                instance_surfaces
                    .get(idx)
                    .and_then(|&slot| slot)
                    .and_then(|s_idx| live_textures.get(usize::from(s_idx))?.as_ref())
                    .map(|t| t.view().clone()),
                None,
                BaseTexels::Surface,
            ),
            None | Some(_) => (None, None, BaseTexels::White),
        };
        let mut data = |image: &Option<Image>| {
            let view = image
                .as_ref()
                .and_then(|image| load_data_texture(resources, image));
            complete &= image.is_none() || view.is_some();
            view
        };
        let material = &inst.material;
        views.push(MaterialViews {
            base: base_view,
            base_range,
            base_texels,
            metallic_roughness: data(&material.metallic_roughness_texture),
            normal: data(&material.normal_texture),
            emissive: data(&material.emissive_texture),
            occlusion: data(&material.occlusion_texture),
        });
    }
    complete
}

/// The per-instance vertex data of `inst`, whose material resolved to `views`.
pub(super) fn mesh_instance(
    inst: &MeshInstance3d,
    views: &MaterialViews,
    surface_samples_linear: bool,
) -> MeshInstance {
    let mut normal_cols = normal_matrix_cols(&inst.transform);
    normal_cols[0][3] = inst.material.occlusion_strength.clamp(0.0, 1.0);
    let [reading, cutoff] = alpha_reading(inst.material.alpha_mode);
    normal_cols[1][3] = reading;
    normal_cols[2][3] = cutoff;
    MeshInstance {
        model: inst.transform.to_cols_array_f32(),
        normal_col0: normal_cols[0],
        normal_col1: normal_cols[1],
        normal_col2: normal_cols[2],
        base_color: inst.material.base_color,
        pbr_params: [
            inst.material.metallic,
            inst.material.roughness,
            if views.normal.is_some() {
                inst.material.normal_scale
            } else {
                0.0
            },
            views.base_texels.mode(surface_samples_linear),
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

/// Whether a texel of no alpha is never seen, so that its colour must not bleed into its neighbours'.
/// Where it is seen, the texture keeps the colour it stores.
fn hides_colour(mode: AlphaMode) -> bool {
    match mode {
        AlphaMode::Opaque => false,
        AlphaMode::Cutout { cutoff } => cutoff > 0.0,
        _ => true,
    }
}

/// How `pbr.wgsl` reads the alpha of a material, and the cutoff of a cut-out: `0` as it is, `1`
/// compared with the cutoff, `2` compared so while the colour of a texel is taken without it.
fn alpha_reading(mode: AlphaMode) -> [f32; 2] {
    match mode {
        AlphaMode::Cutout { cutoff } if hides_colour(mode) => [1.0, cutoff],
        AlphaMode::Cutout { cutoff } => [2.0, cutoff],
        AlphaMode::Opaque => [2.0, 0.0],
        _ => [0.0, 0.0],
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
