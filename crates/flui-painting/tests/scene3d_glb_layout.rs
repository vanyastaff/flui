//! The ways a `.glb` may lay out its numbers and its nodes, and those that leave the file.

use flui_foundation::geometry::Matrix4;
use flui_painting::scene3d::{GlbError, Scene3d, Vertex3d};

use crate::scene3d_contract::build_glb;

const POSITIONS: [[f32; 3]; 4] = [
    [-1.0, -1.0, 0.0],
    [1.0, -1.0, 0.0],
    [1.0, 1.0, 0.0],
    [-1.0, 1.0, 0.0],
];
const UVS: [[u8; 2]; 4] = [[0, 255], [255, 255], [255, 0], [0, 51]];
const INDICES: [u8; 6] = [0, 1, 2, 0, 2, 3];

/// A binary chunk under construction, with the views and accessors that read it.
#[derive(Default)]
struct Layout {
    binary: Vec<u8>,
    views: Vec<String>,
    accessors: Vec<String>,
}

impl Layout {
    /// Appends `elements`, each at `stride` from the one before and the first `before` bytes into the
    /// view, and the accessor `kind` that reads them. The bytes between them are `0xFF`.
    fn push(&mut self, elements: &[Vec<u8>], (before, stride): (usize, usize), kind: &str) {
        let start = self.binary.len();
        self.binary.resize(start + before, 0xFF);
        for element in elements {
            let end = self.binary.len() + stride.max(element.len());
            self.binary.extend_from_slice(element);
            self.binary.resize(end, 0xFF);
        }
        // The view ends with the last element, not a stride after it.
        let past = stride.saturating_sub(elements[0].len());
        let length = self.binary.len() - start - past;
        let stride = match stride {
            0 => String::new(),
            stride => format!(r#","byteStride":{stride}"#),
        };
        let (view, count) = (self.views.len(), elements.len());
        self.views.push(format!(
            r#"{{"buffer":0,"byteOffset":{start},"byteLength":{length}{stride}}}"#
        ));
        self.accessors.push(format!(
            r#"{{"bufferView":{view},"byteOffset":{before},"count":{count},{kind}}}"#
        ));
    }

    /// The file of one mesh of these positions, coordinates and indices, under `nodes`.
    fn file(&self, nodes: &str) -> Vec<u8> {
        let json = format!(
            r#"{{"asset":{{"version":"2.0"}},{nodes}
            "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"TEXCOORD_0":1}},"indices":2}}]}}],
            "buffers":[{{"byteLength":{}}}],"bufferViews":[{}],"accessors":[{}]}}"#,
            self.binary.len(),
            self.views.join(","),
            self.accessors.join(",")
        );
        build_glb(&json, &self.binary)
    }
}

fn floats<const N: usize>(of: &[f32; N]) -> Vec<u8> {
    of.iter().flat_map(|part| part.to_le_bytes()).collect()
}

const PACKED: (usize, usize) = (0, 0);
const VEC3: &str = r#""componentType":5126,"type":"VEC3""#;

