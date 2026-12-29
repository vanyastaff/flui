//! Zero-dependency Khronos **glTF 2.0** binary container (`.glb`) parser and
//! encoder for [`Mesh3d`] and [`Scene3d`].
//!
//! Validates untrusted `.glb` headers, `JSON` (`0x4E4F534A`) and `BIN`
//! (`0x004E4942`) chunks, `bufferViews`, `accessors`, node hierarchies (`matrix`
//! and `translation`/`rotation`/`scale` TRS), `pbrMetallicRoughness` materials,
//! embedded `KTX2` textures and `KHR_lights_punctual` lights without pulling
//! `gltf` or `serde_json` into production dependencies.

use flui_foundation::geometry::Matrix4;
use rustc_hash::FxHashMap;

use crate::paint::Image;
use crate::styling::{linear_to_srgb, srgb_to_linear};

use super::{
    alpha::AlphaMode,
    camera::Camera3d,
    mesh::{MAX_MESH_INDICES, MAX_MESH_VERTICES, Mesh3d, Vertex3d, compute_normals_and_tangents},
    scene::{MeshInstance3d, PbrMaterial, Scene3d},
};

mod lights;

use lights::{Lights, PlacedLight, light_scene};

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const GLB_VERSION_2: u32 = 2;
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_BIN: u32 = 0x004E_4942; // "BIN\0"
const MAX_GLB_BYTES: usize = 256 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 32;
const MAX_NODE_DEPTH: usize = 64;
const MAX_SCENE_INSTANCES: usize = 16_384;
/// Lights a file may place, far past what a scene draws: an application may choose among them.
const MAX_SCENE_LIGHTS: usize = 1_024;
/// Maximum triangle mesh primitives admitted across a single `.glb` asset (`1_024`).
pub const MAX_GLB_PRIMITIVES: usize = 1_024;
/// Maximum decoded vertices admitted across all primitives in a `.glb` asset (`1_048_576`).
pub const MAX_GLB_TOTAL_VERTICES: usize = 1_048_576;

/// Error returned when parsing or encoding a binary glTF 2.0 (`.glb`) container.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GlbError {
    /// Header magic, version (`2`), or total byte length is invalid.
    #[error("invalid glTF 2.0 binary (.glb) header")]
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
}

impl Mesh3d {
    /// Parses the first triangle mesh primitive from a Khronos glTF 2.0 `.glb` buffer.
    ///
    /// # Errors
    /// Returns [`GlbError`] if the `.glb` header, JSON, or binary accessors are invalid,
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
    /// A file whose nodes place `KHR_lights_punctual` lights is lit by them, in the order the
    /// nodes are walked, and not by [`DirectionalLight3d::default`](super::DirectionalLight3d).
    /// An `intensity` is taken as the file states it, and none casts a shadow, about which
    /// glTF says nothing. A file that places no light keeps the light of [`Scene3d::new`], and
    /// every file keeps its [`EnvironmentLight3d`](super::EnvironmentLight3d).
    ///
    /// # Errors
    /// Returns [`GlbError`] if the `.glb` container, JSON schema, or binary accessors are invalid,
    /// and [`GlbError::EmptyScene`] for a valid file with no triangle mesh primitive.
    pub fn from_glb_bytes(bytes: &[u8]) -> Result<Self, GlbError> {
        if bytes.len() < 20 || bytes.len() > MAX_GLB_BYTES {
            return Err(GlbError::InvalidHeader);
        }
        let magic = read_u32_le(bytes, 0)?;
        let version = read_u32_le(bytes, 4)?;
        let declared_len = read_u32_le(bytes, 8)? as usize;
        if magic != GLB_MAGIC || version != GLB_VERSION_2 || declared_len > bytes.len() {
            return Err(GlbError::InvalidHeader);
        }

        let mut offset = 12usize;
        let mut json_slice: Option<&[u8]> = None;
        let mut bin_slice: &[u8] = &[];

        while offset + 8 <= declared_len {
            let chunk_len = read_u32_le(bytes, offset)? as usize;
            let chunk_type = read_u32_le(bytes, offset + 4)?;
            let data_start = offset + 8;
            let data_end = data_start
                .checked_add(chunk_len)
                .ok_or(GlbError::MalformedChunk)?;
            if data_end > declared_len {
                return Err(GlbError::MalformedChunk);
            }
            let payload = &bytes[data_start..data_end];
            match chunk_type {
                CHUNK_JSON if json_slice.is_none() => json_slice = Some(payload),
                CHUNK_BIN if bin_slice.is_empty() => bin_slice = payload,
                _ => {}
            }
            offset = data_end;
        }

        let json_bytes = json_slice.ok_or(GlbError::MalformedChunk)?;
        let json_str = std::str::from_utf8(json_bytes).map_err(|_| GlbError::MalformedChunk)?;
        let root = parse_json(json_str).ok_or(GlbError::MalformedChunk)?;
        let root_obj = root.as_obj().ok_or(GlbError::MalformedChunk)?;

        let views = parse_buffer_views(root_obj)?;
        let accessors = parse_accessors(root_obj)?;
        let images = parse_embedded_images(root_obj, &views, bin_slice);
        let textures = parse_textures(root_obj);
        let materials = parse_materials(root_obj, &textures, &images)?;
        let parsed_meshes = parse_meshes(root_obj, &accessors, &views, bin_slice, &materials)?;

        let mut scene = Scene3d::new(Camera3d::default());
        let nodes = root_obj.get("nodes").and_then(JsonValue::as_arr);

        if let Some(node_list) = nodes
            && !node_list.is_empty()
        {
            let roots = resolve_scene_roots(root_obj, node_list);
            let file = NodeSource {
                nodes: node_list,
                meshes: &parsed_meshes,
                lights: Lights::read(root_obj),
            };
            let mut found = Found {
                scene,
                lights: Vec::new(),
            };
            let mut visited = vec![false; node_list.len()];
            for root_idx in roots {
                collect_node(
                    &file,
                    root_idx,
                    Matrix4::identity(),
                    0,
                    &mut visited,
                    &mut found,
                )?;
            }
            scene = light_scene(found.scene, found.lights);
        } else {
            for prims in &parsed_meshes {
                for (mesh, mat) in prims {
                    if scene.instances().len() >= MAX_SCENE_INSTANCES {
                        return Err(GlbError::MalformedChunk);
                    }
                    scene.push_instance(MeshInstance3d::new(
                        mesh.clone(),
                        mat.clone(),
                        Matrix4::identity(),
                    ));
                }
            }
        }

        if scene.instances().is_empty() {
            return Err(GlbError::EmptyScene);
        }
        Ok(scene)
    }

