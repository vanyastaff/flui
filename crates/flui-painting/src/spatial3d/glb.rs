//! Zero-dependency Khronos **glTF 2.0** binary container (`.glb`) parser and
//! encoder for [`Mesh3d`] and [`Scene3d`].
//!
//! Validates untrusted `.glb` headers, `JSON` (`0x4E4F534A`) and `BIN`
//! (`0x004E4942`) chunks, `bufferViews`, `accessors`, node hierarchies (`matrix`
//! and `translation`/`rotation`/`scale` TRS), `pbrMetallicRoughness` materials,
//! and embedded `KTX2` textures without pulling `gltf` or `serde_json` into
//! production dependencies.

use flui_foundation::geometry::Matrix4;
use rustc_hash::FxHashMap;

use crate::paint::Image;

use super::{
    camera::Camera3d,
    mesh::{MAX_MESH_INDICES, MAX_MESH_VERTICES, Mesh3d, Vertex3d, compute_normals_and_tangents},
    scene::{MeshInstance3d, PbrMaterial, Scene3d},
};

const GLB_MAGIC: u32 = 0x4654_6C67; // "glTF"
const GLB_VERSION_2: u32 = 2;
const CHUNK_JSON: u32 = 0x4E4F_534A; // "JSON"
const CHUNK_BIN: u32 = 0x004E_4942; // "BIN\0"
const MAX_GLB_BYTES: usize = 256 * 1024 * 1024;
const MAX_JSON_DEPTH: usize = 32;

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
    /// Returns [`GlbError`] if the `.glb` header, JSON, or binary accessors are invalid.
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
    /// # Errors
    /// Returns [`GlbError`] if the `.glb` container, JSON schema, or binary accessors are invalid.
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
        let materials = parse_materials(root_obj, &textures, &images);
        let parsed_meshes = parse_meshes(root_obj, &accessors, &views, bin_slice, &materials)?;

        let mut scene = Scene3d::new(Camera3d::default());
        let nodes = root_obj.get("nodes").and_then(JsonVal::as_arr);

        if let Some(node_list) = nodes
            && !node_list.is_empty()
        {
            let roots = resolve_scene_roots(root_obj, node_list.len());
            for root_idx in roots {
                collect_node_instances(
                    node_list,
                    root_idx,
                    Matrix4::identity(),
                    0,
                    &parsed_meshes,
                    &mut scene,
                )?;
            }
        } else {
            for prims in &parsed_meshes {
                for (mesh, mat) in prims {
                    scene = scene.with_instance(MeshInstance3d::new(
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

        let (bmin, bmax) = mesh.bounds();
        let bc = material.base_color;
        let em = material.emissive;
        let m = transform.m;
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
             \"emissiveFactor\":[{},{},{}],\"doubleSided\":{}}}],\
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
            material.metallic,
            material.roughness,
            em[0],
            em[1],
            em[2],
            material.double_sided,
            bin.len(),
            verts.len(),
            bmin[0],
            bmin[1],
            bmin[2],
            bmax[0],
            bmax[1],
            bmax[2],
            verts.len(),
            verts.len(),
            verts.len(),
            indices.len(),
        );

        let mut json_bytes = json.into_bytes();
        while !json_bytes.len().is_multiple_of(4) {
            json_bytes.push(b' ');
        }

        let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
        out.extend_from_slice(&GLB_VERSION_2.to_le_bytes());
        out.extend_from_slice(&(total_len as u32).to_le_bytes());
        out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
        out.extend_from_slice(&json_bytes);
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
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

type JsonObject = FxHashMap<String, JsonVal>;

fn parse_buffer_views(root: &JsonObject) -> Result<Vec<BufferView>, GlbError> {
    let Some(arr) = root.get("bufferViews").and_then(JsonVal::as_arr) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_obj().ok_or(GlbError::MalformedChunk)?;
        let offset = obj
            .get("byteOffset")
            .and_then(JsonVal::as_usize)
            .unwrap_or(0);
        let length = obj
            .get("byteLength")
            .and_then(JsonVal::as_usize)
            .ok_or(GlbError::MalformedChunk)?;
        let stride = obj.get("byteStride").and_then(JsonVal::as_usize);
        out.push(BufferView {
            offset,
            length,
            stride,
        });
    }
    Ok(out)
}

fn parse_accessors(root: &JsonObject) -> Result<Vec<Accessor>, GlbError> {
    let Some(arr) = root.get("accessors").and_then(JsonVal::as_arr) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_obj().ok_or(GlbError::InvalidAccessor)?;
        let view = obj
            .get("bufferView")
            .and_then(JsonVal::as_usize)
            .unwrap_or(usize::MAX);
        let offset = obj
            .get("byteOffset")
            .and_then(JsonVal::as_usize)
            .unwrap_or(0);
        let component_type = obj
            .get("componentType")
            .and_then(JsonVal::as_u32)
            .ok_or(GlbError::InvalidAccessor)?;
        let count = obj
            .get("count")
            .and_then(JsonVal::as_usize)
            .ok_or(GlbError::InvalidAccessor)?;
        let elem_count = match obj.get("type").and_then(JsonVal::as_str) {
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
    let Some(arr) = root.get("images").and_then(JsonVal::as_arr) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let decoded = item
            .as_obj()
            .and_then(|obj| obj.get("bufferView"))
            .and_then(JsonVal::as_usize)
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
                if let Ok(img) = Image::decode(slice) {
                    return Some(img.with_mipmaps());
                }
                None
            });
        out.push(decoded);
    }
    out
}

fn parse_textures(root: &JsonObject) -> Vec<Option<usize>> {
    let Some(arr) = root.get("textures").and_then(JsonVal::as_arr) else {
        return Vec::new();
    };
    arr.iter()
        .map(|item| {
            let obj = item.as_obj()?;
            obj.get("source").and_then(JsonVal::as_usize).or_else(|| {
                obj.get("extensions")
                    .and_then(JsonVal::as_obj)
                    .and_then(|ext| ext.get("KHR_texture_basisu"))
                    .and_then(JsonVal::as_obj)
                    .and_then(|khr| khr.get("source"))
                    .and_then(JsonVal::as_usize)
            })
        })
        .collect()
}

fn resolve_tex_image(
    info_val: Option<&JsonVal>,
    textures: &[Option<usize>],
    images: &[Option<Image>],
) -> Option<Image> {
    let tex_idx = info_val?
        .as_obj()?
        .get("index")
        .and_then(JsonVal::as_usize)?;
    let img_idx = (*textures.get(tex_idx)?)?;
    images.get(img_idx)?.clone()
}

fn parse_materials(
    root: &JsonObject,
    textures: &[Option<usize>],
    images: &[Option<Image>],
) -> Vec<PbrMaterial> {
    let Some(arr) = root.get("materials").and_then(JsonVal::as_arr) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let mut mat = PbrMaterial::default();
        if let Some(obj) = item.as_obj() {
            if let Some(pbr) = obj.get("pbrMetallicRoughness").and_then(JsonVal::as_obj) {
                if let Some(bc) = pbr.get("baseColorFactor").and_then(JsonVal::as_f32_n::<4>) {
                    mat.base_color = bc;
                }
                if let Some(met) = pbr.get("metallicFactor").and_then(JsonVal::as_f32) {
                    mat.metallic = met.clamp(0.0, 1.0);
                }
                if let Some(rgh) = pbr.get("roughnessFactor").and_then(JsonVal::as_f32) {
                    mat.roughness = rgh.clamp(0.04, 1.0);
                }
                if let Some(img) = resolve_tex_image(pbr.get("baseColorTexture"), textures, images)
                {
                    mat = mat.with_base_color_image(img);
                }
                if let Some(mr) =
                    resolve_tex_image(pbr.get("metallicRoughnessTexture"), textures, images)
                {
                    mat = mat.with_metallic_roughness_map(mr);
                }
            }
            if let Some(em) = obj.get("emissiveFactor").and_then(JsonVal::as_f32_n::<3>) {
                mat.emissive = em;
            }
            if let Some(nrm) = resolve_tex_image(obj.get("normalTexture"), textures, images) {
                mat = mat.with_normal_map(nrm);
            }
            if obj.get("alphaMode").and_then(JsonVal::as_str) == Some("BLEND") {
                mat.alpha_blend = true;
            }
            if obj.get("doubleSided").and_then(JsonVal::as_bool) == Some(true) {
                mat.double_sided = true;
            }
        }
        out.push(mat);
    }
    out
}

