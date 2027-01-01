//! The materials a glTF file lists, with their images.

use std::collections::BTreeMap;

use super::super::{
    alpha::AlphaMode,
    scene::PbrMaterial,
    second_uvs::{MaterialMap, MaterialMaps, SecondMaps},
    texture_wrap::TextureWrap,
};
use super::{
    GlbError,
    buffers::Buffers,
    coordinates::Coordinates,
    files,
    json::{JsonObject, JsonValue, extension, whole_number},
    reference,
};
use crate::{
    paint::{Image, KTX2_MAGIC},
    styling::linear_to_srgb,
};

/// How a file has a texture read, of what [`PbrMaterial`] can say. How it goes away is not taken: FLUI always mixes
/// texels there.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sampling {
    wrap: [TextureWrap; 2],
    pixelated: bool,
}

/// What glTF gives a texture without a sampler.
impl Default for Sampling {
    fn default() -> Self {
        Self {
            wrap: [TextureWrap::Repeat; 2],
            pixelated: false,
        }
    }
}

impl Sampling {
    /// The one `sampler` states. A number that glTF gives no meaning refuses the file.
    fn read(sampler: &JsonObject) -> Result<Self, GlbError> {
        let wrap = |name| match whole_number(sampler, name)? {
            None | Some(10_497) => Ok(TextureWrap::Repeat),
            Some(33_071) => Ok(TextureWrap::Clamp),
            Some(33_648) => Ok(TextureWrap::Mirror),
            Some(_) => Err(GlbError::MalformedChunk),
        };
        let pixelated = match whole_number(sampler, "magFilter")? {
            None | Some(9_729) => false,
            Some(9_728) => true,
            Some(_) => return Err(GlbError::MalformedChunk),
        };
        Ok(Self {
            wrap: [wrap("wrapS")?, wrap("wrapT")?],
            pixelated,
        })
    }
}

/// The images of a file, by the textures that name them.
struct Textures {
    images: Vec<Option<Image>>,
    /// The image of each texture.
    sources: Vec<Option<usize>>,
    /// How each texture is read.
    samplings: Vec<Sampling>,
}

impl Textures {
    fn read(root: &JsonObject, buffers: &Buffers<'_>) -> Result<Self, GlbError> {
        let list = |name| root.get(name).and_then(JsonValue::as_arr).unwrap_or(&[]);
        let samplers = (list("samplers").iter())
            .map(|sampler| {
                sampler
                    .as_obj()
                    .map_or(Ok(Sampling::default()), Sampling::read)
            })
            .collect::<Result<Vec<_>, _>>()?;
        let sampling = |texture: &JsonValue| match texture.as_obj() {
            Some(texture) => match whole_number(texture, "sampler")? {
                Some(at) => samplers.get(at).copied().ok_or(GlbError::MalformedChunk),
                None => Ok(Sampling::default()),
            },
            None => Ok(Sampling::default()),
        };
        let samplings = (list("textures").iter())
            .map(sampling)
            .collect::<Result<_, _>>()?;
        Ok(Self {
            images: read_images(list("images"), buffers),
            sources: list("textures").iter().map(source).collect(),
            samplings,
        })
    }

    /// The image of the texture `at`, and `None` where there is none or it could not be read.
    fn image(&self, at: usize) -> Option<Image> {
        let image = (*self.sources.get(at)?)?;
        self.images.get(image)?.clone()
    }
}

/// What a material has of a map it names.
enum MapReference {
    Map(Image),
    /// Nothing of a picture that is there but is read at a third pair of coordinates: it would lie on the wrong
    /// places.
    LeftOut,
    /// None is named, or its picture could not be read. The factor beside it and the coordinates stay for one
    /// an application puts there.
    Nothing,
}

/// The maps of one material as they are taken from the file, read at one or two pairs of coordinates: a mesh has
/// so many.
struct Maps<'a> {
    textures: &'a Textures,
    /// Those of the first map the material names.
    coordinates: Option<Coordinates>,
    /// Those of the first map that is read at others, and its sampling.
    second: Option<(Coordinates, Sampling)>,
    /// The maps read at the second.
    at_second: MaterialMaps,
    /// That of the first map.
    sampling: Option<Sampling>,
}

