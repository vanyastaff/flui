//! Rays through an instance as it is shown, by the tree of its mesh as it was made.
//!
//! A vertex stands between the places its joints take it to. So the vertices under a node of the tree
//! stand in the box around the places its joints take the box of the node to, and a ray asks for the boxes
//! and the vertices it comes near and for no others. Nothing is made for a pose.

use super::{
    bvh::{MeshHit, Ray3d, Shape, Sides},
    mesh::Vertex3d,
    morph::{MorphTargets, MorphWeights3d},
    scene::MeshInstance3d,
    skin::{MeshSkin, NodeJoints, SkinPose3d},
};

impl MeshInstance3d {
    /// Where `local_ray` first meets a triangle on one of `sides`, past every point whose UV `is_there`
    /// refuses, before `transform`.
    pub(super) fn meet(
        &self,
        local_ray: Ray3d,
        sides: Sides,
        is_there: impl Fn([f32; 2]) -> bool,
    ) -> Option<MeshHit> {
        let (tree, indices) = (self.mesh.bvh(), self.mesh.indices());
        if let Some(shape) = BentShape::of(self) {
            return tree.intersect_shape(&shape, indices, local_ray, sides, is_there);
        }
        tree.intersect_shape(self.mesh.vertices(), indices, local_ray, sides, is_there)
    }
}

/// The vertices of a mesh where its targets and then its joints take them.
struct BentShape<'a> {
    vertices: &'a [Vertex3d],
    changes: Option<(&'a MorphTargets, &'a MorphWeights3d)>,
    bends: Option<(&'a MeshSkin, &'a NodeJoints, &'a SkinPose3d)>,
}

impl<'a> BentShape<'a> {
    /// `None` where `instance` shows its mesh as it was made.
    fn of(instance: &'a MeshInstance3d) -> Option<Self> {
        let mesh = &instance.mesh;
        let changes = instance.changes();
        let bends = (instance.bends())
            .map(|(skin, pose)| (skin, skin.joints_of_nodes(mesh.bvh(), mesh.indices()), pose));
        (changes.is_some() || bends.is_some()).then(|| Self {
            vertices: mesh.vertices(),
            changes,
            bends,
        })
    }
}

