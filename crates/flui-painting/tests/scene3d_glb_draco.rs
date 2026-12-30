//! A `.glb` whose primitives are packed as `KHR_draco_mesh_compression` says.

use draco_core::{
    DataType, EncoderOptions, FaceIndex, GeometryAttributeType, Mesh, MeshEncoder, PointAttribute,
};
use flui_painting::scene3d::{GlbError, Mesh3d, Scene3d, VertexColor3d};

use crate::scene3d_contract::build_glb;

/// The box of the sample models of glTF, which Draco itself packed: `Models/Box/glTF-Draco/Box.bin` of
/// `KhronosGroup/glTF-Sample-Assets@6927e3f720516e33929f0361d564a2c075f4b3d2`, © 2017 Cesium, CC BY 4.0. Its
/// attribute 0 is the normals and 1 the positions.
#[rustfmt::skip]
const BOX: &[u8] = &[
    68, 82, 65, 67, 79, 2, 2, 1, 1, 0, 0, 0, 8, 12, 1, 11,
    0, 0, 3, 95, 91, 10, 1, 1, 16, 85, 4, 92, 227, 141, 70, 2,
    255, 0, 0, 0, 1, 0, 1, 0, 9, 3, 0, 1, 2, 1, 1, 9,
    3, 0, 0, 3, 1, 1, 1, 0, 3, 3, 1, 48, 1, 16, 3, 0,
    36, 150, 19, 10, 36, 4, 0, 0, 0, 0, 255, 7, 0, 0, 0, 0,
    0, 191, 0, 0, 0, 191, 0, 0, 0, 191, 0, 0, 128, 63, 11, 6,
    3, 1, 1, 1, 1, 1, 64, 1, 0, 255, 0, 0, 0, 127, 0, 0,
    0, 255, 2, 161, 65, 8,
];

/// The corners of a square, which its two triangles share the second and the third of.
const CORNERS: [[f32; 3]; 4] = [
    [0.0, 0.0, 0.0],
    [4.0, 0.0, 0.0],
    [0.0, 4.0, 0.0],
    [4.0, 4.0, 1.0],
];
const TRIANGLES: [[u32; 3]; 2] = [[0, 1, 2], [2, 1, 3]];

