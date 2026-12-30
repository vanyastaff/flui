//! The maps a material of a `.glb` names beside its base colour, and the factors beside them.

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{
        AlphaMode, GlbError, MaterialMap, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d, SecondMaps,
        TextureWrap,
    },
};
use image::{ImageFormat, Rgba, RgbaImage};

use crate::scene3d_contract::build_glb;

/// The colours of images 0, 1 and 2.
const COLOURS: [[u8; 4]; 3] = [[10, 20, 30, 255], [40, 50, 60, 255], [70, 80, 90, 255]];

/// The texture coordinates of the three vertices, in sets 0 and 1.
const SETS: [[[f32; 2]; 3]; 2] = [
    [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
    [[0.5, 0.5], [0.75, 0.5], [0.5, 0.75]],
];

/// What the texture of image 1 states of how it is read. That of image 2 states one axis alone, and that of image 0 has no
/// sampler.
const SAMPLER: &str = r#"{"wrapS":33071,"wrapT":33648,"magFilter":9728,"minFilter":9987}"#;

/// What a file with one triangle, one image of a texel for each of [`COLOURS`] and
/// `material` loads.
fn read(material: &str) -> Result<MeshInstance3d, GlbError> {
    read_primitive(
        material,
        r#""attributes":{"POSITION":0,"TEXCOORD_0":1,"TEXCOORD_1":2}"#,
    )
}

/// The model of `material` on the primitive that `stated` is.
fn read_primitive(material: &str, stated: &str) -> Result<MeshInstance3d, GlbError> {
    let positions = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let sets = SETS.as_flattened().as_flattened();
    let mut bin: Vec<u8> = positions
        .iter()
        .chain(sets)
        .flat_map(|coordinate| coordinate.to_le_bytes())
        .collect();
    let mut views = r#"{"buffer":0,"byteLength":84}"#.to_owned();
    for colour in COLOURS {
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(1, 1, Rgba(colour))
            .write_to(&mut png, ImageFormat::Png)
            .expect("a texel encodes");
        let png = png.into_inner();
        let view = format!(
            r#",{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#,
            bin.len(),
            png.len()
        );
        views.push_str(&view);
        bin.extend_from_slice(&png);
    }
    let json = format!(
        r#"{{"asset":{{"version":"2.0"}},"buffers":[{{"byteLength":{total}}}],
        "bufferViews":[{views}],
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}},
        {{"bufferView":0,"byteOffset":36,"componentType":5126,"count":3,"type":"VEC2"}},
        {{"bufferView":0,"byteOffset":60,"componentType":5126,"count":3,"type":"VEC2"}}],
        "images":[{{"bufferView":1}},{{"bufferView":2}},{{"bufferView":3}}],
        "samplers":[{{"wrapS":33071}},{SAMPLER}],
        "textures":[{{"source":0}},{{"source":1,"sampler":1}},{{"source":2,"sampler":0}}],
        "materials":[{material}],
        "meshes":[{{"primitives":[{{{stated},"material":0}}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        total = bin.len(),
    );
    Scene3d::from_glb_bytes(&build_glb(&json, &bin)).map(|scene| scene.instances()[0].clone())
}

fn load(material: &str) -> PbrMaterial {
    read(material).expect("the model reads").material
}

/// Each map goes to its own place with the factor beside it, which is one where the file states
/// none.
///
/// Red-check: the strength read beside the wrong map
/// ```diff
/// src/scene3d/glb/materials.rs
/// -        let strength = part("occlusionTexture", "strength");
/// +        let strength = part("normalTexture", "strength");
/// ```
///
/// Red-check: the strength of the glow dropped
/// ```diff
/// src/scene3d/glb/materials.rs
/// -        material.emissive = material.emissive.map(|glow| glow * strength);
/// +        material.emissive = material.emissive.map(|glow| glow * strength.min(1.0));
/// ```
#[test]
fn a_material_takes_its_maps_and_their_factors() {
    let texel = |image: &Option<Image>| {
        let image = image.as_ref()?;
        image.content().pixel_bytes().map(<[u8]>::to_vec)
    };
    let plain = load(
        r#"{"normalTexture":{"index":0},"occlusionTexture":{"index":1},"emissiveTexture":{"index":2},
        "emissiveFactor":[1,0.5,0.25]}"#,
    );
    assert_eq!(
        [
            texel(&plain.normal_texture),
            texel(&plain.occlusion_texture),
            texel(&plain.emissive_texture)
        ],
        COLOURS.map(|colour| Some(colour.to_vec()))
    );
    assert_eq!((plain.normal_scale, plain.occlusion_strength), (1.0, 1.0));
    assert_eq!(plain.emissive, [1.0, 0.5, 0.25]);

    let stated = load(
        r#"{"normalTexture":{"index":0,"scale":0.5},"occlusionTexture":{"index":1,"strength":0.25},
        "emissiveFactor":[1,0.5,0.25],
        "extensions":{"KHR_materials_emissive_strength":{"emissiveStrength":4}}}"#,
    );
    assert_eq!(
        (stated.normal_scale, stated.occlusion_strength),
        (0.5, 0.25)
    );
    assert_eq!(stated.emissive, [4.0, 2.0, 1.0]);
}