    /// Serializes a single [`Mesh3d`] and [`PbrMaterial`] into a standards-compliant
    /// binary glTF 2.0 (`.glb`) byte buffer.
    #[must_use]
    pub fn encode_single_mesh_glb(
        mesh: &Mesh3d,
        material: &PbrMaterial,
        transform: Matrix4,
    ) -> Vec<u8> {
        let verts = mesh.vertices();
        let indices = mesh.indices();

        let mut bin = Vec::with_capacity(verts.len() * 48 + indices.len() * 4);
        // 0: positions (VEC3 f32)
        let pos_off = bin.len();
        for v in verts {
            for c in v.position {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let pos_len = bin.len() - pos_off;

        // 1: normals (VEC3 f32)
        let nrm_off = bin.len();
        for v in verts {
            for c in v.normal {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let nrm_len = bin.len() - nrm_off;

        // 2: tangents (VEC4 f32)
        let tan_off = bin.len();
        for v in verts {
            for c in v.tangent {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let tan_len = bin.len() - tan_off;

        // 3: uvs (VEC2 f32)
        let uv_off = bin.len();
        for v in verts {
            for c in v.uv {
                bin.extend_from_slice(&c.to_le_bytes());
            }
        }
        let uv_len = bin.len() - uv_off;

        // 4: indices (SCALAR u32)
        let idx_off = bin.len();
        for &idx in indices {
            bin.extend_from_slice(&idx.to_le_bytes());
        }
        let idx_len = bin.len() - idx_off;
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }

        let sanitize_f32 = |v: f32| if v.is_finite() { v } else { 0.0 };
        let sanitize_f64 = |v: f64| if v.is_finite() { v } else { 0.0 };
        let (bmin, bmax) = mesh.bounds();
        // `base_color` is sRGB, `baseColorFactor` linear.
        let [red, green, blue, alpha] = material.base_color.map(sanitize_f32);
        let bc = [
            srgb_to_linear(red),
            srgb_to_linear(green),
            srgb_to_linear(blue),
            alpha,
        ];
        let em = material.emissive.map(sanitize_f32);
        let alpha_mode = match material.alpha_mode {
            _ if material.is_translucent() => r#""BLEND""#.to_owned(),
            AlphaMode::Cutout { cutoff } => {
                format!(r#""MASK","alphaCutoff":{}"#, sanitize_f32(cutoff).max(0.0))
            }
            AlphaMode::Painted | AlphaMode::Opaque | AlphaMode::Blend => r#""OPAQUE""#.to_owned(),
        };
        let met = sanitize_f32(material.metallic).clamp(0.0, 1.0);
        let rgh = sanitize_f32(material.roughness).clamp(0.04, 1.0);
        let m = if transform.m.iter().all(|v| v.is_finite()) {
            transform.m.map(sanitize_f64)
        } else {
            Matrix4::IDENTITY.m
        };
        let mat_str = format!(
            "[{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}]",
            m[0],
            m[1],
            m[2],
            m[3],
            m[4],
            m[5],
            m[6],
            m[7],
            m[8],
            m[9],
            m[10],
            m[11],
            m[12],
            m[13],
            m[14],
            m[15]
        );
        let json = format!(
            "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\
             \"scenes\":[{{\"nodes\":[0]}}],\
             \"nodes\":[{{\"mesh\":0,\"matrix\":{mat_str}}}],\
             \"materials\":[{{\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],\
             \"metallicFactor\":{},\"roughnessFactor\":{}}},\
             \"emissiveFactor\":[{},{},{}],\"doubleSided\":{},\"alphaMode\":{alpha_mode}}}],\
             \"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":0,\"NORMAL\":1,\"TANGENT\":2,\"TEXCOORD_0\":3}},\"indices\":4,\"material\":0}}]}}],\
             \"buffers\":[{{\"byteLength\":{}}}],\
             \"bufferViews\":[\
             {{\"buffer\":0,\"byteOffset\":{pos_off},\"byteLength\":{pos_len}}},\
             {{\"buffer\":0,\"byteOffset\":{nrm_off},\"byteLength\":{nrm_len}}},\
             {{\"buffer\":0,\"byteOffset\":{tan_off},\"byteLength\":{tan_len}}},\
             {{\"buffer\":0,\"byteOffset\":{uv_off},\"byteLength\":{uv_len}}},\
             {{\"buffer\":0,\"byteOffset\":{idx_off},\"byteLength\":{idx_len}}}\
             ],\
             \"accessors\":[\
             {{\"bufferView\":0,\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}},\
             {{\"bufferView\":1,\"componentType\":5126,\"count\":{},\"type\":\"VEC3\"}},\
             {{\"bufferView\":2,\"componentType\":5126,\"count\":{},\"type\":\"VEC4\"}},\
             {{\"bufferView\":3,\"componentType\":5126,\"count\":{},\"type\":\"VEC2\"}},\
             {{\"bufferView\":4,\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\"}}\
             ]}}",
            bc[0],
            bc[1],
            bc[2],
            bc[3],
            met,
            rgh,
            em[0],
            em[1],
            em[2],
            material.double_sided,
            bin.len(),
            verts.len(),
            sanitize_f32(bmin[0]),
            sanitize_f32(bmin[1]),
            sanitize_f32(bmin[2]),
            sanitize_f32(bmax[0]),
            sanitize_f32(bmax[1]),
            sanitize_f32(bmax[2]),
            verts.len(),
            verts.len(),
            verts.len(),
            indices.len(),
        );

        let mut json_bytes = json.into_bytes();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }

        let Some(total_len) = 12usize
            .checked_add(8)
            .and_then(|v| v.checked_add(json_bytes.len()))
            .and_then(|v| v.checked_add(8))
            .and_then(|v| v.checked_add(bin.len()))
        else {
            return Vec::new();
        };
        let (Ok(total_u32), Ok(json_u32), Ok(bin_u32)) = (
            u32::try_from(total_len),
            u32::try_from(json_bytes.len()),
            u32::try_from(bin.len()),
        ) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        out.extend_from_slice(&GLB_VERSION_2.to_le_bytes());
        out.extend_from_slice(&total_u32.to_le_bytes());
        out.extend_from_slice(&json_u32.to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&bin_u32.to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&bin);
        out
    }
}

// ─── glTF Schema Readers ─────────────────────────────────────────────────────

#[derive(Clone, Copy)]
struct BufferView {
    offset: usize,
    length: usize,
    stride: Option<usize>,
}

#[derive(Clone, Copy)]
struct Accessor {
    view: usize,
    offset: usize,
    component_type: u32,
    count: usize,
    elem_count: usize,
}

type JsonObject = FxHashMap<String, JsonValue>;

fn parse_buffer_views(root: &JsonObject) -> Result<Vec<BufferView>, GlbError> {
    let Some(arr) = root.get("bufferViews").and_then(JsonValue::as_arr) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_obj().ok_or(GlbError::MalformedChunk)?;
        let offset = obj
            .get("byteOffset")
            .and_then(JsonValue::as_usize)
            .unwrap_or(0);
        let length = obj
            .get("byteLength")
            .and_then(JsonValue::as_usize)
            .ok_or(GlbError::MalformedChunk)?;
        let stride = obj.get("byteStride").and_then(JsonValue::as_usize);
        out.push(BufferView {
            offset,
            length,
            stride,
        });
    }
    Ok(out)
}

fn parse_accessors(root: &JsonObject) -> Result<Vec<Accessor>, GlbError> {
    let Some(arr) = root.get("accessors").and_then(JsonValue::as_arr) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_obj().ok_or(GlbError::InvalidAccessor)?;
        let view = obj
            .get("bufferView")
            .and_then(JsonValue::as_usize)
            .unwrap_or(usize::MAX);
        let offset = obj
            .get("byteOffset")
            .and_then(JsonValue::as_usize)
            .unwrap_or(0);
        let component_type = obj
            .get("componentType")
            .and_then(JsonValue::as_u32)
            .ok_or(GlbError::InvalidAccessor)?;
        let count = obj
            .get("count")
            .and_then(JsonValue::as_usize)
            .ok_or(GlbError::InvalidAccessor)?;
        let elem_count = match obj.get("type").and_then(JsonValue::as_str) {
            Some("SCALAR") => 1,
            Some("VEC2") => 2,
            Some("VEC3") => 3,
            Some("VEC4") => 4,
            Some("MAT4") => 16,
            _ => return Err(GlbError::InvalidAccessor),
        };
        out.push(Accessor {
            view,
            offset,
            component_type,
            count,
            elem_count,
        });
    }
    Ok(out)
}

fn parse_embedded_images(
    root: &JsonObject,
    views: &[BufferView],
    bin: &[u8],
) -> Vec<Option<Image>> {
    let Some(arr) = root.get("images").and_then(JsonValue::as_arr) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let decoded = item
            .as_obj()
            .and_then(|obj| obj.get("bufferView"))
            .and_then(JsonValue::as_usize)
            .and_then(|v_idx| views.get(v_idx))
            .and_then(|bv| {
                let end = bv.offset.checked_add(bv.length)?;
                bin.get(bv.offset..end)
            })
            .and_then(|slice| {
                if let Ok(ktx) = Image::from_ktx2_bytes(slice) {
                    return Some(ktx);
                }
                #[cfg(feature = "decode")]
                if let Ok(img) = Image::decode_as_stored(slice) {
                    return Some(img);
                }
                None
            });
        out.push(decoded);
    }
    out
}

fn parse_textures(root: &JsonObject) -> Vec<Option<usize>> {
    let Some(arr) = root.get("textures").and_then(JsonValue::as_arr) else {
        return Vec::new();
    };
    arr.iter()
        .map(|item| {
            let obj = item.as_obj()?;
            obj.get("source").and_then(JsonValue::as_usize).or_else(|| {
                extension(obj, "KHR_texture_basisu")
                    .and_then(|khr| khr.get("source"))
                    .and_then(JsonValue::as_usize)
            })
        })
        .collect::<Vec<Option<usize>>>()
}

fn resolve_tex_image(
    info_val: Option<&JsonValue>,
    textures: &[Option<usize>],
    images: &[Option<Image>],
) -> Option<Image> {
    let tex_idx = info_val?
        .as_obj()?
        .get("index")
        .and_then(JsonValue::as_usize)?;
    let img_idx = (*textures.get(tex_idx)?)?;
    images.get(img_idx)?.clone()
}

/// The factor `name` beside the texture of `info`, `1` where it states none.
fn tex_factor(info: Option<&JsonValue>, name: &str) -> f32 {
    info.and_then(JsonValue::as_obj)
        .and_then(|info| info.get(name))
        .and_then(JsonValue::as_f32)
        .unwrap_or(1.0)
}

/// The extension `name` of `of`.
fn extension<'a>(of: &'a JsonObject, name: &str) -> Option<&'a JsonObject> {
    of.get("extensions")?.as_obj()?.get(name)?.as_obj()
}

