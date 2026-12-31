//! Meshes that change their shape: where the weights of an instance take the vertices, what a ray meets of
//! them, and the morph targets of a `.glb`.

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    CommandValues,
    scene3d::{
        Camera3d, GlbError, Mesh3d, MeshError, MeshInstance3d, MeshJoints, MorphTarget3d,
        MorphWeights3d, PbrMaterial, Scene3d, SkinPose3d, Vertex3d, VertexJoints, VertexOffset3d,
    },
};

use crate::scene3d_animations::{File, SCALAR, VEC3, after};

/// A square one wide in the plane of `x` and `y`. Its first target lifts the two upper corners, 2 and 3, by
/// one towards the camera and turns their normals up; its second takes corner 0 two to the left.
fn sheet() -> Mesh3d {
    let lifted = [3, 2].map(|vertex| VertexOffset3d {
        vertex,
        position: [0.0, 0.0, 1.0],
        normal: [0.0, 1.0, -1.0],
        tangent: [-1.0, 0.0, 1.0],
    });
    let drawn = VertexOffset3d {
        vertex: 0,
        position: [-2.0, 0.0, 0.0],
        ..VertexOffset3d::default()
    };
    let targets = vec![
        MorphTarget3d::new(lifted).named("lifted"),
        MorphTarget3d::new([drawn]),
    ];
    let sheet = Mesh3d::quad(1.0, 1.0).with_morph_targets(targets);
    sheet.expect("offsets of the four corners")
}

fn shown(weights: &[f32]) -> MeshInstance3d {
    shown_of(sheet(), weights)
}

fn shown_of(mesh: Mesh3d, weights: &[f32]) -> MeshInstance3d {
    MeshInstance3d::new(mesh, PbrMaterial::default(), Matrix4::IDENTITY)
        .morphed(MorphWeights3d::new(weights.iter().copied()))
}

/// The vertices of `instance` as it is drawn.
fn vertices(instance: &MeshInstance3d) -> Vec<Vertex3d> {
    match instance.bent_vertices() {
        Some(bent) => bent.collect(),
        None => instance.mesh.vertices().to_vec(),
    }
}

#[track_caller]
fn assert_near<const N: usize>(is: [f32; N], expected: [f32; N], case: &str) {
    let mut apart = is.iter().zip(expected).map(|(a, b)| (a - b).abs());
    assert!(
        apart.all(|apart| apart < 1e-5),
        "{case}: {is:?} is not {expected:?}"
    );
}

/// Each vertex goes by the sum of its offsets, each times the weight of its target, whatever number the weight
/// is. A target of no weight, one of a weight that is no number and one past the weights leave it.
///
/// Red-check: a target is all there or not at all
/// ```diff
/// src/scene3d/morph.rs
/// -                *sum += weight * f64::from(by);
/// +                *sum += f64::from(by);
/// ```
///
/// Red-check: the first vertex stated is the only one moved
/// ```diff
/// src/scene3d/morph.rs
/// -            for offset in &*target.offsets {
/// -                sums[offset.vertex as usize].add(offset, weight);
/// +            for offset in &target.offsets[..1] {
/// +                sums[offset.vertex as usize].add(offset, weight);
/// ```
#[test]
fn a_vertex_goes_as_far_as_the_weights_of_its_targets_say() {
    for (case, weights, lift, left) in [
        ("neither", &[0.0, 0.0][..], 0.0, 0.0),
        ("the first", &[1.0, 0.0], 1.0, 0.0),
        ("both, in part", &[0.25, 0.5], 0.25, 1.0),
        ("backwards and past the target", &[-1.0, 1.5], -1.0, 3.0),
        ("a weight for one alone", &[0.5], 0.5, 0.0),
        ("more weights than targets", &[0.5, 0.0, 9.0], 0.5, 0.0),
        ("no numbers", &[f32::NAN, f32::INFINITY], 0.0, 0.0),
        ("no weights", &[], 0.0, 0.0),
    ] {
        let instance = shown(weights);
        assert_eq!(instance.is_bent(), lift != 0.0 || left != 0.0, "{case}");
        let made = sheet();
        for (at, vertex) in vertices(&instance).iter().enumerate() {
            let [x, y, _] = made.vertices()[at].position;
            let expected = match at {
                0 => [x - left, y, 0.0],
                1 => [x, y, 0.0],
                _ => [x, y, lift],
            };
            assert_near(vertex.position, expected, case);
            assert_eq!(vertex.uv, made.vertices()[at].uv, "{case}");
        }
    }
}

