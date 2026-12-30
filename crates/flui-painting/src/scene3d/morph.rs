//! A mesh that changes its shape: where each of its targets takes the vertices, and how much of each an
//! instance shows (ADR-0600).

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use rustc_hash::FxHasher;

use super::mesh::{MeshError, Vertex3d};

/// How far a [`MorphTarget3d`] takes one vertex of a mesh from where the mesh has it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "a position, a normal and a tangent are what glTF moves of a vertex drawn here"
)]
pub struct VertexOffset3d {
    /// The number of the vertex in the mesh.
    pub vertex: u32,
    /// What is added to its position.
    pub position: [f32; 3],
    /// What is added to its normal, which is then taken to a length of one.
    pub normal: [f32; 3],
    /// What is added to its tangent, which keeps its handedness and is then taken to a length of one.
    pub tangent: [f32; 3],
}

impl VertexOffset3d {
    fn parts(&self) -> impl Iterator<Item = f32> {
        [self.position, self.normal, self.tangent]
            .into_iter()
            .flatten()
    }
}

/// Another shape of a mesh: a smile, a closed eye, a bent leaf. It states the vertices that stand elsewhere
/// in it and nothing of the others. A clone shares them.
#[derive(Clone, Debug, PartialEq)]
pub struct MorphTarget3d {
    name: Option<Arc<str>>,
    /// Ascending by vertex, none of them zero.
    offsets: Arc<[VertexOffset3d]>,
}

impl MorphTarget3d {
    /// The shape in which the vertices of `offsets` are moved so far. A vertex stated twice goes by the sum.
    #[must_use]
    pub fn new(offsets: impl IntoIterator<Item = VertexOffset3d>) -> Self {
        let moves = |offset: &VertexOffset3d| offset.parts().any(|part| part != 0.0);
        let mut offsets: Vec<_> = offsets.into_iter().filter(moves).collect();
        offsets.sort_by_key(|offset| offset.vertex);
        if !offsets.is_sorted_by(|a, b| a.vertex < b.vertex) {
            let of_vertices = offsets.chunk_by(|a, b| a.vertex == b.vertex);
            offsets = of_vertices.map(added_up).filter(moves).collect();
        }
        Self {
            name: None,
            offsets: offsets.into(),
        }
    }

    /// The target called `name`, by which an application finds it among those of a mesh.
    #[must_use]
    pub fn named(mut self, name: impl Into<Arc<str>>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Its name, where it has one.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The vertices it moves, ascending.
    #[must_use]
    pub fn offsets(&self) -> &[VertexOffset3d] {
        &self.offsets
    }
}

/// The sum of `offsets`, which are one vertex's.
fn added_up(offsets: &[VertexOffset3d]) -> VertexOffset3d {
    let sum = |part: fn(&VertexOffset3d) -> [f32; 3]| {
        [0, 1, 2].map(|axis| {
            let parts = offsets.iter().map(|offset| f64::from(part(offset)[axis]));
            parts.sum::<f64>() as f32
        })
    };
    VertexOffset3d {
        vertex: offsets[0].vertex,
        position: sum(|offset| offset.position),
        normal: sum(|offset| offset.normal),
        tangent: sum(|offset| offset.tangent),
    }
}

/// How much of each target of a mesh an instance shows, by their order in it: of one at `1.0` all, of one
/// at `0.0` nothing. A weight below zero goes the other way and one past `1.0` further.
///
/// A target past the last weight, or one whose weight is not finite, is not shown. A clone shares the
/// weights.
#[derive(Clone, Debug)]
pub struct MorphWeights3d {
    weights: Arc<[f32]>,
    content_hash: u64,
}

impl MorphWeights3d {
    /// The weights of the targets, by their order in the mesh.
    #[must_use]
    pub fn new(weights: impl IntoIterator<Item = f32>) -> Self {
        // Zero of either sign is one weight.
        let shown = |weight: f32| {
            if weight.is_finite() {
                weight + 0.0
            } else {
                0.0
            }
        };
        let weights: Arc<[f32]> = weights.into_iter().map(shown).collect();
        let mut hasher = FxHasher::default();
        for weight in &*weights {
            weight.to_bits().hash(&mut hasher);
        }
        Self {
            weights,
            content_hash: hasher.finish(),
        }
    }

