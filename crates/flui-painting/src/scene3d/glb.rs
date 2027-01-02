//! Zero-dependency Khronos **glTF 2.0** parser, of the binary container (`.glb`) and of the JSON with files
//! beside it (`.gltf`), and encoder of the container, for [`Mesh3d`], [`Scene3d`] and [`Model3d`].
//!
//! Validates untrusted `.glb` headers, `JSON` (`0x4E4F534A`) and `BIN`
//! (`0x004E4942`) chunks, `bufferViews`, `accessors`, node hierarchies (`matrix`
//! and `translation`/`rotation`/`scale` TRS), skins, morph targets, `pbrMetallicRoughness` materials,
//! embedded `KTX2` textures, `KHR_lights_punctual` lights, the integers of `KHR_mesh_quantization` and the
//! views `KHR_meshopt_compression` packs, and with the feature `draco` the primitives
//! `KHR_draco_mesh_compression` packs, without pulling
//! `gltf` or `serde_json` into production dependencies.

mod animations;
mod buffers;
mod coordinates;
#[cfg(feature = "draco")]
mod draco;
mod files;
mod json;
mod lights;
mod materials;
mod meshes;
mod meshopt;
mod nodes;
mod reference;
mod skins;
mod targets;
mod writer;

use super::{
    mesh::Mesh3d,
    model::{Model3d, ModelParts, Motion},
    scene::Scene3d,
};
use buffers::Buffers;
use files::Files;
pub use files::{ModelFile3d, NeededFile3d};
use json::{JsonObject, JsonValue};
use nodes::PlacedNodes;
use std::ops::Range;

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const GLB_VERSION_2: u32 = 2;
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_BIN: u32 = 0x004E_4942; // "BIN\0"
const MAX_GLB_BYTES: usize = 256 * 1024 * 1024;
/// Maximum triangle mesh primitives admitted across a single `.glb` asset (`1_024`).
pub const MAX_GLB_PRIMITIVES: usize = 1_024;
/// Maximum decoded vertices admitted across all primitives in a `.glb` asset (`1_048_576`).
pub const MAX_GLB_TOTAL_VERTICES: usize = 1_048_576;

/// The extensions a file may require, beside that of the feature `draco`.
const READ_EXTENSIONS: [&str; 8] = [
    meshopt::EXTENSIONS[0],
    meshopt::EXTENSIONS[1],
    "KHR_lights_punctual",
    "KHR_materials_emissive_strength",
    "KHR_materials_unlit",
    "KHR_mesh_quantization",
    "KHR_texture_basisu",
    "KHR_texture_transform",
];

/// Error returned when parsing a glTF 2.0 file (`.glb`, or `.gltf` with the files beside it) or encoding one.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlbError {
    /// Header magic, version (`2`), or total byte length of a `.glb` is invalid, or a `.gltf` states no version `2`.
    #[error("no glTF 2.0 file: its header or its version is invalid")]
    InvalidHeader,
    /// Chunk bounds overflow or JSON chunk is missing/malformed.
    #[error("malformed glTF 2.0 JSON or BIN chunk")]
    MalformedChunk,
    /// Accessor or bufferView references out-of-bounds bytes or unsupported component type.
    #[error("invalid or out-of-bounds glTF 2.0 accessor or bufferView")]
    InvalidAccessor,
    /// `.glb` contains no triangle mesh primitives.
    #[error("glTF 2.0 asset contains no triangle mesh primitives")]
    EmptyScene,
    /// Node hierarchy contains a cycle or exceeds maximum depth.
    #[error("glTF 2.0 node hierarchy exceeds maximum depth")]
    NodeHierarchyCycle,
    /// The file requires an extension of glTF that is not read, and would be drawn as another without it.
    /// `KHR_draco_mesh_compression` is read with the feature `draco`.
    #[error("the glTF 2.0 asset requires the extension `{0}`, which is not read")]
    UnreadExtension(String),
    /// A buffer is in no file beside the glTF one: its URI has a scheme, is absolute or leaves the folder.
    #[error("the glTF 2.0 asset has a buffer at {0:?}, which is no file beside it")]
    UnreachableFile(String),
    /// A file that holds a buffer was not [brought](ModelFile3d::bring).
    #[error("the glTF 2.0 asset needs the file {0:?}, which was not brought")]
    MissingFile(String),
    /// A file was brought that the asset does not name, or that is shorter than the buffer it holds.
    #[error("the file {0:?} is not named by the glTF 2.0 asset, or is shorter than its buffer")]
    WrongFile(String),
    /// The asset and the files beside it have more than 256 MiB together.
    #[error("the glTF 2.0 asset and the files beside it have more than 256 MiB together")]
    TooLarge,
}