/// A normal and a tangent go by their offsets and stay as long as they were, one; the tangent keeps its hand.
/// Where the offsets leave them no length they are those of the mesh, and a vertex no target moves is that of the
/// mesh to the bit.
///
/// Red-check: a vertex no target moves is taken to a normal of one
/// ```diff
/// src/scene3d/morph.rs
/// -        if self == Self::made(vertex) {
/// +        if false && self == Self::made(vertex) {
/// ```
///
/// Red-check: a normal is as long as its parts add up to
/// ```diff
/// src/scene3d/morph.rs
/// -            normal: unit(normal, vertex.normal),
/// +            normal: normal.map(|part| part as f32),
/// ```
#[test]
fn a_normal_turns_with_its_target() {
    let half = std::f32::consts::FRAC_1_SQRT_2;
    for (case, weight, normal, tangent) in [
        ("all", 1.0, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0, 1.0]),
        ("half", 0.5, [0.0, half, half], [half, 0.0, half, 1.0]),
    ] {
        let corner = vertices(&shown(&[weight]))[2];
        assert_near(corner.normal, normal, case);
        assert_near(corner.tangent, tangent, case);
    }
    let folded = VertexOffset3d {
        normal: [0.0, 0.0, -1.0],
        tangent: [-1.0, 0.0, 0.0],
        ..VertexOffset3d::default()
    };
    let mesh = Mesh3d::quad(1.0, 1.0).with_morph_targets(vec![MorphTarget3d::new([folded])]);
    let folded = shown_of(mesh.expect("an offset of a corner"), &[1.0]);
    let corner = vertices(&folded)[0];
    assert_eq!(corner, folded.mesh.vertices()[0]);

    // Normals two long, as a file may state them.
    let mut long = Mesh3d::quad(1.0, 1.0).vertices().to_vec();
    for vertex in &mut long {
        vertex.normal = [0.0, 0.0, 2.0];
    }
    let long = Mesh3d::try_new(long, vec![0, 1, 2]);
    let long = long.and_then(|mesh| mesh.with_morph_targets(sheet().morph_targets().to_vec()));
    let long = shown_of(long.expect("four corners"), &[1.0, 0.0]);
    assert_eq!(vertices(&long)[1], long.mesh.vertices()[1]);
}

/// The targets of a mesh change it as it was made, and then its joints bend it, whichever were stated first.
///
/// Red-check: the joints move the mesh as it was made
/// ```diff
/// src/scene3d/bent.rs
/// -            Some((skin, pose)) => skin.bend(at, &made[at], pose),
/// +            Some((skin, pose)) => skin.bend(at, &self.mesh.vertices()[at], pose),
/// ```
///
/// Red-check: a mesh given joints has no targets
/// ```diff
/// src/scene3d/mesh.rs
/// -            skin: Some(skin),
/// +            skin: Some(skin),
/// +            morph: None,
/// ```
#[test]
fn joints_bend_what_the_targets_made() {
    let joints: MeshJoints = std::iter::repeat_n(VertexJoints::whole(0), 4).collect();
    let targets = sheet().morph_targets().to_vec();
    let plain = Mesh3d::quad(1.0, 1.0);
    let joints_first = plain.with_joints(joints.clone()).expect("a joint each");
    let joints_first = joints_first.with_morph_targets(targets);
    let joints_last = sheet().with_joints(joints);
    let quarter = SkinPose3d::new([Matrix4::rotation_x(std::f64::consts::FRAC_PI_2)]);
    assert_eq!(joints_first, joints_last);
    for mesh in [joints_first, joints_last] {
        let mesh = mesh.expect("a mesh with both");
        let instance = shown_of(mesh, &[1.0, 0.0]);
        // The corner `(0.5, 0.5, 1)`, a quarter about `x`.
        let corner = vertices(&instance.posed(quarter.clone()))[2];
        assert_near(corner.position, [0.5, -1.0, 0.5], "a corner");
        assert_near(corner.normal, [0.0, 0.0, 1.0], "its normal");
    }
}

/// The box of a mesh holds every vertex its weights take elsewhere, before its joints and after them, and no
/// more than the targets shown can reach.
///
/// Red-check: a target of a weight below zero goes the way it was made
/// ```diff
/// src/scene3d/morph.rs
/// -                low[axis] += ends[0].min(ends[1]);
/// +                low[axis] += ends[0];
/// ```
///
/// Red-check: the box of a joint is that of the mesh as it was made
/// ```diff
/// src/scene3d/bent.rs
/// -            return skin.bounds(pose, reach);
/// +            return skin.bounds(pose, |(low, high)| (low.map(f64::from), high.map(f64::from)));
/// ```
#[test]
fn the_box_of_a_changed_mesh_holds_all_of_it() {
    let pose = SkinPose3d::new([Matrix4::rotation_y(0.8) * Matrix4::scaling(1.0, -2.0, 1.0)]);
    let jointed = sheet().with_joints(std::iter::repeat_n(VertexJoints::whole(0), 4).collect());
    let jointed = jointed.expect("a joint for each vertex");
    for weights in [[0.0, 0.0], [1.0, 1.0], [-3.0, 0.5], [2.0, -1.0]] {
        let still = shown(&weights);
        let posed = shown_of(jointed.clone(), &weights);
        for instance in [still, posed.posed(pose.clone())] {
            let (low, high) = instance.bounds();
            let vertices = vertices(&instance);
            for axis in 0..3 {
                let along = || vertices.iter().map(|vertex| vertex.position[axis]);
                let least = along().fold(f32::INFINITY, f32::min);
                let greatest = along().fold(f32::NEG_INFINITY, f32::max);
                assert!(
                    low[axis] <= least + 1e-5 && high[axis] >= greatest - 1e-5,
                    "{weights:?}: {low:?} to {high:?} does not hold {least} to {greatest}"
                );
            }
        }
    }
    assert_eq!(shown(&[0.0, 0.0]).bounds(), sheet().bounds());
    let (low, high) = shown(&[0.5, 1.0]).bounds();
    assert_near(low, [-2.5, -0.5, 0.0], "the low end");
    assert_near(high, [0.5, 0.5, 0.5], "the high end");
}

