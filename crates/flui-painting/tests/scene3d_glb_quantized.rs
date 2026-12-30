//! The integers `KHR_mesh_quantization` lets the vertices of a `.glb` be stored in.

use flui_painting::scene3d::{GlbError, Mesh3d, Model3d};

use crate::scene3d_animations::{File, VEC3, VEC4};

/// The component types of the integers of glTF, and the largest of each.
const INTEGERS: [(u32, i32); 4] = [(5120, 127), (5121, 255), (5122, 32_767), (5123, 65_535)];

/// Adds the accessor of `vectors` in the component type `component`, and answers its index.
fn push<const N: usize>(
    file: &mut File,
    (component, normalized): (u32, bool),
    vectors: &[[i32; N]],
) -> usize {
    let size = if component < 5122 { 1 } else { 2 };
    let numbers = vectors.as_flattened().iter();
    let bytes: Vec<u8> = numbers
        .flat_map(|number| number.to_le_bytes().into_iter().take(size))
        .collect();
    let kind = format!(r#""componentType":{component},"normalized":{normalized},"type":"VEC{N}""#);
    file.push_bytes(vectors.len(), &kind, &bytes)
}

/// The mesh of a file whose one primitive states `attributes`.
fn mesh(mut file: File, attributes: &str) -> Mesh3d {
    file.mesh = format!(r#""primitives":[{attributes}]"#);
    let model: Model3d = file.read().expect("the model reads");
    model.scene().instances()[0].mesh.clone()
}

/// A vertex stored in integers stands where they say: as shares of the largest where the accessor is
/// normalized, and as the numbers they are where it is not, which the node or the texture transform scales.
///
/// Red-check: integers are shares whatever the accessor says
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        self.parts(at, self.accessor(at)?.normalized)
/// +        self.parts(at, true)
/// ```
///
/// Red-check: the least of a signed integer is past the least share
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -                    (whole / largest).max(-1.0)
/// +                    whole / largest
/// ```
#[test]
fn a_vertex_in_integers_stands_where_they_say() {
    for (component, largest) in INTEGERS {
        let is_signed = component % 2 == 0;
        let least = if is_signed { -largest - 1 } else { 0 };
        let places = [[0, 0, 0], [largest, 0, 1], [least, largest, 2]];
        let uvs = [[0, 0], [largest, 1], [least, largest]];
        for normalized in [true, false] {
            let mut file = File::new(r#"{"mesh":0}"#);
            let position = push(&mut file, (component, normalized), &places);
            let uv = push(&mut file, (component, normalized), &uvs);
            let attributes =
                format!(r#"{{"attributes":{{"POSITION":{position},"TEXCOORD_0":{uv}}}}}"#);
            let mesh = mesh(file, &attributes);
            let number = |whole: i32| {
                if normalized {
                    (whole as f32 / largest as f32).max(-1.0)
                } else {
                    whole as f32
                }
            };
            for ((vertex, place), uv) in mesh.vertices().iter().zip(places).zip(uvs) {
                let case = format!("{component}, normalized: {normalized}");
                assert_eq!(vertex.position, place.map(number), "{case}");
                assert_eq!(vertex.uv, uv.map(number), "{case}");
            }
        }
    }
}

/// A normal and a tangent of rounded integers have a length of one again, and the side of the tangent stays.
///
/// Red-check: a normal is as long as its integers make it
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        if self.accessor(at)?.component_type != FLOAT {
/// +        if self.accessor(at)?.component_type == FLOAT {
/// ```
#[test]
fn a_direction_in_integers_has_its_length() {
    let mut file = File::new(r#"{"mesh":0}"#);
    let normal = push(&mut file, (5120, true), &[[74, 0, 104]; 3]);
    let tangent = push(&mut file, (5122, true), &[[26_000, 0, -18_500, -32_767]; 3]);
    let attributes =
        format!(r#"{{"attributes":{{"POSITION":0,"NORMAL":{normal},"TANGENT":{tangent}}}}}"#);
    let mesh = mesh(file, &attributes);
    let vertex = mesh.vertices()[0];
    let [x, y, z, side] = vertex.tangent;
    assert_eq!(side, -1.0);
    for (direction, slope) in [
        (vertex.normal, 74.0 / 104.0),
        ([x, y, z], -26_000.0 / 18_500.0),
    ] {
        let length: f32 = direction.iter().map(|part| part * part).sum();
        assert!(
            (length - 1.0).abs() < 1e-6,
            "{direction:?} is {length} long"
        );
        assert!(
            (direction[0] / direction[2] - slope).abs() < 1e-5,
            "{direction:?}"
        );
    }
}

/// A morph target stored in integers takes the vertices as far as they say.
///
/// Red-check: a target has floats alone
/// ```diff
/// src/scene3d/glb/targets.rs
/// -    let positions = stated("POSITION", Buffers::quantized::<3>)?;
/// +    let positions = stated("POSITION", Buffers::floats::<3>)?;
/// ```
#[test]
fn a_target_in_integers_moves_as_far_as_they_say() {
    let mut file = File::new(r#"{"mesh":0}"#);
    let raised = push(
        &mut file,
        (5122, false),
        &[[0, 0, 0], [0, 300, 0], [-2, 0, 0]],
    );
    let primitive =
        format!(r#"{{"attributes":{{"POSITION":0}},"targets":[{{"POSITION":{raised}}}]}}"#);
    let mesh = mesh(file, &primitive);
    let offsets = mesh.morph_targets()[0].offsets().iter();
    let moved: Vec<_> = offsets
        .map(|offset| (offset.vertex, offset.position))
        .collect();
    assert!(moved.contains(&(1, [0.0, 300.0, 0.0])) && moved.contains(&(2, [-2.0, 0.0, 0.0])));
}

/// A normal and a tangent of a morph target stored in integers turn as far as they say, and are not made one
/// long: they are how far, and no direction.
///
/// Red-check: the normals of a target are floats alone
/// ```diff
/// src/scene3d/glb/targets.rs
/// -        stated("NORMAL", Buffers::signed_shares::<3>)?
/// +        stated("NORMAL", Buffers::floats::<3>)?
/// ```
///
/// Red-check: the tangents of a target are one long
/// ```diff
/// src/scene3d/glb/targets.rs
/// -        stated("TANGENT", Buffers::signed_shares::<3>)?
/// +        stated("TANGENT", Buffers::directions::<3>)?
/// ```
#[test]
fn a_target_in_integers_turns_as_far_as_they_say() {
    for (component, largest) in [INTEGERS[0], INTEGERS[2]] {
        let mut file = File::new(r#"{"mesh":0}"#);
        let normal = file.push(3, VEC3, &[0.0, 0.0, 1.0].repeat(3));
        let tangent = file.push(3, VEC4, &[1.0, 0.0, 0.0, 1.0].repeat(3));
        let turned = push(
            &mut file,
            (component, true),
            &[[largest / 2, 0, -largest]; 3],
        );
        let primitive = format!(
            r#"{{"attributes":{{"POSITION":0,"NORMAL":{normal},"TANGENT":{tangent}}},
            "targets":[{{"NORMAL":{turned},"TANGENT":{turned}}}]}}"#
        );
        let mesh = mesh(file, &primitive);
        let expected = [(largest / 2) as f32 / largest as f32, 0.0, -1.0];
        for offset in mesh.morph_targets()[0].offsets() {
            assert_eq!(
                (offset.normal, offset.tangent),
                (expected, expected),
                "{component}"
            );
        }
    }
}

/// A direction in integers glTF does not let it have refuses the file: ones without a sign, and ones that are
/// no shares, of which the side of a tangent would be 127.
///
/// Red-check: a direction may be of whole numbers
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -            BYTE | SHORT if accessor.normalized => self.normalized(at),
/// +            BYTE | SHORT => self.quantized(at),
/// ```
#[test]
fn a_direction_of_whole_or_unsigned_numbers_refuses_the_file() {
    for kind in [(5120, false), (5122, false), (5121, true), (5123, true)] {
        for (name, is_target) in [("NORMAL", false), ("NORMAL", true), ("TANGENT", false)] {
            let mut file = File::new(r#"{"mesh":0}"#);
            // A target moves only the normals the file states.
            let up = file.push(3, VEC3, &[0.0, 0.0, 1.0].repeat(3));
            let direction = if name == "NORMAL" {
                push(&mut file, kind, &[[0, 0, 100]; 3])
            } else {
                push(&mut file, kind, &[[100, 0, 0, 100]; 3])
            };
            file.mesh = if is_target {
                format!(
                    r#""primitives":[{{"attributes":{{"POSITION":0,"NORMAL":{up}}},
                    "targets":[{{"{name}":{direction}}}]}}]"#
                )
            } else {
                format!(r#""primitives":[{{"attributes":{{"POSITION":0,"{name}":{direction}}}}}]"#)
            };
            let read = file.read().err();
            assert_eq!(
                read,
                Some(GlbError::InvalidAccessor),
                "{name} {kind:?} {is_target}"
            );
        }
    }
}
