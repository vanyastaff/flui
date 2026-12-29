//! The maps a material of a `.glb` names beside its base colour, and the factors beside them.

use flui_foundation::geometry::Matrix4;
use flui_painting::{
    paint::Image,
    scene3d::{AlphaMode, GlbError, Mesh3d, PbrMaterial, Scene3d},
};
use image::{ImageFormat, Rgba, RgbaImage};

use crate::scene3d_contract::build_glb;

/// The colours of images 0, 1 and 2.
const COLOURS: [[u8; 4]; 3] = [[10, 20, 30, 255], [40, 50, 60, 255], [70, 80, 90, 255]];

/// The material a file with one triangle, one image of a texel for each of [`COLOURS`] and
/// `material` loads.
fn read(material: &str) -> Result<PbrMaterial, GlbError> {
    let mut bin: Vec<u8> = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0]
        .iter()
        .flat_map(|coordinate| coordinate.to_le_bytes())
        .collect();
    let mut views = r#"{"buffer":0,"byteLength":36}"#.to_owned();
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
        "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3"}}],
        "images":[{{"bufferView":1}},{{"bufferView":2}},{{"bufferView":3}}],
        "textures":[{{"source":0}},{{"source":1}},{{"source":2}}],
        "materials":[{material}],
        "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
        "nodes":[{{"mesh":0}}],"scenes":[{{"nodes":[0]}}],"scene":0}}"#,
        total = bin.len(),
    );
    Scene3d::from_glb_bytes(&build_glb(&json, &bin))
        .map(|scene| scene.instances()[0].material.clone())
}

fn load(material: &str) -> PbrMaterial {
    read(material).expect("the model reads")
}

/// Each map goes to its own place with the factor beside it, which is one where the file states
/// none.
///
/// Red-check: the strength read beside the wrong map
/// ```diff
/// src/scene3d/glb.rs
/// -                let strength = tex_factor(obj.get("occlusionTexture"), "strength");
/// +                let strength = tex_factor(obj.get("normalTexture"), "strength");
/// ```
///
/// Red-check: the strength of the glow dropped
/// ```diff
/// src/scene3d/glb.rs
/// -                mat.emissive = mat.emissive.map(|v| v * strength);
/// +                mat.emissive = mat.emissive.map(|v| v * strength.min(1.0));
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
/// src/scene3d/glb.rs
/// -                        cutoff: cutoff.unwrap_or(0.5),
/// +                        cutoff: 0.5,
/// ```
///
/// Red-check: a material that states nothing is painted
/// ```diff
/// src/scene3d/glb.rs
/// -        .alpha_mode(AlphaMode::Opaque)
/// +        .alpha_mode(AlphaMode::Painted)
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
/// src/scene3d/glb.rs
/// -             \"emissiveFactor\":[{},{},{}],\"doubleSided\":{},\"alphaMode\":{alpha_mode}}}],\
/// +             \"emissiveFactor\":[{},{},{}],\"doubleSided\":{},\"was\":{alpha_mode}}}],\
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
/// src/scene3d/glb.rs
/// -        if !mat.is_finite() || cuts_below_nothing || glows_below_nothing {
/// +        if cuts_below_nothing || glows_below_nothing {
/// ```
///
/// Red-check: a glow below nothing taken
/// ```diff
/// src/scene3d/glb.rs
/// -        if !mat.is_finite() || cuts_below_nothing || glows_below_nothing {
/// +        if !mat.is_finite() || cuts_below_nothing {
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
