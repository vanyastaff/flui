//! What a model shows between two of its poses.

use std::{
    f64::consts::{FRAC_1_SQRT_2, FRAC_PI_4},
    time::Duration,
};

use flui_foundation::{geometry::Matrix4, testing::heap::HeapCounts};
use flui_painting::scene3d::{Model3d, ModelPart3d, ModelPose3d};

use crate::{
    scene3d_animations::{File, SCALAR, VEC3, VEC4, assert_near, place},
    scene3d_morph_targets::{drawn, two_targets},
};

/// The pose at the start of the animation `name`.
fn pose(model: &Model3d, name: &str) -> ModelPose3d {
    let animation = model.animation(name).expect("an animation of the file");
    animation.pose_at(Duration::ZERO)
}

/// The target of a channel that moves `path` of `node`.
fn of(node: usize, path: &str) -> String {
    format!(r#""node":{node},"path":"{path}""#)
}

/// A file of `nodes` with animations of one key each, `(name, target, type, numbers)`.
fn posed(mut file: File, poses: &[(&str, String, &str, &[f32])]) -> Model3d {
    let times = file.push(1, SCALAR, &[0.0]);
    for (name, target, kind, numbers) in poses {
        let count = if *kind == SCALAR { numbers.len() } else { 1 };
        let values = file.push(count, kind, numbers);
        file.animate(name, &[(target, times, values, "")]);
    }
    file.read().expect("the model reads")
}

/// A node between two poses goes straight in its place and its size and along the shorter arc in its turn,
/// in the space of the node that holds it. What one of the poses leaves at rest goes from its rest.
///
/// `far` moves the node that holds the triangle and `turned` turns the triangle about `z`, by 270 degrees
/// one way, which is 90 the other. Half way the triangle has turned by 45 of them.
///
/// Red-check: a node keeps the place of the first pose
/// ```diff
/// src/scene3d/model.rs
/// -                translation: mix(a.translation, b.translation, t),
/// +                translation: a.translation,
/// ```
///
/// Red-check: a node does not turn
/// ```diff
/// src/scene3d/model.rs
/// -                rotation: a.rotation.slerp(b.rotation, t),
/// +                rotation: a.rotation,
/// ```
///
/// Red-check: a node keeps its size
/// ```diff
/// src/scene3d/model.rs
/// -                scale: mix(a.scale, b.scale, t),
/// +                scale: a.scale,
/// ```
#[test]
fn a_node_goes_between_two_poses() {
    let nodes = r#"{"children":[1]},{"mesh":0,"translation":[0,2,0]}"#;
    let half = FRAC_1_SQRT_2 as f32;
    let model = posed(
        File::new(nodes),
        &[
            ("far", of(0, "translation"), VEC3, &[8.0, 0.0, 0.0]),
            ("turned", of(1, "rotation"), VEC4, &[0.0, 0.0, half, -half]),
            ("grown", of(1, "scale"), VEC3, &[5.0, 1.0, 1.0]),
        ],
    );
    let shown = |a: &ModelPose3d, b: &ModelPose3d, t: f64| {
        let pose = ModelPose3d::lerp(a, b, t).expect("poses of one model");
        pose.scene().instances()[0].transform
    };
    let (rest, far) = (model.pose(), pose(&model, "far"));
    let (turned, grown) = (pose(&model, "turned"), pose(&model, "grown"));
    let at = |x: f64| Matrix4::translation(x, 2.0, 0.0);
    let turn = |degrees: f64| Matrix4::rotation_z(degrees.to_radians());

    assert_near(&shown(&rest, &far, 0.25), &at(2.0), "in from rest");
    assert_near(&shown(&far, &rest, 0.25), &at(6.0), "out to rest");
    let expected = at(4.0) * turn(-45.0);
    assert_near(&shown(&far, &turned, 0.5), &expected, "two animations");
    let expected = at(0.0) * turn(-60.0) * Matrix4::scaling(7.0 / 3.0, 1.0, 1.0);
    assert_near(&shown(&turned, &grown, 1.0 / 3.0), &expected, "turn, size");
    // A mix is a pose, so a third one takes over from the middle of a fade.
    let halfway = ModelPose3d::lerp(&far, &rest, 0.5).expect("poses of one model");
    let expected = at(2.0) * turn(-45.0);
    assert_near(&shown(&halfway, &turned, 0.5), &expected, "cut short");
}

/// A mix is of nodes in the ones that hold them: under a node that turns by a quarter, one that stands two
/// away goes round it two away. Half way between its two places in the world it would be 1.4 away.
///
/// Red-check: a node does not turn
/// ```diff
/// src/scene3d/model.rs
/// -                rotation: a.rotation.slerp(b.rotation, t),
/// +                rotation: a.rotation,
/// ```
#[test]
fn a_node_keeps_its_distance_from_one_that_turns() {
    let half = FRAC_1_SQRT_2 as f32;
    let model = posed(
        File::new(r#"{"children":[1]},{"mesh":0,"translation":[2,0,0]}"#),
        &[("turned", of(0, "rotation"), VEC4, &[0.0, 0.0, half, half])],
    );
    let mixed = ModelPose3d::lerp(&model.pose(), &pose(&model, "turned"), 0.5);
    let scene = mixed.expect("one model").scene();
    let expected = Matrix4::rotation_z(FRAC_PI_4) * Matrix4::translation(2.0, 0.0, 0.0);
    assert_near(&scene.instances()[0].transform, &expected, "half way");
}

/// A mix goes on past either end, as a spring that overshoots asks for, and is at each end what stands there.
/// There is none at a `t` that is not finite.
///
/// Red-check: a mix at no number is one
/// ```diff
/// src/scene3d/model/pose.rs
/// -        if !t.is_finite() || !Arc::ptr_eq(&a.model, &b.model) {
/// +        if !Arc::ptr_eq(&a.model, &b.model) {
/// ```
#[test]
fn a_mix_goes_on_past_its_ends() {
    let model = posed(
        File::new(r#"{"mesh":0,"translation":[1,0,0]}"#),
        &[("far", of(0, "translation"), VEC3, &[3.0, 0.0, 0.0])],
    );
    let (rest, far) = (model.pose(), pose(&model, "far"));
    for (t, expected) in [(0.0, 1.0), (1.0, 3.0), (-0.5, 0.0), (1.5, 4.0)] {
        let scene = ModelPose3d::lerp(&rest, &far, t)
            .expect("one model")
            .scene();
        assert_eq!(place(&scene, 0), [expected, 0.0, 0.0], "{t}");
    }
    for t in [f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
        assert!(ModelPose3d::lerp(&rest, &far, t).is_none(), "{t}");
    }
}

/// The weights of the morph targets go with the nodes, each its own way.
///
/// Red-check: a mesh keeps the shape of the first pose
/// ```diff
/// src/scene3d/model/pose.rs
/// -                        let [weight] = mix([f64::from(*a)], [f64::from(*b)], t);
/// +                        let [weight] = mix([f64::from(*a)], [f64::from(*b)], 0.0);
/// ```
#[test]
fn a_shape_goes_between_two_poses() {
    let file = two_targets(r#"{"mesh":0,"weights":[1,0]}"#, "");
    let model = posed(file, &[("open", of(0, "weights"), SCALAR, &[0.0, 1.0])]);
    let open = pose(&model, "open");
    let quarter = ModelPose3d::lerp(&model.pose(), &open, 0.25).expect("one model");
    // The targets take the vertex 1 and 10 along `x`.
    assert_eq!(drawn(&quarter.scene())[0], 0.75 + 2.5);
}

/// A node mirrored in both poses is mirrored all the way between them: what is mixed is its size, and not a
/// size read back from a matrix, which has lost the axis that was mirrored.
///
/// Red-check: a size loses its sign
/// ```diff
/// src/scene3d/model.rs
/// -                scale: mix(a.scale, b.scale, t),
/// +                scale: mix(a.scale.map(f64::abs), b.scale.map(f64::abs), t),
/// ```
#[test]
fn a_mirrored_node_stays_mirrored_between_two_poses() {
    let model = posed(
        File::new(r#"{"mesh":0,"scale":[-1,1,1]}"#),
        &[("grown", of(0, "scale"), VEC3, &[-3.0, 1.0, 1.0])],
    );
    let half = ModelPose3d::lerp(&model.pose(), &pose(&model, "grown"), 0.5);
    let scene = half.expect("one model").scene();
    let expected = Matrix4::scaling(-2.0, 1.0, 1.0);
    assert_near(&scene.instances()[0].transform, &expected, "half way");
}

/// A pose of another model does not mix, even of the same file read again. One of a clone does, and a pose
/// outlives the model it was asked of.
///
/// Red-check: every two poses mix
/// ```diff
/// src/scene3d/model/pose.rs
/// -        if !t.is_finite() || !Arc::ptr_eq(&a.model, &b.model) {
/// +        if !t.is_finite() {
/// ```
#[test]
fn poses_of_two_models_do_not_mix() {
    let file = File::new(r#"{"mesh":0,"translation":[1,0,0]}"#);
    let read = || file.read().expect("the model reads");
    let (one, another) = (read(), read());
    let kept = one.pose();
    assert!(ModelPose3d::lerp(&kept, &another.pose(), 0.5).is_none());
    let clone = one.clone();
    drop(one);
    let mixed = ModelPose3d::lerp(&kept, &clone.pose(), 0.5).expect("one model");
    drop((kept, clone));
    assert_eq!(place(&mixed.scene(), 0), [1.0, 0.0, 0.0]);
}

/// Mixing two poses costs their lists: one allocation for a thousand nodes as for one.
#[test]
fn a_mix_allocates_once_for_any_number_of_nodes() {
    for children in [1_usize, 1_000] {
        let list: Vec<String> = (1..=children).map(|at| at.to_string()).collect();
        let nodes = r#",{"mesh":0}"#.repeat(children);
        let file = File::new(&format!(r#"{{"children":[{}]}}{nodes}"#, list.join(",")));
        let far = ("far", of(1, "translation"), VEC3, &[8.0, 0.0, 0.0][..]);
        let model = posed(file, &[far]);
        let (rest, far) = (model.pose(), pose(&model, "far"));
        let (counts, mixed) = HeapCounts::during(|| ModelPose3d::lerp(&rest, &far, 0.5));
        assert_eq!(
            mixed.expect("one model").scene().instances().len(),
            children
        );
        assert_eq!(counts.allocations, 1, "{children} nodes");
    }
}

/// A part of a model goes by another pose with every node it holds, and the rest stays in the first pose:
/// the nodes before the part and those after it.
///
/// `body` holds `arm`, which holds `hand`, and `leg`.
///
/// Red-check: a part is one node
/// ```diff
/// src/scene3d/model/part.rs
/// -        self.root..self.root().end
/// +        self.root..self.root + 1
/// ```
///
/// Red-check: a part goes on to the end of the model
/// ```diff
/// src/scene3d/model/part.rs
/// -        self.root..self.root().end
/// +        self.root..self.model.nodes.len()
/// ```
#[test]
fn a_part_of_a_model_goes_by_another_pose() {
    let nodes = r#"{"name":"body","children":[1,3],"mesh":0},{"name":"arm","children":[2],"mesh":0},
        {"name":"hand","mesh":0},{"name":"leg","mesh":0}"#;
    let mut file = File::new(nodes);
    let times = file.push(1, SCALAR, &[0.0]);
    let up = file.push(1, VEC3, &[0.0, 4.0, 0.0]);
    let aside = file.push(1, VEC3, &[1.0, 0.0, 0.0]);
    let every = |values| (0..4).map(move |node| (of(node, "translation"), values));
    for (name, values) in [("wave", up), ("walk", aside)] {
        let targets: Vec<_> = every(values).collect();
        let channels: Vec<_> = (targets.iter())
            .map(|(target, values)| (target.as_str(), times, *values, ""))
            .collect();
        file.animate(name, &channels);
    }
    let model = file.read().expect("the model reads");
    let (walk, wave) = (pose(&model, "walk"), pose(&model, "wave"));
    let names: Vec<_> = model.parts().map(|part| part.name()).collect();
    assert_eq!(names, ["body", "arm", "hand", "leg"].map(Some));
    let places = |pose: &ModelPose3d| {
        let scene = pose.scene();
        [0, 1, 2, 3].map(|at| place(&scene, at))
    };
    let mixed = |part: Option<ModelPart3d<'_>>, t| {
        let part = part.expect("a part of the model");
        places(&ModelPose3d::lerp_part(&walk, &wave, part, t).expect("one model"))
    };

    let (body, leg) = ([1.0, 0.0, 0.0], [2.0, 0.0, 0.0]);
    let arm = |arm, hand| [body, arm, hand, leg];
    assert_eq!(
        mixed(model.part("arm"), 1.0),
        arm([1.0, 4.0, 0.0], [1.0, 8.0, 0.0]),
        "the arm with its hand"
    );
    assert_eq!(
        mixed(model.part("arm"), 0.25),
        arm([1.75, 1.0, 0.0], [2.5, 2.0, 0.0]),
        "a quarter of the way"
    );
    assert_eq!(
        mixed(model.part("hand"), 1.0),
        arm([2.0, 0.0, 0.0], [2.0, 4.0, 0.0]),
        "the hand alone"
    );
    assert!(model.part("foot").is_none());
    assert!(
        ModelPose3d::lerp_part(&walk, &wave, model.part("arm").expect("an arm"), f64::NAN)
            .is_none()
    );
}

/// The shape of a mesh goes with the part that holds it, by itself or through another node, and the meshes
/// before the part and after it keep theirs.
///
/// Red-check: every shape after the part goes with it
/// ```diff
/// src/scene3d/model/pose.rs
/// -            if nodes.contains(node) {
/// +            if *node >= nodes.start {
/// ```
///
/// Red-check: the shape goes with the first node of the part alone
/// ```diff
/// src/scene3d/model/pose.rs
/// -            if nodes.contains(node) {
/// +            if *node == nodes.start {
/// ```
#[test]
fn a_shape_goes_with_the_part_that_holds_it() {
    let nodes =
        r#"{"children":[1,2,4]},{"mesh":0},{"name":"head","children":[3]},{"mesh":0},{"mesh":0}"#;
    let mut file = two_targets(nodes, "");
    let times = file.push(1, SCALAR, &[0.0]);
    let shown = file.push(2, SCALAR, &[1.0, 0.5]);
    let targets = [1, 3, 4].map(|node| of(node, "weights"));
    file.animate(
        "all",
        &targets
            .each_ref()
            .map(|target| (target.as_str(), times, shown, "")),
    );
    let model = file.read().expect("the model reads");
    let head = model.part("head").expect("a node of the file");
    let mixed = ModelPose3d::lerp_part(&model.pose(), &pose(&model, "all"), head, 0.5);
    let scene = mixed.expect("one model").scene();
    // The mesh is of two primitives, and the first has the targets.
    let weights = [0, 2, 4].map(|at| {
        let weights = scene.instances()[at].weights.as_ref();
        weights.expect("a mesh with targets").weights().to_vec()
    });
    assert_eq!(weights, [vec![0.0, 0.0], vec![0.5, 0.25], vec![0.0, 0.0]]);
}

/// Of two parts with one name, each is found in the part that holds it, and nowhere else.
///
/// Red-check: a part is looked for to the end of the model
/// ```diff
/// src/scene3d/model/part.rs
/// -        (self.root + 1..self.root().end).map(move |root| Self { model, root })
/// +        (self.root + 1..model.nodes.len()).map(move |root| Self { model, root })
/// ```
#[test]
fn a_part_is_found_in_the_one_that_holds_it() {
    let nodes = r#"{"name":"body","children":[1,2,4]},{"name":"head"},{"name":"left","children":[3]},
        {"name":"hand","mesh":0},{"name":"right","children":[5]},{"name":"hand","mesh":0}"#;
    let mut file = File::new(nodes);
    let times = file.push(1, SCALAR, &[0.0]);
    let up = file.push(1, VEC3, &[0.0, 4.0, 0.0]);
    let targets = [3, 5].map(|node| of(node, "translation"));
    let channels = targets
        .each_ref()
        .map(|target| (target.as_str(), times, up, ""));
    file.animate("up", &channels);
    let model = file.read().expect("the model reads");
    let raised = |hand: Option<ModelPart3d<'_>>| {
        let hand = hand.expect("a hand");
        let mixed = ModelPose3d::lerp_part(&model.pose(), &pose(&model, "up"), hand, 1.0);
        let scene = mixed.expect("one model").scene();
        [0, 1].map(|at| place(&scene, at)[1])
    };
    let inside = |of: &str| model.part(of).expect("a node of the file").part("hand");

    assert_eq!(raised(model.part("hand")), [4.0, 0.0]);
    assert_eq!(raised(inside("left")), [4.0, 0.0]);
    assert_eq!(raised(inside("right")), [0.0, 4.0]);
    assert!(inside("head").is_none() && inside("hand").is_none());
}

/// A part of one model is none of another's pose.
///
/// Red-check: a part is taken by its number
/// ```diff
/// src/scene3d/model/pose.rs
/// -        if !Arc::ptr_eq(&a.model, part.model) {
/// +        if false && !Arc::ptr_eq(&a.model, part.model) {
/// ```
#[test]
fn a_part_of_another_model_does_not_mix() {
    let read = || posed(File::new(r#"{"name":"arm","mesh":0}"#), &[]);
    let (model, other) = (read(), read());
    let part = |of: &Model3d| {
        let part = of.part("arm").expect("a node of the file");
        ModelPose3d::lerp_part(&model.pose(), &model.pose(), part, 0.5).is_some()
    };
    assert!(part(&model) && part(&model.clone()));
    assert!(!part(&other));
}