/// What the alpha of a file's material means: nothing unless the file says so, even that of its
/// base colour, a cutoff of a half where none is stated, or translucency.
///
/// Red-check: a file's cutoff not read
/// ```diff
/// src/scene3d/glb/materials.rs
/// -                cutoff: cutoff.unwrap_or(0.5),
/// +                cutoff: 0.5,
/// ```
///
/// Red-check: a material that states nothing is painted
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            .alpha_mode(AlphaMode::Opaque);
/// +            .alpha_mode(AlphaMode::Painted);
/// ```
#[test]
fn a_material_takes_the_meaning_of_its_alpha() {
    let faint = r#""pbrMetallicRoughness":{"baseColorFactor":[1,1,1,0.4]}"#;
    let cases = [
        ("", AlphaMode::Opaque, false),
        (r#","alphaMode":"OPAQUE""#, AlphaMode::Opaque, false),
        (
            r#","alphaMode":"MASK""#,
            AlphaMode::Cutout { cutoff: 0.5 },
            false,
        ),
        (
            r#","alphaMode":"MASK","alphaCutoff":0.25"#,
            AlphaMode::Cutout { cutoff: 0.25 },
            false,
        ),
        (r#","alphaMode":"BLEND""#, AlphaMode::Blend, true),
    ];
    for (stated, mode, is_translucent) in cases {
        let material = load(&format!("{{{faint}{stated}}}"));
        assert_eq!(material.alpha_mode, mode, "{stated}");
        assert_eq!(material.is_translucent(), is_translucent, "{stated}");
    }
}

/// A material written to a file and read again looks as it did: the file says `BLEND` of a painted
/// one whose base colour is not opaque.
///
/// Red-check: the file says nothing of the alpha
/// ```diff
/// src/scene3d/glb/writer.rs
/// -            r#""alphaMode":{alpha_mode}{light}}}"#,
/// +            r#""was":{alpha_mode}{light}}}"#,
/// ```
#[test]
fn a_written_material_keeps_the_meaning_of_its_alpha() {
    let modes = [
        (AlphaMode::Painted, 1.0, AlphaMode::Opaque),
        (AlphaMode::Painted, 0.5, AlphaMode::Blend),
        (AlphaMode::Opaque, 0.5, AlphaMode::Opaque),
        (AlphaMode::Blend, 1.0, AlphaMode::Blend),
        (
            AlphaMode::Cutout { cutoff: 0.25 },
            0.5,
            AlphaMode::Cutout { cutoff: 0.25 },
        ),
    ];
    for (mode, alpha, read) in modes {
        let mut material = PbrMaterial::default().alpha_mode(mode);
        material.base_color[3] = alpha;
        let quad = Mesh3d::quad(1.0, 1.0);
        let bytes = Scene3d::encode_single_mesh_glb(&quad, &material, Matrix4::IDENTITY);
        let scene = Scene3d::from_glb_bytes(&bytes).expect("the model reads");
        assert_eq!(scene.instances()[0].material.alpha_mode, read, "{mode:?}");
    }
}

/// A file whose factors no material can have is refused, as one with such a light is: a number
/// past what an `f32` holds would leave a scene the canvas draws nothing of, and a glow below
/// nothing would take light away.
///
/// Red-check: the factors of a file taken as they are
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            if !material.is_finite() || cuts_below_nothing || glows_below_nothing {
/// +            if cuts_below_nothing || glows_below_nothing {
/// ```
///
/// Red-check: a glow below nothing taken
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            if !material.is_finite() || cuts_below_nothing || glows_below_nothing {
/// +            if !material.is_finite() || cuts_below_nothing {
/// ```
#[test]
fn a_material_with_factors_none_can_have_refuses_the_file() {
    let glow = |factor: &str, strength: &str| {
        format!(
            r#"{{"emissiveFactor":{factor},
            "extensions":{{"KHR_materials_emissive_strength":{{"emissiveStrength":{strength}}}}}}}"#
        )
    };
    for material in [
        glow("[0,0,0]", "1e39"),
        glow("[1,1e30,2]", "1e30"),
        glow("[1,1,1]", "-4"),
        r#"{"alphaMode":"MASK","alphaCutoff":-0.5}"#.to_owned(),
        r#"{"normalTexture":{"index":0,"scale":1e39}}"#.to_owned(),
        r#"{"pbrMetallicRoughness":{"baseColorFactor":[1,1e39,1,1]}}"#.to_owned(),
    ] {
        assert_eq!(
            read(&material).err(),
            Some(GlbError::MalformedChunk),
            "{material}"
        );
    }
    // A strength past one is all of the map.
    let strong = load(r#"{"occlusionTexture":{"index":1,"strength":1e39}}"#);
    assert_eq!(strong.occlusion_strength, 1.0);
}

/// A vertex stands on the maps of its material where the file reads them: in the set a map names, or the one
/// its transform names instead, scaled, turned and moved.
///
/// `quadrant` is the example of `KHR_texture_transform`: the lower left quarter of the picture, turned
/// clockwise by 90 degrees.
///
/// Red-check: the turn goes the other way
/// ```diff
/// src/scene3d/glb/coordinates.rs
/// -            let (sin, cos) = self.rotation.sin_cos();
/// +            let (sin, cos) = (-self.rotation).sin_cos();
/// ```
///
/// Red-check: the set a transform names is not looked at
/// ```diff
/// src/scene3d/glb/coordinates.rs
/// -            set: whole_number(moved, "texCoord")?.unwrap_or(stated.set),
/// +            set: stated.set,
/// ```
#[test]
fn a_vertex_stands_where_its_maps_are_read() {
    let quadrant = r#""offset":[0,1],"rotation":1.57079632679,"scale":[0.5,0.5]"#;
    let moved = |of: &str| format!(r#","extensions":{{"KHR_texture_transform":{{{of}}}}}"#);
    let cases = [
        (String::new(), SETS[0]),
        (r#","texCoord":1"#.to_owned(), SETS[1]),
        (moved(quadrant), [[0.0, 1.0], [0.0, 0.5], [0.5, 1.0]]),
        (
            format!(r#","texCoord":0{}"#, moved(r#""texCoord":1,"scale":[2,4]"#)),
            [[1.0, 2.0], [1.5, 2.0], [1.0, 3.0]],
        ),
        // A set the mesh does not have.
        (r#","texCoord":7"#.to_owned(), [[0.0; 2]; 3]),
    ];
    for (stated, expected) in cases {
        let texture = format!(r#"{{"index":0{stated}}}"#);
        for material in [
            format!(r#"{{"pbrMetallicRoughness":{{"baseColorTexture":{texture}}}}}"#),
            format!(r#"{{"normalTexture":{texture}}}"#),
            // A picture the file does not have leaves its coordinates.
            format!(r#"{{"normalTexture":{{"index":9{stated}}}}}"#),
        ] {
            let mesh = read(&material).expect("the model reads").mesh;
            let uvs = mesh.vertices().iter().map(|vertex| vertex.uv);
            for (uv, expected) in uvs.zip(expected) {
                let apart = [0, 1].map(|axis| (uv[axis] - expected[axis]).abs());
                assert!(apart[0].max(apart[1]) < 1e-6, "{material}: {uv:?}");
            }
        }
    }
    for bad in [
        r#","texCoord":0.5"#.to_owned(),
        moved(r#""scale":2"#),
        moved(r#""rotation":"half""#),
        moved(r#""offset":[1e300,0]"#),
    ] {
        let material = format!(r#"{{"normalTexture":{{"index":0{bad}}}}}"#);
        assert!(read(&material).is_err(), "{bad}");
    }
}

/// The maps of a material are read at two pairs of coordinates, that of the first map and one more, and the mesh has
/// both. A map at a third pair is left out, and with it the glow it would have placed.
///
/// Red-check: a map lies at the second pair wherever the file puts it
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            has_a_place = *second == coordinates;
/// +            has_a_place = *second == coordinates || texture < 9;
/// ```
///
/// Red-check: a map at the second pair is read at the first
/// ```diff
/// src/scene3d/glb/materials.rs
/// -                self.at_second = self.at_second.with(map);
/// +                let _ = map;
/// ```
///
/// Red-check: a surface whose map is left out glows whole
/// ```diff
/// src/scene3d/glb/materials.rs
/// -        Taken::LeftOut => material.emissive = [0.0; 3],
/// +        Taken::LeftOut => {}
/// ```
#[test]
fn the_maps_of_a_file_lie_at_two_pairs_of_coordinates() {
    use MaterialMap::{Emissive, MetallicRoughness, Normal, Occlusion};
    let at_set_1 = r#","texCoord":1"#;
    let moved = r#","extensions":{"KHR_texture_transform":{"scale":[2,2]}}"#;
    let twice = SETS[0].map(|uv| uv.map(|part| 2.0 * part));
    let all: &[_] = &[MetallicRoughness, Normal, Emissive, Occlusion];
    let (body, rest) = all.split_at(2);
    // Where the first map, those of the body and the rest are read, the pairs of the mesh, and the maps at the second.
    for (stated, uvs, at_second, are_left_out) in [
        (["", "", ""], (SETS[0], None), &[][..], false),
        ([moved, moved, moved], (twice, None), &[], false),
        (["", moved, moved], (SETS[0], Some(twice)), all, false),
        ([at_set_1, "", ""], (SETS[1], Some(SETS[0])), all, false),
        (["", at_set_1, ""], (SETS[0], Some(SETS[1])), body, false),
        (["", "", at_set_1], (SETS[0], Some(SETS[1])), rest, false),
        (["", at_set_1, moved], (SETS[0], Some(SETS[1])), body, true),
    ] {
        let [base, body, rest] = stated;
        let instance = read(&format!(
            r#"{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0{base}}},
            "metallicRoughnessTexture":{{"index":1{body}}}}},"normalTexture":{{"index":1{body}}},
            "occlusionTexture":{{"index":1{rest}}},"emissiveTexture":{{"index":2{rest}}},
            "emissiveFactor":[1,1,1]}}"#
        ))
        .expect("the model reads");
        let (mesh, material) = (instance.mesh, instance.material);
        let first: Vec<_> = mesh.vertices().iter().map(|vertex| vertex.uv).collect();
        assert_eq!(first, uvs.0, "{stated:?}");
        assert_eq!(
            mesh.second_uvs(),
            uvs.1.as_ref().map(|uvs| &uvs[..]),
            "{stated:?}"
        );
        assert_eq!(
            material.second.maps,
            at_second.iter().copied().collect(),
            "{stated:?}"
        );
        let has = [
            material.base_color_texture.is_some(),
            material.metallic_roughness_texture.is_some(),
            material.normal_texture.is_some(),
        ];
        assert_eq!(has, [true; 3], "{stated:?}");
        let stays = !are_left_out;
        assert_eq!(material.occlusion_texture.is_some(), stays, "{stated:?}");
        assert_eq!(material.emissive_texture.is_some(), stays, "{stated:?}");
        let glow = if stays { 1.0 } else { 0.0 };
        assert_eq!(material.emissive, [glow; 3], "{stated:?}");
    }
}

/// A primitive without the coordinates a map names reads the corner of its picture, at the second pair as at the first,
/// and not at coordinates that are for another map.
///
/// Red-check: such a mesh has no second pair
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -    let second_uvs = second_uvs.map(|uvs| uvs.unwrap_or_else(|| vec![[0.0; 2]; count]));
/// +    let second_uvs = second_uvs.flatten();
/// ```
#[test]
fn a_map_without_coordinates_shows_its_corner() {
    let material = r#"{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}},
        "occlusionTexture":{"index":1,"texCoord":1}}"#;
    let corner = [[0.0; 2]; 3];
    for (stated, first, second) in [
        (r#""TEXCOORD_0":1"#, SETS[0], corner),
        (r#""TEXCOORD_1":2"#, corner, SETS[1]),
    ] {
        let stated = format!(r#""attributes":{{"POSITION":0,{stated}}}"#);
        let mesh = read_primitive(material, &stated).expect("reads").mesh;
        let read: Vec<_> = mesh.vertices().iter().map(|vertex| vertex.uv).collect();
        assert_eq!(read, first, "{stated}");
        assert_eq!(mesh.second_uvs(), Some(&second[..]), "{stated}");
    }
}

/// The factors beside a map whose picture could not be read stay, for a picture the application puts there.
///
/// Red-check: a picture that could not be read is one left out
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            None => Taken::Nothing,
/// +            None => Taken::LeftOut,
/// ```
#[test]
fn a_picture_that_could_not_be_read_leaves_its_factors() {
    let material = load(
        r#"{"pbrMetallicRoughness":{"metallicRoughnessTexture":{"index":9},"metallicFactor":0.75},
        "emissiveTexture":{"index":9},"emissiveFactor":[1,0.5,0]}"#,
    );
    assert!(material.metallic_roughness_texture.is_none() && material.emissive_texture.is_none());
    assert_eq!(
        (material.metallic, material.emissive),
        (0.75, [1.0, 0.5, 0.0])
    );
}

/// A tangent the file leaves to be computed goes along the picture as it lies on the mesh, turned over and on
/// a small part of it as well.
///
/// The set goes with the mesh to the right and up, where the picture goes down.
///
/// Red-check: a small part of a picture is no part
/// ```diff
/// src/scene3d/mesh.rs
/// -            let covers_texture = denom.abs() > 1e-6 * (across.abs() + along.abs());
/// +            let covers_texture = denom.abs() > 1e-8;
/// ```
///
/// Red-check: the coordinates stay as the set has them
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -        Ok::<_, GlbError>(read.transpose()?.map(|uvs| coordinates.place(uvs)))
/// +        read.transpose()
/// ```
///
/// Red-check: a tangent goes along the first pair
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -    let normal_uvs = if uvs.along_second {
/// +    let normal_uvs = if false {
/// ```
#[test]
fn a_tangent_goes_along_the_picture_as_it_lies() {
    for (scale, expected) in [
        ("[1,1]", [1.0, 0.0, 0.0, -1.0]),
        ("[1,-1]", [1.0, 0.0, 0.0, 1.0]),
        ("[-1,1]", [-1.0, 0.0, 0.0, 1.0]),
        ("[-0.00001,0.00001]", [-1.0, 0.0, 0.0, 1.0]),
        ("[1e-20,1]", [1.0, 0.0, 0.0, -1.0]),
        ("[-1e-20,1]", [-1.0, 0.0, 0.0, 1.0]),
    ] {
        let material = format!(
            r#"{{"normalTexture":{{"index":0,"extensions":{{"KHR_texture_transform":{{"scale":{scale}}}}}}}}}"#
        );
        let mesh = read(&material).expect("the model reads").mesh;
        for vertex in mesh.vertices() {
            assert_eq!(vertex.tangent, expected, "{scale}");
        }
    }

    // The map of the normals alone has a say, also at the second pair.
    let over = r#""extensions":{"KHR_texture_transform":{"scale":[-1,1]}}"#;
    for (base, normals, expected) in [
        ("", format!(",{over}"), [-1.0, 0.0, 0.0, 1.0]),
        (&format!(",{over}"), String::new(), [1.0, 0.0, 0.0, -1.0]),
    ] {
        let material = format!(
            r#"{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":0{base}}}}},
            "normalTexture":{{"index":1{normals}}}}}"#
        );
        let mesh = read(&material).expect("the model reads").mesh;
        for vertex in mesh.vertices() {
            assert_eq!(vertex.tangent, expected, "{material}");
        }
    }
}

/// A shape the mesh takes, twice as large, has the tangents of the map of the normals too, at whichever pair that lies.
///
/// Red-check: the tangents of a target go along the first pair
/// ```diff
/// src/scene3d/glb/meshes.rs
/// -    let targets = read_targets(primitive, names, &rest, buffers, &mut allowance.targets)?;
/// +    let mut along_first = vertices.clone();
/// +    for (at, vertex) in along_first.iter_mut().enumerate() {
/// +        vertex.uv = first_uvs.as_ref().map_or([0.0, 0.0], |all| all[at]);
/// +    }
/// +    let rest = Rest { vertices: &along_first, ..rest };
/// +    let targets = read_targets(primitive, names, &rest, buffers, &mut allowance.targets)?;
/// ```
#[test]
fn a_target_goes_along_the_map_of_the_normals() {
    let material = r#"{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}},"normalTexture":
        {"index":1,"extensions":{"KHR_texture_transform":{"scale":[-1,1]}}}}"#;
    let stated = r#""attributes":{"POSITION":0,"TEXCOORD_0":1},"targets":[{"POSITION":0}]"#;
    let mesh = read_primitive(material, stated).expect("reads").mesh;
    let offsets = mesh.morph_targets()[0].offsets();
    assert_eq!(offsets.len(), 2, "the vertices that move");
    for offset in offsets {
        assert_eq!(offset.tangent, [0.0; 3]);
    }
}

/// A material reads its maps as the sampler of its first one says, and as glTF does without one: again and again, and
/// mixed. A number that means nothing there refuses the file.
///
/// Red-check: the axes take the place of one another
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            wrap: [wrap("wrapS")?, wrap("wrapT")?],
/// +            wrap: [wrap("wrapT")?, wrap("wrapS")?],
/// ```
///
/// Red-check: the sampler of the last map counts
/// ```diff
/// src/scene3d/glb/materials.rs
/// -        (self.sampling).get_or_insert(sampling.copied().unwrap_or_default());
/// +        self.sampling = Some(sampling.copied().unwrap_or_default());
/// ```
///
/// Red-check: an axis a file says nothing of overrides what an interface needs
/// ```diff
/// src/scene3d/glb/materials.rs
/// -            (sampling.wrap).map(|wrap| Some(wrap).filter(|wrap| *wrap != TextureWrap::Repeat));
/// +            (sampling.wrap).map(Some);
/// ```
#[test]
fn a_file_states_how_its_maps_are_read() {
    let of = |first: usize, second: usize| {
        let material = load(&format!(
            r#"{{"normalTexture":{{"index":{first}}},"occlusionTexture":{{"index":{second}}}}}"#
        ));
        (material.wrap, material.pixelated)
    };
    let stated = [TextureWrap::Clamp, TextureWrap::Mirror].map(Some);
    assert_eq!(of(1, 0), (stated, true), "the first map has a sampler");
    assert_eq!(of(0, 1), ([None; 2], false), "the first map has none");
    let one = [Some(TextureWrap::Clamp), None];
    assert_eq!(of(2, 1), (one, false), "the sampler states one axis");
    let glow = load(
        r#"{"occlusionTexture":{"index":0},"emissiveTexture":{"index":1},"emissiveFactor":[1,1,1]}"#,
    );
    assert_eq!(glow.wrap, stated, "the glow comes before the occlusion");

    // Those at the second coordinates are read as the first of them says.
    let of = |first: usize, second: usize| {
        let at = r#""texCoord":1"#;
        let material = load(&format!(
            r#"{{"pbrMetallicRoughness":{{"baseColorTexture":{{"index":{first}}}}},
            "normalTexture":{{"index":{second},{at}}},"occlusionTexture":{{"index":{first},{at}}}}}"#
        ));
        assert!(material.occlusion_texture.is_some());
        (material.wrap, material.second)
    };
    let both = SecondMaps::new([MaterialMap::Normal, MaterialMap::Occlusion]);
    let ends = both
        .wrap(TextureWrap::Clamp, TextureWrap::Mirror)
        .pixelated(true);
    assert_eq!(of(0, 1), ([None; 2], ends), "the second has a sampler");
    assert_eq!(of(1, 0), (stated, both), "the second has none");

    for refused in [
        r#"{"wrapS":1}"#,
        r#"{"wrapT":33070}"#,
        r#"{"magFilter":9984}"#,
    ] {
        let json =
            format!(r#"{{"asset":{{"version":"2.0"}},"samplers":[{refused}],"materials":[{{}}]}}"#);
        let read = Scene3d::from_glb_bytes(&build_glb(&json, &[]));
        assert_eq!(read.err(), Some(GlbError::MalformedChunk), "{refused}");
    }

    let dangling = r#"{"asset":{"version":"2.0"},"textures":[{"sampler":0}]}"#;
    let read = Scene3d::from_glb_bytes(&build_glb(dangling, &[]));
    assert_eq!(
        read.err(),
        Some(GlbError::MalformedChunk),
        "no such sampler"
    );
}

/// A material that names `KHR_materials_unlit` is one no light reaches, also in a file that requires it, and it is
/// written as one.
///
/// Red-check: the file says nothing of the light
/// ```diff
/// src/scene3d/glb/materials.rs
/// -    material.unlit = extension(stated, "KHR_materials_unlit").is_some();
/// +    material.unlit = false;
/// ```
///
/// Red-check: a file that requires it is refused
/// ```diff
/// src/scene3d/glb.rs
/// -    "KHR_materials_unlit",
/// +    "KHR_materials_lit",
/// ```
///
/// Red-check: a written material is lit
/// ```diff
/// src/scene3d/glb/writer.rs
/// -    let light = if material.unlit {
/// +    let light = if false {
/// ```
///
/// Red-check: a written file does not list the extension
/// ```diff
/// src/scene3d/glb/writer.rs
/// -            used = used,
/// +            used = "",
/// ```
#[test]
fn a_file_states_that_no_light_reaches_a_material() {
    assert!(!load(r#"{"extensions":{"KHR_materials_emissive_strength":{}}}"#).unlit);
    let sign = load(r#"{"extensions":{"KHR_materials_unlit":{}}}"#);
    assert!(sign.unlit);

    let requires = r#"{"asset":{"version":"2.0"},"extensionsRequired":["KHR_materials_unlit"]}"#;
    let read = Scene3d::from_glb_bytes(&build_glb(requires, &[]));
    assert_eq!(read.err(), Some(GlbError::EmptyScene), "read, and empty");

    for unlit in [false, true] {
        let material = sign.clone().unlit(unlit);
        let mesh = Mesh3d::quad(1.0, 1.0);
        let file = Scene3d::encode_single_mesh_glb(&mesh, &material, Matrix4::IDENTITY);
        let listed = br#""extensionsUsed":["KHR_materials_unlit"]"#;
        assert_eq!(file.windows(listed.len()).any(|at| at == listed), unlit);
        let scene = Scene3d::from_glb_bytes(&file).expect("the file reads");
        assert_eq!(scene.instances()[0].material.unlit, unlit);
    }
}