impl Mesh3d {
    /// Parses the first triangle mesh primitive from a Khronos glTF 2.0 `.glb` buffer.
    ///
    /// # Errors
    /// Returns [`GlbError`] if the `.glb` header, JSON, or binary accessors are invalid,
    /// [`GlbError::UnreadExtension`] for one that requires what is not read, such as Draco compression
    /// without the feature `draco`,
    /// and [`GlbError::EmptyScene`] for a valid file with no triangle mesh primitive.
    pub fn from_glb_bytes(bytes: &[u8]) -> Result<Self, GlbError> {
        let scene = Scene3d::from_glb_bytes(bytes)?;
        scene
            .instances()
            .first()
            .map(|inst| inst.mesh.clone())
            .ok_or(GlbError::EmptyScene)
    }
}

impl Scene3d {
    /// Parses a complete [`Scene3d`] (node hierarchy, meshes, and PBR metallic-roughness
    /// materials + embedded `KTX2` textures) from a Khronos glTF 2.0 `.glb` buffer.
    ///
    /// One that names files beside it is read whole by a [`ModelFile3d`]. Here a buffer in such a file refuses it, and
    /// a picture in one is left out.
    ///
    /// A file whose nodes place `KHR_lights_punctual` lights is lit by them, in the order the
    /// nodes are walked, and not by [`DirectionalLight3d::default`](super::DirectionalLight3d).
    /// An `intensity` is taken as the file states it, and none casts a shadow, about which
    /// glTF says nothing. A file that places no light keeps the light of [`Scene3d::new`], and
    /// every file keeps its [`EnvironmentLight3d`](super::EnvironmentLight3d).
    ///
    /// The maps of a material are read at up to two pairs of texture coordinates, a set moved as
    /// `KHR_texture_transform` says each. The first is that of its first map, in the order base colour,
    /// metallic-roughness, normal, emissive, occlusion, whether its picture could be read or not, and the second
    /// that of the first map read at others, which the mesh has as its
    /// [second](super::Mesh3d::with_second_uvs). A map the file reads at a third is left out, with the glow it
    /// would have placed. What the maps at each pair show past their sides, and whether they are pixelated, is what
    /// the sampler of the first of them says.
    ///
    /// # Errors
    /// Returns [`GlbError`] if the `.glb` container, JSON schema, or binary accessors are invalid,
    /// [`GlbError::UnreadExtension`] for one that requires what is not read, such as Draco compression
    /// without the feature `draco`,
    /// and [`GlbError::EmptyScene`] for a valid file with no triangle mesh primitive.
    pub fn from_glb_bytes(bytes: &[u8]) -> Result<Self, GlbError> {
        let model = read(bytes, |_, _, _| Ok(Vec::new()))?;
        Ok(model.scene())
    }
}

impl Model3d {
    /// Reads a `.glb` as [`Scene3d::from_glb_bytes`] does, and keeps its nodes and the `animations` that
    /// move, turn or scale them or change the shape of what they hold.
    ///
    /// A mesh of a node with a `skin` follows the joints of it, up to [`MAX_VERTEX_JOINTS`](super::MAX_VERTEX_JOINTS) a vertex, and the node
    /// does not move it. The morph `targets` of a mesh move its positions, normals and tangents, and have the
    /// names of `extras.targetNames`. The properties an extension animates move nothing.
    ///
    /// # Errors
    /// What [`Scene3d::from_glb_bytes`] refuses, and an animation that glTF does not allow: keys whose
    /// times do not rise, as many values as fit no interpolation, a rotation of no length, two channels
    /// for one property of a node, or one that moves, turns or scales a node placed by a matrix.
    pub fn from_glb_bytes(bytes: &[u8]) -> Result<Self, GlbError> {
        read(bytes, animations::read_animations)
    }
}