/// What glTF 2.0 gives a material that states nothing, and a primitive without a material: both
/// factors 1 and an alpha that is ignored, where [`PbrMaterial`]'s own default is a half-glossy
/// dielectric whose texture may have soft edges. An exporter leaves out what equals this default.
fn gltf_default_material() -> PbrMaterial {
    PbrMaterial::default()
        .metallic(1.0)
        .roughness(1.0)
        .alpha_mode(AlphaMode::Opaque)
}

/// The materials a file lists. One whose factors no material can have, a number past what an `f32`
/// holds, a glow or a cutoff below nothing, refuses the file, as a light with such values does.
fn parse_materials(
    root: &JsonObject,
    textures: &[Option<usize>],
    images: &[Option<Image>],
) -> Result<Vec<PbrMaterial>, GlbError> {
    let Some(arr) = root.get("materials").and_then(JsonValue::as_arr) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let mut mat = gltf_default_material();
        if let Some(obj) = item.as_obj() {
            if let Some(pbr) = obj.get("pbrMetallicRoughness").and_then(JsonValue::as_obj) {
                if let Some(bc) = pbr
                    .get("baseColorFactor")
                    .and_then(JsonValue::as_f32_n::<4>)
                {
                    let [r, g, b, a] = bc;
                    mat.base_color = [linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), a];
                }
                if let Some(met) = pbr.get("metallicFactor").and_then(JsonValue::as_f32) {
                    mat.metallic = met.clamp(0.0, 1.0);
                }
                if let Some(rgh) = pbr.get("roughnessFactor").and_then(JsonValue::as_f32) {
                    mat.roughness = rgh.clamp(0.04, 1.0);
                }
                if let Some(img) = resolve_tex_image(pbr.get("baseColorTexture"), textures, images)
                {
                    mat = mat.base_color_image(img);
                }
                if let Some(mr) =
                    resolve_tex_image(pbr.get("metallicRoughnessTexture"), textures, images)
                {
                    mat = mat.metallic_roughness_map(mr);
                }
            }
            if let Some(em) = obj.get("emissiveFactor").and_then(JsonValue::as_f32_n::<3>) {
                mat.emissive = em;
            }
            if let Some(strength) = extension(obj, "KHR_materials_emissive_strength")
                .and_then(|glow| glow.get("emissiveStrength"))
                .and_then(JsonValue::as_f32)
            {
                mat.emissive = mat.emissive.map(|v| v * strength);
            }
            if let Some(glow) = resolve_tex_image(obj.get("emissiveTexture"), textures, images) {
                mat = mat.emissive_map(glow);
            }
            if let Some(nrm) = resolve_tex_image(obj.get("normalTexture"), textures, images) {
                let scale = tex_factor(obj.get("normalTexture"), "scale");
                mat = mat.normal_map(nrm).normal_scale(scale);
            }
            if let Some(open) = resolve_tex_image(obj.get("occlusionTexture"), textures, images) {
                let strength = tex_factor(obj.get("occlusionTexture"), "strength");
                mat = mat.occlusion_map(open).occlusion_strength(strength);
            }
            match obj.get("alphaMode").and_then(JsonValue::as_str) {
                Some("BLEND") => mat.alpha_mode = AlphaMode::Blend,
                Some("MASK") => {
                    let cutoff = obj.get("alphaCutoff").and_then(JsonValue::as_f32);
                    mat.alpha_mode = AlphaMode::Cutout {
                        cutoff: cutoff.unwrap_or(0.5),
                    };
                }
                _ => {}
            }
            if obj.get("doubleSided").and_then(JsonValue::as_bool) == Some(true) {
                mat.double_sided = true;
            }
        }
        let cuts_below_nothing =
            matches!(mat.alpha_mode, AlphaMode::Cutout { cutoff } if cutoff < 0.0);
        let glows_below_nothing = mat.emissive.iter().any(|&glow| glow < 0.0);
        if !mat.is_finite() || cuts_below_nothing || glows_below_nothing {
            return Err(GlbError::MalformedChunk);
        }
        out.push(mat);
    }
    Ok(out)
}