    /// The weight of each target.
    #[must_use]
    pub fn weights(&self) -> &[f32] {
        &self.weights
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }
}

impl PartialEq for MorphWeights3d {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.weights, &other.weights) || self.weights == other.weights
    }
}

/// A run of numbers along each axis, `(low, high)`.
pub(super) type Extent = ([f64; 3], [f64; 3]);

/// The targets of a mesh.
#[derive(Debug)]
pub(super) struct MorphTargets {
    targets: Vec<MorphTarget3d>,
    /// How far each target takes a vertex of the mesh at least and at most.
    extents: Vec<Extent>,
    content_hash: u64,
}

impl MorphTargets {
    pub(super) fn try_new(
        vertices: &[Vertex3d],
        targets: Vec<MorphTarget3d>,
    ) -> Result<Self, MeshError> {
        let mut hasher = FxHasher::default();
        let mut extents = Vec::with_capacity(targets.len());
        for target in &targets {
            let last = target.offsets.last().map_or(0, |last| last.vertex);
            if last as usize >= vertices.len() {
                return Err(MeshError::OffsetOutOfBounds {
                    vertex: last,
                    vertex_count: vertices.len(),
                });
            }
            target.offsets.len().hash(&mut hasher);
            let mut low = [f64::INFINITY; 3];
            let mut high = [f64::NEG_INFINITY; 3];
            for offset in &*target.offsets {
                offset.vertex.hash(&mut hasher);
                for part in offset.parts() {
                    if !part.is_finite() {
                        return Err(MeshError::NonFiniteAttribute);
                    }
                    (part + 0.0).to_bits().hash(&mut hasher);
                }
                for axis in 0..3 {
                    let by = f64::from(offset.position[axis]);
                    low[axis] = low[axis].min(by);
                    high[axis] = high[axis].max(by);
                }
            }
            if target.offsets.len() < vertices.len() {
                // One that is not stated goes nowhere.
                low = low.map(|end| end.min(0.0));
                high = high.map(|end| end.max(0.0));
            }
            extents.push((low, high));
        }
        Ok(Self {
            targets,
            extents,
            content_hash: hasher.finish(),
        })
    }

    pub(super) fn targets(&self) -> &[MorphTarget3d] {
        &self.targets
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// The box around the vertices between `low` and `high` where the targets take them, as far as `weights`
    /// show each. It adds what [`Self::moved`] adds, in the same order and precision, so a rounded sum of a
    /// vertex lies in it too.
    pub(super) fn reach(&self, (mut low, mut high): Extent, weights: &MorphWeights3d) -> Extent {
        for (extent, &weight) in self.extents.iter().zip(weights.weights()) {
            let weight = f64::from(weight);
            for axis in 0..3 {
                let ends = [extent.0[axis] * weight, extent.1[axis] * weight];
                low[axis] += ends[0].min(ends[1]);
                high[axis] += ends[0].max(ends[1]);
            }
        }
        (low, high)
    }

    /// Whether `weights` show any of them.
    pub(super) fn are_shown(&self, weights: &MorphWeights3d) -> bool {
        self.shown(weights).next().is_some()
    }

    /// `vertices`, those of the mesh, where the targets take them. It costs the vertices and the offsets of
    /// the targets shown.
    pub(super) fn moved(&self, vertices: &[Vertex3d], weights: &MorphWeights3d) -> Vec<Vertex3d> {
        let mut sums: Vec<_> = vertices.iter().map(VertexSum::made).collect();
        for (target, weight) in self.shown(weights) {
            for offset in &*target.offsets {
                sums[offset.vertex as usize].add(offset, weight);
            }
        }
        let moved = |(vertex, sum): (&Vertex3d, VertexSum)| sum.of(vertex);
        vertices.iter().zip(sums).map(moved).collect()
    }

    /// `vertex`, that of the mesh at `at`, where [`Self::moved`] has it. It costs a look in each target
    /// shown.
    pub(super) fn moved_one(
        &self,
        at: u32,
        vertex: &Vertex3d,
        weights: &MorphWeights3d,
    ) -> Vertex3d {
        let mut sum = VertexSum::made(vertex);
        for (offset, weight) in self.offsets_of(at, weights) {
            sum.add(offset, weight);
        }
        sum.of(vertex)
    }

    /// The position of [`Self::moved_one`] alone, for a vertex the mesh has at `position`.
    pub(super) fn place_one(
        &self,
        at: u32,
        position: [f32; 3],
        weights: &MorphWeights3d,
    ) -> [f32; 3] {
        let mut sum = position.map(f64::from);
        for (offset, weight) in self.offsets_of(at, weights) {
            for (sum, by) in sum.iter_mut().zip(offset.position) {
                *sum += f64::from(weight) * f64::from(by);
            }
        }
        sum.map(|part| part as f32)
    }

    /// What the targets that `weights` show add to the vertex `at`, and how much of it.
    fn offsets_of<'a>(
        &'a self,
        at: u32,
        weights: &'a MorphWeights3d,
    ) -> impl Iterator<Item = (&'a VertexOffset3d, f32)> {
        self.shown(weights).filter_map(move |(target, weight)| {
            let offsets = &*target.offsets;
            // One that moves every vertex has each at its own number.
            let offset = match offsets.get(at as usize) {
                Some(offset) if offset.vertex == at => offset,
                _ => {
                    let found = offsets.binary_search_by_key(&at, |offset| offset.vertex);
                    &offsets[found.ok()?]
                }
            };
            Some((offset, weight))
        })
    }