impl Maps<'_> {
    /// The map `info`, a `textureInfo`, names, which is `map` of the material, or the base colour.
    fn take(
        &mut self,
        map: Option<MaterialMap>,
        info: Option<&JsonValue>,
    ) -> Result<MapReference, GlbError> {
        let Some(info) = info.and_then(JsonValue::as_obj) else {
            return Ok(MapReference::Nothing);
        };
        let Some(texture) = info.get("index").and_then(JsonValue::as_usize) else {
            return Ok(MapReference::Nothing);
        };
        let coordinates = Coordinates::read(info)?;
        let sampling = self
            .textures
            .samplings
            .get(texture)
            .copied()
            .unwrap_or_default();
        self.sampling.get_or_insert(sampling);
        let first = self.coordinates.get_or_insert_with(|| coordinates.clone());
        let mut has_a_place = *first == coordinates;
        if let (false, Some(map)) = (has_a_place, map) {
            let (second, _) = (self.second).get_or_insert_with(|| (coordinates.clone(), sampling));
            has_a_place = *second == coordinates;
            if has_a_place {
                self.at_second = self.at_second.with(map);
            }
        }
        Ok(match self.textures.image(texture) {
            Some(image) if has_a_place => MapReference::Map(image),
            Some(_) => MapReference::LeftOut,
            None => MapReference::Nothing,
        })
    }
}

/// A material of a file, and where its maps lie on what it paints.
#[derive(Clone)]
pub(super) struct FileMaterial {
    pub(super) material: PbrMaterial,
    pub(super) coordinates: Coordinates,
    /// Those of the maps at the second set of a mesh, where one is.
    pub(super) second: Option<Coordinates>,
}

/// What glTF 2.0 gives a material that states nothing, and a primitive without a material: both
/// factors 1 and an alpha that is ignored, where [`PbrMaterial`]'s own default is a half-glossy
/// dielectric whose texture may have soft edges. An exporter leaves out what equals this default.
impl Default for FileMaterial {
    fn default() -> Self {
        let material = PbrMaterial::default()
            .metallic(1.0)
            .roughness(1.0)
            .alpha_mode(AlphaMode::Opaque);
        Self {
            material,
            coordinates: Coordinates::default(),
            second: None,
        }
    }
}

/// The images `list` holds or names, and `None` for one that is not at hand or cannot be read. A view and a file
/// many of them name are decoded once, however a URI spells the path.
/// The pictures past [`MAX_PICTURE_BYTES`] are left out.
fn read_images(list: &[JsonValue], buffers: &Buffers<'_>) -> Vec<Option<Image>> {
    let files = buffers.files();
    let mut decoded = BTreeMap::new();
    let mut room = MAX_PICTURE_BYTES;
    let images = list.iter().map(|item| {
        let view = item.as_obj()?.get("bufferView");
        let view = view.and_then(JsonValue::as_usize);
        let place = match (view, files::uri(item)) {
            (Some(view), _) => ImagePlace::View(view),
            (None, None) => return None,
            (None, Some(uri)) if reference::is_embedded(uri) => {
                return image_of(&files.named(uri)?, &mut room);
            }
            (None, Some(uri)) => ImagePlace::Beside(files.path(uri)?),
        };
        let image = decoded
            .entry(place)
            .or_insert_with_key(|place| match place {
                ImagePlace::View(view) => image_of(buffers.view(*view)?, &mut room),
                ImagePlace::Beside(path) => image_of(files.at(path)?, &mut room),
            });
        image.clone()
    });
    images.collect()
}

/// Bytes that several images may name.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum ImagePlace {
    View(usize),
    /// The path of a file beside this one.
    Beside(String),
}

/// The most bytes the pictures of a file may take together, four for each texel or as many as blocks have: 2 GiB, and
/// 1 GiB where a program can address no more than four. A picture of a few kilobytes may stand for 256 MiB, and many
/// images may each name it by a view of its own.
const MAX_PICTURE_BYTES: u64 = if cfg!(target_pointer_width = "32") {
    1 << 30
} else {
    1 << 31
};

/// The picture `bytes` are, which takes what it has decoded from `room` before it is, and `None` for one that cannot
/// be read or takes more than there is.
fn image_of(bytes: &[u8], room: &mut u64) -> Option<Image> {
    let mut take = |size: u64| {
        *room = room.checked_sub(size)?;
        Some(())
    };
    if bytes.starts_with(&KTX2_MAGIC) {
        take(bytes.len() as u64)?;
        return Image::from_ktx2_bytes(bytes).ok();
    }
    #[cfg(feature = "decode")]
    {
        let header = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
        let (width, height) = header.ok()?.into_dimensions().ok()?;
        take((u64::from(width) * u64::from(height)).saturating_mul(4))?;
        Image::decode_as_stored(bytes).ok()
    }
    #[cfg(not(feature = "decode"))]
    None
}

