//! The materials a `.glb` lists, with the images its binary chunk holds.

use super::super::{alpha::AlphaMode, scene::PbrMaterial};
use super::{
    GlbError,
    buffers::Buffers,
    json::{JsonObject, JsonValue, extension},
};
use crate::{paint::Image, styling::linear_to_srgb};

/// The images of a file, by the textures that name them.
struct Textures {
    images: Vec<Option<Image>>,
    /// The image of each texture.
    sources: Vec<Option<usize>>,
}

impl Textures {
    fn read(root: &JsonObject, buffers: &Buffers<'_>) -> Self {
        let list = |name| root.get(name).and_then(JsonValue::as_arr).unwrap_or(&[]);
        Self {
            images: (list("images").iter())
                .map(|item| embedded_image(item, buffers))
                .collect(),
            sources: list("textures").iter().map(source).collect(),
        }
    }

    /// The image `info` names, and `None` where it names none or one that could not be read.
    fn image(&self, info: Option<&JsonValue>) -> Option<Image> {
        let texture = info?.as_obj()?.get("index")?.as_usize()?;
        let image = (*self.sources.get(texture)?)?;
        self.images.get(image)?.clone()
    }
}

/// The image `item` holds in the file, and `None` for one it only points to.
fn embedded_image(item: &JsonValue, buffers: &Buffers<'_>) -> Option<Image> {
    let view = item.as_obj()?.get("bufferView")?.as_usize()?;
    let bytes = buffers.view(view)?;
    let blocks = Image::from_ktx2_bytes(bytes).ok();
    #[cfg(feature = "decode")]
    let blocks = blocks.or_else(|| Image::decode_as_stored(bytes).ok());
    blocks
}

/// The image of the texture `item`: a plain one, or the `KTX2` one of `KHR_texture_basisu`.
fn source(item: &JsonValue) -> Option<usize> {
    let texture = item.as_obj()?;
    let named = |of: &JsonObject| of.get("source").and_then(JsonValue::as_usize);
    named(texture).or_else(|| named(extension(texture, "KHR_texture_basisu")?))
}

/// What glTF 2.0 gives a material that states nothing, and a primitive without a material: both
/// factors 1 and an alpha that is ignored, where [`PbrMaterial`]'s own default is a half-glossy
/// dielectric whose texture may have soft edges. An exporter leaves out what equals this default.
pub(super) fn gltf_default_material() -> PbrMaterial {
    PbrMaterial::default()
        .metallic(1.0)
        .roughness(1.0)
        .alpha_mode(AlphaMode::Opaque)
}

/// The materials `root` lists. One whose factors no material can have, a number past what an `f32`
/// holds, a glow or a cutoff below nothing, refuses the file, as a light with such values does.
pub(super) fn read_materials(
    root: &JsonObject,
    buffers: &Buffers<'_>,
) -> Result<Vec<PbrMaterial>, GlbError> {
    let textures = Textures::read(root, buffers);
    let Some(list) = root.get("materials").and_then(JsonValue::as_arr) else {
        return Ok(Vec::new());
    };
    list.iter()
        .map(|item| {
            let material = item.as_obj().map_or_else(gltf_default_material, |stated| {
                read_material(stated, &textures)
            });
            let cuts_below_nothing =
                matches!(material.alpha_mode, AlphaMode::Cutout { cutoff } if cutoff < 0.0);
            let glows_below_nothing = material.emissive.iter().any(|&glow| glow < 0.0);
            if !material.is_finite() || cuts_below_nothing || glows_below_nothing {
                return Err(GlbError::MalformedChunk);
            }
            Ok(material)
        })
        .collect()
}

fn read_material(stated: &JsonObject, textures: &Textures) -> PbrMaterial {
    let mut material = gltf_default_material();
    if let Some(surface) = stated
        .get("pbrMetallicRoughness")
        .and_then(JsonValue::as_obj)
    {
        material = read_surface(surface, textures, material);
    }
    if let Some(glow) = stated.get("emissiveFactor").and_then(JsonValue::as_f32_n) {
        material.emissive = glow;
    }
    if let Some(strength) = extension(stated, "KHR_materials_emissive_strength")
        .and_then(|glow| glow.get("emissiveStrength")?.as_f32())
    {
        material.emissive = material.emissive.map(|glow| glow * strength);
    }
    if let Some(glow) = textures.image(stated.get("emissiveTexture")) {
        material = material.emissive_map(glow);
    }
    // How much of a texture counts, `1` where the file states nothing.
    let part = |texture, name| {
        let info = stated.get(texture).and_then(JsonValue::as_obj);
        info.and_then(|info| info.get(name)?.as_f32())
            .unwrap_or(1.0)
    };
    if let Some(normals) = textures.image(stated.get("normalTexture")) {
        let scale = part("normalTexture", "scale");
        material = material.normal_map(normals).normal_scale(scale);
    }
    if let Some(open) = textures.image(stated.get("occlusionTexture")) {
        let strength = part("occlusionTexture", "strength");
        material = material.occlusion_map(open).occlusion_strength(strength);
    }
    match stated.get("alphaMode").and_then(JsonValue::as_str) {
        Some("BLEND") => material.alpha_mode = AlphaMode::Blend,
        Some("MASK") => {
            let cutoff = stated.get("alphaCutoff").and_then(JsonValue::as_f32);
            material.alpha_mode = AlphaMode::Cutout {
                cutoff: cutoff.unwrap_or(0.5),
            };
        }
        _ => {}
    }
    material.double_sided = stated.get("doubleSided").and_then(JsonValue::as_bool) == Some(true);
    material
}

/// `material` with the colour and the finish `surface` states.
fn read_surface(
    surface: &JsonObject,
    textures: &Textures,
    mut material: PbrMaterial,
) -> PbrMaterial {
    if let Some([red, green, blue, alpha]) =
        surface.get("baseColorFactor").and_then(JsonValue::as_f32_n)
    {
        let [red, green, blue] = [red, green, blue].map(linear_to_srgb);
        material.base_color = [red, green, blue, alpha];
    }
    if let Some(metallic) = surface.get("metallicFactor").and_then(JsonValue::as_f32) {
        material.metallic = metallic.clamp(0.0, 1.0);
    }
    if let Some(roughness) = surface.get("roughnessFactor").and_then(JsonValue::as_f32) {
        material.roughness = roughness.clamp(0.04, 1.0);
    }
    if let Some(color) = textures.image(surface.get("baseColorTexture")) {
        material = material.base_color_image(color);
    }
    if let Some(finish) = textures.image(surface.get("metallicRoughnessTexture")) {
        material = material.metallic_roughness_map(finish);
    }
    material
}