    /// The targets that `weights` show, and the weight of each.
    fn shown<'a>(
        &'a self,
        weights: &'a MorphWeights3d,
    ) -> impl Iterator<Item = (&'a MorphTarget3d, f32)> {
        let weighted = self.targets.iter().zip(weights.weights().iter().copied());
        weighted.filter(|(target, weight)| *weight != 0.0 && !target.offsets.is_empty())
    }
}

/// The position, the normal and the tangent of a vertex as offsets are added to them. No sum of offsets,
/// each an `f32` times an `f32`, is past an `f64`.
#[derive(Clone, Copy, PartialEq)]
struct VertexSum([[f64; 3]; 3]);

impl VertexSum {
    fn made(vertex: &Vertex3d) -> Self {
        let [x, y, z, _] = vertex.tangent;
        Self([vertex.position, vertex.normal, [x, y, z]].map(|of| of.map(f64::from)))
    }

    fn add(&mut self, offset: &VertexOffset3d, weight: f32) {
        let weight = f64::from(weight);
        for (sum, by) in (self.0.iter_mut()).zip([offset.position, offset.normal, offset.tangent]) {
            for (sum, by) in sum.iter_mut().zip(by) {
                *sum += weight * f64::from(by);
            }
        }
    }

    /// `vertex` with these. One that no target moves stays as it was made, whatever the length of its
    /// normal.
    fn of(self, vertex: &Vertex3d) -> Vertex3d {
        if self == Self::made(vertex) {
            return *vertex;
        }
        let Self([position, normal, tangent]) = self;
        let [x, y, z, hand] = vertex.tangent;
        let [x, y, z] = unit(tangent, [x, y, z]);
        Vertex3d {
            position: position.map(|part| part as f32),
            normal: unit(normal, vertex.normal),
            tangent: [x, y, z, hand],
            ..*vertex
        }
    }
}

/// `vector` at a length of one, or `otherwise` where it has none.
pub(super) fn unit(vector: [f64; 3], otherwise: [f32; 3]) -> [f32; 3] {
    // The greatest part first, so that no square of a small or a great one is lost.
    let greatest = vector
        .iter()
        .fold(0.0_f64, |most, part| most.max(part.abs()));
    let vector = vector.map(|part| part / greatest);
    let length = vector.iter().map(|part| part * part).sum::<f64>().sqrt();
    // No number where the vector has no length or holds one that is none.
    if length.is_finite() {
        vector.map(|part| (part / length) as f32)
    } else {
        otherwise
    }
}