/// The image of the texture `item`: a plain one, or the `KTX2` one of `KHR_texture_basisu`.
pub(super) fn source(item: &JsonValue) -> Option<usize> {
    let texture = item.as_obj()?;
    let named = |of: &JsonObject| of.get("source").and_then(JsonValue::as_usize);
    named(texture).or_else(|| named(extension(texture, "KHR_texture_basisu")?))
}

/// The materials `root` lists. One whose factors no material can have, a number past what an `f32`
/// holds, a glow or a cutoff below nothing, refuses the file, as a light with such values does.
pub(super) fn read_materials(
    root: &JsonObject,
    buffers: &Buffers<'_>,
) -> Result<Vec<FileMaterial>, GlbError> {
    let textures = Textures::read(root, buffers)?;
    let Some(list) = root.get("materials").and_then(JsonValue::as_arr) else {
        return Ok(Vec::new());
    };
    list.iter()
        .map(|item| {
            let Some(stated) = item.as_obj() else {
                return Ok(FileMaterial::default());
            };
            let read = read_material(stated, &textures)?;
            let material = &read.material;
            let cuts_below_nothing =
                matches!(material.alpha_mode, AlphaMode::Cutout { cutoff } if cutoff < 0.0);
            let glows_below_nothing = material.emissive.iter().any(|&glow| glow < 0.0);
            if !material.is_finite() || cuts_below_nothing || glows_below_nothing {
                return Err(GlbError::MalformedChunk);
            }
            Ok(read)
        })
        .collect()
}

fn read_material(stated: &JsonObject, textures: &Textures) -> Result<FileMaterial, GlbError> {
    let mut maps = Maps {
        textures,
        coordinates: None,
        second: None,
        at_second: MaterialMaps::default(),
        sampling: None,
    };
    let mut material = FileMaterial::default().material;
    if let Some(surface) = stated
        .get("pbrMetallicRoughness")
        .and_then(JsonValue::as_obj)
    {
        material = read_surface(surface, &mut maps, material)?;
    }
    if let Some(glow) = stated.get("emissiveFactor").and_then(JsonValue::as_f32_n) {
        material.emissive = glow;
    }
    if let Some(strength) = extension(stated, "KHR_materials_emissive_strength")
        .and_then(|glow| glow.get("emissiveStrength")?.as_f32())
    {
        material.emissive = material.emissive.map(|glow| glow * strength);
    }
    // How much of a texture counts, `1` where the file states nothing.
    let part = |texture, name| {
        let info = stated.get(texture).and_then(JsonValue::as_obj);
        info.and_then(|info| info.get(name)?.as_f32())
            .unwrap_or(1.0)
    };
    if let MapReference::Map(normals) =
        maps.take(Some(MaterialMap::Normal), stated.get("normalTexture"))?
    {
        let scale = part("normalTexture", "scale");
        material = material.normal_map(normals).normal_scale(scale);
    }
    match maps.take(Some(MaterialMap::Emissive), stated.get("emissiveTexture"))? {
        MapReference::Map(glow) => material = material.emissive_map(glow),
        // The factor is for the texels that glow. Without them the whole surface would.
        MapReference::LeftOut => material.emissive = [0.0; 3],
        MapReference::Nothing => {}
    }
    if let MapReference::Map(open) =
        maps.take(Some(MaterialMap::Occlusion), stated.get("occlusionTexture"))?
    {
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
    if let Some(sampling) = maps.sampling {
        // Left unsaid along an axis where it is what an image does, so that an interface ends at its sides there.
        material.wrap =
            (sampling.wrap).map(|wrap| Some(wrap).filter(|wrap| *wrap != TextureWrap::Repeat));
        material.pixelated = sampling.pixelated;
    }
    if let Some((_, sampling)) = &maps.second {
        let Sampling { wrap, pixelated } = *sampling;
        material.second_maps = SecondMaps {
            maps: maps.at_second,
            wrap,
            pixelated,
        };
    }
    material.unlit = extension(stated, "KHR_materials_unlit").is_some();
    Ok(FileMaterial {
        material,
        coordinates: maps.coordinates.unwrap_or_default(),
        second: maps.second.map(|(coordinates, _)| coordinates),
    })
}

/// `material` with the colour and the finish `surface` states.
fn read_surface(
    surface: &JsonObject,
    maps: &mut Maps<'_>,
    mut material: PbrMaterial,
) -> Result<PbrMaterial, GlbError> {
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
    if let MapReference::Map(color) = maps.take(None, surface.get("baseColorTexture"))? {
        material = material.base_color_image(color);
    }
    let finish = surface.get("metallicRoughnessTexture");
    if let MapReference::Map(finish) = maps.take(Some(MaterialMap::MetallicRoughness), finish)? {
        material = material.metallic_roughness_map(finish);
    }
    Ok(material)
}