fn parse_meshes(
    root: &JsonObject,
    accessors: &[Accessor],
    views: &[BufferView],
    bin: &[u8],
    materials: &[PbrMaterial],
) -> Result<Vec<Vec<(Mesh3d, PbrMaterial)>>, GlbError> {
    let Some(mesh_arr) = root.get("meshes").and_then(JsonVal::as_arr) else {
        return Err(GlbError::EmptyScene);
    };
    let mut all_meshes = Vec::with_capacity(mesh_arr.len());
    for m_val in mesh_arr {
        let m_obj = m_val.as_obj().ok_or(GlbError::MalformedChunk)?;
        let Some(prims) = m_obj.get("primitives").and_then(JsonVal::as_arr) else {
            all_meshes.push(Vec::new());
            continue;
        };
        let mut prim_out = Vec::with_capacity(prims.len());
        for p_val in prims {
            let p_obj = p_val.as_obj().ok_or(GlbError::MalformedChunk)?;
            // Mode 4 is TRIANGLES (default in glTF 2.0).
            let mode = p_obj.get("mode").and_then(JsonVal::as_u32).unwrap_or(4);
            if mode != 4 {
                continue;
            }
            let attrs = p_obj
                .get("attributes")
                .and_then(JsonVal::as_obj)
                .ok_or(GlbError::InvalidAccessor)?;
            let pos_acc_idx = attrs
                .get("POSITION")
                .and_then(JsonVal::as_usize)
                .ok_or(GlbError::InvalidAccessor)?;
            let positions = read_f32_vec::<3>(accessors, views, bin, pos_acc_idx)?;
            if positions.is_empty() || positions.len() > MAX_MESH_VERTICES {
                return Err(GlbError::InvalidAccessor);
            }

            let normals = attrs
                .get("NORMAL")
                .and_then(JsonVal::as_usize)
                .map(|idx| read_f32_vec::<3>(accessors, views, bin, idx))
                .transpose()?;
            let tangents = attrs
                .get("TANGENT")
                .and_then(JsonVal::as_usize)
                .map(|idx| read_f32_vec::<4>(accessors, views, bin, idx))
                .transpose()?;
            let uvs = attrs
                .get("TEXCOORD_0")
                .and_then(JsonVal::as_usize)
                .map(|idx| read_uv_vec(accessors, views, bin, idx))
                .transpose()?;

            let indices = if let Some(idx_acc) = p_obj.get("indices").and_then(JsonVal::as_usize) {
                read_indices(accessors, views, bin, idx_acc)?
            } else {
                (0..positions.len() as u32).collect()
            };
            if indices.is_empty()
                || !indices.len().is_multiple_of(3)
                || indices.len() > MAX_MESH_INDICES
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
                .and_then(JsonVal::as_usize)
                .and_then(|i| materials.get(i).cloned())
                .unwrap_or_default();
            prim_out.push((mesh, mat));
        }
        all_meshes.push(prim_out);
    }
    Ok(all_meshes)
}

