//! The lights a `.glb` states in `KHR_lights_punctual`, placed by its nodes.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};

use flui_painting::scene3d::{
    Camera3d, DirectionalLight3d, GlbError, PointLight3d, PunctualLight3d, Scene3d, SpotLight3d,
};

use crate::scene3d_contract::build_glb;

/// One triangle, the `lights` of the extension's list and `nodes` beside node 0, which holds the
/// triangle and has them for children.
fn load(lights: &str, nodes: &[&str]) -> Result<Scene3d, GlbError> {
    let positions = [[-1.0_f32, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0]];
    let bin: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|value| value.to_le_bytes())
        .collect();
    let children: Vec<String> = (1..=nodes.len()).map(|node| node.to_string()).collect();
    let children = children.join(",");
    let nodes = [&[""], nodes].concat().join(",");
    let children = if children.is_empty() {
        String::new()
    } else {
        format!(r#","children":[{children}]"#)
    };
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"extensions":{{"KHR_lights_punctual":{{"lights":[{lights}]}}}},
        "scene":0,"scenes":[{{"nodes":[0]}}],
        "nodes":[{{"mesh":0{children},"translation":[0,1,0],"scale":[2,2,2]}}{nodes}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
        "buffers":[{{"byteLength":36}}],
        "bufferViews":[{{"buffer":0,"byteLength":36}}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}]}}"#
    );
    Scene3d::from_glb_bytes(&build_glb(&json, &bin))
}

