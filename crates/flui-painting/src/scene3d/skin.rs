//! A mesh that bends: which joints each vertex follows, and where a pose puts them (ADR-0592).

use std::{
    borrow::Cow,
    hash::{Hash, Hasher},
    sync::Arc,
};

use flui_foundation::geometry::Matrix4;
use rustc_hash::FxHasher;

use super::{
    mesh::{MeshError, Vertex3d},
    scene::MeshInstance3d,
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
        for (followed, vertex) in joints.iter_mut().zip(vertices) {
            *followed = followed.normalized().ok_or(MeshError::InvalidWeight)?;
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
        })
    }

    pub(super) fn joints(&self) -> &[VertexJoints] {
        &self.vertices
    }

    /// How many joints a pose has to place for each followed one to have a place.
    pub(super) fn joint_count(&self) -> usize {
        let last = self.reaches.last();
        last.map_or(0, |reach| usize::from(reach.joint) + 1)
    }

    /// A box around the mesh in `pose`. A vertex stands between the places its joints take it to, each of
    /// them in the box of that joint.
    pub(super) fn bounds(&self, pose: &SkinPose3d) -> ([f32; 3], [f32; 3]) {
        let mut low = [f32::INFINITY; 3];
        let mut high = [f32::NEG_INFINITY; 3];
        for reach in &self.reaches {
            let joint = pose.joint(reach.joint);
            for (axis, row) in joint.iter().enumerate() {
                let wide = row.map(f64::from);
                let (mut least, mut greatest) = (wide[3], wide[3]);
                for of in 0..3 {
                    let ends = [reach.low[of], reach.high[of]].map(|end| wide[of] * f64::from(end));
                    least += ends[0].min(ends[1]);
                    greatest += ends[0].max(ends[1]);
                }
                low[axis] = low[axis].min(least as f32);
                high[axis] = high[axis].max(greatest as f32);
            }
        }
        (low, high)
    }

    /// `vertices`, those of the mesh, where `pose` puts them.
    pub(super) fn bend<'a>(
        &'a self,
        vertices: &'a [Vertex3d],
        pose: &'a SkinPose3d,
    ) -> impl ExactSizeIterator<Item = Vertex3d> + 'a {
        vertices
            .iter()
            .zip(&self.vertices)
            .map(|(vertex, followed)| bent(vertex, &blend(followed, pose)))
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

fn bent(vertex: &Vertex3d, map: &JointMap) -> Vertex3d {
    let [across, down, deep] = *map;
    let along = |row: [f32; 4], [x, y, z]: [f32; 3]| row[0] * x + row[1] * y + row[2] * z;
    let turned = |of: [f32; 3]| map.map(|row| along(row, of));
    // The cofactors are the inverse of the transpose times the determinant, so a normal stays square to
    // its surface under a joint that stretches, and there is one where the inverse is not.
    let cofactors = [cross(down, deep), cross(deep, across), cross(across, down)];
    let determinant: f32 = (0..3).map(|at| across[at] * cofactors[0][at]).sum();
    // One past an `f32` may be no number, and then the vertex has the side it was made with.
    let side = if determinant < 0.0 { -1.0 } else { 1.0 };
    let normal = cofactors.map(|row| {
        side * (row[0] * vertex.normal[0] + row[1] * vertex.normal[1] + row[2] * vertex.normal[2])
    });
    let [tx, ty, tz, handedness] = vertex.tangent;
    let tangent = [tx, ty, tz];
    let [tx, ty, tz] = unit(turned(tangent), tangent);
    let moved = turned(vertex.position);
    Vertex3d {
        position: std::array::from_fn(|axis| moved[axis] + map[axis][3]),
        normal: unit(normal, vertex.normal),
        tangent: [tx, ty, tz, handedness * side],
        uv: vertex.uv,
    }
}

fn cross(a: [f32; 4], b: [f32; 4]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// `vector` at a length of one, or `otherwise` where it has none.
fn unit(vector: [f32; 3], otherwise: [f32; 3]) -> [f32; 3] {
    let length = vector.iter().map(|part| part * part).sum::<f32>().sqrt();
    if length > 0.0 && length.is_finite() {
        vector.map(|part| part / length)
    } else {
        otherwise
    }
}

impl MeshInstance3d {
    /// A box around the mesh before `transform`, `(min, max)`: of the mesh as it is, or around the reach of
    /// each of its joints where it is posed.
    #[must_use]
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        match self.bends() {
            Some((skin, pose)) => skin.bounds(pose),
            None => self.mesh.bounds(),
        }
    }

    /// The vertices of the mesh where its pose puts them, before `transform`. `None` where they stand as
    /// [`Mesh3d::vertices`](super::Mesh3d::vertices) has them: the mesh has no joints, or the instance no pose.
    #[must_use]
    pub fn bent_vertices(&self) -> Option<impl ExactSizeIterator<Item = Vertex3d> + '_> {
        let (skin, pose) = self.bends()?;
        Some(skin.bend(self.mesh.vertices(), pose))
    }

    /// Whether its pose, if it has one, leaves each vertex at a place an `f32` holds.
    pub(super) fn has_finite_pose(&self) -> bool {
        self.bends().is_none_or(|(skin, pose)| {
            let (low, high) = skin.bounds(pose);
            low.iter().chain(&high).all(|part| part.is_finite())
        })
    }

    /// The vertices as they are shown, before `transform`.
    pub(super) fn vertices(&self) -> Cow<'_, [Vertex3d]> {
        match self.bent_vertices() {
            Some(bent) => Cow::Owned(bent.collect()),
            None => Cow::Borrowed(self.mesh.vertices()),
        }
    }

    fn bends(&self) -> Option<(&MeshSkin, &SkinPose3d)> {
        self.mesh.skin().zip(self.pose.as_ref())
    }
}
