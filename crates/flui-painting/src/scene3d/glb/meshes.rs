//! The triangle meshes a `.glb` lists, each with the material it names.

use super::super::{
    mesh::{MAX_MESH_INDICES, MAX_MESH_VERTICES, Mesh3d, Vertex3d, compute_normals_and_tangents},
    morph::MorphWeights3d,
    scene::PbrMaterial,
    second_uvs::MaterialMap,
    skin::VertexJoints,
};
#[cfg(feature = "draco")]
use super::draco;
use super::{
    GlbError, MAX_GLB_PRIMITIVES, MAX_GLB_TOTAL_VERTICES,
    buffers::Buffers,
    coordinates::Coordinates,
    json::{JsonObject, JsonValue, whole_number},
    materials::FileMaterial,
    targets::{Rest, TargetAllowance, read_targets, read_weights, target_names},
};

/// The `mode` of a primitive of triangles, which is what one without a `mode` is.
const TRIANGLES: usize = 4;

/// The most indices the primitives of a file may have, together: six for each vertex it may have, as a closed
/// surface has. Many primitives may name one list of them.
const MAX_TOTAL_INDICES: usize = 6 * MAX_GLB_TOTAL_VERTICES;

/// A mesh of a file.
pub(super) struct Parts {
    /// The triangles of each material.
    pub(super) primitives: Vec<(Mesh3d, PbrMaterial)>,
    /// How much of each of its morph targets is shown at rest, `None` where it has none.
    weights: Option<MorphWeights3d>,
}

impl Parts {
    fn try_new(
        mesh: &JsonObject,
        primitives: Vec<(Mesh3d, PbrMaterial)>,
    ) -> Result<Self, GlbError> {
        let targets = primitives
            .iter()
            .map(|(mesh, _)| mesh.morph_targets().len());
        let mut targets = targets.filter(|&count| count > 0);
        let weights = match targets.next() {
            Some(count) if targets.any(|other| other != count) => {
                return Err(GlbError::MalformedChunk);
            }
            Some(count) => {
                let stated = read_weights(mesh, count)?;
                Some(stated.unwrap_or_else(|| MorphWeights3d::new(vec![0.0; count])))
            }
            None => None,
        };
        Ok(Self {
            primitives,
            weights,
        })
    }

    /// The weights of its targets at rest where `node` holds it.
    pub(super) fn weights_in(&self, node: &JsonObject) -> Result<Option<MorphWeights3d>, GlbError> {
        let Some(own) = &self.weights else {
            return Ok(None);
        };
        let stated = read_weights(node, own.weights().len())?;
        Ok(stated.or_else(|| self.weights.clone()))
    }
}

/// What the meshes of a file may still take of its limits.
struct Allowance {
    primitives: usize,
    vertices: usize,
    indices: usize,
    /// What its morph targets take.
    targets: TargetAllowance,
}

impl Allowance {
    fn take_primitive(&mut self) -> Result<(), GlbError> {
        let left = self.primitives.checked_sub(1);
        self.primitives = left.ok_or(GlbError::MalformedChunk)?;
        Ok(())
    }

    /// What one more primitive may have.
    #[cfg(feature = "draco")]
    fn room(&self) -> draco::Room {
        draco::Room {
            vertices: self.vertices.min(MAX_MESH_VERTICES),
            indices: self.indices.min(MAX_MESH_INDICES),
        }
    }

    fn take_vertices(&mut self, count: usize) -> Result<(), GlbError> {
        if count == 0 || count > MAX_MESH_VERTICES {
            return Err(GlbError::InvalidAccessor);
        }
        let left = self.vertices.checked_sub(count);
        self.vertices = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }

    fn take_indices(&mut self, count: usize) -> Result<(), GlbError> {
        let left = self.indices.checked_sub(count);
        self.indices = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }
}

/// The meshes `root` lists, in its order. A primitive of points or lines is left out.
pub(super) fn read_meshes(
    root: &JsonObject,
    buffers: &mut Buffers<'_>,
    materials: &[FileMaterial],
) -> Result<Vec<Parts>, GlbError> {
    let meshes = root.get("meshes").and_then(JsonValue::as_arr);
    let mut allowance = Allowance {
        primitives: MAX_GLB_PRIMITIVES,
        vertices: MAX_GLB_TOTAL_VERTICES,
        indices: MAX_TOTAL_INDICES,
        targets: TargetAllowance::new(),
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
            let material = whole_number(primitive, "material")?;
            let material = material.and_then(|at| materials.get(at).cloned());
            let FileMaterial {
                material,
                coordinates,
                second,
            } = material.unwrap_or_default();
            let names = target_names(mesh);
            let uvs = Uvs {
                first: &coordinates,
                second: second.as_ref(),
                along_second: material.second_maps.maps.contains(MaterialMap::Normal),
            };
            let triangles = read_triangles(primitive, names, &uvs, buffers, &mut allowance)?;
            parts.push((triangles, material));
        }
        read.push(Parts::try_new(mesh, parts)?);
    }
    Ok(read)
}

