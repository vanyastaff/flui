//! A `.glb` whose views are packed as `KHR_meshopt_compression` says.
//!
//! The packed bytes come from `meshoptimizer`: most are those it holds its own decoder to
//! (`demo/tests.cpp` at `f2b5da2c1fbc763a63f273c0f26fcf7e99e974ce`), so both read them alike.

use flui_painting::scene3d::{GlbError, Mesh3d, ModelFile3d, Scene3d};

use crate::scene3d_contract::build_glb;

/// The place and the texture coordinates of a vertex.
type Vertex = ([f32; 3], [f32; 2]);

const KHR: &str = "KHR_meshopt_compression";
const EXT: &str = "EXT_meshopt_compression";

/// Four vertices of twelve bytes: a place of three shorts, two bytes, and two shorts of a texture coordinate.
#[rustfmt::skip]
const VERTICES_0: &[u8] = &[
    0xa0, 0x01, 0x3f, 0x00, 0x00, 0x00, 0x58, 0x57, 0x58, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01, 0x0c,
    0x00, 0x00, 0x00, 0x58, 0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x3f, 0x00,
    0x00, 0x00, 0x17, 0x18, 0x17, 0x01, 0x26, 0x00, 0x00, 0x00, 0x01, 0x0c, 0x00, 0x00, 0x00, 0x17,
    0x01, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00
];
/// The same as version 1 packs them.
#[rustfmt::skip]
const VERTICES_1: &[u8] = &[
    0xa1, 0xee, 0xaa, 0xee, 0x00, 0x4b, 0x4b, 0x4b, 0x00, 0x00, 0x4b, 0x00, 0x00, 0x7d, 0x7d, 0x7d,
    0x00, 0x00, 0x7d, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x62, 0x00, 0x62
];
/// The same in every width, control mode and channel mode version 1 has.
#[rustfmt::skip]
const VERTICES_EVERY_WAY: &[u8] = &[
    0xa1, 0xd4, 0x94, 0xd4, 0x01, 0x0e, 0x00, 0x58, 0x57, 0x58, 0x02, 0x02, 0x12, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x58, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x0e, 0x00, 0x7d, 0x7d, 0x7d, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7d, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x62
];

/// Sixteen elements of two shorts, 260 and 514 by turns with 250 and 510, whose differences are of shorts.
const HALVES: &[u8] = &[
    0xa1, 0x9b, 0x00, 0x13, 0x14, 0x13, 0x14, 0x13, 0x14, 0x13, 0x14, 0x13, 0x14, 0x13, 0x14, 0x13,
    0x14, 0x13, 0x02, 0x07, 0x87, 0x87, 0x87, 0x87, 0x87, 0x87, 0x87, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x01,
    0x02, 0x02, 0x01,
];
/// Triangles that start anew and state an index beside the last.
const TRIANGLES: &[u8] = &[
    0xe1, 0xf0, 0x10, 0xfe, 0x1f, 0x3d, 0x00, 0x0a, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86,
    0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];
/// Triangles that state every corner.
const STATED_TRIANGLES: &[u8] = &[
    0xe1, 0xf0, 0x10, 0xfe, 0xff, 0xf0, 0x0c, 0xff, 0x02, 0x02, 0x02, 0x00, 0x76, 0x87, 0x56, 0x67,
    0x78, 0xa9, 0x86, 0x65, 0x89, 0x68, 0x98, 0x01, 0x69, 0x00, 0x00,
];
/// Triangles on each of the three edges of the first.
const FAN: &[u8] = &[
    0xe1, 0xf0, 0x20, 0x30, 0x40, 0x00, 0x76, 0x87, 0x56, 0x67, 0x78, 0xa9, 0x86, 0x65, 0x89, 0x68,
    0x98, 0x01, 0x69, 0x00, 0x00,
];
const SEQUENCE: &[u8] = &[
    0xd1, 0x00, 0x04, 0xcd, 0x01, 0x04, 0x07, 0x98, 0x1f, 0x00, 0x00, 0x00, 0x00,
];