impl Shape for BentShape<'_> {
    fn node_box(&self, node: u32, (low, high): ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
        let mut around = (low.map(f64::from), high.map(f64::from));
        if let Some((targets, weights)) = self.changes {
            around = targets.reach(around, weights);
        }
        if let Some((_, joints, pose)) = self.bends {
            around = joints.reach(node, around, pose);
        }
        (
            around.0.map(|end| end as f32),
            around.1.map(|end| end as f32),
        )
    }

    fn position(&self, at: u32) -> [f32; 3] {
        let made = self.vertices[at as usize].position;
        let changed = (self.changes).map_or(made, |(targets, weights)| {
            targets.place_one(at, made, weights)
        });
        (self.bends).map_or(changed, |(skin, _, pose)| {
            skin.place(at as usize, changed, pose)
        })
    }

    fn vertex(&self, at: u32) -> Vertex3d {
        let made = self.vertices[at as usize];
        let changed = (self.changes).map_or(made, |(targets, weights)| {
            targets.moved_one(at, &made, weights)
        });
        (self.bends).map_or(changed, |(skin, _, pose)| {
            skin.bend(at as usize, &changed, pose)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_foundation::geometry::Matrix4;

    use super::*;
    use crate::scene3d::{Mesh3d, PbrMaterial, VertexJoints};

    /// Counts what a ray asks of a shape.
    struct Asked<'a> {
        shape: BentShape<'a>,
        boxes: Cell<usize>,
        vertices: Cell<usize>,
    }

    impl Shape for Asked<'_> {
        fn node_box(&self, node: u32, made: ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
            self.boxes.set(self.boxes.get() + 1);
            self.shape.node_box(node, made)
        }

        fn position(&self, at: u32) -> [f32; 3] {
            self.vertices.set(self.vertices.get() + 1);
            self.shape.position(at)
        }

        fn vertex(&self, at: u32) -> Vertex3d {
            self.shape.vertex(at)
        }
    }

    /// A ray asks for the vertices it comes near: of a ball of 13 041 on a spine of 41 joints, fewer than
    /// two hundred.
    ///
    /// Red-check: a node follows every joint, so its box holds all of the mesh.
    /// ```diff
    /// src/scene3d/skin.rs
    /// -        for &joint in &self.joints[first..self.ends[node] as usize] {
    /// +        for &joint in &self.joints[first.min(0)..] {
    /// ```
    #[test]
    fn a_ray_asks_a_bent_mesh_for_the_vertices_near_it() {
        let ball = Mesh3d::uv_sphere(1.0, 160, 80);
        let follow = |y: f32| {
            let along = (y + 1.0) * 20.0;
            VertexJoints {
                joints: [along as u16, along as u16 + 1, 0, 0],
                weights: [1.0 - along.fract(), along.fract(), 0.0, 0.0],
            }
        };
        let joints = ball.vertices().iter().map(|v| follow(v.position[1]));
        let joints = joints.collect();
        let ball = ball.with_joints(joints).expect("joints for each vertex");
        assert_eq!(ball.vertices().len(), 13_041);
        let sway = |joint: i32| {
            Matrix4::translation(
                (f64::from(joint) * 0.3).sin() * 0.2,
                0.2 * f64::from(joint),
                0.0,
            )
        };
        let bent = MeshInstance3d::new(ball, PbrMaterial::default(), Matrix4::IDENTITY)
            .posed(SkinPose3d::new((0..42).map(sway)));
        let asked = Asked {
            shape: BentShape::of(&bent).expect("a bent mesh"),
            boxes: Cell::new(0),
            vertices: Cell::new(0),
        };

        let ray = Ray3d::try_new([0.0, 4.1, 4.0], [0.0, 0.0, -1.0]).expect("a ray");
        let (tree, indices) = (bent.mesh.bvh(), bent.mesh.indices());
        let hit = tree.intersect_shape(&asked, indices, ray, Sides::Front, |_| true);

        assert!(
            hit.is_some_and(|hit| (2.9..3.1).contains(&hit.distance)),
            "{hit:?}"
        );
        let (boxes, vertices) = (asked.boxes.get(), asked.vertices.get());
        assert!(
            boxes < 200 && vertices < 200,
            "{boxes} boxes, {vertices} vertices"
        );
    }

    /// The box of a node holds its vertices where the shares of their joints, rounded, do not add up to one.
    ///
    /// Red-check: the box of a node is as wide as exact sums of its joints.
    /// ```diff
    /// src/scene3d/skin.rs
    /// -            widen(&mut around, taken(pose.joint(joint), made, ROUNDING));
    /// +            widen(&mut around, taken(pose.joint(joint), made, 0.0));
    /// ```
    #[test]
    fn the_box_of_a_node_holds_its_rounded_vertices() {
        let ball = Mesh3d::uv_sphere(1.0, 24, 16);
        let share = |at: u16| f32::from(at % 97) + 1.0;
        let joints = (0..ball.vertices().len() as u16).map(|at| VertexJoints {
            joints: [0, 1, 2, 3],
            weights: [
                share(at),
                share(at * 7),
                share(at.wrapping_mul(13)),
                share(at.wrapping_mul(29)),
            ],
        });
        let joints = joints.collect();
        let ball = ball.with_joints(joints).expect("joints for each vertex");
        // A joint of no width takes all of the mesh to one point.
        let point = Matrix4::translation(3.1, -7.3, 911.7) * Matrix4::scaling(0.0, 0.0, 0.0);
        let bent = MeshInstance3d::new(ball, PbrMaterial::default(), Matrix4::IDENTITY)
            .posed(SkinPose3d::new([point; 4]));
        let shape = BentShape::of(&bent).expect("a bent mesh");

        let (low, high) = shape.node_box(0, bent.mesh.bounds());

        for at in 0..bent.mesh.vertices().len() as u32 {
            let place = shape.position(at);
            for axis in 0..3 {
                let along = low[axis]..=high[axis];
                assert!(
                    along.contains(&place[axis]),
                    "{at}: {place:?} in {low:?} {high:?}"
                );
            }
        }
        assert!(high[2] - low[2] < 0.01, "{low:?} {high:?}");
    }
}
