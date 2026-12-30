//! A mesh that bends: which joints each vertex follows, and where a pose puts them (ADR-0592).

use std::{
    hash::{Hash, Hasher},
    sync::{Arc, OnceLock},
};

use flui_foundation::geometry::Matrix4;
use rustc_hash::FxHasher;

use super::{
    bvh::MeshBvh,
    mesh::{MeshError, Vertex3d},
    morph::{Extent, unit},
};

/// The joints one vertex of a [`Mesh3d`](super::Mesh3d) follows, four at most, and how much it follows
/// each.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "four joints and their weights are what glTF states for a vertex"
)]
pub struct VertexJoints {
    /// The numbers of the joints in a [`SkinPose3d`].
    pub joints: [u16; 4],
    /// The share of each. A joint of no weight is not followed.
    pub weights: [f32; 4],
}

impl VertexJoints {
    /// A vertex that follows `joint` alone.
    #[must_use]
    pub const fn whole(joint: u16) -> Self {
        Self {
            joints: [joint, 0, 0, 0],
            weights: [1.0, 0.0, 0.0, 0.0],
        }
    }

    /// The same shares with a sum of one, the first joint alone where none has a share. `None` for a share
    /// below zero or one that is no number.
    fn normalized(self) -> Option<Self> {
        let is_share = |weight: &f32| weight.is_finite() && *weight >= 0.0;
        if !self.weights.iter().all(is_share) {
            return None;
        }
        let sum: f64 = self.weights.iter().copied().map(f64::from).sum();
        Some(if sum > 0.0 {
            Self {
                weights: self.weights.map(|weight| (f64::from(weight) / sum) as f32),
                ..self
            }
        } else {
            Self::whole(self.joints[0])
        })
    }
}

/// Where each joint has gone from the place it had when the mesh was made: the map of the rest of the mesh
/// to the pose, for a joint in the world times the inverse of its bind matrix.
///
/// A joint past the last, or one whose map has a number no `f32` holds, stands where the mesh was made.
/// A clone shares the joints.
#[derive(Clone, Debug)]
pub struct SkinPose3d {
    joints: Arc<[JointMap]>,
    content_hash: u64,
}

/// The three rows of an affine map.
type JointMap = [[f32; 4]; 3];

const STILL: JointMap = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
];

impl SkinPose3d {
    /// The pose of `joints`, by their numbers.
    #[must_use]
    pub fn new(joints: impl IntoIterator<Item = Matrix4>) -> Self {
        let rows = |joint: Matrix4| {
            let rows: JointMap = std::array::from_fn(|row| {
                std::array::from_fn(|column| joint.m[4 * column + row] as f32)
            });
            let is_finite = rows.iter().flatten().all(|part| part.is_finite());
            if is_finite { rows } else { STILL }
        };
        let joints: Arc<[JointMap]> = joints.into_iter().map(rows).collect();
        let mut hasher = FxHasher::default();
        for part in joints.iter().flatten().flatten() {
            // Zero of either sign is one place.
            (part + 0.0).to_bits().hash(&mut hasher);
        }
        Self {
            joints,
            content_hash: hasher.finish(),
        }
    }

    /// The numbers of the maps of its joints, by their order.
    pub(crate) fn parts(&self) -> impl Iterator<Item = f32> + '_ {
        self.joints.iter().flatten().flatten().copied()
    }

    /// How many joints it places.
    #[must_use]
    pub fn joint_count(&self) -> usize {
        self.joints.len()
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    fn joint(&self, at: u16) -> &JointMap {
        self.joints.get(usize::from(at)).unwrap_or(&STILL)
    }
}

impl PartialEq for SkinPose3d {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.joints, &other.joints) || self.joints == other.joints
    }
}

/// What a mesh with joints knows of them.
#[derive(Debug)]
pub(super) struct MeshSkin {
    /// Those of each vertex, their weights with a sum of one.
    vertices: Vec<VertexJoints>,
    /// The box around the vertices that follow each joint, for the joints that some do.
    reaches: Vec<Reach>,
    /// Made by the first ray, by the tree of the mesh.
    nodes: OnceLock<NodeJoints>,
    content_hash: u64,
}

#[derive(Clone, Copy, Debug)]
struct Reach {
    joint: u16,
    low: [f32; 3],
    high: [f32; 3],
}

