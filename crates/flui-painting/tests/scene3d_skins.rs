//! Meshes that bend at their joints: where a pose puts them, what a ray meets of them, and the skins of a
//! `.glb`.

use std::time::Duration;

use flui_foundation::geometry::{Matrix4, Point, Rect, Size};
use flui_painting::scene3d::{
    Camera3d, GlbError, MAX_VERTEX_JOINTS, Mesh3d, MeshError, MeshInstance3d, Model3d, PbrMaterial,
    Scene3d, SkinPose3d, Vertex3d, VertexJoints,
};

use crate::scene3d_contract::build_glb;

/// A strip two high along `y` from the origin, one wide, of two squares. Its foot follows joint 0, its head
/// joint 1 and its middle both alike.
fn strip() -> Mesh3d {
    let rows = [0.0, 1.0, 2.0];
    let vertex = |x: f32, y: f32| {
        Vertex3d::new(
            [x, y, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
            [x + 0.5, 1.0 - y / 2.0],
        )
    };
    let vertices = rows.map(|y| [vertex(-0.5, y), vertex(0.5, y)]);
    let both = VertexJoints {
        joints: [0, 1, 0, 0],
        // Taken to a half each.
        weights: [3.0, 3.0, 0.0, 0.0],
    };
    let joints = [VertexJoints::whole(0), both, VertexJoints::whole(1)];
    Mesh3d::try_new(vertices.concat(), vec![0, 1, 3, 0, 3, 2, 2, 3, 5, 2, 5, 4])
        .and_then(|mesh| {
            mesh.with_joints(joints.into_iter().flat_map(|joint| [joint; 2]).collect())
        })
        .expect("a strip of two squares")
}

fn posed(joints: impl IntoIterator<Item = Matrix4>) -> MeshInstance3d {
    MeshInstance3d::new(strip(), PbrMaterial::default(), Matrix4::IDENTITY)
        .posed(SkinPose3d::new(joints))
}

fn vertices(instance: &MeshInstance3d) -> Vec<Vertex3d> {
    let bent = instance.bent_vertices();
    bent.expect("a mesh with joints in a pose").collect()
}

#[track_caller]
fn assert_near<const N: usize>(is: [f32; N], expected: [f32; N], case: &str) {
    let mut apart = is.iter().zip(expected).map(|(a, b)| (a - b).abs());
    assert!(
        apart.all(|apart| apart < 1e-5),
        "{case}: {is:?} is not {expected:?}"
    );
}

/// A vertex goes with its joint, one of two joints between the places they take it to. A joint the pose does
/// not name, or that no number says, stands where the mesh was made.
///
/// Red-check: the weights are taken as they are stated
/// ```diff
/// src/scene3d/mesh_joints.rs
/// -                let share = (share / sum) as f32;
/// +                let share = (share / sum.min(1.0)) as f32;
/// ```
///
/// Red-check: a joint of no number is taken as it is
/// ```diff
/// src/scene3d/skin.rs
/// -            if is_finite { rows } else { STILL }
/// +            if is_finite || rows.len() == 3 { rows } else { STILL }
/// ```
#[test]
fn a_vertex_stands_between_the_places_its_joints_take_it_to() {
    let up = Matrix4::translation(0.0, 0.0, 4.0);
    for (case, joints, heights) in [
        ("one goes", vec![Matrix4::IDENTITY, up], [0.0, 2.0, 4.0]),
        ("both go", vec![up, up], [4.0, 4.0, 4.0]),
        ("one is not named", vec![up], [4.0, 2.0, 0.0]),
        (
            "one is no number",
            vec![up, Matrix4::translation(0.0, 0.0, f64::NAN)],
            [4.0, 2.0, 0.0],
        ),
        (
            "one is past an f32",
            vec![up, Matrix4::translation(0.0, 0.0, 1e39)],
            [4.0, 2.0, 0.0],
        ),
    ] {
        let instance = posed(joints);
        for (at, vertex) in vertices(&instance).iter().enumerate() {
            let [x, y, _] = strip().vertices()[at].position;
            assert_near(vertex.position, [x, y, heights[at / 2]], case);
        }
    }
}

/// A normal stays square to a surface its joint stretches or mirrors, and a tangent along it.
///
/// The joint leans the strip back by its height and stretches it: a height of one goes to `(0, 1, 1)`, so
/// the normal is `(0, -1, 1)` over its length.
///
/// Red-check: a normal is turned as a direction is
/// ```diff
/// src/scene3d/skin.rs
/// -        let rows = [cross(down, deep), cross(deep, across), cross(across, down)];
/// +        let rows = [across, down, deep];
/// ```
///
/// Red-check: a mirror turns a normal inside out
/// ```diff
/// src/scene3d/skin.rs
/// -    let side = if determinant < 0.0 { -1.0 } else { 1.0 };
/// +    let side = if determinant < 0.0 { 1.0 } else { 1.0 };
/// ```
#[test]
fn a_normal_stays_square_to_what_a_joint_stretches() {
    let mut lean = Matrix4::IDENTITY;
    lean.m[6] = 1.0;
    let half = std::f32::consts::FRAC_1_SQRT_2;
    for (case, joint, normal, tangent) in [
        ("leans", lean, [0.0, -half, half], [1.0, 0.0, 0.0, 1.0]),
        (
            "leans, three times as wide",
            lean * Matrix4::scaling(3.0, 1.0, 1.0),
            [0.0, -half, half],
            [1.0, 0.0, 0.0, 1.0],
        ),
        (
            "mirrored across",
            Matrix4::scaling(-1.0, 1.0, 1.0),
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0, -1.0],
        ),
        (
            "flat, with no normal of its own",
            Matrix4::scaling(0.0, 0.0, 1.0),
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
        ),
        (
            "its cofactors past an f32",
            Matrix4::rotation_y(0.7)
                * Matrix4::rotation_x(0.6)
                * Matrix4::scaling(1e20, 1e20, 1e20),
            [0.531_696, -0.564_642_5, 0.631_252],
            [0.764_842_2, 0.0, -0.644_217_7, 1.0],
        ),
    ] {
        let foot = vertices(&posed([joint]))[0];
        assert_near(foot.normal, normal, case);
        assert_near(foot.tangent, tangent, case);
    }
}