fn resolve_scene_roots(root: &JsonObject, node_count: usize) -> Vec<usize> {
    let scene_idx = root.get("scene").and_then(JsonVal::as_usize).unwrap_or(0);
    if let Some(scenes) = root.get("scenes").and_then(JsonVal::as_arr)
        && let Some(sc_obj) = scenes.get(scene_idx).and_then(JsonVal::as_obj)
        && let Some(n_arr) = sc_obj.get("nodes").and_then(JsonVal::as_arr)
    {
        return n_arr
            .iter()
            .filter_map(JsonVal::as_usize)
            .filter(|&idx| idx < node_count)
            .collect();
    }
    (0..node_count).collect()
}

fn collect_node_instances(
    nodes: &[JsonVal],
    node_idx: usize,
    parent_transform: Matrix4,
    depth: usize,
    parsed_meshes: &[Vec<(Mesh3d, PbrMaterial)>],
    scene: &mut Scene3d,
) -> Result<(), GlbError> {
    if depth > 64 {
        return Err(GlbError::NodeHierarchyCycle);
    }
    let Some(node_obj) = nodes.get(node_idx).and_then(JsonVal::as_obj) else {
        return Ok(());
    };
    let local = parse_node_transform(node_obj);
    let world = parent_transform * local;

    if let Some(m_idx) = node_obj.get("mesh").and_then(JsonVal::as_usize)
        && let Some(prims) = parsed_meshes.get(m_idx)
    {
        for (mesh, mat) in prims {
            *scene =
                scene
                    .clone()
                    .with_instance(MeshInstance3d::new(mesh.clone(), mat.clone(), world));
        }
    }

    if let Some(children) = node_obj.get("children").and_then(JsonVal::as_arr) {
        for child in children {
            if let Some(c_idx) = child.as_usize() {
                collect_node_instances(nodes, c_idx, world, depth + 1, parsed_meshes, scene)?;
            }
        }
    }
    Ok(())
}

