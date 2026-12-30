//! The colours of the vertices of a mesh: what they are, what they make of a mesh, and those of a `.glb`
//! (ADR-0607).

use flui_foundation::geometry::{Matrix4, Point, Rect};
use flui_painting::{
    scene3d::{
        AlphaMode, Camera3d, GlbError, Mesh3d, MeshError, MeshInstance3d, MorphTarget3d,
        PbrMaterial, Scene3d, SkinPose3d, VertexColor3d, VertexJoints, VertexOffset3d,
    },
    styling::Color,
};

use crate::scene3d_contract::build_glb;

/// Four colours of a quad, from its lower left corner around.
fn four() -> Vec<VertexColor3d> {
    let shares = [[1.0, 0.0, 0.5, 1.0], [0.0; 4], [0.25; 4], [1.0; 4]];
    shares.map(VertexColor3d::linear).to_vec()
}

/// A colour holds shares of linear light, those of an `sRGB` one taken to it.
///
/// Red-check: an `sRGB` colour is taken for linear light
/// ```diff
/// src/scene3d/vertex_color.rs
/// -        let [red, green, blue] = [red, green, blue].map(srgb_to_linear);
/// +        let _ = srgb_to_linear;
/// ```
#[test]
fn a_colour_holds_shares_of_linear_light() {
    let shares = |color: VertexColor3d| color.shares();
    // 188 of 255 is half the light: 0.5029.
    let half = shares(VertexColor3d::from(Color::rgba(188, 255, 0, 51)));
    assert_eq!(half, [32_957, 65_535, 0, 13_107]);
    let past = VertexColor3d::linear([1.5, -1.0, f32::NAN, 0.5]);
    assert_eq!(shares(past), [65_535, 0, 0, 32_768]);
}

/// A mesh keeps its colours whatever else it is given, and is another with others.
///
/// Red-check: the hash of a mesh knows nothing of its colours
/// ```diff
/// src/scene3d/mesh.rs
/// -            self.colors.as_ref().map(VertexColors::content_hash),
/// +            self.colors.as_ref().map(|_| 1_u64),
/// ```
///
/// Red-check: meshes with other colours are alike
/// ```diff
/// src/scene3d/mesh.rs
/// -                && self.colors() == other.colors())
/// +                && self.colors().is_some() == other.colors().is_some())
/// ```
#[test]
fn colours_are_a_part_of_a_mesh() {
    let quad = Mesh3d::quad(1.0, 1.0);
    let colored = |colors| quad.clone().with_colors(colors).expect("four of them");
    let mesh = colored(four());
    let joints = vec![VertexJoints::whole(0); 4];
    let lifted = MorphTarget3d::new([VertexOffset3d::default()]);
    let bending = mesh.clone().with_joints(joints).expect("four of them");
    let bending = bending.with_morph_targets(vec![lifted]).expect("a target");
    assert_eq!(bending.colors(), Some(&*four()));

    let mut others = four();
    others.swap(0, 1);
    let others = colored(others);
    let hashes = [&quad, &mesh, &others].map(Mesh3d::content_hash);
    assert!(hashes[0] != hashes[1] && hashes[1] != hashes[2] && hashes[0] != hashes[2]);
    assert!(mesh != quad && mesh != others && mesh == colored(four()));
    assert_ne!(mesh.id(), quad.id());

    let refused = quad.with_colors(four()[1..].to_vec());
    let expected = MeshError::ColorCount {
        colors: 3,
        vertices: 4,
    };
    assert_eq!(refused, Err(expected));
}

/// The colours of the triangle a `.glb` has, whose `COLOR_0` are `bytes` as `accessor` says.
fn read(accessor: &str, bytes: &[u8]) -> Result<Vec<[u16; 4]>, GlbError> {
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{length}}}],
        "bufferViews":[{{"buffer":0,"byteLength":{length}}}],
        "accessors":[{{"componentType":5126,"type":"VEC3","count":3}},{{"bufferView":0,{accessor}}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"COLOR_0":1}}}}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        length = bytes.len()
    );
    let scene = Scene3d::from_glb_bytes(&build_glb(&json, bytes))?;
    let colors = scene.instances()[0].mesh.colors();
    let colors = colors.expect("the file states them").iter();
    Ok(colors.map(|color| color.shares()).collect())
}