/// The box of a posed mesh holds every vertex of it, and no more than its joints reach.
///
/// Red-check: a joint that turns takes the low end of its box for the low end of the turned one
/// ```diff
/// src/scene3d/skin.rs
/// -                    least += ends[0].min(ends[1]);
/// +                    least += ends[0];
/// ```
#[test]
fn the_box_of_a_posed_mesh_holds_all_of_it() {
    let far = Matrix4::translation(7.0, 0.0, 0.0) * Matrix4::rotation_z(2.5);
    for (case, joints) in [
        ("still", [Matrix4::IDENTITY; 2]),
        ("one far", [Matrix4::IDENTITY, far]),
        ("both far", [far; 2]),
        ("mirrored", [Matrix4::scaling(-2.0, -1.0, 1.0), far]),
    ] {
        let instance = posed(joints);
        let (low, high) = instance.bounds();
        let positions: Vec<[f32; 3]> = (vertices(&instance).iter())
            .map(|vertex| vertex.position)
            .collect();
        for axis in 0..3 {
            let all = || positions.iter().map(|position| position[axis]);
            let least = all().fold(f32::INFINITY, f32::min);
            let greatest = all().fold(f32::NEG_INFINITY, f32::max);
            assert!(
                low[axis] <= least + 1e-5 && high[axis] >= greatest - 1e-5,
                "{case}: {low:?} to {high:?} does not hold {least} to {greatest} on axis {axis}"
            );
        }
        assert!(
            high.iter().zip(low).all(|(high, low)| high - low < 12.0),
            "{case}: {low:?} to {high:?}"
        );
    }
}

/// Joints that are not one entry a vertex, or weights that are no shares, make no mesh.
#[test]
fn joints_that_do_not_fit_a_mesh_are_refused() {
    let quad = || Mesh3d::quad(1.0, 1.0);
    let short = quad().with_joints(std::iter::repeat_n(VertexJoints::whole(0), 3).collect());
    assert!(matches!(
        short,
        Err(MeshError::JointCount {
            joints: 3,
            vertices: 4
        })
    ));
    for weight in [-0.5, f32::NAN, f32::INFINITY] {
        let joints = VertexJoints {
            weights: [1.0, weight, 0.0, 0.0],
            ..VertexJoints::default()
        };
        let refused = quad().with_joints(std::iter::repeat_n(joints, 4).collect());
        assert!(matches!(refused, Err(MeshError::InvalidWeight)), "{weight}");
    }
    let of_no_weight = VertexJoints {
        joints: [2, 1, 0, 0],
        weights: [0.0; 4],
    };
    let mesh = quad()
        .with_joints(std::iter::repeat_n(of_no_weight, 4).collect())
        .expect("a mesh");
    assert_eq!(
        mesh.joints(),
        Some(&std::iter::repeat_n([(2, 1.0)], 4).collect())
    );
    // Joints given again take the place of those there are.
    let again = quad().with_joints(std::iter::repeat_n(VertexJoints::whole(5), 4).collect());
    let again = again.and_then(|mesh| {
        mesh.with_joints(std::iter::repeat_n(VertexJoints::whole(2), 4).collect())
    });
    assert_eq!(again, Ok(mesh));
}