fn parse_meshes(
    root: &JsonObject,
    accessors: &[Accessor],
    views: &[BufferView],
    bin: &[u8],
    materials: &[PbrMaterial],
) -> Result<Vec<Vec<(Mesh3d, PbrMaterial)>>, GlbError> {
    let Some(mesh_arr) = root.get("meshes").and_then(JsonValue::as_arr) else {
        return Err(GlbError::EmptyScene);
    };
    let mut total_primitives = 0usize;
    let mut total_vertices = 0usize;
    let mut all_meshes = Vec::with_capacity(mesh_arr.len());
    for m_val in mesh_arr {
        let m_obj = m_val.as_obj().ok_or(GlbError::MalformedChunk)?;
        let Some(prims) = m_obj.get("primitives").and_then(JsonValue::as_arr) else {
            all_meshes.push(Vec::new());
            continue;
        };
        let mut prim_out = Vec::with_capacity(prims.len().min(MAX_GLB_PRIMITIVES));
        for p_val in prims {
            let p_obj = p_val.as_obj().ok_or(GlbError::MalformedChunk)?;
            // Mode 4 is TRIANGLES (default in glTF 2.0).
            let mode = p_obj.get("mode").and_then(JsonValue::as_u32).unwrap_or(4);
            if mode != 4 {
                continue;
            }
            total_primitives = total_primitives
                .checked_add(1)
                .ok_or(GlbError::MalformedChunk)?;
            if total_primitives > MAX_GLB_PRIMITIVES {
                return Err(GlbError::MalformedChunk);
            }
            let attrs = p_obj
                .get("attributes")
                .and_then(JsonValue::as_obj)
                .ok_or(GlbError::InvalidAccessor)?;
            let pos_acc_idx = attrs
                .get("POSITION")
                .and_then(JsonValue::as_usize)
                .ok_or(GlbError::InvalidAccessor)?;
            let pos_count = accessors
                .get(pos_acc_idx)
                .ok_or(GlbError::InvalidAccessor)?
                .count;
            if pos_count == 0 || pos_count > MAX_MESH_VERTICES {
                return Err(GlbError::InvalidAccessor);
            }
            total_vertices = total_vertices
                .checked_add(pos_count)
                .ok_or(GlbError::InvalidAccessor)?;
            if total_vertices > MAX_GLB_TOTAL_VERTICES {
                return Err(GlbError::InvalidAccessor);
            }
            let positions = read_f32_vec::<3>(accessors, views, bin, pos_acc_idx)?;

            let normals = attrs
                .get("NORMAL")
                .and_then(JsonValue::as_usize)
                .map(|idx| read_f32_vec::<3>(accessors, views, bin, idx))
                .transpose()?;
            let tangents = attrs
                .get("TANGENT")
                .and_then(JsonValue::as_usize)
                .map(|idx| read_f32_vec::<4>(accessors, views, bin, idx))
                .transpose()?;
            let uvs = attrs
                .get("TEXCOORD_0")
                .and_then(JsonValue::as_usize)
                .map(|idx| read_uv_vec(accessors, views, bin, idx))
                .transpose()?;

            if normals.as_ref().is_some_and(|n| n.len() != positions.len())
                || tangents
                    .as_ref()
                    .is_some_and(|t| t.len() != positions.len())
                || uvs.as_ref().is_some_and(|u| u.len() != positions.len())
            {
                return Err(GlbError::InvalidAccessor);
            }

            let indices: Vec<u32> =
                if let Some(idx_acc) = p_obj.get("indices").and_then(JsonValue::as_usize) {
                    read_indices(accessors, views, bin, idx_acc)?
                } else {
                    (0..positions.len() as u32).collect::<Vec<u32>>()
                };
            if indices.is_empty()
                || !indices.len().is_multiple_of(3)
                || indices.len() > MAX_MESH_INDICES
                || indices.iter().any(|&idx| (idx as usize) >= positions.len())
            {
                return Err(GlbError::InvalidAccessor);
            }

            let mut vertices = Vec::with_capacity(positions.len());
            for (i, &pos) in positions.iter().enumerate() {
                let nrm = normals
                    .as_ref()
                    .and_then(|n| n.get(i).copied())
                    .unwrap_or([0.0, 0.0, 1.0]);
                let tan = tangents
                    .as_ref()
                    .and_then(|t| t.get(i).copied())
                    .unwrap_or([1.0, 0.0, 0.0, 1.0]);
                let uv = uvs
                    .as_ref()
                    .and_then(|u| u.get(i).copied())
                    .unwrap_or([0.0, 0.0]);
                vertices.push(Vertex3d::new(pos, nrm, tan, uv));
            }
            compute_normals_and_tangents(
                &mut vertices,
                &indices,
                normals.is_none(),
                tangents.is_none(),
            );

            let mesh = Mesh3d::try_new(vertices, indices).map_err(|_| GlbError::InvalidAccessor)?;
            let mat = p_obj
                .get("material")
                .and_then(JsonValue::as_usize)
                .and_then(|i| materials.get(i).cloned())
                .unwrap_or_else(gltf_default_material);
            prim_out.push((mesh, mat));
        }
        all_meshes.push(prim_out);
    }
    Ok(all_meshes)
}

