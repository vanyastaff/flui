//! What a model shows at a moment of an animation of its file.

use std::time::Duration;

use flui_foundation::{geometry::Matrix4, testing::heap::HeapCounts};
use flui_painting::scene3d::{Animation3d, GlbError, Model3d, PunctualLight3d, Scene3d};

use crate::scene3d_contract::build_glb;

/// A file of one mesh, a triangle, with the nodes, lights and animations a test gives it.
pub(crate) struct File {
    /// What mesh 0 states.
    pub(crate) mesh: String,
    nodes: String,
    animations: Vec<String>,
    binary: Vec<u8>,
    accessors: Vec<String>,
}

/// The type of an accessor of floats.
pub(crate) const SCALAR: &str = r#""componentType":5126,"type":"SCALAR""#;
pub(crate) const VEC3: &str = r#""componentType":5126,"type":"VEC3""#;
pub(crate) const VEC4: &str = r#""componentType":5126,"type":"VEC4""#;

impl File {
    /// `nodes` hold mesh 0, a triangle.
    pub(crate) fn new(nodes: &str) -> Self {
        let mut file = Self {
            mesh: r#""primitives":[{"attributes":{"POSITION":0}}]"#.to_owned(),
            nodes: nodes.to_owned(),
            animations: Vec::new(),
            binary: Vec::new(),
            accessors: Vec::new(),
        };
        file.push(3, VEC3, &[-1.0, -1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0]);
        file
    }

    /// Adds an accessor of `count` elements over `numbers`, and answers its index.
    pub(crate) fn push(&mut self, count: usize, kind: &str, numbers: &[f32]) -> usize {
        let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
        self.push_bytes(count, kind, &bytes)
    }

    pub(crate) fn push_bytes(&mut self, count: usize, kind: &str, bytes: &[u8]) -> usize {
        let offset = self.lay(bytes);
        self.state(format!(
            r#"{{"bufferView":0,"byteOffset":{offset},"count":{count},{kind}}}"#
        ))
    }

    /// Adds `bytes` to the one view of the file, and answers where in it they start.
    pub(crate) fn lay(&mut self, bytes: &[u8]) -> usize {
        let offset = self.binary.len();
        self.binary.extend_from_slice(bytes);
        self.binary.resize(self.binary.len().next_multiple_of(4), 0);
        offset
    }

    /// Adds the accessor `stated`, and answers its index.
    pub(crate) fn state(&mut self, stated: String) -> usize {
        self.accessors.push(stated);
        self.accessors.len() - 1
    }

    /// Adds an animation called `name` of `channels`, each a target, the times and the values of its
    /// keys as accessors, and an interpolation.
    pub(crate) fn animate(&mut self, name: &str, channels: &[(&str, usize, usize, &str)]) {
        let samplers = channels.iter().map(|(_, input, output, interpolation)| {
            format!(r#"{{"input":{input},"output":{output}{interpolation}}}"#)
        });
        let samplers: Vec<String> = samplers.collect();
        let channels = channels.iter().enumerate();
        let channels = channels
            .map(|(at, (target, ..))| format!(r#"{{"sampler":{at},"target":{{{target}}}}}"#));
        let channels: Vec<String> = channels.collect();
        self.animations.push(format!(
            r#"{{"name":"{name}","samplers":[{}],"channels":[{}]}}"#,
            samplers.join(","),
            channels.join(",")
        ));
    }

    fn bytes(&self) -> Vec<u8> {
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{}],
            "extensions":{{"KHR_lights_punctual":{{"lights":[{{"type":"point"}},{{"type":"directional"}}]}}}},
            "meshes":[{{{}}}],"animations":[{}],
            "buffers":[{{"byteLength":{length}}}],"bufferViews":[{{"buffer":0,"byteLength":{length}}}],
            "accessors":[{}]}}"#,
            self.nodes,
            self.mesh,
            self.animations.join(","),
            self.accessors.join(","),
            length = self.binary.len(),
        );
        build_glb(&json, &self.binary)
    }

    pub(crate) fn read(&self) -> Result<Model3d, GlbError> {
        Model3d::from_glb_bytes(&self.bytes())
    }
}

pub(crate) fn after(animation: Animation3d<'_>, seconds: f64) -> Scene3d {
    animation.scene_at(Duration::from_secs_f64(seconds))
}

pub(crate) fn place(scene: &Scene3d, instance: usize) -> [f64; 3] {
    let m = scene.instances()[instance].transform.m;
    [m[12], m[13], m[14]]
}