/// A vertex keeps the joints with the greatest shares of a longer list, one named again with all its shares.
///
/// Red-check: the first of the list are kept
/// ```diff
/// src/scene3d/mesh_joints.rs
/// -        followed.sort_by(|a, b| b.1.total_cmp(&a.1));
/// ```
///
/// Red-check: a joint named again is another
/// ```diff
/// src/scene3d/mesh_joints.rs
/// -        let is_same = next.0 == kept.0;
/// +        let is_same = next.0 == kept.0 && next.1 == kept.1;
/// ```
#[test]
fn a_vertex_keeps_the_joints_with_the_greatest_shares() {
    let kept = |list: Vec<(u16, f32)>| -> Vec<(u16, f32)> {
        let quad = Mesh3d::quad(1.0, 1.0).with_joints(std::iter::repeat_n(list, 4).collect());
        let quad = quad.expect("joints for each vertex");
        let joints = quad.joints().expect("they were stated");
        joints.vertex(3).collect()
    };
    assert_eq!(
        kept(vec![(9, 1.0), (2, 4.0), (9, 3.0), (5, 0.0)]),
        [(2, 0.5), (9, 0.5)]
    );
    assert_eq!(kept(Vec::new()), [(0, 1.0)]);

    // A hundred joints of a small share before sixteen of a great one.
    let small = (0..100).map(|joint| (joint, 0.125));
    let great = (100..116).map(|joint| (joint, 1.0));
    let expected: Vec<_> = (100..116).map(|joint| (joint, 0.0625)).collect();
    assert_eq!(expected.len(), MAX_VERTEX_JOINTS);
    assert_eq!(kept(small.chain(great).collect()), expected);
}

const VIEW: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);

fn seen(instance: MeshInstance3d) -> Scene3d {
    let camera = Camera3d::perspective([0.0, 1.0, 6.0], [0.0, 1.0, 0.0], 0.8);
    Scene3d::new(camera).with_instance(instance)
}

/// A ray meets a mesh where its pose has it, and not where it was made.
///
/// Red-check: a ray goes to the mesh as it was made
/// ```diff
/// src/scene3d/bent_rays.rs
/// -        if let Some(shape) = BentShape::of(self) {
/// +        if let Some(shape) = BentShape::of(self).filter(|shape| shape.bends.is_none()) {
/// ```
#[test]
fn a_ray_meets_a_mesh_where_it_is_bent() {
    // All of it goes to the right, and the head a unit towards the camera.
    let right = Matrix4::translation(1.5, 0.0, 0.0);
    let scene = seen(posed([right, right * Matrix4::translation(0.0, 0.0, 1.0)]));
    let hit = scene
        .raycast(Point::new(80.0, 50.0), VIEW)
        .expect("the strip is there");
    // Its middle is half as far as its head.
    assert!((hit.world_point[2] - 0.5).abs() < 0.05, "{hit:?}");
    assert!(
        scene.raycast(Point::new(50.0, 50.0), VIEW).is_none(),
        "nothing is where the mesh was made"
    );
}

/// The front of a mesh is the outside of it also where it is mirrored, by its transform or by its pose. A mirror
/// of a mirror is none, and neither is one joint of two. A ray meets the front and not the back.
///
/// Red-check: a pose mirrors no mesh
/// ```diff
/// src/scene3d/bent.rs
/// -        (self.bends()).is_some_and(|(skin, pose)| skin.is_mirrored(pose))
/// +        (self.bends()).is_some_and(|(skin, pose)| skin.is_mirrored(pose) && false)
/// ```
///
/// Red-check: a transform mirrors none
/// ```diff
/// src/scene3d/bent.rs
/// -        self.is_mirrored_by_pose() != (self.transform.determinant() < 0.0)
/// +        self.is_mirrored_by_pose()
/// ```
#[test]
fn the_front_of_a_mirrored_mesh_is_its_outside() {
    let still = Matrix4::IDENTITY;
    let mirror = Matrix4::scaling(-1.0, 1.0, 1.0);
    let around = Matrix4::rotation_y(std::f64::consts::PI);
    for (case, joints, transform, is_mirrored) in [
        ("as it was made", [still; 2], still, false),
        ("by its transform", [still; 2], mirror, true),
        ("by its pose", [mirror; 2], still, true),
        ("by both", [mirror; 2], mirror, false),
    ] {
        let mut instance = posed(joints);
        instance.transform = transform;
        assert_eq!(instance.is_mirrored(), is_mirrored, "{case}");
        // A place of the strip's foot, which every case leaves on the axis.
        let hit = |instance: MeshInstance3d| seen(instance).raycast(Point::new(48.0, 62.0), VIEW);
        let front = hit(instance.clone()).expect(case);
        assert!(front.world_normal[2] > 0.99, "{case}: {front:?}");
        instance.transform = around * transform;
        assert!(hit(instance.clone()).is_none(), "{case}: from behind");
        instance.material.double_sided = true;
        let back = hit(instance).expect(case);
        assert!(back.world_normal[2] < -0.99, "{case}: {back:?}");
    }
    assert!(!posed([mirror, still]).is_mirrored());
    // Its determinant is no number of an `f32`.
    let least = Matrix4::scaling(-1e-16, 1e-16, 1e-16);
    assert!(posed([least; 2]).is_mirrored());
}