fn resolve_scene_roots(root: &JsonObject, nodes: &[JsonValue]) -> Vec<usize> {
    let node_count = nodes.len();
    let scene_idx = root.get("scene").and_then(JsonValue::as_usize).unwrap_or(0);
    if let Some(scenes) = root.get("scenes").and_then(JsonValue::as_arr)
        && let Some(sc_obj) = scenes.get(scene_idx).and_then(JsonValue::as_obj)
        && let Some(n_arr) = sc_obj.get("nodes").and_then(JsonValue::as_arr)
    {
        return n_arr
            .iter()
            .filter_map(JsonValue::as_usize)
            .filter(|&idx| idx < node_count)
            .collect::<Vec<usize>>();
    }
    let mut is_child = vec![false; node_count];
    for node_val in nodes {
        if let Some(children) = node_val
            .as_obj()
            .and_then(|o| o.get("children"))
            .and_then(JsonValue::as_arr)
        {
            for child in children {
                if let Some(c_idx) = child.as_usize()
                    && c_idx < node_count
                {
                    is_child[c_idx] = true;
                }
            }
        }
    }
    (0..node_count)
        .filter(|&idx| !is_child[idx])
        .collect::<Vec<usize>>()
}

/// What a node names by index: the file's nodes, meshes and lights.
struct NodeSource<'a> {
    nodes: &'a [JsonValue],
    meshes: &'a [Vec<(Mesh3d, PbrMaterial)>],
    lights: Lights,
}