impl MeshSkin {
    pub(super) fn try_new(
        vertices: &[Vertex3d],
        mut joints: Vec<VertexJoints>,
    ) -> Result<Self, MeshError> {
        if joints.len() != vertices.len() {
            return Err(MeshError::JointCount {
                joints: joints.len(),
                vertices: vertices.len(),
            });
        }
        let mut reaches: Vec<Option<Reach>> = Vec::new();
        let mut hasher = FxHasher::default();
        for (followed, vertex) in joints.iter_mut().zip(vertices) {
            *followed = followed.normalized().ok_or(MeshError::InvalidWeight)?;
            followed.joints.hash(&mut hasher);
            (followed.weights.map(|weight| (weight + 0.0).to_bits())).hash(&mut hasher);
            for (joint, weight) in followed.joints.into_iter().zip(followed.weights) {
                if weight <= 0.0 {
                    continue;
                }
                let at = usize::from(joint);
                if reaches.len() <= at {
                    reaches.resize(at + 1, None);
                }
                let reach = reaches[at].get_or_insert(Reach {
                    joint,
                    low: vertex.position,
                    high: vertex.position,
                });
                for axis in 0..3 {
                    reach.low[axis] = reach.low[axis].min(vertex.position[axis]);
                    reach.high[axis] = reach.high[axis].max(vertex.position[axis]);
                }
            }
        }
        Ok(Self {
            vertices: joints,
            reaches: reaches.into_iter().flatten().collect(),
            nodes: OnceLock::new(),
            content_hash: hasher.finish(),
        })
    }

    pub(super) fn joints(&self) -> &[VertexJoints] {
        &self.vertices
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }

    /// Whether `pose` mirrors the mesh: most of the joints it follows do.
    pub(super) fn is_mirrored(&self, pose: &SkinPose3d) -> bool {
        let mirrors = |reach: &&Reach| Cofactors::of(pose.joint(reach.joint)).determinant < 0.0;
        2 * self.reaches.iter().filter(mirrors).count() > self.reaches.len()
    }

    /// How many joints a pose has to place for each followed one to have a place.
    pub(super) fn joint_count(&self) -> usize {
        let last = self.reaches.last();
        last.map_or(0, |reach| usize::from(reach.joint) + 1)
    }

    /// A box around the mesh in `pose`, after `reach` has taken the box of some vertices to where they stand
    /// before their joints move them. A vertex stands between the places its joints take it to, each of them
    /// in the box of that joint.
    pub(super) fn bounds(
        &self,
        pose: &SkinPose3d,
        reach: impl Fn(([f32; 3], [f32; 3])) -> Extent,
    ) -> ([f32; 3], [f32; 3]) {
        let mut around = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for followed in &self.reaches {
            let box_made = reach((followed.low, followed.high));
            widen(&mut around, taken(pose.joint(followed.joint), box_made));
        }
        (
            around.0.map(|end| end as f32),
            around.1.map(|end| end as f32),
        )
    }

    /// The joints that each node of `tree`, that of the mesh over `indices`, follows. They are looked up
    /// for the first ray that comes near a pose of the mesh.
    pub(super) fn joints_of_nodes(&self, tree: &MeshBvh, indices: &[u32]) -> &NodeJoints {
        (self.nodes).get_or_init(|| NodeJoints::of(tree, indices, &self.vertices))
    }

    #[cfg(test)]
    pub(super) fn has_joints_of_nodes(&self) -> bool {
        self.nodes.get().is_some()
    }

    /// Where `pose` puts a vertex, that of the mesh at `at`, which stands at `position` before its joints
    /// move it: the place [`Self::bend`] gives it.
    pub(super) fn place(&self, at: usize, position: [f32; 3], pose: &SkinPose3d) -> [f32; 3] {
        placed(position, &blend(&self.vertices[at], pose))
    }

    /// `vertex`, that of the mesh at `at`, where `pose` puts it.
    pub(super) fn bend(&self, at: usize, vertex: &Vertex3d, pose: &SkinPose3d) -> Vertex3d {
        bent(vertex, &blend(&self.vertices[at], pose))
    }
}

/// The joints that the vertices under each node of a mesh's tree follow.
#[derive(Debug)]
pub(super) struct NodeJoints {
    /// Where those of each node end in `joints`; they begin where those of the node before it end.
    ends: Vec<u32>,
    joints: Vec<u16>,
}

impl NodeJoints {
    fn of(tree: &MeshBvh, indices: &[u32], vertices: &[VertexJoints]) -> Self {
        let follow = |joints: &mut Vec<u16>, joint: u16| {
            if let Err(at) = joints.binary_search(&joint) {
                joints.insert(at, joint);
            }
        };
        let of_nodes = tree.over_triangles(
            |joints: &mut Vec<u16>, triangle| {
                let first = triangle as usize * 3;
                for &vertex in &indices[first..first + 3] {
                    let followed = &vertices[vertex as usize];
                    for (joint, weight) in followed.joints.into_iter().zip(followed.weights) {
                        if weight > 0.0 {
                            follow(joints, joint);
                        }
                    }
                }
            },
            |joints, of_child| {
                // Both ascend, so a node costs the joints of its children and not a search for each.
                let mut both = Vec::with_capacity(joints.len() + of_child.len());
                let (mut left, mut right) = (
                    joints.iter().copied().peekable(),
                    of_child.iter().copied().peekable(),
                );
                while let Some(joint) = match (left.peek(), right.peek()) {
                    (Some(a), Some(b)) => Some(*a.min(b)),
                    (a, b) => a.or(b).copied(),
                } {
                    left.next_if_eq(&joint);
                    right.next_if_eq(&joint);
                    both.push(joint);
                }
                *joints = both;
            },
        );
        let mut ends = Vec::with_capacity(of_nodes.len());
        let mut joints = Vec::with_capacity(of_nodes.iter().map(Vec::len).sum());
        for of_node in of_nodes {
            joints.extend(of_node);
            ends.push(joints.len() as u32);
        }
        Self { ends, joints }
    }

