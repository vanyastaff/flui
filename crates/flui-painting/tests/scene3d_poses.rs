//! What a model shows between two of its poses.

use std::{f64::consts::FRAC_1_SQRT_2, time::Duration};

use flui_foundation::{geometry::Matrix4, testing::heap::HeapCounts};
use flui_painting::scene3d::{Model3d, ModelPose3d};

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
/// -                translation: mix(from.translation, to.translation, share),
/// +                translation: from.translation,
/// ```
///
/// Red-check: a node does not turn
/// ```diff
/// src/scene3d/model.rs
/// -                rotation: from.rotation.slerp(to.rotation, share),
/// +                rotation: from.rotation,
/// ```
///
/// Red-check: a node keeps its size
/// ```diff
/// src/scene3d/model.rs
/// -                scale: mix(from.scale, to.scale, share),
/// +                scale: from.scale,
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
    let shown = |from: &ModelPose3d, to: &ModelPose3d, share: f64| {
        let pose = from.toward(to, share).expect("poses of one model");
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
    let halfway = far.toward(&rest, 0.5).expect("poses of one model");
    let expected = at(2.0) * turn(-45.0);
    assert_near(&shown(&halfway, &turned, 0.5), &expected, "cut short");
}

/// A share past either end stays at the end, as the overshoot of a spring asks for, and one that is not a
/// number is the start.
///
/// Red-check: a share goes past the end
/// ```diff
/// src/scene3d/model/pose.rs
/// -        let share = if share > 0.0 { share.min(1.0) } else { 0.0 };
/// +        let share = if share > 0.0 { share } else { 0.0 };
/// ```
///
/// Red-check: a share is taken as it is
/// ```diff
/// src/scene3d/model/pose.rs
/// -        let share = if share > 0.0 { share.min(1.0) } else { 0.0 };
/// +        let share = share.min(1.0);
/// ```
#[test]
fn a_share_past_an_end_stays_at_it() {
    let model = posed(
        File::new(r#"{"mesh":0,"translation":[1,0,0]}"#),
        &[("far", of(0, "translation"), VEC3, &[3.0, 0.0, 0.0])],
    );
    let (rest, far) = (model.pose(), pose(&model, "far"));
    for (share, expected) in [
        (0.0, 1.0),
        (1.0, 3.0),
        (-0.5, 1.0),
        (1.5, 3.0),
        (f64::NEG_INFINITY, 1.0),
        (f64::INFINITY, 3.0),
        (f64::NAN, 1.0),
    ] {
        let scene = rest.toward(&far, share).expect("one model").scene();
        assert_eq!(place(&scene, 0), [expected, 0.0, 0.0], "{share}");
    }
}

/// The weights of the morph targets go with the nodes, each its own way.
///
/// Red-check: a mesh keeps the shape of the first pose
/// ```diff
/// src/scene3d/model/pose.rs
/// -                        let [weight] = mix([f64::from(*from)], [f64::from(*to)], share);
/// +                        let [weight] = mix([f64::from(*from)], [f64::from(*to)], 0.0);
/// ```
#[test]
fn a_shape_goes_between_two_poses() {
    let file = two_targets(r#"{"mesh":0,"weights":[1,0]}"#, "");
    let model = posed(file, &[("open", of(0, "weights"), SCALAR, &[0.0, 1.0])]);
    let open = pose(&model, "open");
    let quarter = model.pose().toward(&open, 0.25).expect("one model");
    // The targets take the vertex 1 and 10 along `x`.
    assert_eq!(drawn(&quarter.scene())[0], 0.75 + 2.5);
}

/// A node mirrored in both poses is mirrored all the way between them: what is mixed is its size, and not a
/// size read back from a matrix, which has lost the axis that was mirrored.
///
/// Red-check: a size loses its sign
/// ```diff
/// src/scene3d/model.rs
/// -                scale: mix(from.scale, to.scale, share),
/// +                scale: mix(from.scale.map(f64::abs), to.scale.map(f64::abs), share),
/// ```
#[test]
fn a_mirrored_node_stays_mirrored_between_two_poses() {
    let model = posed(
        File::new(r#"{"mesh":0,"scale":[-1,1,1]}"#),
        &[("grown", of(0, "scale"), VEC3, &[-3.0, 1.0, 1.0])],
    );
    let half = model.pose().toward(&pose(&model, "grown"), 0.5);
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
/// -        if !Arc::ptr_eq(&self.model, &other.model) {
/// +        if false {
/// ```
#[test]
fn poses_of_two_models_do_not_mix() {
    let file = File::new(r#"{"mesh":0,"translation":[1,0,0]}"#);
    let read = || file.read().expect("the model reads");
    let (one, another) = (read(), read());
    let kept = one.pose();
    assert!(kept.toward(&another.pose(), 0.5).is_none());
    let clone = one.clone();
    drop(one);
    let mixed = kept.toward(&clone.pose(), 0.5).expect("one model");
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
        let (counts, mixed) = HeapCounts::during(|| rest.toward(&far, 0.5));
        assert_eq!(mixed.expect("one model").scene().instances().len(), children);
        assert_eq!(counts.allocations, 1, "{children} nodes");
    }
}