const VIEW: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 100.0);

fn seen(instance: MeshInstance3d) -> Scene3d {
    let camera = Camera3d::orthographic([0.0, 0.0, 6.0], [0.0; 3], 2.0);
    Scene3d::new(camera).with_instance(instance)
}

/// A ray meets a mesh where its weights have it. What a scene shows is another by its weights, and the same by
/// equal ones, and an application that sets those of an instance changes no other.
///
/// Red-check: the weights are no part of the content
/// ```diff
/// src/scene3d/scene.rs
/// -            self.0.write_u64(weights.content_hash());
/// +            self.0.write_u64(weights.content_hash() & 0);
/// ```
#[test]
fn weights_are_a_part_of_what_a_scene_shows() {
    let left_of_the_sheet = Point::new(30.0, 60.0);
    let met = |weights: &[f32]| seen(shown(weights)).raycast(left_of_the_sheet, VIEW);
    assert!(met(&[0.0, 0.0]).is_none());
    let hit = met(&[0.0, 1.0]).expect("the corner is drawn over there");
    assert_eq!(hit.instance_index, 0);

    let mesh = sheet();
    let scene = |weights: [f32; 2]| {
        let instance = shown_of(mesh.clone(), &weights);
        seen(instance.clone()).with_instance(instance)
    };
    assert_eq!(scene([0.5, 0.0]), scene([0.5, -0.0]));
    assert_eq!(
        scene([0.5, 0.0]).content_hash(),
        scene([0.5, -0.0]).content_hash()
    );
    assert_ne!(scene([0.5, 0.0]), scene([0.0, 0.5]));
    assert_ne!(
        scene([0.5, 0.0]).content_hash(),
        scene([0.0, 0.5]).content_hash()
    );

    let one = MorphWeights3d::new([1.0, 0.0]);
    let set = scene([0.5, 0.0]).with_morph_weights(1, one.clone());
    let weights = |at: usize| set.instances()[at].weights.clone();
    assert_eq!(weights(0), Some(MorphWeights3d::new([0.5, 0.0])));
    assert_eq!(weights(1), Some(one));
    assert_ne!(set.content_hash(), scene([0.5, 0.0]).content_hash());
}

/// Meshes are equal, and hash alike, where their targets are.
#[test]
fn meshes_with_other_targets_are_other_meshes() {
    assert_eq!(sheet(), sheet());
    assert_eq!(sheet().content_hash(), sheet().content_hash());
    let plain = Mesh3d::quad(1.0, 1.0);
    let first = sheet().morph_targets()[..1].to_vec();
    let first = plain.clone().with_morph_targets(first);
    for other in [plain, first.expect("one of the targets")] {
        assert_ne!(sheet(), other);
        assert_ne!(sheet().content_hash(), other.content_hash());
    }
}

/// A recorded scene is drawn anew where its weights, its pose, its joints or its targets are others, and not
/// where they are the same: a face whose weights alone change is seen to move.
///
/// Red-check: a list with other weights draws as the one before
/// ```diff
/// src/display_list/fingerprint.rs
/// -                    self.f32(weight);
/// +                    self.f32(0.0 * weight);
/// ```
///
/// Red-check: one with another pose does
/// ```diff
/// src/display_list/fingerprint.rs
/// -                    self.f32(part);
/// +                    self.f32(0.0 * part);
/// ```
///
/// Red-check: a mesh goes by its vertices alone
/// ```diff
/// src/display_list/fingerprint.rs
/// -                mesh.id().get()
/// +                mesh.vertices().as_ptr().addr() as u64
/// ```
#[test]
fn a_list_reads_apart_by_the_shape_of_what_it_shows() {
    let list = |instance: &MeshInstance3d| {
        flui_painting::testing::record(|canvas| canvas.draw_scene3d(VIEW, seen(instance.clone())))
    };
    let turned = |angle: f64| SkinPose3d::new([Matrix4::rotation_x(angle)]);
    let jointed = sheet().with_joints(std::iter::repeat_n(VertexJoints::whole(0), 4).collect());
    let jointed = jointed.expect("a joint for each vertex");
    let first = jointed.morph_targets()[..1].to_vec();
    let first = jointed
        .clone()
        .with_morph_targets(first)
        .expect("one of them");
    let is = shown_of(jointed.clone(), &[0.5, 0.0]).posed(turned(0.5));
    let mut values = CommandValues::default();
    for (case, other, is_alike) in [
        ("itself", is.clone(), true),
        (
            "no weights",
            {
                let still = MeshInstance3d::new(jointed.clone(), is.material.clone(), is.transform);
                still.posed(turned(0.5))
            },
            false,
        ),
        (
            "other weights",
            is.clone().morphed(MorphWeights3d::new([0.5, 0.1])),
            false,
        ),
        ("no pose", shown_of(jointed, &[0.5, 0.0]), false),
        ("another pose", is.clone().posed(turned(0.6)), false),
        (
            "other targets",
            shown_of(first, &[0.5, 0.0]).posed(turned(0.5)),
            false,
        ),
    ] {
        let (is, other) = (list(&is), list(&other));
        assert_eq!(is.draws_as(&other, &mut values), is_alike, "{case}");
        assert_eq!(is.fingerprint() == other.fingerprint(), is_alike, "{case}");
    }
}

