//! The triangle meshes a `.glb` lists, each with the material it names.

use super::super::{
    mesh::{MAX_MESH_INDICES, MAX_MESH_VERTICES, Mesh3d, Vertex3d, compute_normals_and_tangents},
    scene::PbrMaterial,
    skin::VertexJoints,
};
use super::{
    GlbError, MAX_GLB_PRIMITIVES, MAX_GLB_TOTAL_VERTICES,
    buffers::Buffers,
    json::{JsonObject, JsonValue, whole_number},
    materials::gltf_default_material,
};

/// The `mode` of a primitive of triangles, which is what one without a `mode` is.
const TRIANGLES: usize = 4;

/// A mesh of a file: the triangles of each material.
pub(super) type Parts = Vec<(Mesh3d, PbrMaterial)>;

/// What the meshes of a file may still take of its limits.
struct Allowance {
    primitives: usize,
    vertices: usize,
}

impl Allowance {
    fn take_primitive(&mut self) -> Result<(), GlbError> {
        let left = self.primitives.checked_sub(1);
        self.primitives = left.ok_or(GlbError::MalformedChunk)?;
        Ok(())
    }

    fn take_vertices(&mut self, count: usize) -> Result<(), GlbError> {
        if count == 0 || count > MAX_MESH_VERTICES {
            return Err(GlbError::InvalidAccessor);
        }
        let left = self.vertices.checked_sub(count);
        self.vertices = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }
}

/// The meshes `root` lists, in its order. A primitive of points or lines is left out.
pub(super) fn read_meshes(
    root: &JsonObject,
    buffers: &Buffers<'_>,
    materials: &[PbrMaterial],
) -> Result<Vec<Parts>, GlbError> {
    let meshes = root.get("meshes").and_then(JsonValue::as_arr);
    let mut allowance = Allowance {
        primitives: MAX_GLB_PRIMITIVES,
        vertices: MAX_GLB_TOTAL_VERTICES,
    };
    let mut read = Vec::new();
    for mesh in meshes.ok_or(GlbError::EmptyScene)? {
        let mesh = mesh.as_obj().ok_or(GlbError::MalformedChunk)?;
        let primitives = mesh.get("primitives").and_then(JsonValue::as_arr);
        let mut parts = Vec::new();
        for primitive in primitives.unwrap_or(&[]) {
            let primitive = primitive.as_obj().ok_or(GlbError::MalformedChunk)?;
            let mode = whole_number(primitive, "mode")?;
            if mode.is_some_and(|mode| mode != TRIANGLES) {
                continue;
            }
            let triangles = read_triangles(primitive, buffers, &mut allowance)?;
            let material = whole_number(primitive, "material")?;
            let material = material.and_then(|at| materials.get(at).cloned());
            let material = material.unwrap_or_else(gltf_default_material);
            parts.push((triangles, material));
        }
        read.push(parts);
    }
    Ok(read)
}

fn read_triangles(
    primitive: &JsonObject,
    buffers: &Buffers<'_>,
    allowance: &mut Allowance,
) -> Result<Mesh3d, GlbError> {
    allowance.take_primitive()?;
    let attributes = primitive.get("attributes").and_then(JsonValue::as_obj);
    let attributes = attributes.ok_or(GlbError::InvalidAccessor)?;
    let named = |name| whole_number(attributes, name);

    let positions = named("POSITION")?.ok_or(GlbError::InvalidAccessor)?;
    allowance.take_vertices(buffers.count(positions)?)?;
    let positions = buffers.floats::<3>(positions)?;
    let normals = named("NORMAL")?.map(|at| buffers.floats::<3>(at));
    let normals = normals.transpose()?;
    let tangents = named("TANGENT")?.map(|at| buffers.floats::<4>(at));
    let tangents = tangents.transpose()?;
    let uvs = named("TEXCOORD_0")?.map(|at| buffers.texture_coordinates(at));
    let uvs = uvs.transpose()?;
    let joints = named("JOINTS_0")?
        .map(|at| buffers.joints(at))
        .transpose()?;
    let weights = named("WEIGHTS_0")?.map(|at| buffers.normalized(at));
    let weights = weights.transpose()?;
    let count = positions.len();
    let lengths = [
        normals.as_ref().map(Vec::len),
        tangents.as_ref().map(Vec::len),
        uvs.as_ref().map(Vec::len),
        joints.as_ref().map(Vec::len),
        weights.as_ref().map(Vec::len),
    ];
    if lengths.into_iter().flatten().any(|length| length != count) {
        return Err(GlbError::InvalidAccessor);
    }

    let indices = match whole_number(primitive, "indices")? {
        Some(at) => buffers.indices(at)?,
        None => (0..count as u32).collect(),
    };
    let are_triangles = !indices.is_empty() && indices.len().is_multiple_of(3);
    if !are_triangles
        || indices.len() > MAX_MESH_INDICES
        || indices.iter().any(|&index| index as usize >= count)
    {
        return Err(GlbError::InvalidAccessor);
    }

    let mut vertices: Vec<Vertex3d> = (positions.into_iter().enumerate())
        .map(|(at, position)| {
            Vertex3d::new(
                position,
                normals.as_ref().map_or([0.0, 0.0, 1.0], |all| all[at]),
                tangents
                    .as_ref()
                    .map_or([1.0, 0.0, 0.0, 1.0], |all| all[at]),
                uvs.as_ref().map_or([0.0, 0.0], |all| all[at]),
            )
        })
        .collect();
    compute_normals_and_tangents(
        &mut vertices,
        &indices,
        normals.is_none(),
        tangents.is_none(),
    );
    let mesh = Mesh3d::try_new(vertices, indices).map_err(|_| GlbError::InvalidAccessor)?;
    let (joints, weights) = match (joints, weights) {
        (Some(joints), Some(weights)) => (joints, weights),
        (None, None) => return Ok(mesh),
        _ => return Err(GlbError::InvalidAccessor),
    };
    let joints = joints.into_iter().zip(weights);
    let joints = joints.map(|(joints, weights)| VertexJoints { joints, weights });
    let mesh = mesh.with_joints(joints.collect());
    mesh.map_err(|_| GlbError::InvalidAccessor)
}
