//! The morph targets a primitive of a `.glb` lists, their names, and how much of each is shown.

use super::super::{
    mesh::{Vertex3d, compute_normals_and_tangents},
    morph::{MorphTarget3d, MorphWeights3d, VertexOffset3d, unit},
};
use super::{
    GlbError,
    buffers::Buffers,
    json::{JsonObject, JsonValue, whole_number},
};

/// The offsets that move a vertex the targets of a file may have together, and those the instances of its
/// scene go through in a frame: 52 shapes of a face of 80 000 vertices, each moved in all of them. Many
/// targets may name one accessor, and many nodes one mesh, so the bytes of a file do not bound it.
pub(super) const MAX_MORPH_OFFSETS: usize = 4_194_304;

/// The vertices of all targets of a file that are looked at, whether they move or not, and the
/// indices where normals or tangents are computed with them.
const MAX_TARGET_READS: usize = 67_108_864;

/// What the targets of a file may still take of its limits.
pub(super) struct TargetAllowance {
    offsets: usize,
    reads: usize,
}

impl TargetAllowance {
    pub(super) const fn new() -> Self {
        Self {
            offsets: MAX_MORPH_OFFSETS,
            reads: MAX_TARGET_READS,
        }
    }

    fn take_reads(&mut self, count: usize) -> Result<(), GlbError> {
        let left = self.reads.checked_sub(count);
        self.reads = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }

    fn take_offsets(&mut self, count: usize) -> Result<(), GlbError> {
        let left = self.offsets.checked_sub(count);
        self.offsets = left.ok_or(GlbError::InvalidAccessor)?;
        Ok(())
    }
}

/// A primitive as it stands without its targets.
pub(super) struct Rest<'a> {
    pub(super) vertices: &'a [Vertex3d],
    pub(super) indices: &'a [u32],
    /// Whether the file left its normals to be computed, and those of each target with them.
    pub(super) computes_normals: bool,
    /// The same of its tangents.
    pub(super) computes_tangents: bool,
}

/// The targets of `primitive`, `names` those of its mesh.
pub(super) fn read_targets(
    primitive: &JsonObject,
    names: &[JsonValue],
    rest: &Rest<'_>,
    buffers: &Buffers<'_>,
    allowance: &mut TargetAllowance,
) -> Result<Vec<MorphTarget3d>, GlbError> {
    let listed = primitive.get("targets").and_then(JsonValue::as_arr);
    let listed = listed.unwrap_or(&[]);
    let computes = rest.computes_normals || rest.computes_tangents;
    let indices = if computes { rest.indices.len() } else { 0 };
    allowance.take_reads(listed.len().saturating_mul(rest.vertices.len() + indices))?;

    let read = |(at, target): (usize, &JsonValue)| {
        let target = target.as_obj().ok_or(GlbError::MalformedChunk)?;
        let offsets = read_offsets(target, rest, buffers)?;
        let target = MorphTarget3d::new(offsets);
        allowance.take_offsets(target.offsets().len())?;
        let name = names.get(at).and_then(JsonValue::as_str);
        Ok(match name {
            Some(name) => target.named(name),
            None => target,
        })
    };
    let listed = listed.iter().enumerate();
    listed.map(read).collect()
}

/// How far `target` takes each vertex. A normal or a tangent the file leaves to be computed is computed for
/// the target too, from the vertices where it takes them.
fn read_offsets<'a, 'b>(
    target: &JsonObject,
    rest: &Rest<'_>,
    buffers: &'b Buffers<'a>,
) -> Result<Vec<VertexOffset3d>, GlbError> {
    let stated = |name, read: fn(&'b Buffers<'a>, usize) -> Result<Vec<_>, GlbError>| {
        let offsets = whole_number(target, name)?.map(|at| read(buffers, at));
        let offsets = offsets.transpose()?;
        let fits = |offsets: &Vec<_>| offsets.len() == rest.vertices.len();
        if offsets.as_ref().is_none_or(fits) {
            Ok(offsets.unwrap_or_default())
        } else {
            Err(GlbError::InvalidAccessor)
        }
    };
    let positions = stated("POSITION", Buffers::quantized::<3>)?;
    let normals = if rest.computes_normals {
        Vec::new()
    } else {
        stated("NORMAL", Buffers::signed_shares::<3>)?
    };
    let tangents = if rest.computes_tangents {
        Vec::new()
    } else {
        stated("TANGENT", Buffers::signed_shares::<3>)?
    };

    if positions.is_empty() && normals.is_empty() && tangents.is_empty() {
        return Ok(Vec::new());
    }

    let of = |offsets: &[[f32; 3]], at: usize| offsets.get(at).copied().unwrap_or_default();
    let vertices = rest.vertices.iter().enumerate();
    let mut offsets: Vec<VertexOffset3d> = vertices
        .clone()
        .map(|(at, _)| VertexOffset3d {
            vertex: at as u32,
            position: of(&positions, at),
            normal: of(&normals, at),
            tangent: of(&tangents, at),
        })
        .collect();
    let computes = rest.computes_normals || rest.computes_tangents;
    if !computes || (positions.is_empty() && normals.is_empty()) {
        return Ok(offsets);
    }

    let moved = |(offset, vertex): (&VertexOffset3d, &Vertex3d)| Vertex3d {
        position: sum(vertex.position, offset.position),
        // The same to the bit where it stays, or a computed tangent would differ from the one it had.
        normal: if offset.normal == [0.0; 3] {
            vertex.normal
        } else {
            unit(
                sum(vertex.normal, offset.normal).map(f64::from),
                vertex.normal,
            )
        },
        ..*vertex
    };
    let mut moved: Vec<Vertex3d> = offsets.iter().zip(rest.vertices).map(moved).collect();
    compute_normals_and_tangents(
        &mut moved,
        rest.indices,
        rest.computes_normals,
        rest.computes_tangents,
    );
    for ((offset, moved), (_, vertex)) in offsets.iter_mut().zip(moved).zip(vertices) {
        for axis in 0..3 {
            if rest.computes_normals {
                offset.normal[axis] = moved.normal[axis] - vertex.normal[axis];
            }
            if rest.computes_tangents {
                offset.tangent[axis] = moved.tangent[axis] - vertex.tangent[axis];
            }
        }
    }
    Ok(offsets)
}

fn sum(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|axis| a[axis] + b[axis])
}

/// The names most tools give the targets of `mesh`, which glTF has no place of its own for.
pub(super) fn target_names(mesh: &JsonObject) -> &[JsonValue] {
    let names = || mesh.get("extras")?.as_obj()?.get("targetNames")?.as_arr();
    names().unwrap_or(&[])
}

/// The `weights` that `of`, a mesh or a node, states for `targets` morph targets.
pub(super) fn read_weights(
    of: &JsonObject,
    targets: usize,
) -> Result<Option<MorphWeights3d>, GlbError> {
    let Some(stated) = of.get("weights") else {
        return Ok(None);
    };
    let stated = stated.as_arr().ok_or(GlbError::MalformedChunk)?;
    let weight = |stated: &JsonValue| stated.as_f32().filter(|weight| weight.is_finite());
    let weights: Option<Vec<f32>> = stated.iter().map(weight).collect();
    let weights = weights.filter(|weights| weights.len() == targets);
    let weights = weights.ok_or(GlbError::MalformedChunk)?;
    Ok(Some(MorphWeights3d::new(weights)))
}