/// A target that takes each corner of a square so far.
fn all_corners(position: [f32; 3], normal: [f32; 3]) -> MorphTarget3d {
    MorphTarget3d::new((0..4).map(|vertex| VertexOffset3d {
        vertex,
        position,
        normal,
        ..VertexOffset3d::default()
    }))
}

/// Weights that take a vertex past an `f32` make a scene that is not drawn, also where a joint brings it back.
///
/// Red-check: the vertices are looked at after their joints alone
/// ```diff
/// src/scene3d/bent.rs
/// -            && changes.is_none_or(|(targets, weights)| is_finite(targets.reach(made, weights)))
/// +            && changes.is_none_or(|_| is_finite(made))
/// ```
#[test]
fn weights_past_the_numbers_of_a_shader_are_not_finite() {
    assert!(seen(shown(&[1e37, 1e37])).is_finite());
    assert!(!seen(shown(&[0.0, 3e38])).is_finite());
    let jointed = sheet().with_joints(std::iter::repeat_n(VertexJoints::whole(0), 4).collect());
    let jointed = jointed.expect("a joint for each vertex");
    let small = SkinPose3d::new([Matrix4::scaling(1e-10, 1e-10, 1e-10)]);
    let small = |weight| seen(shown_of(jointed.clone(), &[0.0, weight]).posed(small.clone()));
    assert!(small(1e37).is_finite());
    assert!(!small(3e38).is_finite());
}

/// Targets that go far apart and back leave a vertex where their sum has it, and the box around it holds it,
/// whatever is lost of the numbers on the way. A normal turned by a great offset has a length of one.
///
/// Red-check: the box is rounded in another order than the vertices
/// ```diff
/// src/scene3d/bent.rs
/// -            let made = (low.map(f64::from), high.map(f64::from));
/// -            changed.map_or(made, |(targets, weights)| targets.reach(made, weights))
/// +            let made = (low.map(f64::from), high.map(f64::from));
/// +            let by = changed.map(|(targets, weights)| targets.reach(Extent::default(), weights));
/// +            let by = by.unwrap_or_default();
/// +            let add = |a: [f64; 3], b: [f64; 3]| [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
/// +            (add(made.0, by.0), add(made.1, by.1))
/// ```
#[test]
fn targets_that_cancel_leave_a_mesh_in_its_box() {
    let still = [0.0; 3];
    for (case, far) in [("near an f32", 1e38), ("as far as an f64 is exact", 1e18)] {
        let there = all_corners([far, 0.0, 0.0], still);
        let back = all_corners([-far, 0.0, 0.0], still);
        // Away from the origin, where a sum that lost its first number ends.
        let square = Mesh3d::quad(1.0, 1.0);
        let mut corners = square.vertices().to_vec();
        for corner in &mut corners {
            corner.position[0] += 2.0;
        }
        let mesh = Mesh3d::try_new(corners, square.indices().to_vec());
        let mesh = mesh.and_then(|mesh| mesh.with_morph_targets(vec![there, back]));
        let instance = shown_of(mesh.expect("an offset a corner"), &[4.0; 2]);
        assert!(seen(instance.clone()).is_finite(), "{case}");
        let (low, high) = instance.bounds();
        for vertex in vertices(&instance) {
            let is_in = |axis: usize| {
                let at = vertex.position[axis];
                low[axis] <= at && at <= high[axis]
            };
            assert!(
                (0..3).all(is_in),
                "{case}: {vertex:?} is not in {low:?} to {high:?}"
            );
        }
    }

    let turned = all_corners(still, [1e20, 0.0, 0.0]);
    let turned = Mesh3d::quad(1.0, 1.0).with_morph_targets(vec![turned]);
    let turned = shown_of(turned.expect("an offset a corner"), &[1.0]);
    assert_near(vertices(&turned)[0].normal, [1.0, 0.0, 0.0], "turned far");
}