/// A node that carries light 0 and `place`, its other properties.
fn node(place: &str) -> String {
    format!(r#"{{"extensions":{{"KHR_lights_punctual":{{"light":0}}}}{place}}}"#)
}

/// The spot light 0 a node at the origin places from `light`.
fn spot(light: &str) -> SpotLight3d {
    let scene = load(light, &[&node("")]).expect("parses");
    match scene.punctual_lights() {
        [PunctualLight3d::Spot(spot)] => *spot,
        other => panic!("one spot light, not {other:?}"),
    }
}

/// A file's lights stand where its nodes stand and shine along their `-z`, whatever the scale
/// above them, and take the place of the light an empty scene has.
///
/// Red-check: a light that keeps the direction it has in its own node
/// ```diff
/// src/scene3d/model/light.rs
/// -    let [x, y, z] = [-world.m[8], -world.m[9], -world.m[10]];
/// +    let [x, y, z] = [0.0 * world.m[8], 0.0, -1.0_f64];
/// ```
#[test]
fn a_files_lights_stand_and_shine_as_its_nodes_place_them() {
    let lights = r#"
        {"type":"point","color":[1,0.5,0.25],"intensity":40,"range":6},
        {"type":"directional","intensity":3},
        {"type":"spot","spot":{"innerConeAngle":0.25,"outerConeAngle":0.5},"intensity":9}"#;
    // A quarter turn about `x` lays `-z` along `-y`.
    let scene = load(
        lights,
        &[
            r#"{"extensions":{"KHR_lights_punctual":{"light":0}},"translation":[3,0,-1]}"#,
            r#"{"extensions":{"KHR_lights_punctual":{"light":1}},"rotation":[-0.70710678,0,0,0.70710678]}"#,
            r#"{"extensions":{"KHR_lights_punctual":{"light":2}},"translation":[0,2,0]}"#,
        ],
    )
    .expect("parses");
    let [sun] = scene.lights() else {
        panic!("the file's sun alone, not {:?}", scene.lights());
    };
    let [x, y, z] = sun.direction;
    assert!(
        x.abs() < 1e-6 && (y + 1.0).abs() < 1e-6 && z.abs() < 1e-6,
        "{sun:?}"
    );
    assert_eq!(
        *sun,
        DirectionalLight3d::new(sun.direction, [1.0; 3], 3.0),
        "a light without a colour is white, and none casts a shadow"
    );
    // The scale of the node above reaches the places of the lights and neither their reach nor
    // their strength.
    assert_eq!(
        scene.punctual_lights(),
        [
            PointLight3d::new([6.0, 1.0, -2.0], [1.0, 0.5, 0.25], 40.0)
                .range(6.0)
                .into(),
            SpotLight3d::new([0.0, 5.0, 0.0], [0.0, 0.0, -1.0], [1.0; 3], 9.0)
                .cone(0.25, 0.5)
                .into(),
        ]
    );
}

/// What a light leaves out has the extension's defaults, and a cone or a range a file rounds or
/// writes as `0` still lights the scene.
///
/// Red-check: a range of `0` read as a light that reaches nothing
/// ```diff
/// src/scene3d/glb/lights.rs
/// -            .filter(|range| *range != 0.0)
/// +            .filter(|range| *range != -1.0)
/// ```
///
/// Red-check: a hard-edged cone refused
/// ```diff
/// src/scene3d/glb/lights.rs
/// -                    Some(inner) if inner == outer => outer.next_down(),
/// +                    Some(inner) if inner == outer => inner,
/// ```
#[test]
fn a_light_takes_the_extensions_defaults() {
    let bare = spot(r#"{"type":"spot"}"#);
    assert_eq!((bare.color, bare.intensity), ([1.0; 3], 1.0));
    assert_eq!(bare.range, f32::INFINITY);
    assert_eq!(
        (bare.inner_cone_angle, bare.outer_cone_angle),
        (0.0, FRAC_PI_4)
    );
    assert_eq!(
        spot(r#"{"type":"spot","range":0}"#).range,
        f32::INFINITY,
        "a range of 0"
    );
    let hard = spot(r#"{"type":"spot","spot":{"innerConeAngle":0.5,"outerConeAngle":0.5}}"#);
    assert_eq!(hard.outer_cone_angle, 0.5, "a hard edge");
    assert!(
        hard.inner_cone_angle < 0.5 && hard.inner_cone_angle > 0.499,
        "{hard:?}"
    );
    let half = spot(r#"{"type":"spot","spot":{"outerConeAngle":1.5708}}"#);
    assert_eq!(half.outer_cone_angle, FRAC_PI_2, "a rounded half circle");
}

/// A file that places no light keeps the light a scene is born with: one it lists and no node
/// names, one of an unknown type, an index past the list, and a sun whose node has no size and
/// so no direction.
///
/// Red-check: a file with no light left dark
/// ```diff
/// src/scene3d/model.rs
/// -        if parts.lights.iter().any(shines) {
/// +        if parts.lights.len() < usize::MAX {
/// ```
#[test]
fn a_file_that_places_no_light_keeps_the_scenes_own() {
    let own = Scene3d::new(Camera3d::default()).lights().to_vec();
    let sun = r#"{"type":"directional"}"#;
    let sized = node("");
    let sizeless = node(r#","scale":[0,0,0]"#);
    for (case, lights, nodes) in [
        ("no light", "", &[][..]),
        ("a list no node names", sun, &[]),
        ("a light past the list", "", &[sized.as_str()]),
        ("a type of a later version", r#"{"type":"area"}"#, &[&sized]),
        ("a node of no size", sun, &[&sizeless]),
    ] {
        let scene = load(lights, nodes).expect(case);
        assert_eq!(scene.lights(), own, "{case}");
        assert!(scene.punctual_lights().is_empty(), "{case}");
    }
}

/// A value no light can have refuses the file, though its node has no size and so no direction yet, and
/// so do more lights than a file may place.
///
/// Red-check: a light past the bound let in
/// ```diff
/// src/scene3d/glb/nodes.rs
/// -            if self.placed.lights.len() >= MAX_SCENE_LIGHTS {
/// +            if self.placed.lights.len() > MAX_SCENE_LIGHTS {
/// ```
///
/// Red-check: a light handed on unchecked
/// ```diff
/// src/scene3d/model.rs
/// -        if !at_rest.iter().all(is_drawable) || !parts.lights.iter().all(is_sound) {
/// +        if !at_rest.iter().all(is_drawable) {
/// ```
#[test]
fn a_light_with_values_none_can_have_refuses_the_file() {
    let [node, sizeless] = [node(""), node(r#","scale":[0,0,0]"#)];
    for light in [
        r#"{"type":"point","intensity":-1}"#,
        r#"{"type":"directional","intensity":-1}"#,
        r#"{"type":"point","intensity":1e60}"#,
        r#"{"type":"point","range":-2}"#,
        r#"{"type":"spot","spot":{"outerConeAngle":-0.5}}"#,
        r#"{"type":"spot","spot":{"innerConeAngle":-0.5}}"#,
        r#"{"type":"spot","spot":{"innerConeAngle":0.6,"outerConeAngle":0.5}}"#,
        r#"{"type":"spot","spot":{"outerConeAngle":100}}"#,
        r#"{"type":"spot","spot":{"outerConeAngle":1e60}}"#,
    ] {
        for at in [&node, &sizeless] {
            assert_eq!(
                load(light, &[at]).err(),
                Some(GlbError::MalformedChunk),
                "{light} at {at}"
            );
        }
    }
    let point = r#"{"type":"point"}"#;
    let most = load(point, &vec![node.as_str(); 1_024]).expect("the most lights");
    assert_eq!(most.punctual_lights().len(), 1_024);
    assert_eq!(
        load(point, &vec![node.as_str(); 1_025]).err(),
        Some(GlbError::MalformedChunk)
    );
}
