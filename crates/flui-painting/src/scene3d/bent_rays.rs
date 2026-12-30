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
    skin::{MeshSkin, SkinPose3d},
};

impl MeshInstance3d {
    /// Where `local_ray` first meets a triangle on one of `sides`, past every hit `is_there`
    /// refuses, before `transform`.
    pub(super) fn meet(
        &self,
        local_ray: Ray3d,
        sides: Sides,
        is_there: impl Fn(&MeshHit) -> bool,
    ) -> Option<MeshHit> {
        let (tree, indices) = (self.mesh.bvh(), self.mesh.indices());
        if let Some(shape) = BentShape::of(self) {
            return tree.intersect_shape(&shape, indices, local_ray, sides, is_there);
        }
        tree.intersect_shape(self.mesh.vertices(), indices, local_ray, sides, is_there)
    }
}

/// The vertices of the mesh of an instance where its targets and then its joints take them.
struct BentShape<'a> {
    instance: &'a MeshInstance3d,
    changes: Option<(&'a MorphTargets, &'a MorphWeights3d)>,
    bends: Option<(&'a MeshSkin, &'a SkinPose3d)>,
}

impl<'a> BentShape<'a> {
    /// `None` where `instance` shows its mesh as it was made.
    fn of(instance: &'a MeshInstance3d) -> Option<Self> {
        let (changes, bends) = (instance.changes(), instance.bends());
        (changes.is_some() || bends.is_some()).then_some(Self {
            instance,
            changes,
            bends,
        })
    }

    fn made(&self, at: u32) -> &'a Vertex3d {
        &self.instance.mesh.vertices()[at as usize]
    }
}

impl Shape for BentShape<'_> {
    fn node_box(&self, node: u32, (low, high): ([f32; 3], [f32; 3])) -> ([f32; 3], [f32; 3]) {
        if node == 0 {
            // It is known without the joints of the nodes, which a ray past the mesh leaves alone.
            return self.instance.bounds();
        }
        let mut around = (low.map(f64::from), high.map(f64::from));
        if let Some((targets, weights)) = self.changes {
            around = targets.reach(around, weights);
        }
        if let Some((skin, pose)) = self.bends {
            let mesh = &self.instance.mesh;
            let joints = skin.joints_of_nodes(mesh.bvh(), mesh.indices());
            around = joints.reach(node, around, pose);
        }
        (
            around.0.map(|end| end as f32),
            around.1.map(|end| end as f32),
        )
    }

    fn position(&self, at: u32) -> [f32; 3] {
        let made = self.made(at).position;
        let changed = (self.changes).map_or(made, |(targets, weights)| {
            targets.place_one(at, made, weights)
        });
        (self.bends).map_or(changed, |(skin, pose)| {
            skin.place(at as usize, changed, pose)
        })
    }

    fn vertex(&self, at: u32) -> Vertex3d {
        let made = self.made(at);
        let changed = (self.changes).map_or(*made, |(targets, weights)| {
            targets.moved_one(at, made, weights)
        });
        (self.bends).map_or(changed, |(skin, pose)| {
            skin.bend(at as usize, &changed, pose)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use flui_foundation::geometry::Matrix4;

    use super::*;
    use crate::scene3d::{Mesh3d, MeshJoints, PbrMaterial, VertexJoints};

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
    /// -        taken.1[axis] = greatest + rounding * summed;
    /// +        taken.1[axis] = greatest;
    /// ```
    ///
    /// Red-check: a vertex of many joints has the room of one with four.
    /// ```diff
    /// src/scene3d/skin.rs
    /// -            rounding: rounding(most),
    /// +            rounding: rounding(most.min(4)),
    /// ```
    #[test]
    fn the_box_of_a_node_holds_its_rounded_vertices() {
        let ball = Mesh3d::uv_sphere(1.0, 24, 16);
        let vertices = ball.vertices().len() as u16;
        let share = |at: u16| f32::from(at % 97) + 1.0;
        let few = (0..vertices).map(|at| VertexJoints {
            joints: [0, 1, 2, 3],
            weights: [
                share(at),
                share(at * 7),
                share(at.wrapping_mul(13)),
                share(at.wrapping_mul(29)),
            ],
        });
        // Equal shares round one way over and over.
        let many = (0..vertices).map(|at| (0..=at).map(|joint| (joint, 1.0)));
        // A joint of no width takes all of the mesh to one point.
        let point = Matrix4::translation(3.1, -7.3, 911.7) * Matrix4::scaling(0.0, 0.0, 0.0);
        let cases: [(MeshJoints, f32); 2] = [(few.collect(), 0.01), (many.collect(), 0.2)];
        for (joints, wide) in cases {
            let ball = ball.clone().with_joints(joints);
            let ball = ball.expect("joints for each vertex");
            let bent = MeshInstance3d::new(ball, PbrMaterial::default(), Matrix4::IDENTITY)
                .posed(SkinPose3d::new(std::iter::repeat_n(point, vertices.into())));
            let shape = BentShape::of(&bent).expect("a bent mesh");
            let places = (0..u32::from(vertices)).map(|at| shape.position(at));
            let places: Vec<_> = places.collect();

            // Every node is at that point, so every one holds each vertex.
            for node in 0..bent.mesh.bvh().node_count() as u32 {
                let (low, high) = shape.node_box(node, bent.mesh.bounds());
                assert!(high[2] - low[2] < wide, "{low:?} {high:?}");
                for (at, place) in places.iter().enumerate() {
                    let holds = |axis: usize| (low[axis]..=high[axis]).contains(&place[axis]);
                    assert!(
                        (0..3).all(holds),
                        "{node}, {at}: {place:?} in {low:?} {high:?}"
                    );
                }
            }
        }
    }

    /// A ray past a mesh does not look up what its nodes follow, which costs as much as to bend it.
    ///
    /// Red-check: the box of the whole mesh is told by the joints of its nodes.
    /// ```diff
    /// src/scene3d/bent_rays.rs
    /// -        if node == 0 {
    /// +        if node == u32::MAX {
    /// ```
    #[test]
    fn a_ray_past_a_bent_mesh_prepares_nothing() {
        let cube = Mesh3d::cube(1.0);
        let joints = std::iter::repeat_n(VertexJoints::whole(0), cube.vertices().len()).collect();
        let cube = cube.with_joints(joints).expect("joints for each vertex");
        let bent = MeshInstance3d::new(cube, PbrMaterial::default(), Matrix4::IDENTITY)
            .posed(SkinPose3d::new([Matrix4::translation(5.0, 0.0, 0.0)]));
        let skin = bent.mesh.skin().expect("a mesh with joints");
        let hit = |x: f64| {
            let ray = Ray3d::try_new([x, 0.1, 4.0], [0.0, 0.0, -1.0]).expect("a ray");
            bent.meet(ray, Sides::Front, |_| true).is_some()
        };

        assert!(!hit(0.0), "it was made there and is not shown there");
        assert!(!skin.has_joints_of_nodes());
        assert!(hit(5.0));
        assert!(skin.has_joints_of_nodes());
    }
}
