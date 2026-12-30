//! The vertices of an instance as it shows them: those of its mesh, changed by its targets (ADR-0596), then
//! bent at its joints (ADR-0592).

use std::borrow::Cow;

use super::{
    mesh::Vertex3d,
    morph::{MorphTargets, MorphWeights3d},
    scene::MeshInstance3d,
    skin::{MeshSkin, SkinPose3d},
};

impl MeshInstance3d {
    /// A box around the mesh before `transform`, `(min, max)`: of the mesh as it is, or one that holds every
    /// vertex where its targets and its pose take it.
    #[must_use]
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let moved = self.changes();
        let moved = moved.map(|(targets, weights)| targets.extent(weights));
        if let Some((skin, pose)) = self.bends() {
            return skin.bounds(pose, moved.unwrap_or_default());
        }
        let (mut low, mut high) = self.mesh.bounds();
        if let Some((least, most)) = moved {
            for axis in 0..3 {
                low[axis] = (f64::from(low[axis]) + least[axis]) as f32;
                high[axis] = (f64::from(high[axis]) + most[axis]) as f32;
            }
        }
        (low, high)
    }

    /// Whether its vertices stand elsewhere than [`Mesh3d::vertices`](super::Mesh3d::vertices) has them:
    /// it shows a target of the mesh, or it has a pose and the mesh has joints.
    #[must_use]
    pub fn is_bent(&self) -> bool {
        self.changes().is_some() || self.bends().is_some()
    }

    /// The vertices of the mesh where its targets and then its pose take them, before `transform`. `None`
    /// where it is not [bent](Self::is_bent).
    #[must_use]
    pub fn bent_vertices(&self) -> Option<impl ExactSizeIterator<Item = Vertex3d> + '_> {
        let mut morph = (self.changes()).map(|(targets, weights)| targets.walk(weights));
        let bends = self.bends();
        if morph.is_none() && bends.is_none() {
            return None;
        }
        let vertices = self.mesh.vertices().iter().enumerate();
        Some(vertices.map(move |(at, vertex)| {
            let vertex = match &mut morph {
                Some(morph) => morph.moved(at, vertex),
                None => *vertex,
            };
            match bends {
                Some((skin, pose)) => skin.bend(at, &vertex, pose),
                None => vertex,
            }
        }))
    }

    /// Whether each vertex, where it is shown, has a place an `f32` holds.
    pub(super) fn has_finite_vertices(&self) -> bool {
        let (low, high) = self.bounds();
        low.iter().chain(&high).all(|part| part.is_finite())
    }

    /// The vertices as they are shown, before `transform`.
    pub(super) fn vertices(&self) -> Cow<'_, [Vertex3d]> {
        match self.bent_vertices() {
            Some(bent) => Cow::Owned(bent.collect()),
            None => Cow::Borrowed(self.mesh.vertices()),
        }
    }

    /// The targets of the mesh, where it shows any of them.
    fn changes(&self) -> Option<(&MorphTargets, &MorphWeights3d)> {
        let targets = self.mesh.morph().zip(self.weights.as_ref());
        targets.filter(|(targets, weights)| targets.are_shown(weights))
    }

    fn bends(&self) -> Option<(&MeshSkin, &SkinPose3d)> {
        self.mesh.skin().zip(self.pose.as_ref())
    }
}