/// A target that names no vertex of the mesh, or an offset that is no number, makes no mesh. What a target
/// says of a vertex twice adds up, and an offset of nothing is not kept.
///
/// Red-check: the last vertex a target names is not looked at
/// ```diff
/// src/scene3d/morph.rs
/// -            if last as usize >= vertices.len() {
/// +            if last as usize > vertices.len() {
/// ```
#[test]
fn a_target_that_does_not_fit_a_mesh_is_refused() {
    let at = |vertex, x| VertexOffset3d {
        vertex,
        position: [x, 0.0, 0.0],
        ..VertexOffset3d::default()
    };
    let with = |offset| {
        let target = MorphTarget3d::new([at(0, 1.0), offset]);
        Mesh3d::quad(1.0, 1.0).with_morph_targets(vec![target])
    };
    assert_eq!(
        with(at(4, 1.0)).err(),
        Some(MeshError::OffsetOutOfBounds {
            vertex: 4,
            vertex_count: 4
        })
    );
    for x in [f32::NAN, f32::INFINITY] {
        assert_eq!(with(at(1, x)).err(), Some(MeshError::NonFiniteAttribute));
    }
    let twice = with(at(0, 2.0)).expect("a corner stated twice");
    let twice = shown_of(twice, &[1.0]);
    assert_near(
        vertices(&twice)[0].position,
        [2.5, -0.5, 0.0],
        "stated twice",
    );
    assert_near(twice.bounds().1, [3.5, 0.5, 0.0], "its box");
    let apart = MorphTarget3d::new([2e38, 2e38, -2e38, -2e38].map(|x| at(0, x)));
    assert!(apart.offsets().is_empty(), "a sum of nothing");
    let still = with(at(2, 0.0)).expect("an offset of nothing");
    assert_eq!(still.morph_targets()[0].offsets(), [at(0, 1.0)]);
}

/// Three offsets along `x`.
fn along_x(file: &mut File, by: [f32; 3]) -> usize {
    file.push(3, VEC3, by.map(|x| [x, 0.0, 0.0]).as_flattened())
}

/// How far each instance of `scene` has its second vertex, made at `x = 1`, from there.
pub(crate) fn drawn(scene: &Scene3d) -> Vec<f32> {
    let instances = scene.instances().iter();
    let second = |instance| vertices(instance)[1].position[0] - 1.0;
    instances.map(second).collect()
}

/// A file whose mesh has a primitive of two targets, which take a vertex 1 and 10 along `x`, and one of none,
/// under `nodes`. The mesh says what `stated` does beside them.
pub(crate) fn two_targets(nodes: &str, stated: &str) -> File {
    let mut file = File::new(nodes);
    let one = along_x(&mut file, [0.0, 1.0, 0.0]);
    let ten = along_x(&mut file, [10.0; 3]);
    file.mesh = format!(
        r#""primitives":[{{"attributes":{{"POSITION":0}},"targets":[{{"POSITION":{one}}},{{"POSITION":{ten}}}]}},
        {{"attributes":{{"POSITION":0}}}}]{stated}"#
    );
    file
}