/// What a scene shows is another where a joint is elsewhere, and the same where the joints are equal.
///
/// Red-check: a pose is not a part of the content
/// ```diff
/// src/scene3d/scene.rs
/// -            self.0.write_u64(pose.content_hash());
/// +            self.0.write_u64(pose.content_hash() & 0);
/// ```
#[test]
fn a_pose_is_a_part_of_what_a_scene_shows() {
    let mesh = strip();
    let scene = |x: f64| {
        let instance = MeshInstance3d::new(mesh.clone(), PbrMaterial::default(), Matrix4::IDENTITY);
        seen(instance.posed(SkinPose3d::new([Matrix4::translation(x, 0.0, 0.0)])))
    };
    assert_eq!(scene(1.0), scene(1.0));
    assert_eq!(scene(1.0).content_hash(), scene(1.0).content_hash());
    assert_ne!(scene(1.0), scene(2.0));
    assert_ne!(scene(1.0).content_hash(), scene(2.0).content_hash());

    let following = |joint| {
        let mesh = Mesh3d::quad(1.0, 1.0);
        mesh.with_joints(std::iter::repeat_n(VertexJoints::whole(joint), 4).collect())
            .expect("a joint for each vertex")
    };
    assert_eq!(following(1), following(1));
    assert_ne!(following(1), following(2), "meshes whose joints differ");
    assert_ne!(following(1).content_hash(), following(2).content_hash());
}

/// A flat surface on a mesh lands where the pose has it.
///
/// Red-check: the surface stands on the mesh as it was made
/// ```diff
/// src/scene3d/placement.rs
/// -            vertices: instance.vertices(),
/// +            vertices: Cow::Borrowed(instance.mesh.vertices()),
/// ```
#[test]
fn a_surface_on_a_mesh_goes_with_its_pose() {
    let size = Size::new(50.0, 100.0);
    let corner = |instance: MeshInstance3d| {
        let placed = seen(instance).surface_transform(0, size, VIEW);
        let [x, y, _] = placed.expect("it is shown").transform_point3([0.0; 3]);
        [x as f32, y as f32]
    };
    let right = Matrix4::translation(0.7, 0.2, 0.0);
    let bent = corner(posed([right; 2]));
    let moved = MeshInstance3d::new(strip(), PbrMaterial::default(), right);
    assert_near(bent, corner(moved), "as the mesh moved whole");
}

/// A pose that takes a vertex past an `f32` makes a scene that is not drawn: a shadow is cast over the box
/// around all of its meshes, and there is none.
///
/// Red-check: only the numbers of the joints are looked at
/// ```diff
/// src/scene3d/scene.rs
/// -                    && inst.has_finite_vertices()
/// ```
#[test]
fn a_pose_past_the_numbers_of_a_shader_is_not_finite() {
    // The head is two high.
    let scaled = |by: f64| seen(posed([Matrix4::scaling(by, by, by); 2]));
    assert!(scaled(1e38).is_finite());
    assert!(!scaled(3e38).is_finite());
}

/// Whether a mesh may be seen, and how large its surface has to be, go by its pose: a child on it is hidden
/// from a reader and made as sharp as it is shown.
///
/// Red-check: a mesh is looked for where it was made
/// ```diff
/// src/scene3d/placement.rs
/// -        let vertices = self.vertices();
/// +        let vertices = self.mesh.vertices();
/// ```
///
/// Red-check: a surface is as large as on the mesh that was made
/// ```diff
/// src/scene3d/placement.rs
/// -            vertices: instance.vertices(),
/// +            vertices: Cow::Borrowed(instance.mesh.vertices()),
/// ```
#[test]
fn a_child_is_hidden_and_sharp_by_the_pose() {
    let away = Matrix4::translation(100.0, 0.0, 0.0);
    let is_shown = |instance: MeshInstance3d| seen(instance).may_show(0, 1.0);
    assert!(is_shown(posed([Matrix4::IDENTITY; 2])));
    assert!(!is_shown(posed([away; 2])));

    let zoom =
        |instance| seen(instance).surface_zoom(0, Size::new(10.0, 20.0), Size::new(400.0, 400.0));
    let near = Matrix4::translation(0.0, 0.0, 4.0);
    let moved = MeshInstance3d::new(strip(), PbrMaterial::default(), near);
    let still = zoom(posed([Matrix4::IDENTITY; 2]));
    assert_eq!(zoom(posed([near; 2])), zoom(moved));
    assert!(zoom(posed([near; 2]))[0] > still[0], "{still:?}");
}