/// The model of the container `bytes`, with the animations `animations` reads from it.
fn read(
    bytes: &[u8],
    animations: impl FnOnce(&JsonObject, &Buffers<'_>, &PlacedNodes) -> Result<Vec<Motion>, GlbError>,
) -> Result<Model3d, GlbError> {
    let (json, binary) = chunks(bytes)?;
    let root = read_root(&bytes[json])?;
    read_model(&root, Files::of_container(&bytes[binary]), animations)
}

/// The JSON of a glTF file, which requires nothing that is not read.
fn read_root(json: &[u8]) -> Result<JsonObject, GlbError> {
    let json = std::str::from_utf8(json).map_err(|_| GlbError::MalformedChunk)?;
    let Some(JsonValue::Obj(root)) = json::parse_json(json) else {
        return Err(GlbError::MalformedChunk);
    };
    check_required(&root)?;
    Ok(root)
}

/// The model `root` says, whose bytes are in `files`.
fn read_model(
    root: &JsonObject,
    files: Files<'_>,
    animations: impl FnOnce(&JsonObject, &Buffers<'_>, &PlacedNodes) -> Result<Vec<Motion>, GlbError>,
) -> Result<Model3d, GlbError> {
    let mut buffers = Buffers::read(root, files)?;
    let materials = materials::read_materials(root, &buffers)?;
    let meshes = meshes::read_meshes(root, &mut buffers, &materials)?;
    let placed_nodes = nodes::place(root, &meshes)?;
    let skins = skins::read_skins(root, &buffers, &placed_nodes)?;
    let motions = animations(root, &buffers, &placed_nodes)?;
    if placed_nodes.instance_motions.is_empty() {
        return Err(GlbError::EmptyScene);
    }
    let parts = ModelParts {
        scene: placed_nodes.scene,
        nodes: placed_nodes.nodes,
        instance_motions: placed_nodes.instance_motions,
        skins,
        weights: placed_nodes.weights,
        lights: placed_nodes.lights,
        motions,
    };
    Model3d::try_new(parts).ok_or(GlbError::MalformedChunk)
}

/// Whether `root` requires the extension `name`.
#[cfg(feature = "draco")]
fn requires(root: &JsonObject, name: &str) -> bool {
    let required = root.get("extensionsRequired").and_then(JsonValue::as_arr);
    let mut required = required.unwrap_or_default().iter();
    required.any(|stated| stated.as_str() == Some(name))
}

/// Whether a file may require the extension `name`.
fn is_read(name: &str) -> bool {
    #[cfg(feature = "draco")]
    if name == draco::EXTENSION {
        return true;
    }
    READ_EXTENSIONS.contains(&name)
}

/// Refuses the file whose `extensionsRequired` names one that is not read.
fn check_required(root: &JsonObject) -> Result<(), GlbError> {
    let Some(required) = root.get("extensionsRequired") else {
        return Ok(());
    };
    for name in required.as_arr().ok_or(GlbError::MalformedChunk)? {
        let name = name.as_str().ok_or(GlbError::MalformedChunk)?;
        if !is_read(name) {
            return Err(GlbError::UnreadExtension(name.to_owned()));
        }
    }
    Ok(())
}

/// Where the JSON chunk of the container `bytes` is, and its binary one, empty where it has none. The first of
/// each kind counts, and a chunk of another kind is passed over.
fn chunks(bytes: &[u8]) -> Result<(Range<usize>, Range<usize>), GlbError> {
    let word = |at: usize| {
        let word = bytes.get(at..).and_then(|rest| rest.first_chunk::<4>());
        word.map(|word| u32::from_le_bytes(*word))
    };
    let length = word(8).map(|length| length as usize);
    let length = length.filter(|&length| length <= bytes.len());
    let is_container = word(0) == Some(GLB_MAGIC) && word(4) == Some(GLB_VERSION_2);
    let (true, true, Some(length)) = (is_container, bytes.len() <= MAX_GLB_BYTES, length) else {
        return Err(GlbError::InvalidHeader);
    };

    let (mut json, mut binary) = (None, None);
    let mut at = 12;
    while let (true, Some(size), Some(kind)) = (at + 8 <= length, word(at), word(at + 4)) {
        let start = at + 8;
        let end = start.checked_add(size as usize);
        let end = end.filter(|&end| end <= length);
        let end = end.ok_or(GlbError::MalformedChunk)?;
        let chunk = start..end;
        match kind {
            CHUNK_JSON => json = json.or(Some(chunk)),
            CHUNK_BIN => binary = binary.or(Some(chunk)),
            _ => {}
        }
        at = end;
    }
    Ok((
        json.ok_or(GlbError::MalformedChunk)?,
        binary.unwrap_or_default(),
    ))
}
