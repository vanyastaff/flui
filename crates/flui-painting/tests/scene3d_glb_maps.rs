//! The maps a material of a `.glb` names beside its base colour, and the factors beside them.

use flui_painting::{
    paint::Image,
    scene3d::{PbrMaterial, Scene3d},
};
use image::{ImageFormat, Rgba, RgbaImage};

use crate::scene3d_contract::build_glb;

/// The colours of images 0, 1 and 2.
const COLOURS: [[u8; 4]; 3] = [[10, 20, 30, 255], [40, 50, 60, 255], [70, 80, 90, 255]];

/// The material a file with one triangle, one image of a texel for each of [`COLOURS`] and
/// `material` loads.
fn load(material: &str) -> PbrMaterial {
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
    let scene = Scene3d::from_glb_bytes(&build_glb(&json, &bin)).expect("the model reads");
    scene.instances()[0].material.clone()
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
        image.content().pixel_bytes().map(|bytes| bytes.to_vec())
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