/// The strip in a file: node 0 holds it and stands elsewhere, node 1 is the joint of its foot and node 2,
/// in node 1, the joint of its head, bound at a height of one. The animation lifts node 2.
struct File {
    joints: &'static str,
    weights: &'static str,
    skin: String,
    binds: &'static str,
    foot: &'static str,
    head: &'static str,
}

const SKIN: &str = r#"{"joints":[1,2],"inverseBindMatrices":3}"#;
const BINDS: &str = r#""bufferView":3,"componentType":5126,"count":2,"type":"MAT4""#;
/// Joints as bytes and weights as 16-bit shares.
const JOINTS: &str = r#""bufferView":1,"componentType":5121,"count":6,"type":"VEC4""#;
const WIDE_JOINTS: &str = r#""bufferView":1,"componentType":5123,"count":6,"type":"VEC4""#;
const WEIGHTS: &str = r#""bufferView":2,"componentType":5123,"count":6,"type":"VEC4""#;

impl Default for File {
    fn default() -> Self {
        Self {
            joints: JOINTS,
            weights: WEIGHTS,
            skin: SKIN.to_owned(),
            binds: BINDS,
            foot: r#""translation":[3,0,0]"#,
            head: r#""translation":[0,1,0]"#,
        }
    }
}

impl File {
    fn read(&self) -> Result<Model3d, GlbError> {
        let strip = strip();
        let floats = |numbers: &[f32]| -> Vec<u8> {
            numbers.iter().flat_map(|part| part.to_le_bytes()).collect()
        };
        let positions: Vec<f32> = (strip.vertices().iter())
            .flat_map(|vertex| vertex.position)
            .collect();
        let followed = strip.joints().expect("a strip with joints");
        // The four of a row in the file.
        let rows: Vec<(u16, f32)> = (0..followed.vertex_count())
            .flat_map(|at| {
                followed
                    .vertex(at)
                    .chain(std::iter::repeat((0, 0.0)))
                    .take(4)
            })
            .collect();
        let width = if self.joints == WIDE_JOINTS { 2 } else { 1 };
        let joints: Vec<u8> = (rows.iter())
            .flat_map(|(joint, _)| joint.to_le_bytes().into_iter().take(width))
            .collect();
        let weights: Vec<u8> = (rows.iter())
            .map(|(_, weight)| (weight * 65_535.0).round() as u16)
            .flat_map(u16::to_le_bytes)
            .collect();
        let binds: Vec<f32> = [Matrix4::IDENTITY, Matrix4::translation(0.0, -1.0, 0.0)]
            .iter()
            .flat_map(Matrix4::to_cols_array_f32)
            .collect();
        let indices: Vec<u8> = strip.indices().iter().map(|&index| index as u8).collect();
        let runs = [
            floats(&positions),
            joints,
            weights,
            floats(&binds),
            indices,
            floats(&[0.0, 1.0]),
            floats(&[0.0, 1.0, 0.0, 0.0, 1.0, 4.0]),
        ];
        let mut binary = Vec::new();
        let mut views = Vec::new();
        for run in runs {
            let (offset, length) = (binary.len(), run.len());
            views.push(format!(
                r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{length}}}"#
            ));
            binary.extend(run);
            binary.resize(binary.len().next_multiple_of(4), 0);
        }
        let Self {
            joints,
            weights,
            skin,
            binds,
            foot,
            head,
        } = self;
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0,1]}}],
            "nodes":[{{"mesh":0,"skin":0,"translation":[50,0,0]}},
                     {{{foot},"children":[2]}},{{{head}}},{{}}],
            "skins":[{skin}],
            "meshes":[{{"primitives":[{{"indices":4,"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}}}}]}}],
            "animations":[{{"name":"Lift","samplers":[{{"input":5,"output":6}}],
                "channels":[{{"sampler":0,"target":{{"node":2,"path":"translation"}}}}]}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":6,"type":"VEC3"}},
                {{{joints}}},{{{weights}}},
                {{{binds}}},
                {{"bufferView":4,"componentType":5121,"count":12,"type":"SCALAR"}},
                {{"bufferView":5,"componentType":5126,"count":2,"type":"SCALAR"}},
                {{"bufferView":6,"componentType":5126,"count":2,"type":"VEC3"}}],
            "bufferViews":[{}],"buffers":[{{"byteLength":{}}}]}}"#,
            views.join(","),
            binary.len()
        );
        Model3d::from_glb_bytes(&build_glb(&json, &binary))
    }
}

/// The mesh of a node with a skin stands where its joints do, whatever the node, at rest and in an
/// animation of a joint.
///
/// Red-check: the node that holds the mesh moves it
/// ```diff
/// src/scene3d/model.rs
/// -                    pose.map(|pose| (Matrix4::IDENTITY, Some(pose)))
/// +                    pose.map(|pose| (transforms[0], Some(pose)))
/// ```
///
/// Red-check: a joint is taken without its bind matrix
/// ```diff
/// src/scene3d/glb/skins.rs
/// -        Some(at) => buffers.matrices(at, joints.len())?,
/// +        Some(at) => vec![Matrix4::IDENTITY; buffers.matrices(at, joints.len())?.len()],
/// ```
#[test]
fn a_mesh_with_a_skin_follows_its_joints() {
    let model = File::default().read().expect("a file with a skin");
    let lift = model.animation("Lift").expect("the file has it");
    let middle = lift.scene_at(Duration::from_millis(500));
    for (case, scene, lifted) in [
        ("at rest", model.scene(), 0.0),
        ("half way", middle, 2.0),
        ("over", lift.scene_at(lift.duration()), 4.0),
    ] {
        let instance = &scene.instances()[0];
        assert_eq!(instance.transform, Matrix4::IDENTITY, "{case}");
        for (at, vertex) in vertices(instance).iter().enumerate() {
            let [x, y, _] = strip().vertices()[at].position;
            let share = [0.0, 0.5, 1.0][at / 2];
            assert_near(vertex.position, [x + 3.0, y, lifted * share], case);
        }
    }
}

/// A joint an animation carries past an `f32` leaves its mesh in the scene, and nothing of it to draw or to
/// meet. One that is there at rest refuses the file.
///
/// Red-check: such a joint stands still
/// ```diff
/// src/scene3d/model.rs
/// -            .all(|map| is_drawable(&map))
/// +            .all(|map| is_drawable(&map) || !self.joints.is_empty())
/// ```
#[test]
fn a_joint_past_the_numbers_of_a_shader_draws_nothing() {
    let file = File {
        foot: r#""scale":[1e38,1e38,1e38]"#,
        ..File::default()
    };
    let model = file.read().expect("at rest every joint is a number");
    let lift = model.animation("Lift").expect("the file has it");
    let over = lift.scene_at(lift.duration());
    let instance = &over.instances()[0];
    assert_eq!(instance.transform, Matrix4::scaling(0.0, 0.0, 0.0));
    assert!(over.raycast(Point::new(50.0, 50.0), VIEW).is_none());

    let file = File {
        foot: r#""scale":[1e39,1e39,1e39]"#,
        ..File::default()
    };
    assert_eq!(file.read().err(), Some(GlbError::MalformedChunk));
}

/// A file whose skin glTF does not allow is refused: what of it would be shown is not what was made.
///
/// Red-check: a vertex may name a joint the skin does not have
/// ```diff
/// src/scene3d/glb/skins.rs
/// -        if skin.joints.len() < needed {
/// +        if skin.joints.len() < needed.min(1) {
/// ```
///
/// Red-check: the joints of a file are not counted
/// ```diff
/// src/scene3d/glb/skins.rs
/// -    *left = after.ok_or(GlbError::MalformedChunk)?;
/// +    *left = after.unwrap_or(0);
/// ```
///
/// Red-check: weights with a sign are taken
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        let set = (buffers.joints(joints)?, buffers.shares(weights)?);
/// +        let set = (buffers.joints(joints)?, buffers.normalized(weights)?);
/// ```
#[test]
fn a_skin_gltf_does_not_allow_refuses_the_file() {
    let crowd = format!(r#"{{"joints":[{}]}}"#, vec!["1"; 65_537].join(","));
    let skins = [
        (
            "a joint too few",
            r#"{"joints":[1],"inverseBindMatrices":3}"#,
        ),
        ("a joint of no scene", r#"{"joints":[1,3]}"#),
        ("a joint of no node", r#"{"joints":[1,9]}"#),
        ("no joints", r"{}"),
        (
            "matrices of another type",
            r#"{"joints":[1,2],"inverseBindMatrices":0}"#,
        ),
        (
            "a matrix too few",
            r#"{"joints":[1,2,0],"inverseBindMatrices":3}"#,
        ),
        ("more joints than a vertex can name", &crowd),
    ];
    for (case, skin) in skins {
        let file = File {
            skin: skin.to_owned(),
            ..File::default()
        };
        assert!(file.read().is_err(), "{case}");
    }
    for (case, joints, weights) in [
        ("joints of another type", WEIGHTS_AS_SHARES, WEIGHTS),
        (
            "weights of another type",
            JOINTS,
            r#""bufferView":2,"componentType":5125,"count":3,"type":"VEC4""#,
        ),
        (
            "fewer joints than vertices",
            r#""bufferView":1,"componentType":5121,"count":5,"type":"VEC4""#,
            WEIGHTS,
        ),
        (
            "weights with a sign",
            JOINTS,
            // Zeros and ones, as the joints are.
            r#""bufferView":1,"componentType":5120,"count":6,"type":"VEC4""#,
        ),
    ] {
        let file = File {
            joints,
            weights,
            ..File::default()
        };
        assert!(file.read().is_err(), "{case}");
    }
}

/// A small file cannot ask for more bending than the largest mesh does: its nodes place one mesh many times,
/// and each is bent, and looked through by a ray, on its own.
///
/// Red-check: the vertices of the instances are not counted
/// ```diff
/// src/scene3d/glb/nodes.rs
/// -                self.bent[0] += mesh.vertices().len();
/// ```
///
/// Red-check: their triangles are not
/// ```diff
/// src/scene3d/glb/nodes.rs
/// -                self.bent[1] += mesh.indices().len();
/// ```
#[test]
fn a_file_bends_no_more_than_the_largest_mesh_has() {
    let read = |vertices: usize, indices: usize, nodes: usize| {
        let mut binary = vec![0; 12 * vertices];
        // A triangle that has an area.
        for (at, part) in [(3, 1.0_f32), (7, 1.0)] {
            binary[4 * at..4 * at + 4].copy_from_slice(&part.to_le_bytes());
        }
        // The joints and the weights of each vertex are zeros, so it follows the first joint.
        let followed = binary.len();
        binary.resize(followed + 4 * vertices, 0);
        let listed = binary.len();
        binary.extend([0, 1, 2].iter().cycle().take(indices));
        binary.resize(binary.len().next_multiple_of(4), 0);
        let places: Vec<String> = (0..nodes).map(|node| node.to_string()).collect();
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[{}]}}],"nodes":[{}],
            "skins":[{{"joints":[0]}}],
            "meshes":[{{"primitives":[{{"indices":2,"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":3}}}}]}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":{vertices},"type":"VEC3"}},
                {{"bufferView":1,"componentType":5121,"count":{vertices},"type":"VEC4"}},
                {{"bufferView":2,"componentType":5121,"count":{indices},"type":"SCALAR"}},
                {{"bufferView":1,"componentType":5121,"normalized":true,"count":{vertices},"type":"VEC4"}}],
            "bufferViews":[{{"buffer":0,"byteLength":{followed}}},
                {{"buffer":0,"byteOffset":{followed},"byteLength":{}}},
                {{"buffer":0,"byteOffset":{listed},"byteLength":{indices}}}],
            "buffers":[{{"byteLength":{}}}]}}"#,
            places.join(","),
            vec![r#"{"mesh":0,"skin":0}"#; nodes].join(","),
            4 * vertices,
            binary.len(),
        );
        Scene3d::from_glb_bytes(&build_glb(&json, &binary)).err()
    };
    // 1 048 576 vertices and 3 145 728 indices.
    assert_eq!(read(4_096, 3, 256), None);
    assert_eq!(read(4_096, 3, 257), Some(GlbError::InvalidAccessor));
    assert_eq!(read(3, 12_288, 256), None);
    assert_eq!(read(3, 12_288, 257), Some(GlbError::InvalidAccessor));
}