/// The square of [`POSITIONS`], its elements where `at` puts them, its coordinates and indices written
/// in integers of `uv_bytes` and `index_bytes`, or its coordinates in floats of four.
fn square(at: (usize, usize), uv_bytes: usize, index_bytes: usize) -> Layout {
    let mut layout = Layout::default();
    layout.push(&POSITIONS.map(|position| floats(&position)), at, VEC3);
    let coordinates = UVS.map(|uv| match uv_bytes {
        1 => uv.to_vec(),
        2 => uv.map(|part| [part, part]).concat(),
        _ => floats(&uv.map(|part| f32::from(part) / 255.0)),
    });
    let component = [5121, 5123, 0, 5126][uv_bytes - 1];
    let kind = format!(r#""componentType":{component},"normalized":true,"type":"VEC2""#);
    layout.push(&coordinates, at, &kind);
    let indices = INDICES.map(|index| u32::from(index).to_le_bytes()[..index_bytes].to_vec());
    let component = [5121, 5123, 0, 5125][index_bytes - 1];
    let kind = format!(r#""componentType":{component},"type":"SCALAR""#);
    layout.push(&indices, (at.0, 0), &kind);
    layout
}

/// The same square is read out of every layout glTF has for it.
///
/// Red-check: the elements are read as if they were packed
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -            let stride = self.views[view].stride.unwrap_or(size);
/// +            let stride = size;
/// ```
#[test]
fn a_mesh_is_the_same_in_every_layout() {
    for at in [PACKED, (4, 0), (0, 16), (8, 32)] {
        for uv_bytes in [1, 2, 4] {
            for index_bytes in [1, 2, 4] {
                let file = square(at, uv_bytes, index_bytes).file("");
                let scene = Scene3d::from_glb_bytes(&file).expect("the square reads");
                let mesh = &scene.instances()[0].mesh;
                let case = format!("{at:?}, coordinates of {uv_bytes}, indices of {index_bytes}");
                assert_eq!(mesh.indices(), INDICES.map(u32::from), "{case}");
                let read = mesh.vertices().iter();
                let places: Vec<[f32; 3]> = read.clone().map(|v: &Vertex3d| v.position).collect();
                assert_eq!(places, POSITIONS, "{case}");
                let uvs: Vec<[f32; 2]> = read.map(|vertex| vertex.uv).collect();
                assert_eq!(
                    uvs,
                    UVS.map(|uv| uv.map(|part| f32::from(part) / 255.0)),
                    "{case}"
                );
            }
        }
    }
}

/// An element that ends past its view refuses the file, by a byte as by an overflow, and so does a
/// stride shorter than the element or an offset no byte can have.
///
/// Red-check: an element may lie anywhere in the chunk
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -            let bytes = self.view(view)?;
/// +            let bytes = &self.binary[self.views[view].offset..];
/// ```
///
/// Red-check: an offset that is no whole number is read as none
/// ```diff
/// src/scene3d/glb/json.rs
/// -    stated.map(number).transpose()
/// +    Ok(stated.and_then(|value| number(value).ok()))
/// ```
#[test]
fn an_element_outside_its_view_refuses_the_file() {
    let good = r#""byteOffset":0,"byteLength":48"#;
    for bad in [
        r#""byteOffset":0,"byteLength":47"#,
        r#""byteOffset":18446744073709549568,"byteLength":48"#,
        r#""byteOffset":0,"byteLength":48,"byteStride":8"#,
        r#""byteOffset":0,"byteLength":48,"byteStride":9223372036854775807"#,
        r#""byteOffset":1e30,"byteLength":48"#,
        r#""byteOffset":-4,"byteLength":48"#,
        r#""byteOffset":0.5,"byteLength":48"#,
        r#""byteOffset":"0","byteLength":48"#,
        r#""byteOffset":0,"byteLength":48,"byteStride":1e30"#,
    ] {
        let mut layout = square(PACKED, 1, 1);
        assert!(layout.views[0].contains(good));
        layout.views[0] = layout.views[0].replace(good, bad);
        let read = Scene3d::from_glb_bytes(&layout.file(""));
        assert_eq!(read.err(), Some(GlbError::InvalidAccessor), "{bad}");
    }
}

/// A node scales, then turns, then moves what it holds, and a child stands in the space of its parent.
/// A file without a scene starts from the nodes that are no node's child.
///
/// Red-check: a node's scale is applied after its rotation
/// ```diff
/// src/scene3d/model.rs
/// -                turned * Matrix4::scaling(width, height, depth)
/// +                Matrix4::scaling(width, height, depth) * turned
/// ```
#[test]
fn a_node_places_its_mesh_in_the_space_of_its_parent() {
    let child = r#"{"mesh":0,"rotation":[0,0,2,2],"scale":[2,3,4],"translation":[1,0,0]}"#;
    let parent = r#"{"children":[0],"translation":[0,5,0]}"#;
    let quarter = Matrix4::rotation_z(std::f64::consts::FRAC_PI_2);
    let expected = Matrix4::translation(1.0, 5.0, 0.0) * quarter * Matrix4::scaling(2.0, 3.0, 4.0);
    for scene in ["", r#""scene":0,"scenes":[{"nodes":[1]}],"#] {
        let nodes = format!(r#"{scene}"nodes":[{child},{parent}],"#);
        let file = square(PACKED, 1, 1).file(&nodes);
        let scene = Scene3d::from_glb_bytes(&file).expect("the square reads");
        assert_eq!(scene.instances().len(), 1);
        let placed = scene.instances()[0].transform.m;
        let apart = placed
            .iter()
            .zip(expected.m)
            .map(|(is, was)| (is - was).abs());
        assert!(apart.fold(0.0, f64::max) < 1e-9, "{placed:?}");
    }
}

/// A file that means something this reader does not know is refused, not drawn as another: an index that is
/// no whole number.
#[test]
fn a_file_that_would_be_drawn_as_another_is_refused() {
    let layout = square(PACKED, 1, 1);
    for bad in [
        r#""scene":0.5,"nodes":[{"mesh":0}],"#,
        r#""nodes":[{"mesh":0.5}],"#,
    ] {
        let read = Scene3d::from_glb_bytes(&layout.file(bad));
        assert_eq!(read.err(), Some(GlbError::InvalidAccessor), "{bad}");
    }
}

/// A file that cannot be drawn without an extension this reader does not know is refused by the name of it. One
/// that only uses such an extension reads, and so does one that requires what is known.
///
/// Red-check: what a file requires is not looked at
/// ```diff
/// src/scene3d/glb.rs
/// -        if !READ_EXTENSIONS.contains(&name) {
/// +        if name.is_empty() {
/// ```
#[test]
fn a_file_is_refused_by_the_extension_it_requires() {
    const DRACO: &str = "KHR_draco_mesh_compression";
    let layout = square(PACKED, 1, 1);
    let read = |stated: &str| Scene3d::from_glb_bytes(&layout.file(stated)).err();
    let known = r#""extensionsRequired":["KHR_mesh_quantization","KHR_texture_transform","KHR_texture_basisu",
        "KHR_lights_punctual","KHR_materials_emissive_strength"],"#;
    let unread = Some(GlbError::UnreadExtension(DRACO.to_owned()));
    assert_eq!(read(known), None);
    assert_eq!(read(&format!(r#""extensionsUsed":["{DRACO}"],"#)), None);
    let required = format!(r#""extensionsRequired":["KHR_mesh_quantization","{DRACO}"],"#);
    assert_eq!(read(&required), unread);
    assert_eq!(
        read(r#""extensionsRequired":[1],"#),
        Some(GlbError::MalformedChunk)
    );
}