/// A mesh of a file is shown at rest by the weights of the node that holds it, or by its own where the node
/// states none, or as it was made where neither does. Its targets have the names `extras` gives them.
///
/// Red-check: the node says nothing
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        let stated = read_weights(node, own.weights().len())?;
/// +        let stated = read_weights(node, own.weights().len())?.filter(|_| false);
/// ```
#[test]
fn a_node_says_how_much_of_each_target_is_shown() {
    let own = r#","weights":[0.5,0.25],"extras":{"targetNames":["Smile"]}"#;
    let stated = r#"{"mesh":0,"weights":[1,-1]}"#;
    for (case, node, mesh, expected) in [
        ("neither", r#"{"mesh":0}"#, "", 0.0),
        ("the mesh", r#"{"mesh":0}"#, own, 3.0),
        ("the node", stated, "", -9.0),
        ("both", stated, own, -9.0),
    ] {
        let model = two_targets(node, mesh).read().expect("the file reads");
        let scene = model.scene();
        assert_eq!(drawn(&scene), [expected, 0.0], "{case}");
        assert_eq!(scene.instances()[1].weights, None, "{case}");
        let targets = scene.instances()[0].mesh.morph_targets();
        let names: Vec<_> = targets.iter().map(MorphTarget3d::name).collect();
        let first = (!mesh.is_empty()).then_some("Smile");
        assert_eq!(names, [first, None], "{case}");
    }
}

/// An animation moves all the weights of the node it names, each along its own keys, and no others: those of
/// another node that holds the same mesh are at rest.
///
/// The keys are `(0, 0)`, `(1, 0.5)` and `(0, 1)` at zero, one and two seconds.
///
/// Red-check: every weight goes by the keys of the first
/// ```diff
/// src/scene3d/model/animation.rs
/// -            let [number] = self.at_column(column, time, mix);
/// +            let [number] = self.at_column(0 * column, time, mix);
/// ```
#[test]
fn an_animation_changes_the_shape_of_a_node() {
    let nodes = r#"{"children":[1,2]},{"mesh":0,"weights":[0,0.5]},{"mesh":0}"#;
    let mut file = two_targets(nodes, "");
    let times = file.push(3, SCALAR, &[0.0, 1.0, 2.0]);
    let keys = [[0.0_f32, 0.0], [1.0, 0.5], [0.0, 1.0]];
    let floats = file.push(6, SCALAR, keys.as_flattened());
    let bytes: Vec<u8> = keys
        .as_flattened()
        .iter()
        .map(|key| (key * 255.0).round() as u8)
        .collect();
    let bytes = file.push_bytes(6, r#""componentType":5121,"type":"SCALAR""#, &bytes);
    // Each key is a row of tangents into it, one of values and one of tangents out of it.
    let curve: Vec<[f32; 2]> = keys
        .iter()
        .flat_map(|&key| [[0.0; 2], key, [0.0, 2.0]])
        .collect();
    let curve = file.push(18, SCALAR, curve.as_flattened());
    let target = r#""node":2,"path":"weights""#;
    let ways = [
        ("LINEAR", floats, [0.0, 3.0, 6.0, 8.0, 10.0]),
        ("STEP", floats, [0.0, 0.0, 6.0, 6.0, 10.0]),
        // Half way a tangent out of a key adds an eighth of itself.
        ("CUBICSPLINE", curve, [0.0, 5.5, 6.0, 10.5, 10.0]),
    ];
    for (way, values, _) in ways {
        let stated = format!(r#","interpolation":"{way}""#);
        file.animate(way, &[(target, times, values, &stated)]);
    }
    file.animate("bytes", &[(target, times, bytes, "")]);
    let model = file.read().expect("the file reads");
    let in_bytes = ("bytes", bytes, ways[0].2);
    for (way, _, expected) in ways.into_iter().chain([in_bytes]) {
        let animation = model.animation(way).expect("an animation of the file");
        for (time, expected) in [0.0, 0.5, 1.0, 1.5, 9.0].into_iter().zip(expected) {
            let drawn = drawn(&after(animation, time));
            assert_eq!(drawn[0], 5.0, "{way}: the other node is at rest");
            assert!(
                (drawn[2] - expected).abs() < 0.03,
                "{way} at {time}: {drawn:?} is not {expected}"
            );
        }
    }
}

/// Offsets that a file states for a few vertices alone, over zeros it does not store or over those of a view,
/// are read as if all were there.
///
/// Red-check: values stated apart are passed over
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -                    *element = read(value);
/// ```
#[test]
fn offsets_stated_for_a_few_vertices_are_read() {
    let mut file = File::new(r#"{"mesh":0,"weights":[1]}"#);
    let values: Vec<u8> = [7.0_f32, 0.0, 0.0]
        .iter()
        .flat_map(|part| part.to_le_bytes())
        .collect();
    let values = file.lay(&values);
    let bytes = file.lay(&[1]);
    let shorts = file.lay(&[1, 0]);
    let words = file.lay(&[1, 0, 0, 0]);
    let all = [3.0_f32, 3.0, 3.0].map(|x| [x, 0.0, 0.0].map(f32::to_le_bytes));
    let all = file.lay(all.as_flattened().as_flattened());
    let over_a_view = format!(r#""bufferView":0,"byteOffset":{all},"#);
    for (case, over, component, indices, others) in [
        ("bytes over zeros", "", 5121, bytes, 0.0),
        ("shorts over zeros", "", 5123, shorts, 0.0),
        ("words over a view", over_a_view.as_str(), 5125, words, 3.0),
    ] {
        let offsets = file.state(format!(
            r#"{{{over}"count":3,{VEC3},"sparse":{{"count":1,
            "indices":{{"bufferView":0,"byteOffset":{indices},"componentType":{component}}},
            "values":{{"bufferView":0,"byteOffset":{values}}}}}}}"#
        ));
        file.mesh = format!(
            r#""primitives":[{{"attributes":{{"POSITION":0}},"targets":[{{"POSITION":{offsets}}}]}}]"#
        );
        let scene = file.read().expect("the file reads").scene();
        let instance = &scene.instances()[0];
        let made = instance.mesh.vertices();
        let along = vertices(instance);
        let along = [0, 1, 2].map(|at| along[at].position[0] - made[at].position[0]);
        assert_eq!(along, [others, 7.0, others], "{case}");
    }
}

/// Where a file leaves the normals of a mesh to be computed, those of its targets are computed too: the
/// surface is lit as it stands. Normals the file states stay where a target says nothing of them.
///
/// Red-check: the normals of a target are those of the mesh
/// ```diff
/// src/scene3d/glb/targets.rs
/// -                offset.normal[axis] = moved.normal[axis] - vertex.normal[axis];
/// +                offset.normal[axis] = 0.0;
/// ```
///
/// Red-check: a computed tangent stays where the surface turns
/// ```diff
/// src/scene3d/glb/targets.rs
/// -                offset.tangent[axis] = moved.tangent[axis] - vertex.tangent[axis];
/// +                offset.tangent[axis] = 0.0;
/// ```
#[test]
fn normals_a_file_leaves_out_go_with_its_targets() {
    // The triangle faces `z`. Its target lays it back, into the plane of `x` and `z`.
    let mut file = File::new(r#"{"mesh":0,"weights":[1]}"#);
    let laid = file.push(3, VEC3, &[0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 0.0, -1.0, -1.0]);
    let faces = file.push(3, VEC3, &[0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0]);
    let uvs = file.push(
        3,
        r#""componentType":5126,"type":"VEC2""#,
        &[0.0, 1.0, 0.0, 0.0, 1.0, 0.0],
    );
    for (case, normals, normal, tangent) in [
        ("computed", String::new(), [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]),
        (
            "stated",
            format!(r#""NORMAL":{faces},"#),
            [0.0, 0.0, 1.0],
            // Along `v = 0` the surface runs into its stated normal.
            [1.0, 0.0, 0.0],
        ),
    ] {
        file.mesh = format!(
            r#""primitives":[{{"attributes":{{{normals}"POSITION":0,"TEXCOORD_0":{uvs}}},
            "targets":[{{"POSITION":{laid}}}]}}]"#
        );
        let scene = file.read().expect("the file reads").scene();
        for vertex in vertices(&scene.instances()[0]) {
            assert_near(vertex.normal, normal, case);
            let [x, y, z, _] = vertex.tangent;
            assert_near([x, y, z], tangent, case);
        }
    }
}

/// A file whose targets glTF does not allow is refused: what of it would be shown is not what was made.
///
/// Red-check: an animation may have a weight too few
/// ```diff
/// src/scene3d/glb/animations.rs
/// -    keys(times, weights, targets, interpolation)
/// +    let row = targets.min(weights.len() / times.len());
/// +    keys(times, weights, row, interpolation)
/// ```
#[test]
fn a_target_gltf_does_not_allow_refuses_the_file() {
    let node = r#"{"mesh":0}"#;
    for (case, node, mesh) in [
        ("a weight too few", r#"{"mesh":0,"weights":[1]}"#, ""),
        ("one too many", node, r#","weights":[1,1,1]"#),
        ("a weight that is none", node, r#","weights":[1,"1"]"#),
        ("a weight past an f32", node, r#","weights":[1,1e39]"#),
        ("weights that are no list", node, r#","weights":1"#),
    ] {
        let read = two_targets(node, mesh).read();
        assert_eq!(read.err(), Some(GlbError::MalformedChunk), "{case}");
    }

    let mut file = two_targets(node, "");
    let short = file.push(2, VEC3, &[0.0; 6]);
    let endless = file.push(3, VEC3, &[f32::NAN; 9]);
    let index = file.lay(&[3, 0, 0, 0]);
    let twice = file.lay(&[1, 1, 0, 0]);
    let mut apart = |count: usize, indices: usize| {
        file.state(format!(
            r#"{{"count":3,{VEC3},"sparse":{{"count":{count},
            "indices":{{"bufferView":0,"byteOffset":{indices},"componentType":5121}},
            "values":{{"bufferView":0}}}}}}"#
        ))
    };
    let (past, twice) = (apart(1, index), apart(2, twice));
    for (case, targets) in [
        (
            "fewer offsets than vertices",
            format!(r#"{{"POSITION":{short}}}"#),
        ),
        (
            "an offset that is no number",
            format!(r#"{{"POSITION":{endless}}}"#),
        ),
        ("an accessor of no file", r#"{"POSITION":99}"#.to_owned()),
        (
            "an offset for a vertex past the last",
            format!(r#"{{"POSITION":{past}}}"#),
        ),
        ("two for one vertex", format!(r#"{{"POSITION":{twice}}}"#)),
        ("a target that is none", "7".to_owned()),
    ] {
        file.mesh =
            format!(r#""primitives":[{{"attributes":{{"POSITION":0}},"targets":[{targets}]}}]"#);
        assert!(file.read().is_err(), "{case}");
    }
    file.mesh = r#""primitives":[{"attributes":{"POSITION":0},"targets":[{},{}]},
        {"attributes":{"POSITION":0},"targets":[{}]}]"#
        .to_owned();
    assert!(
        file.read().is_err(),
        "primitives of other counts of targets"
    );

    for (case, count, is_read) in [
        ("a row each", 4, true),
        ("a weight for each key alone", 2, false),
    ] {
        let mut file = two_targets(node, "");
        let times = file.push(2, SCALAR, &[0.0, 1.0]);
        let weights = file.push(count, SCALAR, &vec![0.0; count]);
        let target = r#""node":0,"path":"weights""#;
        file.animate("one", &[(target, times, weights, "")]);
        assert_eq!(file.read().is_ok(), is_read, "{case}");
    }
}

/// A small file cannot ask for more offsets than a detailed face has: its targets may name one accessor, or
/// none, and its nodes one mesh.
///
/// Red-check: the offsets of the instances are not counted
/// ```diff
/// src/scene3d/glb/nodes.rs
/// -                    || self.bent[2] > MAX_MORPH_OFFSETS
/// ```
///
/// Red-check: those of the targets are not
/// ```diff
/// src/scene3d/glb/targets.rs
/// -        self.offsets = left.ok_or(GlbError::InvalidAccessor)?;
/// +        self.offsets = left.unwrap_or(0);
/// ```
#[test]
fn a_file_has_no_more_offsets_than_a_detailed_face() {
    // 4 194 304 offsets in all.
    let read = |targets: usize, nodes: usize| {
        let children: Vec<String> = (1..=nodes).map(|node| node.to_string()).collect();
        let held = vec![r#"{"mesh":0}"#; nodes].join(",");
        let mut file = File::new(&format!(
            r#"{{"children":[{}]}},{held}"#,
            children.join(",")
        ));
        let moved = along_x(&mut file, [1.0; 3]);
        let targets = vec![format!(r#"{{"POSITION":{moved}}}"#); targets].join(",");
        file.mesh =
            format!(r#""primitives":[{{"attributes":{{"POSITION":0}},"targets":[{targets}]}}]"#);
        file.read().err()
    };
    // Three offsets and a target each.
    assert_eq!(read(1_024, 1_024), None);
    assert_eq!(read(1_024, 1_025), Some(GlbError::InvalidAccessor));

    // 1 048 575 vertices, which each target moves, of a mesh no node shows.
    let dense = |targets: usize| {
        let mut file = File::new("{}");
        let still = file.state(format!(r#"{{"count":1048575,{VEC3}}}"#));
        let moved = file.push(1_048_575, VEC3, &vec![1.0; 3 * 1_048_575]);
        let tangents = r#"{"count":1048575,"componentType":5126,"type":"VEC4"}"#;
        let tangents = file.state(tangents.to_owned());
        let targets = vec![format!(r#"{{"POSITION":{moved}}}"#); targets].join(",");
        file.mesh = format!(
            r#""primitives":[{{"attributes":{{"POSITION":{still},"NORMAL":{still},"TANGENT":{tangents}}},
            "targets":[{targets}]}}]"#
        );
        file.read().err()
    };
    assert_eq!(dense(4), Some(GlbError::EmptyScene));
    assert_eq!(dense(5), Some(GlbError::InvalidAccessor));

    // 67 108 864 vertices and indices looked at in all, though no target moves one.
    let looked_at = |targets: usize, attributes: &str, indices: &str| {
        let mut file = File::new(r#"{"mesh":0}"#);
        let many = file.state(format!(r#"{{"count":1048575,{VEC3}}}"#));
        let corners = file.push_bytes(
            1_048_575,
            r#""componentType":5121,"type":"SCALAR""#,
            &vec![0; 1_048_575],
        );
        let tangents = r#"{"count":1048575,"componentType":5126,"type":"VEC4"}"#;
        let tangents = file.state(tangents.to_owned());
        let of = |stated: &str| {
            let stated = stated.replace("many", &many.to_string());
            let stated = stated.replace("corners", &corners.to_string());
            stated.replace("tangents", &tangents.to_string())
        };
        file.mesh = format!(
            r#""primitives":[{{"attributes":{{{}}}{},"targets":[{}]}}]"#,
            of(attributes),
            of(indices),
            vec!["{}"; targets].join(",")
        );
        file.read().err()
    };
    let stated = r#""POSITION":many,"NORMAL":many,"TANGENT":tangents"#;
    assert_eq!(looked_at(64, stated, ""), None);
    assert_eq!(looked_at(65, stated, ""), Some(GlbError::InvalidAccessor));
    let (computed, indices) = (r#""POSITION":0"#, r#","indices":corners"#);
    assert_eq!(looked_at(63, computed, indices), None);
    assert_eq!(
        looked_at(64, computed, indices),
        Some(GlbError::InvalidAccessor)
    );
}

/// A target keeps the vertices it moves and no others, also where the file leaves the tangents to be computed
/// and a normal of the mesh is not one to the last bit.
///
/// Red-check: a vertex a target leaves gets a new normal, and an offset with it
/// ```diff
/// src/scene3d/glb/targets.rs
/// -        normal: if offset.normal == [0.0; 3] {
/// +        normal: if false {
/// ```
#[test]
fn a_target_keeps_the_vertices_it_moves() {
    let mut file = File::new(r#"{"mesh":0}"#);
    // Four triangles apart from each other, their normals aslant. The target moves the first alone.
    let corner = |at: usize| match at % 3 {
        0 => [0.0, 0.0, 0.0],
        1 => [1.0, 0.0, 0.0],
        _ => [0.0, 1.0, 0.0],
    };
    let corners: Vec<[f32; 3]> = (0..12).map(corner).collect();
    let aslant = |at: usize| {
        let [x, y, z] = [1.0 + at as f32, 2.0, 3.0];
        let length = (x * x + y * y + z * z).sqrt();
        [x / length, y / length, z / length]
    };
    let normals: Vec<[f32; 3]> = (0..12).map(aslant).collect();
    let lift = |at: usize| [0.0, 0.0, if at < 3 { corner(at)[0] } else { 0.0 }];
    let lifts: Vec<[f32; 3]> = (0..12).map(lift).collect();
    let positions = file.push(12, VEC3, corners.as_flattened());
    let normals = file.push(12, VEC3, normals.as_flattened());
    let lifts = file.push(12, VEC3, lifts.as_flattened());
    file.mesh = format!(
        r#""primitives":[{{"attributes":{{"POSITION":{positions},"NORMAL":{normals}}},
        "targets":[{{"POSITION":{lifts}}}]}}]"#
    );
    let scene = file.read().expect("the file reads").scene();
    let targets = scene.instances()[0].mesh.morph_targets();
    let moved: Vec<u32> = targets[0].offsets().iter().map(|one| one.vertex).collect();
    assert!(moved.contains(&1), "the corner that is lifted: {moved:?}");
    assert!(moved.iter().all(|&at| at < 3), "{moved:?}");
}
