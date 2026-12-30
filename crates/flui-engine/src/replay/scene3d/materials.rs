//! What the materials of a `Scene3d` resolve to: the textures each instance
//! samples, the group its batch binds and its per-instance vertex data.

use std::num::NonZeroU8;

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{AlphaMode, MaterialMap, MeshInstance3d, PbrMaterial, SurfaceContent},
};

use crate::resources::{
    GpuResources, image_range::ImageRangeBinding, texture_cache::TextureKey,
    texture_pool::PooledTexture,
};

use super::{
    bindings::{MaterialBinding, MaterialSampling},
    load_color_texture, load_data_texture,
    resources::FallbackTextures,
    uniforms::MeshInstance,
};

/// What the texels of a material's base colour are.
#[derive(Clone, Copy)]
enum BaseTexels {
    /// The material names no texture, or its image did not load.
    White,
    /// An image whose colours are not multiplied by their alpha.
    StraightImage,
    /// An image whose colours are multiplied by their alpha, or opaque, or a live 2D surface, which
    /// holds encoded colours whatever the target is.
    Premultiplied,
}

impl BaseTexels {
    /// The mode `pbr.wgsl` reads in `pbr_params.w`.
    const fn mode(self) -> f32 {
        match self {
            Self::White => 0.0,
            Self::StraightImage => 1.0,
            Self::Premultiplied => 2.0,
        }
    }
}

/// The textures of one instance's material, `None` where it names none or its
/// image did not load.
pub(super) struct MaterialViews {
    base: Option<wgpu::TextureView>,
    base_range: Option<ImageRangeBinding>,
    base_texels: BaseTexels,
    /// Whether the levels of `base` after the first hold how much of a cut-out is there.
    holds_shares: bool,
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

    /// What the material of `inst`, the one resolved, binds: its own textures, and the stand-ins that leave
    /// its factors as they are for those it lacks.
    pub(super) fn binding(
        &self,
        inst: &MeshInstance3d,
        fallbacks: &FallbackTextures,
        sdr_range: &ImageRangeBinding,
    ) -> MaterialBinding {
        let or = |view: &Option<wgpu::TextureView>, fallback: &wgpu::TextureView| {
            view.as_ref().unwrap_or(fallback).clone()
        };
        MaterialBinding {
            samplings: samplings(inst, self),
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
        let mut holds_shares = false;
        let (base_view, base_range, base_texels) = match &inst.material.base_color_texture {
            Some(SurfaceContent::Image(img)) => {
                let loaded = load_color_texture(resources, color_key(img, &inst.material));
                complete &= loaded.is_some();
                holds_shares = loaded.as_ref().is_some_and(|texture| texture.holds_shares);
                match loaded {
                    Some(texture) if texture.is_premultiplied => {
                        (Some(texture.view), texture.range, BaseTexels::Premultiplied)
                    }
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
                BaseTexels::Premultiplied,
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
            holds_shares,
            metallic_roughness: data(&material.metallic_roughness_texture),
            normal: data(&material.normal_texture),
            emissive: data(&material.emissive_texture),
            occlusion: data(&material.occlusion_texture),
        });
    }
    complete
}

/// The per-instance vertex data of `inst`, whose material resolved to `views`.
pub(super) fn mesh_instance(inst: &MeshInstance3d, views: &MaterialViews) -> MeshInstance {
    let mut normal_cols = normal_matrix_cols(&inst.transform);
    normal_cols[0][3] = inst.material.occlusion_strength.clamp(0.0, 1.0);
    let [reading, cutoff] = alpha_reading(inst.material.alpha_mode, views.holds_shares);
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
            views.base_texels.mode(),
        ],
        emissive: [
            inst.material.emissive[0],
            inst.material.emissive[1],
            inst.material.emissive[2],
            map_reading(&inst.material, views),
        ],
    }
}