/// Joints are read as 16-bit numbers as well as bytes.
#[test]
fn joints_of_either_width_are_read() {
    let wide = File {
        joints: WIDE_JOINTS,
        ..File::default()
    };
    let joints = |file: File| {
        let model = file.read().expect("a file with a skin");
        let scene = model.scene();
        let mesh = &scene.instances()[0].mesh;
        mesh.joints().expect("they are read").clone()
    };
    assert_eq!(joints(wide), joints(File::default()));
}

/// A triangle whose corners follow the joints 0 to 3 by `first`, and 4 to 7 by `second`, of a skin whose joint
/// `n` stands `n` up. `sets` are the attributes that name their rows.
fn file_of_eight_joints(sets: &str, first: [u8; 4], second: [u8; 4]) -> Result<f32, GlbError> {
    let corners = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let corners = corners.iter().flat_map(|part| part.to_le_bytes());
    let rows = [[0, 1, 2, 3], [4, 5, 6, 7], first, second];
    let binary: Vec<u8> = corners
        .chain(rows.into_iter().flat_map(|row| [row; 3].concat()))
        .collect();
    let row = |at: usize, normalized: bool| {
        format!(
            r#"{{"bufferView":0,"byteOffset":{},"componentType":5121,"normalized":{normalized},"count":3,
            "type":"VEC4"}}"#,
            36 + 12 * at
        )
    };
    let nodes = (0..8).map(|joint| format!(r#"{{"translation":[0,0,{joint}]}}"#));
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0,1,2,3,4,5,6,7,8]}}],
        "nodes":[{},{{"mesh":0,"skin":0}}],"skins":[{{"joints":[0,1,2,3,4,5,6,7]}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,{sets}}}}}]}}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},{},{},{},{}],
        "bufferViews":[{{"buffer":0,"byteLength":84}}],"buffers":[{{"byteLength":84}}]}}"#,
        nodes.collect::<Vec<_>>().join(","),
        row(0, false),
        row(1, false),
        row(2, true),
        row(3, true),
    );
    let scene = Scene3d::from_glb_bytes(&build_glb(&json, &binary))?;
    Ok(vertices(&scene.instances()[0])[0].position[2])
}