/// What the walk of the nodes has placed so far.
struct Found {
    scene: Scene3d,
    lights: Vec<PlacedLight>,
}

fn collect_node(
    file: &NodeSource<'_>,
    node_idx: usize,
    parent_transform: Matrix4,
    depth: usize,
    visited: &mut [bool],
    found: &mut Found,
) -> Result<(), GlbError> {
    if depth > MAX_NODE_DEPTH || node_idx >= file.nodes.len() {
        return Err(GlbError::NodeHierarchyCycle);
    }
    if visited[node_idx] {
        return Err(GlbError::NodeHierarchyCycle);
    }
    visited[node_idx] = true;

    let Some(node_obj) = file.nodes.get(node_idx).and_then(JsonValue::as_obj) else {
        return Err(GlbError::MalformedChunk);
    };
    let local = parse_node_transform(node_obj)?;
    let world = parent_transform * local;
    if !world
        .m
        .iter()
        .all(|v| v.is_finite() && (*v as f32).is_finite())
    {
        return Err(GlbError::MalformedChunk);
    }

    if let Some(m_idx) = node_obj.get("mesh").and_then(JsonValue::as_usize)
        && let Some(prims) = file.meshes.get(m_idx)
    {
        for (mesh, mat) in prims {
            if found.scene.instances().len() >= MAX_SCENE_INSTANCES {
                return Err(GlbError::MalformedChunk);
            }
            found
                .scene
                .push_instance(MeshInstance3d::new(mesh.clone(), mat.clone(), world));
        }
    }

    if let Some(light) = file.lights.of_node(node_obj, &world)? {
        if found.lights.len() >= MAX_SCENE_LIGHTS {
            return Err(GlbError::MalformedChunk);
        }
        found.lights.push(light);
    }

    if let Some(children) = node_obj.get("children").and_then(JsonValue::as_arr) {
        for child in children {
            let c_idx = child.as_usize().ok_or(GlbError::MalformedChunk)?;
            collect_node(file, c_idx, world, depth + 1, visited, found)?;
        }
    }
    Ok(())
}

fn parse_node_transform(node_obj: &JsonObject) -> Result<Matrix4, GlbError> {
    if let Some(mat_vals) = node_obj.get("matrix").and_then(JsonValue::as_f64_n::<16>) {
        if !mat_vals
            .iter()
            .all(|v| v.is_finite() && (*v as f32).is_finite())
        {
            return Err(GlbError::MalformedChunk);
        }
        return Ok(Matrix4::from(mat_vals));
    }
    let tr = node_obj
        .get("translation")
        .and_then(JsonValue::as_f64_n::<3>)
        .unwrap_or([0.0, 0.0, 0.0]);
    let rot = node_obj
        .get("rotation")
        .and_then(JsonValue::as_f64_n::<4>)
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let sc = node_obj
        .get("scale")
        .and_then(JsonValue::as_f64_n::<3>)
        .unwrap_or([1.0, 1.0, 1.0]);

    let qlen = (rot[0] * rot[0] + rot[1] * rot[1] + rot[2] * rot[2] + rot[3] * rot[3]).sqrt();
    if !qlen.is_finite() || qlen <= 1e-12 {
        return Err(GlbError::MalformedChunk);
    }
    let (qx, qy, qz, qw) = (rot[0] / qlen, rot[1] / qlen, rot[2] / qlen, rot[3] / qlen);
    let xx = qx * qx;
    let yy = qy * qy;
    let zz = qz * qz;
    let xy = qx * qy;
    let xz = qx * qz;
    let yz = qy * qz;
    let wx = qw * qx;
    let wy = qw * qy;
    let wz = qw * qz;

    let rot_mat = Matrix4::from([
        1.0 - 2.0 * (yy + zz),
        2.0 * (xy + wz),
        2.0 * (xz - wy),
        0.0,
        2.0 * (xy - wz),
        1.0 - 2.0 * (xx + zz),
        2.0 * (yz + wx),
        0.0,
        2.0 * (xz + wy),
        2.0 * (yz - wx),
        1.0 - 2.0 * (xx + yy),
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]);
    let out =
        Matrix4::translation(tr[0], tr[1], tr[2]) * rot_mat * Matrix4::scaling(sc[0], sc[1], sc[2]);
    if out
        .m
        .iter()
        .all(|v| v.is_finite() && (*v as f32).is_finite())
    {
        Ok(out)
    } else {
        Err(GlbError::MalformedChunk)
    }
}

