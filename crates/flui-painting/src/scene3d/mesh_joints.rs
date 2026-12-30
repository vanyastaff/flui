//! The joints each vertex of a mesh follows, and its share in each (ADR-0592 §1).

use std::{array, iter::Zip, ops::Range};

/// The most joints a vertex of a mesh follows (`16`): a file may name thousands for each, and a frame and a ray pay
/// for every one.
pub const MAX_VERTEX_JOINTS: usize = 16;

/// The joints one vertex of a [`Mesh3d`](super::Mesh3d) follows, up to four, and how much it follows each: a row
/// of `JOINTS_n` and `WEIGHTS_n` in glTF. [`MeshJoints`] are made of one for each vertex, or of longer lists.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "four joints and their weights are what glTF states in a row"
)]
pub struct VertexJoints {
    /// The numbers of the joints in a [`SkinPose3d`](super::SkinPose3d).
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
}

impl IntoIterator for VertexJoints {
    type Item = (u16, f32);
    type IntoIter = Zip<array::IntoIter<u16, 4>, array::IntoIter<f32, 4>>;

    fn into_iter(self) -> Self::IntoIter {
        self.joints.into_iter().zip(self.weights)
    }
}

/// The joints each vertex of a [`Mesh3d`](super::Mesh3d) follows, by their numbers in a
/// [`SkinPose3d`](super::SkinPose3d), and its share in each. A list may name any number of them, and a
/// mesh keeps the [`MAX_VERTEX_JOINTS`] with the greatest shares of each.
///
/// They are collected from a list of joints for each vertex, in the order of the vertices:
///
/// ```
/// use flui_painting::scene3d::{Mesh3d, MeshJoints, VertexJoints};
///
/// let page = Mesh3d::quad(1.0, 1.0);
/// let held: MeshJoints = page.vertices().iter().map(|_| VertexJoints::whole(0)).collect();
/// let page = page.with_joints(held)?;
///
/// // A cheek that five joints pull at.
/// let cheek = vec![(0, 0.3), (1, 0.3), (2, 0.2), (3, 0.1), (4, 0.1)];
/// let pulled: MeshJoints = std::iter::repeat_n(cheek, 4).collect();
/// assert_eq!(pulled.vertex(3).count(), 5);
/// let page = page.with_joints(pulled)?;
/// # Ok::<(), flui_painting::scene3d::MeshError>(())
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MeshJoints {
    /// Where those of each vertex end in `joints` and `weights`; they begin where those of the vertex before it
    /// end. A vertex has one at least.
    ends: Vec<usize>,
    joints: Vec<u16>,
    weights: Vec<f32>,
}

/// A vertex whose list is empty follows joint `0`, as one of no weight follows its first.
impl<V: IntoIterator<Item = (u16, f32)>> FromIterator<V> for MeshJoints {
    fn from_iter<T: IntoIterator<Item = V>>(vertices: T) -> Self {
        let mut all = Self::default();
        for vertex in vertices {
            let before = all.joints.len();
            for (joint, weight) in vertex {
                all.joints.push(joint);
                all.weights.push(weight);
            }
            if all.joints.len() == before {
                all.joints.push(0);
                all.weights.push(1.0);
            }
            all.ends.push(all.joints.len());
        }
        all
    }
}

impl MeshJoints {
    /// How many vertices they are for.
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        self.ends.len()
    }

    /// The joints the vertex `at` follows and its share in each, and none for a vertex past the last. Those of a mesh
    /// ascend, each named once, with a sum of one and none without a share.
    pub fn vertex(&self, at: usize) -> impl Iterator<Item = (u16, f32)> + '_ {
        let of_vertex = if at < self.ends.len() {
            self.range(at)
        } else {
            0..0
        };
        let joints = self.joints[of_vertex.clone()].iter().copied();
        joints.zip(self.weights[of_vertex].iter().copied())
    }

    fn range(&self, at: usize) -> Range<usize> {
        at.checked_sub(1).map_or(0, |before| self.ends[before])..self.ends[at]
    }

    /// The same as a mesh keeps them: the joints of each vertex ascending, each once, [`MAX_VERTEX_JOINTS`] at most and
    /// none without a share, with a sum of one. The first joint is alone where none has a share. `None` for a share
    /// below zero or one that is no number.
    pub(super) fn normalized(mut self) -> Option<Self> {
        let is_share = |weight: &f32| weight.is_finite() && *weight >= 0.0;
        if !self.weights.iter().all(is_share) {
            return None;
        }
        // What is kept moves to the front, never past what is read next.
        let (mut first, mut kept) = (0, 0);
        let mut followed: Vec<(u16, f64)> = Vec::new();
        for end in &mut self.ends {
            let of_vertex = first..*end;
            first = *end;
            let leading = self.joints[of_vertex.start];
            let joints = self.joints[of_vertex.clone()].iter().copied();
            let shares = self.weights[of_vertex].iter().copied().map(f64::from);
            followed.clear();
            followed.extend(joints.zip(shares).filter(|(_, share)| *share > 0.0));
            keep_greatest(&mut followed);
            let sum: f64 = followed.iter().map(|(_, share)| share).sum();
            let begins = kept;
            for (joint, share) in &followed {
                let share = (share / sum) as f32;
                if share > 0.0 {
                    self.joints[kept] = *joint;
                    self.weights[kept] = share;
                    kept += 1;
                }
            }
            if kept == begins {
                self.joints[kept] = leading;
                self.weights[kept] = 1.0;
                kept += 1;
            }
            *end = kept;
        }
        self.joints.truncate(kept);
        self.weights.truncate(kept);
        self.joints.shrink_to_fit();
        self.weights.shrink_to_fit();
        Some(self)
    }
}

/// Leaves each joint of a vertex once, with all its shares, and of more than [`MAX_VERTEX_JOINTS`] those with the
/// greatest, ascending by their numbers.
fn keep_greatest(followed: &mut Vec<(u16, f64)>) {
    followed.sort_unstable_by_key(|(joint, _)| *joint);
    followed.dedup_by(|next, kept| {
        let is_same = next.0 == kept.0;
        if is_same {
            kept.1 += next.1;
        }
        is_same
    });
    if followed.len() > MAX_VERTEX_JOINTS {
        followed.sort_by(|a, b| b.1.total_cmp(&a.1));
        followed.truncate(MAX_VERTEX_JOINTS);
        followed.sort_unstable_by_key(|(joint, _)| *joint);
    }
}