/// A vertex follows the joints of every pair of rows its file states, each by its share of all of them.
///
/// Red-check: the first four alone
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        sets.push(set);
/// +        sets.push(set);
/// +        break;
/// ```
///
/// Red-check: joints without weights are passed over
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -            (None, None) => break,
/// -            _ => return Err(GlbError::InvalidAccessor),
/// +            _ => break,
/// ```
#[test]
fn a_vertex_follows_every_joint_its_file_states() {
    let both = r#""JOINTS_0":1,"JOINTS_1":2,"WEIGHTS_0":3,"WEIGHTS_1":4"#;
    // The sixth and the seventh joint take it to 5 and 6, and the shares of all eight add up to one.
    assert_eq!(
        file_of_eight_joints(both, [0; 4], [0, 100, 100, 0]),
        Ok(5.5)
    );
    let all = file_of_eight_joints(both, [25; 4], [25; 4]).expect("the file reads");
    assert!((all - 3.5).abs() < 1e-5, "{all}");
    // No share in the second row, and no second row.
    assert_eq!(file_of_eight_joints(both, [0, 0, 9, 0], [0; 4]), Ok(2.0));
    let first = r#""JOINTS_0":1,"WEIGHTS_0":3"#;
    assert_eq!(file_of_eight_joints(first, [0, 0, 9, 0], [9; 4]), Ok(2.0));

    for halved in [
        r#""JOINTS_0":1,"JOINTS_1":2,"WEIGHTS_0":3"#,
        r#""JOINTS_0":1,"WEIGHTS_0":3,"WEIGHTS_1":4"#,
        r#""JOINTS_0":1"#,
    ] {
        assert_eq!(
            file_of_eight_joints(halved, [9; 4], [9; 4]),
            Err(GlbError::InvalidAccessor),
            "{halved}"
        );
    }
}