fn read_f32_vec<const N: usize>(
    accessors: &[Accessor],
    views: &[BufferView],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<[f32; N]>, GlbError> {
    let acc = accessors.get(acc_idx).ok_or(GlbError::InvalidAccessor)?;
    if acc.component_type != 5126 || acc.elem_count != N || acc.count > MAX_MESH_VERTICES {
        return Err(GlbError::InvalidAccessor);
    }
    let bv = views.get(acc.view).ok_or(GlbError::InvalidAccessor)?;
    let elem_bytes = N * 4;
    let stride = bv.stride.unwrap_or(elem_bytes);
    if stride < elem_bytes {
        return Err(GlbError::InvalidAccessor);
    }
    let view_end = bv
        .offset
        .checked_add(bv.length)
        .ok_or(GlbError::InvalidAccessor)?;
    let view_slice = bin
        .get(bv.offset..view_end)
        .ok_or(GlbError::InvalidAccessor)?;

    let mut out = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let off = acc
            .offset
            .checked_add(i.checked_mul(stride).ok_or(GlbError::InvalidAccessor)?)
            .ok_or(GlbError::InvalidAccessor)?;
        let end = off
            .checked_add(elem_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
        let raw = view_slice.get(off..end).ok_or(GlbError::InvalidAccessor)?;
        let mut item = [0.0_f32; N];
        for (slot, chunk) in item.iter_mut().zip(raw.as_chunks::<4>().0) {
            *slot = f32::from_le_bytes(*chunk);
        }
        out.push(item);
    }
    Ok(out)
}

fn read_uv_vec(
    accessors: &[Accessor],
    views: &[BufferView],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<[f32; 2]>, GlbError> {
    let acc = accessors.get(acc_idx).ok_or(GlbError::InvalidAccessor)?;
    if acc.elem_count != 2 || acc.count > MAX_MESH_VERTICES {
        return Err(GlbError::InvalidAccessor);
    }
    if acc.component_type == 5126 {
        return read_f32_vec::<2>(accessors, views, bin, acc_idx);
    }
    let comp_bytes = match acc.component_type {
        5121 => 1usize, // UNSIGNED_BYTE normalized
        5123 => 2usize, // UNSIGNED_SHORT normalized
        _ => return Err(GlbError::InvalidAccessor),
    };
    let bv = views.get(acc.view).ok_or(GlbError::InvalidAccessor)?;
    let elem_bytes = comp_bytes * 2;
    let stride = bv.stride.unwrap_or(elem_bytes);
    if stride < elem_bytes {
        return Err(GlbError::InvalidAccessor);
    }
    let view_end = bv
        .offset
        .checked_add(bv.length)
        .ok_or(GlbError::InvalidAccessor)?;
    let view_slice = bin
        .get(bv.offset..view_end)
        .ok_or(GlbError::InvalidAccessor)?;
    let mut out = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let off = acc
            .offset
            .checked_add(i.checked_mul(stride).ok_or(GlbError::InvalidAccessor)?)
            .ok_or(GlbError::InvalidAccessor)?;
        let end = off
            .checked_add(elem_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
        let raw = view_slice.get(off..end).ok_or(GlbError::InvalidAccessor)?;
        let uv = if comp_bytes == 1 {
            [f32::from(raw[0]) / 255.0, f32::from(raw[1]) / 255.0]
        } else {
            [
                f32::from(u16::from_le_bytes([raw[0], raw[1]])) / 65535.0,
                f32::from(u16::from_le_bytes([raw[2], raw[3]])) / 65535.0,
            ]
        };
        out.push(uv);
    }
    Ok(out)
}

fn read_indices(
    accessors: &[Accessor],
    views: &[BufferView],
    bin: &[u8],
    acc_idx: usize,
) -> Result<Vec<u32>, GlbError> {
    let acc = accessors.get(acc_idx).ok_or(GlbError::InvalidAccessor)?;
    if acc.elem_count != 1 || acc.count > MAX_MESH_INDICES {
        return Err(GlbError::InvalidAccessor);
    }
    let comp_bytes = match acc.component_type {
        5121 => 1usize, // UNSIGNED_BYTE
        5123 => 2usize, // UNSIGNED_SHORT
        5125 => 4usize, // UNSIGNED_INT
        _ => return Err(GlbError::InvalidAccessor),
    };
    let bv = views.get(acc.view).ok_or(GlbError::InvalidAccessor)?;
    let stride = bv.stride.unwrap_or(comp_bytes);
    if stride < comp_bytes {
        return Err(GlbError::InvalidAccessor);
    }
    let view_end = bv
        .offset
        .checked_add(bv.length)
        .ok_or(GlbError::InvalidAccessor)?;
    let view_slice = bin
        .get(bv.offset..view_end)
        .ok_or(GlbError::InvalidAccessor)?;
    let mut out = Vec::with_capacity(acc.count);
    for i in 0..acc.count {
        let off = acc
            .offset
            .checked_add(i.checked_mul(stride).ok_or(GlbError::InvalidAccessor)?)
            .ok_or(GlbError::InvalidAccessor)?;
        let end = off
            .checked_add(comp_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
        let raw = view_slice.get(off..end).ok_or(GlbError::InvalidAccessor)?;
        let val = match comp_bytes {
            1 => u32::from(raw[0]),
            2 => u32::from(u16::from_le_bytes([raw[0], raw[1]])),
            _ => u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]),
        };
        out.push(val);
    }
    Ok(out)
}

fn read_u32_le(bytes: &[u8], offset: usize) -> Result<u32, GlbError> {
    let s = bytes
        .get(offset..offset + 4)
        .ok_or(GlbError::InvalidHeader)?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

// ─── Minimal Bounded RFC-8259 JSON Reader ────────────────────────────────────

enum JsonValue {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonValue>),
    Obj(JsonObject),
}

impl JsonValue {
    fn as_obj(&self) -> Option<&JsonObject> {
        if let Self::Obj(o) = self {
            Some(o)
        } else {
            None
        }
    }

    fn as_arr(&self) -> Option<&[JsonValue]> {
        if let Self::Arr(a) = self {
            Some(a)
        } else {
            None
        }
    }

    fn as_str(&self) -> Option<&str> {
        if let Self::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }

    fn as_bool(&self) -> Option<bool> {
        if let Self::Bool(b) = self {
            Some(*b)
        } else {
            None
        }
    }

    fn as_f64(&self) -> Option<f64> {
        if let Self::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "glTF material factors use f32"
    )]
    fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|v| v as f32)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked non-negative integer range"
    )]
    fn as_usize(&self) -> Option<usize> {
        let v = self.as_f64()?;
        (v.is_finite() && v >= 0.0 && v <= (usize::MAX as f64)).then_some(v as usize)
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked u32 range"
    )]
    fn as_u32(&self) -> Option<u32> {
        let v = self.as_f64()?;
        (v.is_finite() && v >= 0.0 && v <= f64::from(u32::MAX)).then_some(v as u32)
    }

    fn as_f32_n<const N: usize>(&self) -> Option<[f32; N]> {
        let arr = self.as_arr()?;
        if arr.len() != N {
            return None;
        }
        let mut out = [0.0_f32; N];
        for (slot, item) in out.iter_mut().zip(arr) {
            *slot = item.as_f32()?;
        }
        Some(out)
    }

    fn as_f64_n<const N: usize>(&self) -> Option<[f64; N]> {
        let arr = self.as_arr()?;
        if arr.len() != N {
            return None;
        }
        let mut out = [0.0_f64; N];
        for (slot, item) in out.iter_mut().zip(arr) {
            *slot = item.as_f64()?;
        }
        Some(out)
    }
}