    /// A box around the vertices under `node` in `pose`, where they stand in `made` before their joints
    /// move them.
    pub(super) fn reach(&self, node: u32, made: Extent, pose: &SkinPose3d) -> Extent {
        let node = node as usize;
        let first = node.checked_sub(1).map_or(0, |before| self.ends[before]) as usize;
        let mut around = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &joint in &self.joints[first..self.ends[node] as usize] {
            widen(&mut around, taken(pose.joint(joint), made));
        }
        around
    }
}

/// More than the `f32` sums of a vertex's place, and the shares that add up to one but for their last
/// digits, can take it out of the box of its joints, as a part of the numbers summed.
const ROUNDING: f64 = 1.0 / (1 << 20) as f64;

/// The box around where `joint` takes the points of the box `(near, far)`, with room for [`ROUNDING`].
fn taken(joint: &JointMap, (near, far): Extent) -> Extent {
    let mut taken = ([0.0; 3], [0.0; 3]);
    for (axis, row) in joint.iter().enumerate() {
        let wide = row.map(f64::from);
        let (mut least, mut greatest) = (wide[3], wide[3]);
        let mut summed = wide[3].abs();
        for of in 0..3 {
            let ends = [near[of], far[of]].map(|end| wide[of] * end);
            least += ends[0].min(ends[1]);
            greatest += ends[0].max(ends[1]);
            summed += ends[0].abs().max(ends[1].abs());
        }
        taken.0[axis] = least - ROUNDING * summed;
        taken.1[axis] = greatest + ROUNDING * summed;
    }
    taken
}

fn widen(around: &mut Extent, by: Extent) {
    for axis in 0..3 {
        around.0[axis] = around.0[axis].min(by.0[axis]);
        around.1[axis] = around.1[axis].max(by.1[axis]);
    }
}

/// The map of a vertex: those of its joints, each by its share.
fn blend(followed: &VertexJoints, pose: &SkinPose3d) -> JointMap {
    let mut blended = [[0.0; 4]; 3];
    for (joint, weight) in followed.joints.into_iter().zip(followed.weights) {
        if weight > 0.0 {
            for (into, from) in blended.iter_mut().zip(pose.joint(joint)) {
                for (into, from) in into.iter_mut().zip(from) {
                    *into += weight * from;
                }
            }
        }
    }
    blended
}

/// Where `map` takes a vertex that stands at `position`.
fn placed(position: [f32; 3], map: &JointMap) -> [f32; 3] {
    let turned = turned(position, map);
    std::array::from_fn(|axis| turned[axis] + map[axis][3])
}

fn turned([x, y, z]: [f32; 3], map: &JointMap) -> [f32; 3] {
    map.map(|row| row[0] * x + row[1] * y + row[2] * z)
}

fn bent(vertex: &Vertex3d, map: &JointMap) -> Vertex3d {
    let turned = |of| turned(of, map);
    let Cofactors { rows, determinant } = Cofactors::of(map);
    let side = if determinant < 0.0 { -1.0 } else { 1.0 };
    let [nx, ny, nz] = vertex.normal.map(f64::from);
    let normal = rows.map(|[x, y, z]| f64::from(side) * (x * nx + y * ny + z * nz));
    let [tx, ty, tz, handedness] = vertex.tangent;
    let tangent = [tx, ty, tz];
    let [tx, ty, tz] = unit(turned(tangent).map(f64::from), tangent);
    Vertex3d {
        position: placed(vertex.position, map),
        normal: unit(normal, vertex.normal),
        tangent: [tx, ty, tz, handedness * side],
        uv: vertex.uv,
    }
}

/// The cofactors of the turning part of a joint map, in `f64`, where no product of three of its numbers is lost.
/// They are the inverse of its transpose times its determinant, so a normal they turn stays square to its
/// surface under a joint that stretches, and there is one where the inverse is not.
struct Cofactors {
    rows: [[f64; 3]; 3],
    determinant: f64,
}

impl Cofactors {
    fn of(map: &JointMap) -> Self {
        let [across, down, deep] = map.map(|[x, y, z, _]| [x, y, z].map(f64::from));
        let cross = |a: [f64; 3], b: [f64; 3]| {
            [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]
        };
        let rows = [cross(down, deep), cross(deep, across), cross(across, down)];
        let determinant = (0..3).map(|at| across[at] * rows[0][at]).sum();
        Self { rows, determinant }
    }
}