fn parse_node_transform(node_obj: &JsonObject) -> Matrix4 {
    if let Some(mat_vals) = node_obj.get("matrix").and_then(JsonVal::as_f64_n::<16>) {
        return Matrix4::from(mat_vals);
    }
    let tr = node_obj
        .get("translation")
        .and_then(JsonVal::as_f64_n::<3>)
        .unwrap_or([0.0, 0.0, 0.0]);
    let rot = node_obj
        .get("rotation")
        .and_then(JsonVal::as_f64_n::<4>)
        .unwrap_or([0.0, 0.0, 0.0, 1.0]);
    let sc = node_obj
        .get("scale")
        .and_then(JsonVal::as_f64_n::<3>)
        .unwrap_or([1.0, 1.0, 1.0]);

    let (qx, qy, qz, qw) = (rot[0], rot[1], rot[2], rot[3]);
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
    Matrix4::translation(tr[0], tr[1], tr[2]) * rot_mat * Matrix4::scaling(sc[0], sc[1], sc[2])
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
        let raw = view_slice
            .get(off..off + elem_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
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
        let raw = view_slice
            .get(off..off + elem_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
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
        let raw = view_slice
            .get(off..off + comp_bytes)
            .ok_or(GlbError::InvalidAccessor)?;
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

enum JsonVal {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(JsonObject),
}

impl JsonVal {
    fn as_obj(&self) -> Option<&JsonObject> {
        if let Self::Obj(o) = self {
            Some(o)
        } else {
            None
        }
    }

    fn as_arr(&self) -> Option<&[JsonVal]> {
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

fn parse_json(src: &str) -> Option<JsonVal> {
    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let val = parse_json_value(bytes, &mut pos, 0)?;
    skip_ws(bytes, &mut pos);
    (pos == bytes.len()).then_some(val)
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

fn parse_json_value(bytes: &[u8], pos: &mut usize, depth: usize) -> Option<JsonVal> {
    if depth > MAX_JSON_DEPTH {
        return None;
    }
    skip_ws(bytes, pos);
    match *bytes.get(*pos)? {
        b'{' => {
            *pos += 1;
            skip_ws(bytes, pos);
            let mut map = JsonObject::default();
            if *bytes.get(*pos)? == b'}' {
                *pos += 1;
                return Some(JsonVal::Obj(map));
            }
            loop {
                skip_ws(bytes, pos);
                let key = parse_json_string(bytes, pos)?;
                skip_ws(bytes, pos);
                if *bytes.get(*pos)? != b':' {
                    return None;
                }
                *pos += 1;
                let val = parse_json_value(bytes, pos, depth + 1)?;
                map.insert(key, val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b'}' => {
                        *pos += 1;
                        return Some(JsonVal::Obj(map));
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
                return Some(JsonVal::Arr(list));
            }
            loop {
                let val = parse_json_value(bytes, pos, depth + 1)?;
                list.push(val);
                skip_ws(bytes, pos);
                match *bytes.get(*pos)? {
                    b',' => *pos += 1,
                    b']' => {
                        *pos += 1;
                        return Some(JsonVal::Arr(list));
                    }
                    _ => return None,
                }
            }
        }
        b'"' => parse_json_string(bytes, pos).map(JsonVal::Str),
        b't' if bytes.get(*pos..*pos + 4) == Some(b"true") => {
            *pos += 4;
            Some(JsonVal::Bool(true))
        }
        b'f' if bytes.get(*pos..*pos + 5) == Some(b"false") => {
            *pos += 5;
            Some(JsonVal::Bool(false))
        }
        b'n' if bytes.get(*pos..*pos + 4) == Some(b"null") => {
            *pos += 4;
            Some(JsonVal::Null)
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
            let s = std::str::from_utf8(&bytes[start..*pos]).ok()?;
            let n: f64 = s.parse().ok()?;
            n.is_finite().then_some(JsonVal::Num(n))
        }
        _ => None,
    }
}

fn parse_json_string(bytes: &[u8], pos: &mut usize) -> Option<String> {
    if *bytes.get(*pos)? != b'"' {
        return None;
    }
    *pos += 1;
    let mut out = String::new();
    while let Some(&b) = bytes.get(*pos) {
        *pos += 1;
        match b {
            b'"' => return Some(out),
            b'\\' => {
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
                        let hex = std::str::from_utf8(bytes.get(*pos..*pos + 4)?).ok()?;
                        *pos += 4;
                        let code = u32::from_str_radix(hex, 16).ok()?;
                        out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                    }
                    _ => return None,
                }
            }
            _ => {
                // Step back 1 byte and decode full UTF-8 scalar cleanly.
                let char_start = *pos - 1;
                let rest = std::str::from_utf8(&bytes[char_start..]).ok()?;
                let ch = rest.chars().next()?;
                *pos = char_start + ch.len_utf8();
                out.push(ch);
            }
        }
    }
    None
}