fn parse_json(src: &str) -> Option<JsonValue> {
    let mut pos = 0usize;
    let val = parse_json_value(src, &mut pos, 0)?;
    skip_ws(src.as_bytes(), &mut pos);
    (pos == src.len()).then_some(val)
}

fn skip_ws(bytes: &[u8], pos: &mut usize) {
    while let Some(&b) = bytes.get(*pos) {
        if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
            *pos += 1;
        } else {
            break;
        }
    }
}

fn parse_json_value(src: &str, pos: &mut usize, depth: usize) -> Option<JsonValue> {
    if depth > MAX_JSON_DEPTH {
        return None;
    }
    let bytes = src.as_bytes();
    skip_ws(bytes, pos);
    match *bytes.get(*pos)? {
        b'{' => {
            *pos += 1;
            skip_ws(bytes, pos);
            let mut map = JsonObject::default();
            if *bytes.get(*pos)? == b'}' {
                *pos += 1;
                return Some(JsonValue::Obj(map));
            }
            loop {
                skip_ws(bytes, pos);
                let key = parse_json_string(src, pos)?;
                skip_ws(bytes, pos);
                if *bytes.get(*pos)? != b':' {
                    return None;
                }
                *pos += 1;
                let val = parse_json_value(src, pos, depth + 1)?;
                map.insert(key, val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b'}' => {
                        *pos += 1;
                        return Some(JsonValue::Obj(map));
                    }
                    _ => return None,
                }
            }
        }
        b'[' => {
            *pos += 1;
            skip_ws(bytes, pos);
            let mut list = Vec::new();
            if *bytes.get(*pos)? == b']' {
                *pos += 1;
                return Some(JsonValue::Arr(list));
            }
            loop {
                let val = parse_json_value(src, pos, depth + 1)?;
                list.push(val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b']' => {
                        *pos += 1;
                        return Some(JsonValue::Arr(list));
                    }
                    _ => return None,
                }
            }
        }
        b'"' => parse_json_string(src, pos).map(JsonValue::Str),
        b't' if bytes.get(*pos..*pos + 4) == Some(b"true") => {
            *pos += 4;
            Some(JsonValue::Bool(true))
        }
        b'f' if bytes.get(*pos..*pos + 5) == Some(b"false") => {
            *pos += 5;
            Some(JsonValue::Bool(false))
        }
        b'n' if bytes.get(*pos..*pos + 4) == Some(b"null") => {
            *pos += 4;
            Some(JsonValue::Null)
        }
        b'-' | b'0'..=b'9' => {
            let start = *pos;
            *pos += 1;
            while let Some(&b) = bytes.get(*pos) {
                if matches!(b, b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    *pos += 1;
                } else {
                    break;
                }
            }
            let s = src.get(start..*pos)?;
            let n: f64 = s.parse().ok()?;
            n.is_finite().then_some(JsonValue::Num(n))
        }
        _ => None,
    }
}

fn parse_json_string(src: &str, pos: &mut usize) -> Option<String> {
    let bytes = src.as_bytes();
    if *bytes.get(*pos)? != b'"' {
        return None;
    }
    *pos += 1;
    let mut out = String::new();
    while *pos < src.len() {
        let b = bytes[*pos];
        if b < 0x20 {
            return None;
        }
        match b {
            b'"' => {
                *pos += 1;
                return Some(out);
            }
            b'\\' => {
                *pos += 1;
                let esc = *bytes.get(*pos)?;
                *pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = parse_hex4(bytes, pos)?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if bytes.get(*pos..*pos + 2) != Some(b"\\u") {
                                return None;
                            }
                            *pos += 2;
                            let low = parse_hex4(bytes, pos)?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return None;
                            }
                            let scalar = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            out.push(char::from_u32(scalar)?);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return None;
                        } else {
                            out.push(char::from_u32(u32::from(code))?);
                        }
                    }
                    _ => return None,
                }
            }
            _ => {
                // `src` is already valid UTF-8 and `*pos` sits on a char boundary.
                let ch = src[*pos..].chars().next()?;
                *pos += ch.len_utf8();
                out.push(ch);
            }
        }
    }
    None
}

fn parse_hex4(bytes: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = bytes.get(*pos..*pos + 4)?;
    let mut val = 0u16;
    for &b in slice {
        let nibble = match b {
            b'0'..=b'9' => u16::from(b - b'0'),
            b'a'..=b'f' => u16::from(b - b'a' + 10),
            b'A'..=b'F' => u16::from(b - b'A' + 10),
            _ => return None,
        };
        val = (val << 4) | nibble;
    }
    *pos += 4;
    Some(val)
}