#[track_caller]
pub(crate) fn assert_near(is: &Matrix4, expected: &Matrix4, case: &str) {
    let apart = is.m.iter().zip(expected.m).map(|(a, b)| (a - b).abs());
    assert!(
        apart.fold(0.0, f64::max) < 1e-5,
        "{case}: {is:?} is not {expected:?}"
    );
}

/// A value holds, goes straight or goes along its curve between two keys, as the file says. It is that
/// of the first key before it and of the last after it.
///
/// The keys are 0, 4 and 10 at one, three and four seconds. The curve leaves each at 1 a second and
/// arrives at each at -1: half way from the first to the second it is at `2 + (1 + 1) * 2 / 8`.
///
/// Red-check: a step goes to the nearest key
/// ```diff
/// src/scene3d/model/animation.rs
/// -        if next == self.times.len() || self.interpolation == Interpolation::Step {
/// +        if next == self.times.len() {
/// ```
///
/// Red-check: the tangents of a curve are taken for the whole segment
/// ```diff
/// src/scene3d/model/animation.rs
/// -            (cube - 2.0 * square + part) * length,
/// +            (cube - 2.0 * square + part),
/// ```
///
/// Red-check: a curve is read through its tangents
/// ```diff
/// src/scene3d/model/animation.rs
/// -            Interpolation::CubicSpline => self.vector(key * 3 + 1, column),
/// +            Interpolation::CubicSpline => self.vector(key * 3, column),
/// ```
#[test]
fn a_property_goes_from_key_to_key_as_its_file_says() {
    let mut file = File::new(r#"{"mesh":0,"translation":[7,8,9]}"#);
    let times = file.push(3, SCALAR, &[1.0, 3.0, 4.0]);
    let values = [0.0, 4.0, 10.0].map(|x: f32| [x, 0.0, 0.0]);
    let straight = file.push(3, VEC3, values.as_flattened());
    let curve = values.map(|value| [[-1.0, 0.0, 0.0], value, [1.0, 0.0, 0.0]]);
    let curve = file.push(9, VEC3, curve.as_flattened().as_flattened());
    let target = r#""node":0,"path":"translation""#;
    let ways = [
        ("LINEAR", straight, [0.0, 0.0, 2.0, 4.0, 7.0, 10.0, 10.0]),
        ("STEP", straight, [0.0, 0.0, 0.0, 4.0, 4.0, 10.0, 10.0]),
        ("CUBICSPLINE", curve, [0.0, 0.0, 2.5, 4.0, 7.25, 10.0, 10.0]),
    ];
    for (way, values, _) in ways {
        let way_stated = format!(r#","interpolation":"{way}""#);
        file.animate(way, &[(target, times, values, &way_stated)]);
    }
    file.animate("unstated", &[(target, times, straight, "")]);
    let model = file.read().expect("the model reads");
    let unstated = ("unstated", straight, ways[0].2);
    for (way, _, expected) in ways.into_iter().chain([unstated]) {
        let animation = model.animation(way).expect("an animation of the file");
        assert_eq!(animation.duration(), Duration::from_secs(4), "{way}");
        let read =
            [0.0, 1.0, 2.0, 3.0, 3.5, 4.0, 9.0].map(|time| place(&after(animation, time), 0));
        assert_eq!(read, expected.map(|x| [x, 0.0, 0.0]), "{way}");
    }
    assert_eq!(place(&model.scene(), 0), [7.0, 8.0, 9.0], "at rest");
}

/// A curve of rotations stays a rotation between its keys, where its numbers grow shorter; where they pass
/// through nothing the node keeps the rotation it has at rest.
#[test]
fn a_curve_of_rotations_is_a_rotation_all_along() {
    let half = 0.5_f32.sqrt();
    let mut file = File::new(r#"{"mesh":0,"rotation":[1,0,0,0]}"#);
    let times = file.push(2, SCALAR, &[0.0, 1.0]);
    let still = [0.0_f32; 4];
    for (name, to) in [
        ("quarter", [0.0, 0.0, half, half]),
        ("back", [0.0, 0.0, 0.0, -1.0]),
    ] {
        let keys = [still, [0.0, 0.0, 0.0, 1.0], still, still, to, still].concat();
        let values = file.push(6, VEC4, &keys);
        let channel = (r#""node":0,"path":"rotation""#, times, values);
        file.animate(
            name,
            &[(
                channel.0,
                channel.1,
                channel.2,
                r#","interpolation":"CUBICSPLINE""#,
            )],
        );
    }
    let model = file.read().expect("the model reads");
    let halfway = |name| after(model.animation(name).expect("named"), 0.5).instances()[0].transform;
    let eighth = Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
    assert_near(&halfway("quarter"), &eighth, "half way to a quarter");
    let at_rest = Matrix4::rotation_x(std::f64::consts::PI);
    assert_near(&halfway("back"), &at_rest, "through nothing");
}

/// A rotation goes along the shorter arc at one speed, whichever of its two quaternions a key states and
/// whatever numbers it is written in.
///
/// Red-check: the parts of a rotation go straight
/// ```diff
/// src/scene3d/model/animation.rs
/// -                        (Some(from), Some(to)) => from.slerp(to, part).parts(),
/// +                        (Some(from), Some(to)) => mix(from.parts(), to.parts(), part),
/// ```
///
/// Red-check: a signed byte is read as an unsigned one
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -            BYTE => (1, |part| f32::from(part[0].cast_signed()), 127.0),
/// +            BYTE => (1, |part| f32::from(part[0]), 127.0),
/// ```
#[test]
fn a_rotation_turns_along_the_shorter_arc() {
    let turn = |degrees: f64| {
        let (sin, cos) = (degrees / 2.0).to_radians().sin_cos();
        [0.0, 0.0, sin as f32, cos as f32]
    };
    let there = turn(160.0);
    let mut file = File::new(r#"{"mesh":0}"#);
    let times = file.push(2, SCALAR, &[0.0, 4.0]);
    let floats = [turn(0.0), there.map(|part| -part)].concat();
    let signed = |scale: f32| floats.iter().map(move |part| (part * scale).round());
    let bytes: Vec<u8> = signed(127.0)
        .map(|part| (part as i8).cast_unsigned())
        .collect();
    let shorts: Vec<u8> = signed(32_767.0)
        .flat_map(|part| (part as i16).to_le_bytes())
        .collect();
    let positive = [turn(0.0), there].concat();
    let unsigned = |scale: f32| positive.iter().map(move |part| (part * scale).round());
    let wide: Vec<u8> = unsigned(65_535.0)
        .flat_map(|part| (part as u16).to_le_bytes())
        .collect();
    let narrow: Vec<u8> = unsigned(255.0).map(|part| part as u8).collect();
    let kind =
        |component: u32| format!(r#""componentType":{component},"normalized":true,"type":"VEC4""#);
    let written = [
        ("floats", file.push(2, VEC4, &floats), 1e-3),
        ("bytes", file.push_bytes(2, &kind(5120), &bytes), 1.0),
        ("shorts", file.push_bytes(2, &kind(5122), &shorts), 1e-2),
        (
            "unsigned shorts",
            file.push_bytes(2, &kind(5123), &wide),
            1e-2,
        ),
        (
            "unsigned bytes",
            file.push_bytes(2, &kind(5121), &narrow),
            0.5,
        ),
    ];
    for (name, values, _) in written {
        file.animate(
            name,
            &[(r#""node":0,"path":"rotation""#, times, values, "")],
        );
    }
    let model = file.read().expect("the model reads");
    for (name, _, tolerance) in written {
        let animation = model.animation(name).expect("an animation of the file");
        for (time, expected) in [(0.0, 0.0), (1.0, 40.0), (3.0, 120.0), (4.0, 160.0)] {
            let m = after(animation, time).instances()[0].transform.m;
            let angle = m[1].atan2(m[0]).to_degrees();
            assert!(
                (angle - expected).abs() < tolerance,
                "{name}, {time}: {angle}"
            );
        }
    }
}

/// Animations are of nodes: what a node holds, the nodes under it and its light all go with it, and what
/// no channel names is at rest. Two animations of a file are apart.
///
/// Red-check: a node does not follow the one that holds it
/// ```diff
/// src/scene3d/model.rs
/// -            Some(parent) => transforms[parent] * local,
/// +            Some(_) => local,
/// ```
#[test]
fn what_a_node_holds_goes_with_it() {
    let light = |at: usize| format!(r#""extensions":{{"KHR_lights_punctual":{{"light":{at}}}}}"#);
    let mut file = File::new(&format!(
        r#"{{"children":[2,1]}},{{"mesh":0,"translation":[0,1,0]}},
        {{"mesh":0,"scale":[2,2,2],"children":[3]}},{{"mesh":0,"translation":[1,0,0],{}}}"#,
        light(0)
    ));
    let times = file.push(2, SCALAR, &[0.0, 1.0]);
    let up = file.push(2, VEC3, &[0.0, 0.0, 0.0, 0.0, 8.0, 0.0]);
    let grown = file.push(2, VEC3, &[2.0, 2.0, 2.0, 6.0, 6.0, 6.0]);
    let of = |node: usize, path: &str| format!(r#""node":{node},"path":"{path}""#);
    file.animate(
        "both",
        &[
            (&of(2, "scale"), times, grown, ""),
            (&of(0, "translation"), times, up, ""),
        ],
    );
    file.animate("rise", &[(&of(0, "translation"), times, up, "")]);
    let model = file.read().expect("the model reads");
    let names: Vec<_> = model.animations().map(|one| one.name()).collect();
    assert_eq!(names, [Some("both"), Some("rise")]);

    // The instances stand in the order the nodes are walked: 2, 3 under it, then 1.
    let of_scene = |scene: &Scene3d| {
        let lit = match scene.punctual_lights() {
            [PunctualLight3d::Point(light)] => light.position,
            other => panic!("one point light, not {other:?}"),
        };
        ([0, 1, 2].map(|at| place(scene, at)), lit)
    };
    let rest = (
        [[0.0; 3], [2.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        [2.0, 0.0, 0.0],
    );
    assert_eq!(of_scene(&model.scene()), rest);
    let file_scene = Scene3d::from_glb_bytes(&file.bytes()).expect("the model reads");
    assert_eq!(file_scene, model.scene());

    let half = |name| after(model.animation(name).expect("named"), 0.5);
    assert_eq!(
        of_scene(&half("both")),
        (
            [[0.0, 4.0, 0.0], [4.0, 4.0, 0.0], [0.0, 5.0, 0.0]],
            [4.0, 4.0, 0.0]
        )
    );
    assert_eq!(
        of_scene(&half("rise")),
        (
            [[0.0, 4.0, 0.0], [2.0, 4.0, 0.0], [0.0, 5.0, 0.0]],
            [2.0, 4.0, 0.0]
        )
    );
}

/// An instance carried past the numbers of a shader is drawn by nothing and keeps its number, so what an
/// application says of another by its index still holds. A light so far away, or left without a direction,
/// shines on nothing: the
/// scene is dark, not lit by the light of a scene without any.
///
/// Red-check: a scene keeps the transform no shader can read
/// ```diff
/// src/scene3d/model.rs
/// -                    is_drawable(&transforms[node]).then_some((transforms[node], None))
/// +                    Some((transforms[node], None))
/// ```
///
/// Red-check: a light past an `f32` shines from where its numbers fail
/// ```diff
/// src/scene3d/model.rs
/// -            is_drawable(world).then(|| light.placed(world)).flatten()
/// +            light.placed(world)
/// ```
///
/// Red-check: a scene whose light has no direction is lit by its own
/// ```diff
/// src/scene3d/model.rs
/// -        if parts.lights.iter().any(shines) {
/// +        if parts.lights.len() > 2 {
/// ```
#[test]
fn an_animation_out_of_range_leaves_a_scene_that_can_be_drawn() {
    let mut file = File::new(
        r#"{"children":[1,2,3]},{"mesh":0,"children":[4]},{"mesh":0,"translation":[1,2,3]},
        {"extensions":{"KHR_lights_punctual":{"light":1}}},
        {"mesh":0,"scale":[1e30,1,1],"extensions":{"KHR_lights_punctual":{"light":0}}}"#,
    );
    let times = file.push(2, SCALAR, &[0.0, 1.0]);
    let grown = file.push(2, VEC3, &[1.0, 1.0, 1.0, 1e30, 1e30, 1e30]);
    let gone = file.push(2, VEC3, &[1.0, 1.0, 1.0, 0.0, 0.0, 0.0]);
    file.animate(
        "far",
        &[
            (r#""node":1,"path":"scale""#, times, grown, ""),
            (r#""node":3,"path":"scale""#, times, gone, ""),
        ],
    );
    let model = file.read().expect("the model reads");
    let far = model.animations().next().expect("one animation");
    let (start, end) = (after(far, 0.0), after(far, 1.0));
    assert_eq!(
        [start.lights().len(), start.punctual_lights().len()],
        [1, 1]
    );
    assert!(end.lights().is_empty() && end.punctual_lights().is_empty());
    assert!(end.is_finite());
    assert_eq!(end.instances().len(), 3);
    let nothing = Matrix4::scaling(0.0, 0.0, 0.0);
    assert_near(&end.instances()[1].transform, &nothing, "past an f32");
    assert_eq!(place(&end, 2), [1.0, 2.0, 3.0], "the one beside it");
}

/// Channels that move nothing here are passed over and count for the duration alone.
#[test]
fn a_channel_with_nothing_to_move_moves_nothing() {
    let mut file = File::new(r#"{"mesh":0},{"mesh":0}"#);
    let times = file.push(1, SCALAR, &[2.5]);
    let later = file.push(1, SCALAR, &[3.5]);
    let moved = file.push(1, VEC3, &[1.0, 1.0, 1.0]);
    file.animate(
        "nothing",
        &[
            (r#""node":0,"path":"weights""#, times, 99, ""),
            (r#""node":0,"path":"pointer""#, times, 99, ""),
            (r#""path":"pointer""#, later, 99, ""),
            (r#""node":1,"path":"translation""#, times, moved, ""),
        ],
    );
    let model = file.read().expect("the model reads");
    let nothing = model.animation("nothing").expect("named");
    assert_eq!(nothing.duration(), Duration::from_millis(3_500));
    assert_eq!(after(nothing, 2.5), model.scene());
}

/// An animation asked for its duration is at its last key, though the time of the key is seldom a whole
/// number of nanoseconds: here the frames of ten seconds at 24 a second.
///
/// Red-check: the duration is the nearest nanosecond
/// ```diff
/// src/scene3d/glb/animations.rs
/// -    Some(if nearest.as_secs_f64() < end {
/// +    Some(if nearest.as_secs_f64() < 0.0 {
/// ```
#[test]
fn an_animation_at_its_duration_is_at_its_last_key() {
    let mut file = File::new(r#"{"mesh":0}"#);
    let values = file.push(2, VEC3, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    for frame in 1..=240_u8 {
        let times = file.push(2, SCALAR, &[0.0, f32::from(frame) / 24.0]);
        let step = r#","interpolation":"STEP""#;
        let target = r#""node":0,"path":"translation""#;
        file.animate("one of many", &[(target, times, values, step)]);
    }
    let model = file.read().expect("the model reads");
    for (at, animation) in model.animations().enumerate() {
        let end = animation.scene_at(animation.duration());
        assert_eq!(place(&end, 0), [1.0, 0.0, 0.0], "frame {}", at + 1);
    }
}

/// Keys glTF does not allow refuse the model, and its scene alone is read as before.
///
/// Red-check: times may stand still
/// ```diff
/// src/scene3d/glb/animations.rs
/// -        let is_rising = times.is_sorted_by(|before, after| before < after);
/// +        let is_rising = times.is_sorted_by(|before, after| before <= after);
/// ```
///
/// Red-check: a property is moved twice
/// ```diff
/// src/scene3d/glb/animations.rs
/// -        if !moved.insert((node, property)) {
/// +        if !moved.insert((node, property)) && end < 0.0 {
/// ```
///
/// Red-check: an animation moves what a matrix places
/// ```diff
/// src/scene3d/glb/animations.rs
/// -                if !matches!(placed_nodes.nodes[node].place, Place::Posed(_)) {
/// +                if end < 0.0 {
/// ```
#[test]
fn keys_that_gltf_does_not_allow_refuse_the_model() {
    type Channels<'a> = Vec<(&'a str, usize, usize, &'a str)>;
    let still = r#"{"mesh":0,"matrix":[1,0,0,0,0,1,0,0,0,0,1,0,0,0,0,1]}"#;
    let free = r#"{"mesh":0}"#;
    let (moves, turns) = (
        r#""node":0,"path":"translation""#,
        r#""node":0,"path":"rotation""#,
    );
    let cubic = r#","interpolation":"CUBICSPLINE""#;
    let mut file = File::new(free);
    let times = file.push(2, SCALAR, &[0.0, 1.0]);
    let values = file.push(2, VEC3, &[0.0; 6]);
    let bad_times = [
        [1.0, 1.0],
        [1.0, 0.5],
        [-1.0, 0.0],
        [0.0, f32::INFINITY],
        [f32::NAN, 1.0],
    ]
    .map(|bad| file.push(2, SCALAR, &bad));
    let no_times = file.push(0, SCALAR, &[]);
    let three = file.push(3, VEC3, &[0.0; 9]);
    let not_finite = file.push(2, VEC3, &[0.0, 0.0, 0.0, 0.0, 0.0, f32::NAN]);
    let no_turn = file.push(2, VEC4, &[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
    let endless = file.push(2, SCALAR, &[0.0, 1e30]);

    let mut cases: Vec<(&str, &str, Channels<'_>)> = vec![
        ("no key", free, vec![(moves, no_times, values, "")]),
        (
            "three values for two keys",
            free,
            vec![(moves, times, three, "")],
        ),
        (
            "a curve without its tangents",
            free,
            vec![(moves, times, values, cubic)],
        ),
        (
            "a value that is no number",
            free,
            vec![(moves, times, not_finite, "")],
        ),
        (
            "a rotation without a direction",
            free,
            vec![(turns, times, no_turn, "")],
        ),
        (
            "a rotation of three parts",
            free,
            vec![(turns, times, values, "")],
        ),
        ("no accessor", free, vec![(moves, 99, values, "")]),
        (
            "no node",
            free,
            vec![(r#""node":7,"path":"scale""#, times, values, "")],
        ),
        (
            "a way unknown",
            free,
            vec![(moves, times, values, r#","interpolation":"SPRING""#)],
        ),
        (
            "two for one",
            free,
            vec![(moves, times, values, ""), (moves, times, values, "")],
        ),
        (
            "a node placed by a matrix",
            still,
            vec![(moves, times, values, "")],
        ),
        ("longer than time", free, vec![(moves, endless, values, "")]),
    ];
    cases.extend(bad_times.map(|bad| {
        (
            "times that do not rise",
            free,
            vec![(moves, bad, values, "")],
        )
    }));
    for (case, nodes, channels) in cases {
        nodes.clone_into(&mut file.nodes);
        file.animations.clear();
        file.animate("bad", &channels);
        assert!(file.read().is_err(), "{case}");
        assert!(Scene3d::from_glb_bytes(&file.bytes()).is_ok(), "{case}");
    }
    file.nodes = free.to_owned();
    file.animations.clear();
    file.animate("good", &[(moves, times, values, "")]);
    assert!(file.read().is_ok(), "what the cases are made of");
}

/// Many channels may read one long run of keys, so what they hold together is bounded and not the bytes
/// of the file alone.
///
/// Red-check: the values are not counted
/// ```diff
/// src/scene3d/glb/animations.rs
/// -    source.take(source.buffers.count(output)?)?;
/// +    source.buffers.count(output)?;
/// ```
#[test]
fn the_keys_of_a_file_are_bounded_together() {
    const KEYS: usize = 1 << 20;
    let mut file = File::new(r#"{"mesh":0}"#);
    let rising: Vec<f32> = (0..KEYS).map(|key| key as f32).collect();
    let times = file.push(KEYS, SCALAR, &rising);
    let values = file.push(KEYS, VEC3, &vec![0.0; KEYS * 3]);
    let channel = (r#""node":0,"path":"translation""#, times, values, "");
    for _ in 0..3 {
        file.animate("long", &[channel]);
    }
    assert!(file.read().is_ok(), "one run of times and three of values");
    file.animate("one more", &[channel]);
    assert_eq!(file.read().err(), Some(GlbError::InvalidAccessor));
}

/// A moment of a model costs its lists and not its meshes: as many allocations for a thousand nodes as
/// for one.
#[test]
fn a_moment_allocates_the_same_for_any_number_of_nodes() {
    let counted = |children: usize| {
        let list: Vec<String> = (1..=children).map(|at| at.to_string()).collect();
        let nodes = r#",{"mesh":0}"#.repeat(children);
        let mut file = File::new(&format!(r#"{{"children":[{}]}}{nodes}"#, list.join(",")));
        let times = file.push(2, SCALAR, &[0.0, 1.0]);
        let values = file.push(2, VEC3, &[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]);
        let targets: Vec<String> = (1..=children)
            .map(|node| format!(r#""node":{node},"path":"translation""#))
            .collect();
        let channels: Vec<_> = targets
            .iter()
            .map(|to| (to.as_str(), times, values, ""))
            .collect();
        file.animate("all", &channels);
        let model = file.read().expect("the model reads");
        let all = model.animation("all").expect("named");
        let (counts, scene) = HeapCounts::during(|| after(all, 0.5));
        assert_eq!(scene.instances().len(), children);
        counts.allocations
    };
    let of_one = counted(1);
    assert!(of_one > 0, "the allocator counts");
    assert_eq!(counted(1_000), of_one);
}
