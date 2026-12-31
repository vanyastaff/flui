//! A model in several files: which ones it asks for, what it takes for them, and what it reads then.

use std::time::Duration;

use flui_painting::{
    paint::Image,
    scene3d::{GlbError, Model3d, ModelFile3d, Scene3d},
};
use image::{ImageFormat, Rgba, RgbaImage};

use crate::scene3d_contract::build_glb;

const COLOUR: [u8; 4] = [40, 50, 60, 255];

/// The three corners of a triangle.
fn corners() -> Vec<u8> {
    let corners = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 2.0, 0.0];
    corners.iter().flat_map(|part| part.to_le_bytes()).collect()
}

fn picture() -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    RgbaImage::from_pixel(1, 1, Rgba(COLOUR))
        .write_to(&mut png, ImageFormat::Png)
        .expect("a texel encodes");
    png.into_inner()
}

/// A file of one triangle under one map, whose corners are in the buffer `buffer` of `buffers`.
fn json(buffers: &str, buffer: usize, images: &str) -> String {
    format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{buffers}],
        "bufferViews":[{{"buffer":{buffer},"byteLength":36}}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
        "images":[{images}],"textures":[{{"source":0}}],
        "materials":[{{"emissiveTexture":{{"index":0}}}}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#
    )
}

fn file(buffer_uri: &str, image_uri: &str) -> Result<ModelFile3d, GlbError> {
    let buffer = format!(r#"{{"byteLength":36,"uri":"{buffer_uri}"}}"#);
    let image = format!(r#"{{"uri":"{image_uri}"}}"#);
    ModelFile3d::try_new(json(&buffer, 0, &image).into_bytes())
}

/// The paths `file` asks for, with the bytes it says a buffer has.
fn needed(file: &ModelFile3d) -> Vec<(String, Option<usize>)> {
    let needed = file.needed().into_iter();
    needed.map(|one| (one.path, one.buffer_bytes)).collect()
}

/// How far the triangle of `scene` reaches, and the colour of its map.
fn shown(scene: &Scene3d) -> (f32, Option<[u8; 4]>) {
    let instance = &scene.instances()[0];
    let map = instance.material.emissive_texture.as_ref();
    let texel = map.map(|map| {
        let texel = map
            .content()
            .pixel_bytes()
            .and_then(<[u8]>::first_chunk::<4>);
        *texel.expect("a picture has a texel")
    });
    (instance.mesh.vertices()[2].position[1], texel)
}

/// Red-check: reading an image's bytes only from a view leaves the model without its picture.
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            (None, Some(uri)) => ImagePlace::Beside(files.path(uri)?),
/// +            (None, Some(_)) => return None,
/// ```
#[test]
fn a_model_reads_from_the_files_beside_it() {
    let mut file = file("parts/mesh.bin", "my%20skin.png").expect("the file reads");
    assert_eq!(
        needed(&file),
        [
            ("my skin.png".to_owned(), None),
            ("parts/mesh.bin".to_owned(), Some(36))
        ]
    );
    file.bring("my skin.png", picture())
        .expect("it is asked for");
    assert_eq!(needed(&file), [("parts/mesh.bin".to_owned(), Some(36))]);
    file.bring("parts/mesh.bin", corners())
        .expect("it is asked for");
    assert_eq!(needed(&file), []);

    let model = file.model().expect("every file is there");
    assert_eq!(shown(&model.scene()), (2.0, Some(COLOUR)));
    let scene = file.scene().expect("every file is there");
    assert_eq!(shown(&scene), (2.0, Some(COLOUR)));
}

/// Red-check: a buffer that was not brought read as an empty one is told as a broken accessor.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        let is_missing = |file: &FileBeside| file.buffer_bytes.is_some() && file.bytes.is_none();
/// +        let is_missing = |_: &FileBeside| false;
/// ```
#[test]
fn a_model_waits_for_its_buffers_and_not_for_its_pictures() {
    let mut file = file("mesh.bin", "skin.png").expect("the file reads");
    let missing = Some(GlbError::MissingFile("mesh.bin".to_owned()));
    assert_eq!(file.model().err(), missing);
    assert_eq!(file.scene().err(), missing);

    file.bring("mesh.bin", corners()).expect("it is asked for");
    let scene = file.scene().expect("the buffer is there");
    assert_eq!(shown(&scene), (2.0, None));
}

/// Red-check: without a look at its length a cut off buffer is taken, and found out as a broken accessor.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        if file.buffer_bytes.is_some_and(|least| bytes.len() < least) {
/// +        if false {
/// ```
#[test]
fn a_file_that_does_not_fit_is_refused_and_the_one_before_it_stays() {
    let mut file = file("mesh.bin", "skin.png").expect("the file reads");
    let wrong = |path: &str| Err(GlbError::WrongFile(path.to_owned()));
    assert_eq!(file.bring("other.bin", corners()), wrong("other.bin"));
    assert_eq!(file.bring("./mesh.bin", corners()), wrong("./mesh.bin"));

    file.bring("mesh.bin", corners()).expect("it is asked for");
    let cut = corners()[..35].to_vec();
    assert_eq!(file.bring("mesh.bin", cut), wrong("mesh.bin"));
    assert_eq!(shown(&file.scene().expect("the first stays")), (2.0, None));
}

/// Red-check: a path judged before its escapes are read lets an escaped `..` out of the folder.
/// ```diff
/// src/scene3d/glb/reference.rs
/// -    let path = percent_decoded(&written)?;
/// +    let path = written.clone();
/// @@
/// -    Some(names.join("/"))
/// +    percent_decoded(&names.join("/"))
/// ```
#[test]
fn a_path_stays_in_the_folder_of_its_file() {
    let inside = [
        ("a.bin", "a.bin"),
        ("./a.bin", "a.bin"),
        ("x/../a.bin", "a.bin"),
        ("x//y/a.bin", "x/y/a.bin"),
        (r"x\\y\\a.bin", "x/y/a.bin"),
        (" a.bin ", "a.bin"),
        (r"a\n.bin", "a.bin"),
        ("grande_sph%C3%A8re.bin", "grande_sphère.bin"),
        ("grande_sphère.bin", "grande_sphère.bin"),
        ("100%.bin", "100%.bin"),
        ("a%23b%3f.bin", "a#b?.bin"),
        ("..a/b.bin", "..a/b.bin"),
        ("com10.bin", "com10.bin"),
        ("console.bin", "console.bin"),
    ];
    for (uri, path) in inside {
        let file = file(uri, "skin.png");
        let file = file.unwrap_or_else(|error| panic!("{uri} names {path}: {error}"));
        let mut paths = needed(&file).into_iter().map(|(path, _)| path);
        assert!(paths.any(|needed| needed == path), "{uri}");
    }
    let outside = [
        "",
        ".",
        "x/..",
        "..",
        "../a.bin",
        "x/../../a.bin",
        "%2e%2e/a.bin",
        "..%2fa.bin",
        "%2E%2E%5Ca.bin",
        r"..\\a.bin",
        "/a.bin",
        "%2fa.bin",
        "//host/a.bin",
        "https://host/a.bin",
        "file:a.bin",
        "C:/a.bin",
        "C%3a/a.bin",
        "a.bin%3Astream",
        "a.bin?x=1",
        "a.bin#x",
        "a%00.bin",
        "a%ff.bin",
        "x/",
        "x/.",
        ".../a.bin",
        "NUL",
        "parts/con.bin",
        "Com1.tar.bin",
        "lpt%C2%B9.bin",
        "aux .bin",
        "aux/a.bin",
        ".../a.bin",
        "NUL",
        "parts/con.bin",
        "Com1.tar.bin",
        "lpt%C2%B9.bin",
        "aux .bin",
        "aux/a.bin",
        "a.bin.",
    ];
    for uri in outside {
        let stated = uri.replace(r"\\", r"\");
        assert_eq!(
            file(uri, "skin.png").err(),
            Some(GlbError::UnreachableFile(stated)),
            "{uri}"
        );
        // A model is read without a picture, so one out of reach is not asked for and refuses nothing.
        let file = file("mesh.bin", uri).expect("only a picture is out of reach");
        assert_eq!(needed(&file), [("mesh.bin".to_owned(), Some(36))], "{uri}");
    }
}

/// `bytes` as the digits of base64, filled up by `=`.
fn base64(bytes: &[u8]) -> String {
    let digits = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in bytes.chunks(3) {
        let word = three
            .iter()
            .fold(0_u32, |word, &byte| word << 8 | u32::from(byte));
        let word = word << (8 * (3 - three.len()));
        for at in 0..4 {
            let digit = digits[(word >> (18 - 6 * at)) as usize & 63];
            let is_there = at <= three.len();
            text.push(if is_there { char::from(digit) } else { '=' });
        }
    }
    text
}

/// Red-check: a buffer read only from a file beside this one leaves the one in its own URI out.
/// ```diff
/// src/scene3d/glb/files.rs
/// -            return reference::embedded_bytes(uri).map(Cow::Owned);
/// +            return None;
/// ```
#[test]
fn what_a_file_holds_as_base64_is_not_asked_for() {
    let digits = base64(&corners());
    let buffers = [
        format!("data:application/octet-stream;base64,{digits}"),
        format!("DATA:;BASE64,{digits}"),
        format!("data:;base64,{}", digits.trim_end_matches('=')),
        format!(r"data:;base64,{}\n{}", &digits[..5], &digits[5..]),
    ];
    for buffer in buffers {
        let image = format!("data:image/png;base64,{}", base64(&picture()));
        let file = file(&buffer, &image).expect("the file reads");
        assert_eq!(needed(&file), []);
        let scene = file.scene().expect("it holds everything");
        assert_eq!(shown(&scene), (2.0, Some(COLOUR)), "{buffer}");
    }
    // Not base64, digits it does not have, and one digit too many.
    for buffer in ["data:,AAAA", "data:;base64,AA*A", "data:;base64,AAAAA"] {
        let file = file(buffer, "skin.png").expect("the bytes are read with the model");
        assert_eq!(
            file.scene().err(),
            Some(GlbError::InvalidAccessor),
            "{buffer}"
        );
    }
}

/// Red-check: a container whose first buffer is its chunk whatever it names reads the wrong bytes.
/// ```diff
/// src/scene3d/glb/files.rs
/// -                Some(uri) => self.named(uri),
/// +                Some(_) if at == 0 => Some(Cow::Borrowed(self.binary)),
/// +                Some(uri) => self.named(uri),
/// ```
#[test]
fn a_container_may_name_files_as_well() {
    let picture_of = r#"{"uri":"skin.png"}"#;
    let chunk_and_file = r#"{"byteLength":4},{"byteLength":36,"uri":"mesh.bin"}"#;
    let file_alone = r#"{"byteLength":36,"uri":"mesh.bin"}"#;
    for (buffers, buffer) in [(chunk_and_file, 1), (file_alone, 0)] {
        let glb = build_glb(&json(buffers, buffer, picture_of), &[0; 36]);
        let mut file = ModelFile3d::try_new(glb).expect("the file reads");
        file.bring("mesh.bin", corners()).expect("it is asked for");
        assert_eq!(
            shown(&file.scene().expect("the buffer is there")),
            (2.0, None)
        );
    }

    // One that holds everything reads as it does without this type.
    let glb = build_glb(&json(r#"{"byteLength":36}"#, 0, picture_of), &corners());
    let file = ModelFile3d::try_new(glb.clone()).expect("the file reads");
    let model = Model3d::from_glb_bytes(&glb).expect("the file reads");
    assert_eq!(
        shown(&file.scene().expect("it has its buffer")),
        shown(&model.scene())
    );
}

/// Red-check: a buffer that only repeats a packed one asked for like any other.
/// ```diff
/// src/scene3d/glb/files.rs
/// -    for item in list("buffers").iter().filter(|item| !is_fallback(item)) {
/// +    for item in list("buffers") {
/// ```
#[test]
fn a_file_is_asked_for_once_and_only_where_it_is_read() {
    let packed_again = r#"{"byteLength":36,"uri":"mesh.bin"},{"byteLength":99,"uri":"mesh.bin"},
        {"byteLength":36,"uri":"plain.bin","extensions":{"EXT_meshopt_compression":{"fallback":true}}}"#;
    // No texture names the second picture.
    let images = r#"{"uri":"mesh.bin"},{"uri":"unused.png"}"#;
    let file = ModelFile3d::try_new(json(packed_again, 0, images).into_bytes());
    let file = file.expect("the file reads");
    assert_eq!(needed(&file), [("mesh.bin".to_owned(), Some(99))]);
}

/// Red-check: a sum of buffers that is not held lets a file ask for more than is read.
/// ```diff
/// src/scene3d/glb/files.rs
/// -            room: room.ok_or(GlbError::TooLarge)?,
/// +            room: room.unwrap_or(0),
/// ```
///
/// Red-check: the text of a `.gltf` not counted with its files.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        let room = stated.try_fold(MAX_GLB_BYTES - read, usize::checked_sub);
/// +        let room = stated.try_fold(MAX_GLB_BYTES - bytes.len(), usize::checked_sub);
/// ```
#[test]
fn buffers_past_the_limit_are_refused_before_one_is_read() {
    let two = |second: usize| {
        let buffers = format!(
            r#"{{"byteLength":100000000,"uri":"a.bin"}},{{"byteLength":{second},"uri":"b.bin"}}"#
        );
        json(&buffers, 0, "")
    };
    // As many digits in every length asked about here.
    let left = 256 * 1024 * 1024 - 100_000_000 - two(100_000_000).len();
    let read = |second| ModelFile3d::try_new(two(second).into_bytes());
    assert!(read(left).is_ok(), "as many as are read");
    assert_eq!(read(left + 1).err(), Some(GlbError::TooLarge));
}

/// Red-check: files brought without a count of them hold as much memory as an application hands over.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        self.room = room.ok_or(GlbError::TooLarge)?;
/// +        self.room = room.unwrap_or(self.room);
/// ```
///
/// Red-check: a picture that takes the room of a buffer.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        let before = before.or(file.buffer_bytes).unwrap_or(0);
/// +        let before = before.unwrap_or(0);
/// ```
#[test]
fn a_picture_leaves_the_buffers_their_room() {
    let limit = 256 * 1024 * 1024;
    let mut file = file("mesh.bin", "skin.png").expect("the file reads");
    // Zeroed pages are not touched, so neither takes memory.
    let too_large = file.bring("skin.png", vec![0; limit]);
    assert_eq!(too_large, Err(GlbError::TooLarge));
    let text = json(
        r#"{"byteLength":36,"uri":"mesh.bin"}"#,
        0,
        r#"{"uri":"skin.png"}"#,
    )
    .len();
    let left = limit - text - 36;
    assert_eq!(
        file.bring("skin.png", vec![0; left + 1]),
        Err(GlbError::TooLarge)
    );
    file.bring("skin.png", vec![0; left]).expect("it fits");
    file.bring("mesh.bin", corners()).expect("its room is kept");
    // The room of what is replaced is free again.
    let longer = [corners(), vec![0]].concat();
    assert_eq!(
        file.bring("mesh.bin", longer.clone()),
        Err(GlbError::TooLarge)
    );
    file.bring("skin.png", picture()).expect("it is smaller");
    file.bring("mesh.bin", longer).expect("there is room");
    let scene = file.scene().expect("every file is there");
    assert_eq!(shown(&scene), (2.0, Some(COLOUR)));
}

/// Red-check: the folder of the file left out of the paths.
/// ```diff
/// src/scene3d/glb/reference.rs
/// -    for name in folder.split('/').chain(path.split('/')) {
/// +    for name in "".split(folder).chain(path.split('/')) {
/// ```
#[test]
fn a_model_shares_its_pictures_with_those_beside_its_folder() {
    let buffer = r#"{"byteLength":36,"uri":"chair.bin"}"#;
    let of = |folder: &str, picture: &str| {
        let text = json(buffer, 0, &format!(r#"{{"uri":"{picture}"}}"#));
        ModelFile3d::try_new_in(folder, text.into_bytes()).expect("the file reads")
    };
    for folder in ["models/chair", "/models/chair/"] {
        let mut file = of(folder, "../textures/oak.png");
        let expected = [
            ("models/chair/chair.bin".to_owned(), Some(36)),
            ("models/textures/oak.png".to_owned(), None),
        ];
        assert_eq!(needed(&file), expected, "{folder}");
        file.bring("models/chair/chair.bin", corners())
            .expect("it is asked for");
        file.bring("models/textures/oak.png", picture())
            .expect("it is asked for");
        let scene = file.scene().expect("every file is there");
        assert_eq!(shown(&scene), (2.0, Some(COLOUR)), "{folder}");
    }
    let past_the_root = of("models/chair", "../../../oak.png");
    assert_eq!(needed(&past_the_root).len(), 1, "only the buffer");
}

/// Red-check: a picture decoded anew for each spelling of its path.
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            (None, Some(uri)) => ImagePlace::Beside(files.path(uri)?),
/// +            (None, Some(uri)) => return image_of(files.at(&files.path(uri)?)?, &mut room),
/// ```
#[test]
fn a_picture_named_in_two_ways_is_one() {
    let buffer = r#"{"byteLength":36,"uri":"mesh.bin"}"#;
    let text = json(buffer, 0, r#"{"uri":"skin.png"},{"uri":"./%73kin.png"}"#)
        .replace(r#""textures":["#, r#""textures":[{"source":1},"#)
        .replace(
            r#""emissiveTexture":{"index":0}"#,
            r#""emissiveTexture":{"index":0},"occlusionTexture":{"index":1}"#,
        );
    let mut file = ModelFile3d::try_new(text.into_bytes()).expect("the file reads");
    file.bring("mesh.bin", corners()).expect("it is asked for");
    file.bring("skin.png", picture()).expect("it is asked for");
    let scene = file.scene().expect("every file is there");
    let material = &scene.instances()[0].material;
    let glow = material.emissive_texture.as_ref();
    let open = material.occlusion_texture.as_ref();
    let of = Image::content;
    let glow = glow.map(of).expect("the picture reads").pixel_bytes();
    let open = open.map(of).expect("the picture reads").pixel_bytes();
    assert_eq!(glow.map(<[u8]>::as_ptr), open.map(<[u8]>::as_ptr));
}

/// Red-check: the animations of a file in parts left out.
/// ```diff
/// src/scene3d/glb/files.rs
/// -        read_model(&self.root, self.files()?, read_animations)
/// +        read_model(&self.root, self.files()?, |_, _, _| Ok(Vec::new()))
/// ```
#[test]
fn a_model_in_several_files_moves() {
    let keys = [0.0_f32, 1.0, 0.0, 0.0, 0.0, 4.0, 0.0, 0.0];
    let keys = keys.iter().flat_map(|part| part.to_le_bytes()).collect();
    let buffers = r#"{"byteLength":36,"uri":"mesh.bin"},{"byteLength":32,"uri":"walk.bin"}"#;
    let text = json(buffers, 0, "")
        .replace(
            r#""bufferViews":["#,
            r#""animations":[{"samplers":[{"input":1,"output":2}],
            "channels":[{"sampler":0,"target":{"node":0,"path":"translation"}}]}],"bufferViews":["#,
        )
        .replace(
            r#""byteLength":36}],"#,
            r#""byteLength":36},{"buffer":1,"byteLength":32}],"#,
        )
        .replace(
            r#""type":"VEC3"}"#,
            r#""type":"VEC3"},{"bufferView":1,"componentType":5126,"count":2,"type":"SCALAR"},
            {"bufferView":1,"byteOffset":8,"componentType":5126,"count":2,"type":"VEC3"}"#,
        );
    let mut file = ModelFile3d::try_new(text.into_bytes()).expect("the file reads");
    file.bring("mesh.bin", corners()).expect("it is asked for");
    file.bring("walk.bin", keys).expect("it is asked for");
    let model = file.model().expect("every file is there");
    let walk = model.animations().next().expect("the file has one");
    let half = walk.scene_at(Duration::from_millis(500));
    assert_eq!(half.instances()[0].transform.m[12], 2.0);
}

/// A container read by itself takes what its URIs hold and nothing that they only name.
///
/// Red-check: a buffer that names a file read out of the chunk.
/// ```diff
/// src/scene3d/glb/files.rs
/// -                Some(uri) => self.named(uri),
/// +                Some(_) if at == 0 => Some(Cow::Borrowed(self.binary)),
/// +                Some(uri) => self.named(uri),
/// ```
#[test]
fn a_container_read_by_itself_holds_what_its_uris_hold() {
    let read = |buffer: &str, picture: &str| {
        let buffer = format!(r#"{{"byteLength":36,"uri":"{buffer}"}}"#);
        let picture = format!(r#"{{"uri":"{picture}"}}"#);
        let glb = build_glb(&json(&buffer, 0, &picture), &[0; 36]);
        Scene3d::from_glb_bytes(&glb).map(|scene| shown(&scene))
    };
    let buffer = format!("data:;base64,{}", base64(&corners()));
    let inside = format!("data:image/png;base64,{}", base64(&picture()));
    assert_eq!(read(&buffer, &inside), Ok((2.0, Some(COLOUR))));
    assert_eq!(read(&buffer, "skin.png"), Ok((2.0, None)));
    assert_eq!(read("mesh.bin", &inside), Err(GlbError::InvalidAccessor));
}

/// Red-check: JSON of the first version of glTF read as if it were of the second is told as a scene without
/// a mesh.
/// ```diff
/// src/scene3d/glb/files.rs
/// -    version().is_some_and(|(major, _)| major == "2")
/// +    version().is_none_or(|_| true)
/// ```
#[test]
fn json_of_another_version_is_refused() {
    let second = json(r#"{"byteLength":36,"uri":"mesh.bin"}"#, 0, "");
    let first = second.replace(r#""version":"2.0""#, r#""version":"1.0""#);
    let of = |json: &str| ModelFile3d::try_new(json.as_bytes().to_vec()).err();
    assert_eq!(of(&first), Some(GlbError::InvalidHeader));
    assert_eq!(of("{}"), Some(GlbError::InvalidHeader));
    assert_eq!(of("no JSON"), Some(GlbError::MalformedChunk));
    assert_eq!(of(&second), None);
    assert_eq!(
        of(&format!("\u{feff}{second}")),
        None,
        "after a byte order mark"
    );
}

/// A picture that says it is of 8192 by 8192 texels, 256 MiB decoded, and holds one.
fn claimed_picture() -> Vec<u8> {
    let mut png = picture();
    png[16..24].copy_from_slice(&[0, 0, 32, 0, 0, 0, 32, 0]);
    // The CRC-32 of the chunk with its name.
    let crc = png[12..29].iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(crc ^ u32::from(byte), |crc, _| {
            (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg())
        })
    });
    png[29..33].copy_from_slice(&(!crc).to_be_bytes());
    png
}

/// Red-check: pictures take no room
/// ```diff
/// src/scene3d/glb/materials.rs
/// -        take((u64::from(width) * u64::from(height)).saturating_mul(4))?;
/// +        take(u64::from(width.min(height).min(0)))?;
/// ```
#[test]
fn pictures_past_the_limit_of_a_file_are_left_out() {
    let buffer = r#"{"byteLength":36,"uri":"mesh.bin"}"#;
    // 2 GiB are for all of them.
    for (claimed, expected) in [(7, Some(COLOUR)), (8, None)] {
        let names = (0..claimed).map(|at| format!("{at}.png"));
        let names: Vec<_> = names.chain(["skin.png".to_owned()]).collect();
        let images: Vec<_> = names
            .iter()
            .map(|name| format!(r#"{{"uri":"{name}"}}"#))
            .collect();
        let sources: Vec<_> = (0..=claimed)
            .map(|at| format!(r#"{{"source":{at}}}"#))
            .collect();
        let text = json(buffer, 0, &images.join(","))
            .replace(r#"{"source":0}"#, &sources.join(","))
            .replace(
                r#""emissiveTexture":{"index":0}"#,
                &format!(r#""emissiveTexture":{{"index":{claimed}}}"#),
            );
        let mut file = ModelFile3d::try_new(text.into_bytes()).expect("the file reads");
        file.bring("mesh.bin", corners()).expect("it is asked for");
        for name in &names[..claimed] {
            file.bring(name, claimed_picture())
                .expect("it is asked for");
        }
        file.bring("skin.png", picture()).expect("it is asked for");
        let scene = file.scene().expect("a model reads without a picture");
        assert_eq!(shown(&scene), (2.0, expected), "{claimed}");
    }
}
