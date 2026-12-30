//! The vertices of an instance as it shows them: those of its mesh, changed by its targets (ADR-0600), then
//! bent at its joints (ADR-0592).

use std::borrow::Cow;

use super::{
    mesh::Vertex3d,
    morph::{Extent, MorphTargets, MorphWeights3d},
    scene::MeshInstance3d,
    skin::{MeshSkin, SkinPose3d},
};

impl MeshInstance3d {
    /// A box around the mesh before `transform`, `(min, max)`: of the mesh as it is, or one that holds every
    /// vertex where its targets and its pose take it.
    #[must_use]
    pub fn bounds(&self) -> ([f32; 3], [f32; 3]) {
        let changed = self.changes();
        let reach = |(low, high): ([f32; 3], [f32; 3])| {
            let made = (low.map(f64::from), high.map(f64::from));
            changed.map_or(made, |(targets, weights)| targets.reach(made, weights))
        };
        if let Some((skin, pose)) = self.bends() {
            return skin.bounds(pose, reach);
        }
        let (low, high) = reach(self.mesh.bounds());
        (low.map(|end| end as f32), high.map(|end| end as f32))
    }

    /// Whether its vertices stand elsewhere than [`Mesh3d::vertices`](super::Mesh3d::vertices) has them:
    /// it shows a target of the mesh, or it has a pose and the mesh has joints.
    #[must_use]
    pub fn is_bent(&self) -> bool {
        self.changes().is_some() || self.bends().is_some()
    }

    /// Whether its pose and its transform together mirror the mesh, as the second of two symmetric parts
    /// often is. The corners of a triangle then go around its front clockwise where it is shown; they still
    /// do counterclockwise in the mesh, and the front stays the outside.
    #[must_use]
    pub fn is_mirrored(&self) -> bool {
        self.is_mirrored_by_pose() != (self.transform.determinant() < 0.0)
    }

    /// Whether its pose mirrors the mesh before `transform`. A pose that mirrors some of the joints a mesh
    /// follows mirrors it where most of them do.
    pub(super) fn is_mirrored_by_pose(&self) -> bool {
        (self.bends()).is_some_and(|(skin, pose)| skin.is_mirrored(pose))
    }

    /// The vertices of the mesh where its targets and then its pose take them, before `transform`. `None`
    /// where it is not [bent](Self::is_bent).
    #[must_use]
    pub fn bent_vertices(&self) -> Option<impl ExactSizeIterator<Item = Vertex3d> + '_> {
        let bends = self.bends();
        if self.changes().is_none() && bends.is_none() {
            return None;
        }
        let made = self.changed_vertices();
        Some((0..made.len()).map(move |at| match bends {
            Some((skin, pose)) => skin.bend(at, &made[at], pose),
            None => made[at],
        }))
    }

    /// Whether each vertex has a place an `f32` holds where it is shown, and where its targets take it before
    /// its joints do.
    pub(super) fn has_finite_vertices(&self) -> bool {
        let is_finite = |(low, high): Extent| {
            let mut ends = low.into_iter().chain(high);
            ends.all(|end| (end as f32).is_finite())
        };
        let (low, high) = self.bounds();
        let (made_low, made_high) = self.mesh.bounds();
        let made = (made_low.map(f64::from), made_high.map(f64::from));
        let changes = self.changes();
        is_finite((low.map(f64::from), high.map(f64::from)))
            && changes.is_none_or(|(targets, weights)| is_finite(targets.reach(made, weights)))
    }

    /// The vertices as they are shown, before `transform`.
    pub(super) fn vertices(&self) -> Cow<'_, [Vertex3d]> {
        if self.bends().is_none() {
            return self.changed_vertices();
        }
        match self.bent_vertices() {
            Some(bent) => Cow::Owned(bent.collect()),
            None => Cow::Borrowed(self.mesh.vertices()),
        }
    }

    /// The vertices of the mesh where its targets take them, before its joints.
    fn changed_vertices(&self) -> Cow<'_, [Vertex3d]> {
        let vertices = self.mesh.vertices();
        match self.changes() {
            Some((targets, weights)) => Cow::Owned(targets.moved(vertices, weights)),
            None => Cow::Borrowed(vertices),
        }
    }

    /// The targets of the mesh, where it shows any of them.
    pub(super) fn changes(&self) -> Option<(&MorphTargets, &MorphWeights3d)> {
        let targets = self.mesh.morph().zip(self.weights.as_ref());
        targets.filter(|(targets, weights)| targets.are_shown(weights))
    }

    pub(super) fn bends(&self) -> Option<(&MeshSkin, &SkinPose3d)> {
        self.mesh.skin().zip(self.pose.as_ref())
    }
}