/// Where the maps of a material lie on a primitive.
struct Uvs<'a> {
    first: &'a Coordinates,
    second: Option<&'a Coordinates>,
    /// Whether the map of the normals is read at the second, and the tangents go along it.
    along_second: bool,
}

fn read_triangles(
    primitive: &JsonObject,
    names: &[JsonValue],
    uvs: &Uvs<'_>,
    buffers: &mut Buffers<'_>,
    allowance: &mut Allowance,
) -> Result<Mesh3d, GlbError> {
    allowance.take_primitive()?;
    #[cfg(feature = "draco")]
    let unpacked = draco::unpack(primitive, buffers, &allowance.room())?;
    #[cfg(feature = "draco")]
    let primitive = unpacked.as_ref().unwrap_or(primitive);
    let attributes = primitive.get("attributes").and_then(JsonValue::as_obj);
    let attributes = attributes.ok_or(GlbError::InvalidAccessor)?;
    let named = |name: &str| whole_number(attributes, name);

    let positions = named("POSITION")?.ok_or(GlbError::InvalidAccessor)?;
    allowance.take_vertices(buffers.count(positions)?)?;
    let positions = buffers.quantized::<3>(positions)?;
    let normals = named("NORMAL")?.map(|at| buffers.directions::<3>(at));
    let normals = normals.transpose()?;
    let tangents = named("TANGENT")?.map(|at| buffers.directions::<4>(at));
    let tangents = tangents.transpose()?;
    let uvs_at = |coordinates: &Coordinates| {
        let read = named(&coordinates.attribute())?.map(|at| buffers.quantized::<2>(at));
        Ok::<_, GlbError>(read.transpose()?.map(|uvs| coordinates.place(uvs)))
    };
    let first_uvs = uvs_at(uvs.first)?;
    let colors = named("COLOR_0")?.map(|at| buffers.colors(at)).transpose()?;
    let joints = named("JOINTS_0")?
        .map(|at| buffers.joints(at))
        .transpose()?;
    let weights = named("WEIGHTS_0")?.map(|at| buffers.shares(at));
    let weights = weights.transpose()?;
    let count = positions.len();
    // The place of a map on a primitive without its coordinates is the corner of the picture, at the first pair too.
    let second_uvs = uvs.second.map(uvs_at).transpose()?;
    let second_uvs = second_uvs.map(|uvs| uvs.unwrap_or_else(|| vec![[0.0; 2]; count]));
    let lengths = [
        normals.as_ref().map(Vec::len),
        tangents.as_ref().map(Vec::len),
        first_uvs.as_ref().map(Vec::len),
        second_uvs.as_ref().map(Vec::len),
        joints.as_ref().map(Vec::len),
        weights.as_ref().map(Vec::len),
        colors.as_ref().map(Vec::len),
    ];
    if lengths.into_iter().flatten().any(|length| length != count) {
        return Err(GlbError::InvalidAccessor);
    }

    let indices = match whole_number(primitive, "indices")? {
        Some(at) => {
            allowance.take_indices(buffers.count(at)?)?;
            buffers.indices(at)?
        }
        None => (0..count as u32).collect(),
    };
    let are_triangles = !indices.is_empty() && indices.len().is_multiple_of(3);
    if !are_triangles
        || indices.len() > MAX_MESH_INDICES
        || indices.iter().any(|&index| index as usize >= count)
    {
        return Err(GlbError::InvalidAccessor);
    }

    // The tangents, those of the targets with them, go along the map of the normals.
    let normal_uvs = if uvs.along_second {
        &second_uvs
    } else {
        &first_uvs
    };
    let mut vertices: Vec<Vertex3d> = (positions.into_iter().enumerate())
        .map(|(at, position)| {
            Vertex3d::new(
                position,
                normals.as_ref().map_or([0.0, 0.0, 1.0], |all| all[at]),
                tangents
                    .as_ref()
                    .map_or([1.0, 0.0, 0.0, 1.0], |all| all[at]),
                normal_uvs.as_ref().map_or([0.0, 0.0], |all| all[at]),
            )
        })
        .collect();
    let (computes_normals, computes_tangents) = (normals.is_none(), tangents.is_none());
    compute_normals_and_tangents(&mut vertices, &indices, computes_normals, computes_tangents);
    let rest = Rest {
        vertices: &vertices,
        indices: &indices,
        computes_normals,
        computes_tangents,
    };
    let targets = read_targets(primitive, names, &rest, buffers, &mut allowance.targets)?;
    for (at, vertex) in vertices.iter_mut().enumerate() {
        vertex.uv = first_uvs.as_ref().map_or([0.0, 0.0], |all| all[at]);
    }
    let mesh = Mesh3d::try_new(vertices, indices);
    let mesh = if targets.is_empty() {
        mesh
    } else {
        mesh.and_then(|mesh| mesh.with_morph_targets(targets))
    };
    let mesh = match second_uvs {
        Some(uvs) => mesh.and_then(|mesh| mesh.with_second_uvs(uvs)),
        None => mesh,
    };
    let mesh = match colors {
        Some(colors) => mesh.and_then(|mesh| mesh.with_colors(colors)),
        None => mesh,
    };
    let mesh = mesh.map_err(|_| GlbError::InvalidAccessor)?;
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