/// A small file may name one accessor for many rows, so the rows of its primitives are counted together.
///
/// Red-check: the rows are not counted
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        allowance.take_joint_rows(buffers.count(joints)?)?;
/// ```
#[test]
fn a_file_names_no_more_joints_than_eight_for_each_vertex_it_may_have() {
    let read = |vertices: usize, sets: usize| {
        let mut binary = vec![0; 12 * vertices];
        for (at, part) in [(3, 1.0_f32), (7, 1.0)] {
            binary[4 * at..4 * at + 4].copy_from_slice(&part.to_le_bytes());
        }
        let sets = (0..sets).map(|set| format!(r#""JOINTS_{set}":1,"WEIGHTS_{set}":2"#));
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
            "nodes":[{{"mesh":0,"skin":0}}],"skins":[{{"joints":[0]}}],
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,{}}}}}]}}],
            "accessors":[{{"bufferView":0,"componentType":5126,"count":{vertices},"type":"VEC3"}},
                {{"componentType":5121,"count":{vertices},"type":"VEC4"}},
                {{"componentType":5121,"normalized":true,"count":{vertices},"type":"VEC4"}}],
            "bufferViews":[{{"buffer":0,"byteLength":{length}}}],"buffers":[{{"byteLength":{length}}}]}}"#,
            sets.collect::<Vec<_>>().join(","),
            length = binary.len(),
        );
        Scene3d::from_glb_bytes(&build_glb(&json, &binary)).err()
    };
    // 2 097 152 rows.
    assert_eq!(read(196_608, 10), None);
    assert_eq!(read(196_608, 11), Some(GlbError::InvalidAccessor));
}

/// An accessor of floats where joints are wanted.
const WEIGHTS_AS_SHARES: &str = r#""bufferView":0,"componentType":5126,"count":4,"type":"VEC4""#;

/// Many skins may name one long accessor, so of the matrices it states apart no more are looked at than the
/// joints of the skin.
///
/// Red-check: all of them are looked at
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -                    break;
/// +                    continue;
/// ```
#[test]
fn the_matrices_past_the_joints_of_a_skin_are_not_looked_at() {
    // The two stated apart are both the third, which no accessor may have.
    let binds = r#""componentType":5126,"count":4,"type":"MAT4","sparse":{"count":2,
        "indices":{"bufferView":4,"byteOffset":5,"componentType":5121},"values":{"bufferView":3}}"#;
    let read = |skin: &str| {
        let file = File {
            binds,
            skin: skin.to_owned(),
            ..File::default()
        };
        file.read().is_ok()
    };
    assert!(read(SKIN));
    assert!(!read(r#"{"joints":[1,2,1,2],"inverseBindMatrices":3}"#));
}
