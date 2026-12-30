//! Rays through a mesh that its targets and its joints move: each meets what the mesh shows, found by the
//! tree of the mesh as it was made.

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::scene3d::{
    Camera3d, Mesh3d, MeshInstance3d, MorphTarget3d, MorphWeights3d, PbrMaterial, Scene3d,
    SkinPose3d, VertexJoints, VertexOffset3d,
};

/// How many joints stand along the height of a mesh.
const JOINTS: u16 = 12;

/// `mesh`, whose vertices follow the two joints nearest to them along `y`, from -1 to 1.
fn with_a_spine(mesh: Mesh3d) -> Mesh3d {
    let follow = |y: f32| {
        let along = f32::midpoint(y, 1.0) * f32::from(JOINTS - 1);
        let below = along.floor().clamp(0.0, f32::from(JOINTS - 2));
        let above = (along - below).clamp(0.0, 1.0);
        VertexJoints {
            joints: [below as u16, below as u16 + 1, 0, 0],
            weights: [1.0 - above, above, 0.0, 0.0],
        }
    };
    let joints = (mesh.vertices().iter())
        .map(|vertex| follow(vertex.position[1]))
        .collect();
    mesh.with_joints(joints).expect("joints for each vertex")
}

/// `mesh` with a target that swells its upper half and one that moves all of it aside.
fn with_targets(mesh: Mesh3d) -> Mesh3d {
    let numbered = || (0_u32..).zip(mesh.vertices());
    let swollen: Vec<_> = numbered()
        .filter(|(_, vertex)| vertex.position[1] > 0.0)
        .map(|(vertex, made)| VertexOffset3d {
            vertex,
            position: made.normal.map(|part| part * 0.3),
            ..VertexOffset3d::default()
        })
        .collect();
    let aside: Vec<_> = numbered()
        .map(|(vertex, _)| VertexOffset3d {
            vertex,
            position: [0.4, 0.0, 0.0],
            ..VertexOffset3d::default()
        })
        .collect();
    let targets = vec![MorphTarget3d::new(swollen), MorphTarget3d::new(aside)];
    mesh.with_morph_targets(targets)
        .expect("offsets of its vertices")
}

/// A wave that runs up the spine, each joint turned a little more than the one below it.
fn wave() -> SkinPose3d {
    SkinPose3d::new((0..JOINTS).map(|joint| {
        let along = f64::from(joint);
        Matrix4::translation(0.3 * (along * 0.9).sin(), 0.0, 0.2 * along.cos())
            * Matrix4::rotation_z(0.08 * along)
    }))
}

fn instance(mesh: Mesh3d) -> MeshInstance3d {
    let shown = PbrMaterial::default().double_sided(true);
    MeshInstance3d::new(mesh, shown, Matrix4::IDENTITY)
}

/// A ray meets a bent mesh where it meets one made of the vertices the bent mesh shows, and misses where
/// that one is missed.
///
/// Red-check: in `NodeJoints::of`, a node knows the joints of one of its children alone.
/// ```diff
/// src/scene3d/bvh.rs
///                  join(&mut whole, &found[node.left_or_first as usize]);
/// -                join(&mut whole, &found[node.right_child as usize]);
/// ```
///
/// Red-check: the box of a node is not moved by the targets.
/// ```diff
/// src/scene3d/bent_rays.rs
/// -            around = targets.reach(around, weights);
/// +            let _ = (targets, weights);
/// ```
///
/// Red-check: the box of a node is as wide as exact sums of its joints.
/// ```diff
/// src/scene3d/skin.rs
/// -            widen(&mut around, taken(pose.joint(joint), made, ROUNDING));
/// +            widen(&mut around, taken(pose.joint(joint), made, 0.0));
/// ```
#[test]
fn a_ray_meets_a_bent_mesh_where_it_is_shown() {
    let ball = || Mesh3d::uv_sphere(1.0, 24, 16);
    let far = Matrix4::translation(3.1, -7.3, 911.7)
        * Matrix4::rotation_x(0.7)
        * Matrix4::rotation_y(0.4);
    let cases = [
        ("a spine", instance(with_a_spine(ball())).posed(wave())),
        (
            "targets",
            instance(with_targets(ball())).morphed(MorphWeights3d::new([0.8, 0.5])),
        ),
        (
            "a target taken away",
            instance(with_targets(ball())).morphed(MorphWeights3d::new([-0.6])),
        ),
        (
            "targets under a spine",
            instance(with_a_spine(with_targets(ball())))
                .posed(wave())
                .morphed(MorphWeights3d::new([0.7, -0.4])),
        ),
        // Its boxes have no depth but for the rounding of its vertices.
        (
            "a sheet far away",
            instance(with_a_spine(Mesh3d::quad(2.0, 2.0)))
                .posed(SkinPose3d::new([far; JOINTS as usize])),
        ),
    ];
    let view = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
    for (case, bent) in cases {
        let vertices: Vec<_> = (bent.bent_vertices().expect("a bent mesh")).collect();
        let made = Mesh3d::try_new(vertices, bent.mesh.indices().to_vec()).expect("the same mesh");
        let (low, high) = made.bounds();
        let middle = [0, 1, 2].map(|axis| f64::midpoint(low[axis].into(), high[axis].into()));
        let eye = [middle[0] + 0.5, middle[1] + 0.8, middle[2] + 4.0];
        let seen = |instance| {
            Scene3d::new(Camera3d::perspective(eye, middle, 0.7)).with_instance(instance)
        };
        let (bent, made) = (seen(bent), seen(instance(made)));
        let mut met = 0;
        for at in 0..64 * 64 {
            let at = Point::new(f64::from(at % 64) + 0.5, f64::from(at / 64) + 0.5);
            let there = |scene: &Scene3d| {
                (scene.raycast(at, view)).map(|hit| (hit.distance, hit.world_normal, hit.uv))
            };
            let expected = there(&made).map(|(distance, ..)| distance);
            assert_eq!(
                there(&bent).map(|(distance, ..)| distance),
                expected,
                "{case}: the distance at {at:?}"
            );
            met += usize::from(expected.is_some());
        }
        assert!((400..3600).contains(&met), "{case}: {met} rays meet it");
    }
}