/// An accessor of `count` vectors of floats that names no view.
fn floats(kind: &str, count: usize) -> String {
    format!(r#"{{"componentType":5126,"type":"{kind}","count":{count}}}"#)
}

/// The file whose primitive packs `attributes` in `packed`, over `accessors`. View 1 is `beside` as it is, and
/// `required` says whether the file states that it cannot be read without Draco.
fn file(
    packed: &[u8],
    attributes: &str,
    primitives: &str,
    accessors: &str,
    beside: &[u8],
) -> Vec<u8> {
    let start = packed.len().next_multiple_of(4);
    let mut binary = packed.to_vec();
    binary.resize(start, 0);
    binary.extend_from_slice(beside);
    let extension = format!(
        r#""extensions":{{"KHR_draco_mesh_compression":{{"bufferView":0,"attributes":{attributes}}}}}"#
    );
    let primitives = primitives.replace("PACKED", &extension);
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"extensionsUsed":["KHR_draco_mesh_compression"],
        "extensionsRequired":["KHR_draco_mesh_compression"],"buffers":[{{"byteLength":{length}}}],
        "bufferViews":[{{"buffer":0,"byteLength":{packed}}},
        {{"buffer":0,"byteOffset":{start},"byteLength":{beside}}}],
        "accessors":[{accessors}],"meshes":[{{"primitives":[{primitives}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        length = binary.len(),
        packed = packed.len(),
        beside = beside.len(),
    );
    build_glb(&json, &binary)
}

fn mesh_of(file: &[u8]) -> Result<Mesh3d, GlbError> {
    let scene = Scene3d::from_glb_bytes(file)?;
    Ok(scene.instances()[0].mesh.clone())
}

/// The square, with `attributes` after its positions, packed vertex after vertex. The first has the number 0.
fn packed_square(attributes: Vec<PointAttribute>) -> Vec<u8> {
    let bytes = CORNERS.as_flattened().iter();
    let bytes = bytes.flat_map(|part| part.to_le_bytes()).collect();
    let mut mesh = Mesh::new();
    mesh.add_attribute(attribute(3, DataType::Float32, bytes));
    for attribute in attributes {
        mesh.add_attribute(attribute);
    }
    mesh.set_num_faces(TRIANGLES.len());
    for (at, triangle) in (0..).zip(TRIANGLES) {
        mesh.set_face(FaceIndex(at), triangle.map(Into::into));
    }
    let mut options = EncoderOptions::new();
    // One after another, as the vertices of the attributes beside the packed ones are.
    options.set_encoding_method(0);
    MeshEncoder::encode_to_vec(mesh, &options).expect("a mesh packs")
}

/// The `components` numbers of `kind` each corner has in `bytes`.
fn attribute(components: u8, kind: DataType, bytes: Vec<u8>) -> PointAttribute {
    let role = GeometryAttributeType::Generic;
    PointAttribute::from_packed_bytes(role, components, kind, false, CORNERS.len(), bytes)
        .expect("the bytes of four corners")
}

/// Red-check: the values of a packed attribute are read in the order they are stored in, not by vertex
/// ```diff
/// src/scene3d/glb/draco.rs
/// -        bytes: attribute.read_packed_bytes(mesh.num_points()).ok()?,
/// +        bytes: attribute.buffer().data().to_vec(),
/// ```
#[test]
fn a_box_packed_by_draco_reads_as_a_box() {
    let accessors = [floats("VEC3", 24), floats("VEC3", 24), floats("SCALAR", 36)].join(",");
    let primitive = r#"{"attributes":{"NORMAL":0,"POSITION":1},"indices":2,PACKED}"#;
    let file = file(
        BOX,
        r#"{"NORMAL":0,"POSITION":1}"#,
        primitive,
        &accessors,
        &[0],
    );
    let mesh = mesh_of(&file).expect("the box reads");
    let vertices = mesh.vertices();
    assert_eq!((vertices.len(), mesh.indices().len()), (24, 36));
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    let mut area = [0.0; 6];
    for triangle in mesh.indices().as_chunks::<3>().0 {
        let [a, b, c] = triangle.map(|at| vertices[at as usize]);
        let side = |from: [f32; 3], to: [f32; 3]| std::array::from_fn(|at| to[at] - from[at]);
        let ([ux, uy, uz], [vx, vy, vz]): ([f32; 3], [f32; 3]) =
            (side(a.position, b.position), side(a.position, c.position));
        let cross = [uy * vz - uz * vy, uz * vx - ux * vz, ux * vy - uy * vx];
        let axis = (0..3).find(|&axis| near(cross[axis].abs(), 1.0));
        let axis = axis.expect("half a side of the box, along an axis");
        let outward = cross[axis].signum();
        area[2 * axis + usize::from(outward > 0.0)] += 0.5;
        for corner in [a, b, c] {
            assert!(near(corner.position[axis], 0.5 * outward), "{corner:?}");
            assert!(near(corner.normal[axis], outward), "{corner:?}");
        }
    }
    assert_eq!(area, [1.0; 6], "every side whole, and its front outward");
}

/// Whole numbers keep the type the packed mesh has, and the accessor says whether they are shares.
///
/// Red-check: an accessor is not asked whether its numbers are shares
/// ```diff
/// src/scene3d/glb/draco.rs
/// -            .is_some_and(|at| buffers.is_normalized(at));
/// +            .is_some_and(|_| false);
/// ```
/// Red-check: an attribute of an application's own, of a type no accessor has, refuses the file
/// ```diff
/// src/scene3d/glb/draco.rs
/// -        let Some(id) = packed.get(name).filter(|_| !name.starts_with('_')) else {
/// +        let Some(id) = packed.get(name) else {
/// ```
#[test]
fn a_packed_primitive_has_its_own_attributes_and_those_beside_it() {
    let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
    let numbers = [7_i64, 8, 9, 10].iter().flat_map(|part| part.to_le_bytes());
    let packed = packed_square(vec![
        attribute(3, DataType::Uint8, colors.as_flattened().to_vec()),
        attribute(1, DataType::Int64, numbers.collect()),
    ]);
    let uvs = [[0.0_f32, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 0.5]];
    let beside = uvs
        .as_flattened()
        .iter()
        .flat_map(|part| part.to_le_bytes());
    let beside: Vec<u8> = beside.collect();
    // The accessors state fewer vertices than the packed mesh has, as real encoders do.
    let accessors = [
        floats("VEC3", 3),
        r#"{"componentType":5121,"type":"VEC3","count":3,"normalized":true}"#.to_owned(),
        floats("SCALAR", 3),
        r#"{"bufferView":1,"componentType":5126,"type":"VEC2","count":4}"#.to_owned(),
        floats("SCALAR", 3),
    ]
    .join(",");
    let primitive = r#"{"attributes":{"POSITION":0,"COLOR_0":1,"_NUMBER":2,"TEXCOORD_0":3},"indices":4,PACKED}"#;
    let attributes = r#"{"POSITION":0,"COLOR_0":1,"_NUMBER":2}"#;
    let file = file(&packed, attributes, primitive, &accessors, &beside);
    let mesh = mesh_of(&file).expect("the square reads");

    let corners: Vec<_> = mesh.vertices().iter().map(|at| at.position).collect();
    assert_eq!(corners, CORNERS);
    assert_eq!(mesh.indices(), TRIANGLES.as_flattened());
    let read: Vec<_> = mesh.vertices().iter().map(|at| at.uv).collect();
    assert_eq!(read, uvs);
    let colors = colors.map(|[red, green, blue]| {
        let share = |part: i32| if part == 0 { 0.0 } else { 1.0 };
        VertexColor3d::linear([
            share(red.into()),
            share(green.into()),
            share(blue.into()),
            1.0,
        ])
    });
    assert_eq!(mesh.colors(), Some(&colors[..]));
}

/// Red-check: the number of an attribute is where it stands in the stream
/// ```diff
/// src/scene3d/glb/draco.rs
/// -        let attribute = mesh.attribute_by_unique_id(id);
/// +        let attribute = Some(mesh.attribute(id.min(1).cast_signed()));
/// ```
#[test]
fn a_packed_primitive_that_does_not_read_refuses_the_file() {
    let accessors = [floats("VEC3", 24), floats("SCALAR", 36)].join(",");
    let primitive = r#"{"attributes":{"POSITION":0},"indices":1,PACKED}"#;
    let read = |packed: &[u8], attributes: &str| {
        mesh_of(&file(packed, attributes, primitive, &accessors, &[0])).err()
    };
    let position = r#"{"POSITION":1}"#;
    assert_eq!(read(BOX, position), None);
    let refused = Some(GlbError::InvalidAccessor);
    assert_eq!(read(&BOX[..60], position), refused, "a stream cut short");
    assert_eq!(read(&[], position), refused, "no stream");
    assert_eq!(read(BOX, r#"{"POSITION":2}"#), refused, "no such attribute");
    assert_eq!(read(BOX, r#"{"POSITION":-1}"#), refused, "no number");
}