/// How the base colour of `inst` is read, and each of the [`MAPS`], which lie at the second coordinates only where the
/// mesh has them. A map the material lacks is read as its base colour is,
/// so that two materials that show the same bind the same.
fn samplings(inst: &MeshInstance3d, views: &MaterialViews) -> [MaterialSampling; 5] {
    let material = &inst.material;
    let has_second = inst.mesh.second_uvs().is_some();
    let first = MaterialSampling {
        wrap: material.effective_wrap(),
        pixelated: material.shows_pixels(),
    };
    let second = MaterialSampling {
        wrap: material.second_maps.wrap,
        pixelated: material.second_maps.pixelated,
    };
    let of = |map, view: &Option<wgpu::TextureView>| match view {
        Some(_) if has_second && material.second_maps.maps.contains(map) => second,
        _ => first,
    };
    [
        first,
        of(MaterialMap::MetallicRoughness, &views.metallic_roughness),
        of(MaterialMap::Normal, &views.normal),
        of(MaterialMap::Emissive, &views.emissive),
        of(MaterialMap::Occlusion, &views.occlusion),
    ]
}

/// How `pbr.wgsl` reads the maps of a surface. The first two bits say where its finish is: `0` in the factors of the
/// material, `1` in its map too, `2` nowhere, for no light reaches it. Each of the next is one of [`MAPS`], read at
/// the second coordinates.
fn map_reading(material: &PbrMaterial, views: &MaterialViews) -> f32 {
    let finish = match (material.unlit, &views.metallic_roughness) {
        (true, _) => 2,
        (false, Some(_)) => 1,
        (false, None) => 0,
    };
    let second = |(at, &map)| u8::from(material.second_maps.maps.contains(map)) << (at + 2);
    f32::from(
        MAPS.iter()
            .enumerate()
            .map(second)
            .fold(finish, |all, bit| all | bit),
    )
}

/// The maps that may be read at the second coordinates, in the order of their bits.
const MAPS: [MaterialMap; 4] = [
    MaterialMap::MetallicRoughness,
    MaterialMap::Normal,
    MaterialMap::Emissive,
    MaterialMap::Occlusion,
];

/// The texture of `image` as the base colour of `material`. A texel of no alpha must not bleed its
/// colour into its neighbours', but where it is seen the texture keeps the colour it stores.
fn color_key(image: &Image, material: &PbrMaterial) -> TextureKey {
    match material.alpha_mode {
        AlphaMode::Opaque => TextureKey::as_given(image, true),
        // No texel is there.
        AlphaMode::Cutout { cutoff } if cutoff > material.base_color[3] => {
            TextureKey::standalone(image, true)
        }
        AlphaMode::Cutout { cutoff } => match least_alpha(cutoff, material.base_color[3]) {
            Some(least) => TextureKey::cutout(image, least),
            None => TextureKey::as_given(image, true),
        },
        _ => TextureKey::standalone(image, true),
    }
}

/// The least alpha of a texel, in steps of 1/255, that reaches `cutoff` once it is multiplied by
/// `base`; `None` where every texel does.
fn least_alpha(cutoff: f32, base: f32) -> Option<NonZeroU8> {
    // A thousandth of a step for a cutoff written as a level over 255.
    let level = (cutoff / base * 255.0 - 1e-3).ceil().clamp(1.0, 255.0);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number of at most 255"
    )]
    NonZeroU8::new(level as u8).filter(|_| cutoff > 0.0)
}

/// How `pbr.wgsl` reads the alpha of a material, and the cutoff of a cut-out: `0` as it is, `1`
/// compared with the cutoff, `2` so at the first level of a texture whose others hold how much is
/// there, `3` compared so while the colour of a texel is taken without it.
fn alpha_reading(mode: AlphaMode, holds_shares: bool) -> [f32; 2] {
    match mode {
        AlphaMode::Cutout { cutoff } if cutoff <= 0.0 => [3.0, cutoff],
        AlphaMode::Cutout { cutoff } if holds_shares => [2.0, cutoff],
        AlphaMode::Cutout { cutoff } => [1.0, cutoff],
        AlphaMode::Opaque => [3.0, 0.0],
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