/// The mesh of `primitive` over `accessors`, where view 0 unpacks from `packed` as `stated` says to `count`
/// elements of `stride` bytes, and view 1 holds the indices of the first triangle.
fn read(
    (packed, stated): (&[u8], &str),
    (stride, count): (usize, usize),
    primitive: &str,
    accessors: &str,
) -> Result<Mesh3d, GlbError> {
    let bytes = packed.len();
    // Only vertices may state how far apart they stand.
    let apart = if stated.contains("ATTRIBUTES") {
        format!(r#","byteStride":{stride}"#)
    } else {
        String::new()
    };
    let views = format!(
        r#"{{"buffer":1,"byteLength":{length}{apart},"extensions":{{"{KHR}":{{"buffer":0,
        "byteLength":{bytes},"byteStride":{stride},"count":{count},{stated}}}}}}},
        {{"buffer":0,"byteOffset":{bytes},"byteLength":3}}"#,
        length = stride.saturating_mul(count),
    );
    mesh_of(&views, &[packed, &[0, 1, 2]].concat(), primitive, accessors)
}

/// The mesh of `primitives` over `accessors` of `views` of `binary`, and of a second buffer the file leaves out.
fn mesh_of(
    views: &str,
    binary: &[u8],
    primitives: &str,
    accessors: &str,
) -> Result<Mesh3d, GlbError> {
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"extensionsRequired":["KHR_mesh_quantization"],
        "buffers":[{{"byteLength":{length}}},{{"byteLength":268435456}}],"bufferViews":[{views}],
        "accessors":[{accessors}],"meshes":[{{"primitives":[{primitives}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        length = binary.len(),
    );
    let scene = Scene3d::from_glb_bytes(&build_glb(&json, binary))?;
    Ok(scene.instances()[0].mesh.clone())
}

/// The `count` indices of `stride` bytes `packed` holds in `mode`.
fn indices(
    packed: &[u8],
    mode: &str,
    (stride, count): (usize, usize),
) -> Result<Vec<u32>, GlbError> {
    let component = if stride == 2 { 5123 } else { 5125 };
    let accessors = format!(
        r#"{{"componentType":5126,"type":"VEC3","count":1001}},
        {{"bufferView":0,"componentType":{component},"type":"SCALAR","count":{count}}}"#
    );
    let primitive = r#"{"attributes":{"POSITION":0},"indices":1}"#;
    let mode = format!(r#""mode":"{mode}""#);
    let mesh = read((packed, &mode), (stride, count), primitive, &accessors)?;
    Ok(mesh.indices().to_vec())
}

/// The first three and the last two numbers of the `count` elements `packed` holds, each number of the
/// component type `kind`, the last two from byte `at` of their element.
fn vertices(
    packed: (&[u8], &str),
    (stride, count): (usize, usize),
    (kind, at): (u32, usize),
) -> Result<Vec<Vertex>, GlbError> {
    let accessors = format!(
        r#"{{"bufferView":0,"componentType":{kind},"type":"VEC3","count":{count}}},
        {{"bufferView":0,"byteOffset":{at},"componentType":{kind},"type":"VEC2","count":{count}}},
        {{"bufferView":1,"componentType":5121,"type":"SCALAR","count":3}}"#
    );
    let primitive = r#"{"attributes":{"POSITION":0,"TEXCOORD_0":1},"indices":2}"#;
    let mesh = read(packed, (stride, count), primitive, &accessors)?;
    let vertices = mesh.vertices().iter();
    Ok(vertices
        .map(|vertex| (vertex.position, vertex.uv))
        .collect())
}

/// Packs `elements` of `N` bytes in the plainest way version 1 has: every difference as it is.
fn pack<const N: usize>(elements: &[[u8; N]]) -> Vec<u8> {
    let mut packed = vec![0xA1];
    let mut last = [0; N];
    for block in elements.chunks((8192 / N / 16 * 16).min(256)) {
        packed.resize(packed.len() + N / 4, 0xFF);
        for (at, last) in last.iter_mut().enumerate() {
            for element in block {
                let difference = element[at].wrapping_sub(*last).cast_signed();
                packed.push(((difference << 1) ^ (difference >> 7)).cast_unsigned());
                *last = element[at];
            }
        }
    }
    packed.resize(packed.len() + (N + N / 4).max(24), 0);
    packed
}

/// The numbers of vertices come out of every width, control mode and channel mode, and of more than a block.
///
/// Red-check: two bytes differ each by itself
/// ```diff
/// src/scene3d/glb/meshopt/attributes.rs
/// -            (1, 0) => Some(Self::Halves),
/// +            (1, 0) => Some(Self::Bytes),
/// ```
///
/// Red-check: a bit of each byte is looked for from the highest
/// ```diff
/// src/scene3d/glb/meshopt/attributes.rs
/// -        let place = if width == 1 {
/// +        let place = if width == 9 {
/// ```
///
/// Red-check: a block starts from zeros
/// ```diff
/// src/scene3d/glb/meshopt/attributes.rs
/// -            last[at..at + 4].copy_from_slice(&before);
/// +            last[at..at + 4].fill(0);
/// ```
#[test]
fn vertices_come_out_of_every_packing() {
    let square = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    let square = square.map(|[x, y]| ([x * 300.0, y * 300.0, 0.0], [x * 500.0, y * 500.0]));
    for packed in [VERTICES_0, VERTICES_1, VERTICES_EVERY_WAY] {
        let read = vertices((packed, r#""mode":"ATTRIBUTES""#), (12, 4), (5123, 8));
        assert_eq!(read.expect("the vertices read"), square, "{:x}", packed[1]);
    }

    let read = vertices((HALVES, r#""mode":"ATTRIBUTES""#), (4, 16), (5121, 2));
    let bytes = |x: u16, z: u16| [x.to_le_bytes(), z.to_le_bytes()].concat();
    for (at, (place, uv)) in read.expect("the vertices read").into_iter().enumerate() {
        let element = if at % 2 == 0 {
            bytes(260, 514)
        } else {
            bytes(250, 510)
        };
        let [x, y, z, w] = [0, 1, 2, 3].map(|at| f32::from(element[at]));
        assert_eq!((place, uv), ([x, y, z], [z, w]), "{at}");
    }

    let many: Vec<[u8; 4]> = (0..600_u32)
        .map(|at| [at % 256, at % 7, at / 256, at % 11].map(|part| part as u8))
        .collect();
    let packed = pack(&many);
    let read = vertices((&packed, r#""mode":"ATTRIBUTES""#), (4, 600), (5121, 2));
    let expected: Vec<_> = many
        .iter()
        .map(|element| {
            let [x, y, z, w] = element.map(f32::from);
            ([x, y, z], [z, w])
        })
        .collect();
    assert_eq!(read.expect("the vertices read"), expected);
}

/// Indices come out as they went in, triangles by what they share with those before and others one by one.
///
/// Red-check: a triangle leaves its edges as they stand in it
/// ```diff
/// src/scene3d/glb/meshopt/indices.rs
/// -        edges.push((c, b));
/// +        edges.push((b, c));
/// ```
///
/// Red-check: triangles go on counting where the file starts anew
/// ```diff
/// src/scene3d/glb/meshopt/indices.rs
/// -        corners.next = 0;
/// +        corners.next += 0;
/// ```
///
/// Red-check: a sequence has one last index
/// ```diff
/// src/scene3d/glb/meshopt/indices.rs
/// -        let last = &mut last[(stored & 1) as usize];
/// +        let last = &mut last[0];
/// ```
#[test]
fn indices_come_out_of_every_packing() {
    let cases: [(&[u8], &str, &[u32]); 4] = [
        (
            TRIANGLES,
            "TRIANGLES",
            &[0, 1, 2, 2, 1, 3, 0, 1, 2, 2, 1, 5, 2, 1, 4],
        ),
        (
            STATED_TRIANGLES,
            "TRIANGLES",
            &[0, 1, 2, 2, 1, 3, 4, 6, 5, 7, 8, 9],
        ),
        (FAN, "TRIANGLES", &[0, 1, 2, 1, 0, 3, 2, 1, 4, 0, 2, 5]),
        (SEQUENCE, "INDICES", &[0, 1, 51, 2, 49, 1000]),
    ];
    for (packed, mode, expected) in cases {
        for stride in [2, 4] {
            let read = indices(packed, mode, (stride, expected.len()));
            assert_eq!(
                read.expect("the indices read"),
                expected,
                "{mode} of {stride}"
            );
        }
    }
}

/// What a filter turned the numbers into for the sake of their packing is turned back.
///
/// Red-check: a direction on the far half of the octahedron stays unfolded
/// ```diff
/// src/scene3d/glb/meshopt/filters.rs
/// -    let folded = z.min(0.0);
/// +    let folded = z.min(0.0) * 0.0;
/// ```
///
/// Red-check: a colour is as bright as its few bits
/// ```diff
/// src/scene3d/glb/meshopt/filters.rs
/// -    let whole = (1 << bits) - 1;
/// +    let whole = (1 << bits.max(16)) - 1;
/// ```
///
/// Red-check: the largest part of a rotation is always its first
/// ```diff
/// src/scene3d/glb/meshopt/filters.rs
/// -    parts.rotate_right((scale & 3) as usize);
/// +    parts.rotate_right((scale & 0) as usize);
/// ```
#[test]
fn a_filter_is_turned_back() {
    let shorts = |all: [[i16; 4]; 4]| {
        all.map(|element| {
            let bytes = element.map(i16::to_le_bytes);
            std::array::from_fn::<u8, 8, _>(|at| bytes[at / 2][at % 2])
        })
    };
    let numbers = |of: [i16; 4]| {
        let [x, y, z, w] = of.map(f32::from);
        ([x, y, z], [z, w])
    };
    let read = |packed: &[u8], filter: &str, stride, numbers| {
        let stated = format!(r#""mode":"ATTRIBUTES","filter":"{filter}""#);
        vertices((packed, &stated), (stride, 4), numbers).expect("the vertices read")
    };

    let directions: [[u8; 4]; 4] = [
        [0, 1, 127, 0],
        [0, 187, 127, 1],
        [255, 1, 127, 0],
        [14, 130, 127, 1],
    ];
    let expected = [
        [0, 1, 127, 0],
        [0, -97, 82, 1],
        [-1, 1, 127, 0],
        [1, -126, -15, 1],
    ];
    let signed = read(&pack(&directions), "OCTAHEDRAL", 4, (5120, 2));
    assert_eq!(signed, expected.map(numbers));

    let directions = [
        [0, 1, 2047, 0],
        [0, 1870, 2047, 1],
        [2017, 1, 2047, 0],
        [14, 1300, 2047, 1],
    ];
    let expected = [
        [0, 16, 32767, 0],
        [0, 32621, 3088, 1],
        [32764, 16, 471, 0],
        [307, 28541, 16093, 1],
    ];
    let signed = read(&pack(&shorts(directions)), "OCTAHEDRAL", 8, (5122, 4));
    assert_eq!(signed, expected.map(numbers));

    let turns = [
        [0, 1, 0, 0x7FC],
        [0, 1870, 0, 0x7FD],
        [2017, 1, 0, 0x7FE],
        [14, 1300, 0, 0x7FF],
    ];
    let expected = [
        [32767, 0, 11, 0],
        [0, 25013, 0, 21166],
        [11, 0, 23504, 22830],
        [158, 14715, 0, 29277],
    ];
    let signed = read(&pack(&shorts(turns)), "QUATERNION", 8, (5122, 4));
    assert_eq!(signed, expected.map(numbers));

    // Red, half of green, a quarter of blue and a grey, as `meshoptimizer` turns them into 8 and 12 bits.
    let colors = [
        [0x40, 0x7F, 0xC1, 0xFF],
        [0x7F, 0x00, 0x7F, 0xC0],
        [0x40, 0x81, 0xC0, 0xA0],
        [0x66, 0x00, 0x00, 0xDF],
    ];
    let expected = [
        ([254.0, 1.0, 0.0], [0.0, 255.0]),
        ([0.0, 254.0, 0.0], [0.0, 128.0]),
        ([1.0, 0.0, 255.0], [255.0, 64.0]),
        ([102.0, 102.0, 102.0], [102.0, 191.0]),
    ];
    let whole = read(&pack(&colors), "COLOR", 4, (5121, 2));
    assert_eq!(whole, expected);
    let colors = [
        [0x0400, 0x07FF, 0xFC01, 0x0FFF],
        [0x07FF, 0x0000, 0x07FF, 0x0C00],
        [0x0400, 0xF801, 0xFC00, 0x0A00],
        [0x0666, 0x0000, 0x0000, 0x0DFF],
    ];
    let whole = read(
        &pack(&shorts(colors.map(|color| color.map(u16::cast_signed)))),
        "COLOR",
        8,
        (5123, 4),
    );
    let expected = [
        ([65_519.0, 16.0, 0.0], [0.0, 65_535.0]),
        ([0.0, 65_519.0, 0.0], [0.0, 32_776.0]),
        ([16.0, 0.0, 65_535.0], [65_535.0, 16_388.0]),
        ([26_214.0, 26_214.0, 26_214.0], [26_214.0, 49_147.0]),
    ];
    assert_eq!(whole, expected);

    let floats = [0, 0xFF00_0003, 0x02FF_FFF7, 0xFE7F_FFFF_u32].map(u32::to_le_bytes);
    let element: [u8; 16] = std::array::from_fn(|at| floats[at / 4][at % 4]);
    let read = read(&pack(&[element; 4]), "EXPONENTIAL", 16, (5126, 8));
    assert_eq!(read, [([0.0, 1.5, -36.0], [-36.0, 8_388_607.0 / 4.0]); 4]);
}

/// Packed bytes that end early or late, name what never was, or are of a kind this reader does not know refuse
/// the file.
///
/// Red-check: what is left over is passed over
/// ```diff
/// src/scene3d/glb/meshopt/attributes.rs
/// -    stream.is_read().then_some(elements)
/// +    Some(elements)
/// ```
#[test]
fn packed_bytes_that_do_not_fit_refuse_the_file() {
    const ATTRIBUTES: &str = r#""mode":"ATTRIBUTES""#;
    let refused = Some(GlbError::InvalidAccessor);
    for packed in [VERTICES_0, VERTICES_1, VERTICES_EVERY_WAY] {
        let read = |packed: &[u8]| vertices((packed, ATTRIBUTES), (12, 4), (5123, 8)).err();
        for length in 0..packed.len() {
            assert_eq!(read(&packed[..length]), refused, "{length} bytes");
        }
        // One more before the tail, which has 32 bytes in version 0 and 24 in version 1.
        let mut long = packed.to_vec();
        let tail = if packed[0] == 0xA0 { 32 } else { 24 };
        long.insert(packed.len() - tail, 0);
        assert_eq!(read(&long), refused, "{} bytes", long.len());
    }
    for (packed, mode, count) in [
        (TRIANGLES, "TRIANGLES", 15),
        (STATED_TRIANGLES, "TRIANGLES", 12),
        (FAN, "TRIANGLES", 12),
        (SEQUENCE, "INDICES", 6),
    ] {
        let read = |packed: &[u8], count| indices(packed, mode, (4, count)).err();
        for length in 0..packed.len() {
            assert_eq!(
                read(&packed[..length], count),
                refused,
                "{mode}, {length} bytes"
            );
        }
        for other in [count - 3, count + 3] {
            assert_eq!(read(packed, other), refused, "{mode}, {other} indices");
        }
    }
    // The first triangle shares an edge, where there is none.
    let mut shared = FAN.to_vec();
    shared[1] = 0x00;
    assert_eq!(indices(&shared, "TRIANGLES", (4, 12)).err(), refused);

    for stated in [
        r#""mode":"POINTS""#,
        r#""mode":"ATTRIBUTES","filter":"QUATERNION""#,
        r#""mode":"ATTRIBUTES","filter":"UNKNOWN""#,
        r#""mode":"ATTRIBUTES","filter":5"#,
        r#""mode":"ATTRIBUTES","byteOffset":4000000000"#,
    ] {
        let read = vertices((VERTICES_1, stated), (12, 4), (5123, 8));
        assert_eq!(read.err(), refused, "{stated}");
    }
}

/// A view is read as it is packed where the file holds that, and else as it is stated beside it for a reader
/// that does not unpack.
///
/// Red-check: a view that is packed elsewhere is not read where it stands
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        let packed_elements = PackedElements::read(view)?.filter(PackedElements::is_readable);
/// +        let packed_elements = PackedElements::read(view)?;
/// ```
///
/// Red-check: every buffer is the one in the file
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        let held = |buffer: usize| buffers.get(buffer)?.as_deref();
/// +        let held = |_: usize| buffers.first()?.as_deref();
/// ```
///
/// Red-check: a view may have another length than its elements
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -            let left = packed_elements
/// -                .unpacked_bytes()
/// -                .filter(|&bytes| bytes == length);
/// +            let left = packed_elements.unpacked_bytes().filter(|&bytes| bytes >= length);
/// ```
///
/// Red-check: each view may unpack to as much as all of them
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -                *unpacked = left;
/// +                *unpacked = left.max(*unpacked);
/// ```
#[test]
fn a_view_is_read_where_the_file_holds_it() {
    let binary = [VERTICES_1, &[1; 48], &[0, 1, 2]].concat();
    let packed = VERTICES_1.len();
    // The second vertex is at 300 packed, and at 257 as the file states it beside that.
    let second = |before: &str, view: &str| {
        let views = format!(
            r#"{before}{{"byteOffset":{},"byteLength":3,"buffer":0}},{{"byteStride":12,{view}}}"#,
            packed + 48
        );
        let at = usize::from(!before.is_empty());
        let accessors = format!(
            r#"{{"bufferView":{},"componentType":5123,"type":"VEC3","count":4}},
            {{"bufferView":{at},"componentType":5121,"type":"SCALAR","count":3}}"#,
            at + 1
        );
        let primitive = r#"{"attributes":{"POSITION":0},"indices":1}"#;
        let mesh = mesh_of(&views, &binary, primitive, &accessors)?;
        Ok(mesh.vertices()[1].position[0])
    };
    let extension = |name: &str, buffer: usize, more: &str| {
        format!(
            r#""extensions":{{"{name}":{{"buffer":{buffer},"byteLength":{packed},"byteStride":12,
            "count":4,"mode":"ATTRIBUTES"{more}}}}}"#
        )
    };
    let beside = format!(r#""buffer":0,"byteOffset":{packed},"byteLength":48"#);
    let elsewhere = r#""buffer":1,"byteLength":48"#;
    let refused = Err(GlbError::InvalidAccessor);
    for (view, expected) in [
        (format!("{elsewhere},{}", extension(KHR, 0, "")), Ok(300.0)),
        (format!("{elsewhere},{}", extension(EXT, 0, "")), Ok(300.0)),
        (format!("{beside},{}", extension(KHR, 0, "")), Ok(300.0)),
        (format!("{beside},{}", extension(KHR, 1, "")), Ok(257.0)),
        (
            format!("{beside},{}", extension(KHR, 0, r#","filter":"COLOR""#)),
            Ok(257.0),
        ),
        (
            format!("{elsewhere},{}", extension(KHR, 1, "")),
            refused.clone(),
        ),
        (elsewhere.to_owned(), refused.clone()),
        (
            format!(r#""buffer":1,"byteLength":47,{}"#, extension(KHR, 0, "")),
            refused.clone(),
        ),
    ] {
        assert_eq!(second("", &view), expected, "{view}");
    }

    // The views of a file unpack to 268435456 bytes together.
    let view = format!("{elsewhere},{}", extension(KHR, 0, ""));
    for (count, expected) in [(16_777_213, Ok(300.0)), (16_777_214, refused)] {
        let before = format!(
            r#"{{"buffer":1,"byteLength":{},"extensions":{{"{KHR}":{{"buffer":0,"byteLength":0,
            "byteStride":16,"count":{count},"mode":"ATTRIBUTES"}}}}}},"#,
            count * 16
        );
        assert_eq!(
            second(&before, &view),
            expected,
            "{count} elements before it"
        );
    }
}

/// A packed view is read from the buffer it names, as `gltfpack` writes a `.gltf` and its `.bin`.
///
/// Red-check: a packed view read from the buffer of the plain one
/// ```diff
/// src/scene3d/glb/buffers.rs
/// -        let packed_elements = packed_elements
/// -            .and_then(|packed_elements| Some((held(packed_elements.buffer())?, packed_elements)));
/// +        let packed_elements = packed_elements.and_then(|packed_elements| Some((held(0)?, packed_elements)));
/// ```
#[test]
fn a_packed_view_is_read_from_a_file_beside_the_model() {
    let text = format!(
        r#"{{"asset":{{"version":"2.0"}},"extensionsRequired":["{KHR}"],
        "buffers":[{{"byteLength":48,"extensions":{{"{KHR}":{{"fallback":true}}}}}},
        {{"byteLength":{length},"uri":"packed.bin"}}],
        "bufferViews":[{{"buffer":0,"byteLength":48,"byteStride":12,"extensions":{{"{KHR}":
        {{"buffer":1,"byteLength":{length},"byteStride":12,"count":4,"mode":"ATTRIBUTES"}}}}}}],
        "accessors":[{{"bufferView":0,"componentType":5123,"type":"VEC3","count":3}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        length = VERTICES_1.len()
    );
    let mut file = ModelFile3d::try_new(text.into_bytes()).expect("the file reads");
    file.bring("packed.bin", VERTICES_1.to_vec())
        .expect("it is asked for");
    let scene = file.scene().expect("every file is there");
    assert_eq!(scene.instances()[0].mesh.vertices()[1].position[0], 300.0);
}

/// A few packed bytes stand for millions of indices, which a file may name for two primitives and not for more.
///
/// Red-check: each primitive may have as many as all of them
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        self.indices = left.ok_or(GlbError::InvalidAccessor)?;
/// +        self.indices = left.map(|_| self.indices).ok_or(GlbError::InvalidAccessor)?;
/// ```
#[test]
fn indices_many_primitives_name_are_counted_for_each() {
    const INDICES: usize = 3_145_728;
    // A block of 256 zeros has a byte.
    let blocks = INDICES / 4 / 256;
    let mut packed = vec![0xAA; 1 + blocks + 24];
    packed[0] = 0xA1;
    packed[1 + blocks..].fill(0);
    let views = format!(
        r#"{{"buffer":1,"byteLength":{INDICES},"extensions":{{"{KHR}":{{"buffer":0,"byteLength":{},
        "byteStride":4,"count":{},"mode":"ATTRIBUTES"}}}}}}"#,
        packed.len(),
        INDICES / 4
    );
    let accessors = format!(
        r#"{{"componentType":5126,"type":"VEC3","count":3}},{{"componentType":5126,"type":"VEC4","count":3}},
        {{"bufferView":0,"componentType":5121,"type":"SCALAR","count":{INDICES}}}"#
    );
    let primitive = r#"{"attributes":{"POSITION":0,"NORMAL":0,"TANGENT":1},"indices":2}"#;
    let read = |count| {
        mesh_of(
            &views,
            &packed,
            &vec![primitive; count].join(","),
            &accessors,
        )
    };
    let mesh = read(2).expect("two of them are within the limit");
    assert_eq!(mesh.indices().len(), INDICES);
    assert_eq!(read(3).err(), Some(GlbError::InvalidAccessor));
}