/// A file states colours of three or four parts, in floats or in either integer, and one without a fourth lets
/// all of the alpha through.
///
/// Red-check: a colour of three parts lets nothing through
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -                .map(|[red, green, blue]| VertexColor3d::linear([red, green, blue, 1.0]))
/// +                .map(|[red, green, blue]| VertexColor3d::linear([red, green, blue, 0.0]))
/// ```
///
/// Red-check: numbers with a sign are shares
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        if matches!(accessor.component_type, BYTE | SHORT) {
/// +        if false && matches!(accessor.component_type, BYTE | SHORT) {
/// ```
#[test]
fn a_file_states_the_colours_of_its_vertices() {
    let whole = u16::MAX;
    let bytes = [255, 51, 0, 0, 0, 0, 255, 255, 255];
    let three = read(
        r#""componentType":5121,"normalized":true,"type":"VEC3","count":3"#,
        &bytes,
    );
    let expected = [[whole, 13_107, 0, whole], [0, 0, 0, whole], [whole; 4]];
    assert_eq!(three, Ok(expected.to_vec()));

    let stated = [[whole, 1, 0, 300], [0; 4], [whole; 4]];
    let shorts = stated
        .as_flattened()
        .iter()
        .flat_map(|part| part.to_le_bytes());
    let shorts: Vec<u8> = shorts.collect();
    let four = read(
        r#""componentType":5123,"normalized":true,"type":"VEC4","count":3"#,
        &shorts,
    );
    assert_eq!(four, Ok(stated.to_vec()));

    let floats = [[1.0_f32, 0.2, 0.0, 0.5], [0.0; 4], [1.0; 4]];
    let floats = floats
        .as_flattened()
        .iter()
        .flat_map(|part| part.to_le_bytes());
    let floats: Vec<u8> = floats.collect();
    let four = read(r#""componentType":5126,"type":"VEC4","count":3"#, &floats);
    assert_eq!(
        four,
        Ok(vec![[whole, 13_107, 0, 32_768], [0; 4], [whole; 4]])
    );

    for refused in [
        r#""componentType":5120,"normalized":true,"type":"VEC4","count":3"#,
        r#""componentType":5121,"normalized":true,"type":"VEC2","count":3"#,
        r#""componentType":5121,"normalized":true,"type":"VEC4","count":2"#,
    ] {
        assert_eq!(
            read(refused, &floats),
            Err(GlbError::InvalidAccessor),
            "{refused}"
        );
    }
}

/// A mesh written as a `.glb` has its colours, and reads as it was.
///
/// Red-check: green is written where blue is read
/// ```diff
/// src/scene3d/glb/writer.rs
/// -                    [blue[0], blue[1], alpha[0], alpha[1]],
/// +                    [green[0], green[1], alpha[0], alpha[1]],
/// ```
#[test]
fn colours_are_written_as_they_are() {
    let mesh = Mesh3d::quad(1.0, 1.0)
        .with_colors(four())
        .expect("four of them");
    let material = PbrMaterial::default();
    let file = Scene3d::encode_single_mesh_glb(&mesh, &material, Matrix4::IDENTITY);
    let scene = Scene3d::from_glb_bytes(&file).expect("the file reads");
    assert_eq!(scene.instances()[0].mesh, mesh);
}

/// A ray goes through a cut-out where its vertices let through less than the cutoff, also of one that is bent.
///
/// Red-check: a ray asks the texture alone
/// ```diff
/// src/scene3d/scene.rs
/// -        let is_there = |hit: &MeshHit| self.material.is_there(hit.uv, self.mesh.alpha_at(hit));
/// +        let is_there = |hit: &MeshHit| self.material.is_there(hit.uv, 1.0);
/// ```
///
/// Red-check: two corners of a triangle are taken for one another
/// ```diff
/// src/scene3d/mesh.rs
/// -        a + (b - a) * along_b + (c - a) * along_c
/// +        a + (c - a) * along_b + (b - a) * along_c
/// ```
#[test]
fn a_ray_goes_through_what_the_vertices_leave_out() {
    // Nothing at the left side, everything at the right one.
    let colors = [0.0, 1.0, 1.0, 0.0].map(|alpha| VertexColor3d::linear([1.0, 1.0, 1.0, alpha]));
    let mesh = Mesh3d::quad(2.0, 2.0).with_colors(colors.to_vec());
    let mesh = mesh
        .expect("four of them")
        .with_joints(vec![VertexJoints::whole(0); 4]);
    let mesh = mesh.expect("four of them");
    let viewport = Rect::from_xywh(0.0, 0.0, 100.0, 100.0);
    let camera = Camera3d::orthographic([0.0, 0.0, 4.0], [0.0; 3], 1.0);
    for pose in [
        None,
        Some(SkinPose3d::new([Matrix4::translation(0.0, 0.0, 0.5)])),
    ] {
        for (mode, there) in [
            (AlphaMode::Opaque, [true, true]),
            (AlphaMode::Cutout { cutoff: 0.6 }, [false, true]),
        ] {
            let material = PbrMaterial::default().alpha_mode(mode);
            let mut instance = MeshInstance3d::new(mesh.clone(), material, Matrix4::IDENTITY);
            instance.pose = pose.clone();
            let scene = Scene3d::new(camera).with_instance(instance);
            // Both triangles, a little to each side of the place.
            for y in [20.0, 80.0] {
                let is_met =
                    [57.0, 63.0].map(|x| scene.raycast(Point::new(x, y), viewport).is_some());
                assert_eq!(is_met, there, "{mode:?} at {y}, bent: {}", pose.is_some());
            }
        }
    }
}
