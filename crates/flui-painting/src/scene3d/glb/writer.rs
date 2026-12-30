//! A mesh and its material written as a `.glb`.

use flui_foundation::geometry::Matrix4;

use super::super::{
    alpha::AlphaMode,
    mesh::Mesh3d,
    scene::{PbrMaterial, Scene3d},
};
use super::{CHUNK_BIN, CHUNK_JSON, GLB_MAGIC, GLB_VERSION_2};
use crate::styling::srgb_to_linear;

/// The bytes of the binary chunk, and where each run of them stands.
#[derive(Default)]
struct Binary {
    bytes: Vec<u8>,
    /// The `bufferViews` of the file, one for each run.
    views: Vec<String>,
}

impl Binary {
    fn push_run<const N: usize>(&mut self, numbers: impl Iterator<Item = [[u8; 4]; N]>) {
        let offset = self.bytes.len();
        for number in numbers.flatten() {
            self.bytes.extend_from_slice(&number);
        }
        let length = self.bytes.len() - offset;
        self.views.push(format!(
            r#"{{"buffer":0,"byteOffset":{offset},"byteLength":{length}}}"#
        ));
    }
}

/// The numbers of a list, one after the other with commas between.
fn listed<T: ToString>(numbers: impl IntoIterator<Item = T>) -> String {
    let numbers = numbers.into_iter().map(|number| number.to_string());
    numbers.collect::<Vec<String>>().join(",")
}

/// `value`, or `0` for what JSON has no number for.
fn finite(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

fn material_json(material: &PbrMaterial) -> String {
    // `base_color` is sRGB, `baseColorFactor` linear.
    let [red, green, blue, alpha] = material.base_color.map(finite);
    let [red, green, blue] = [red, green, blue].map(srgb_to_linear);
    let alpha_mode = match material.alpha_mode {
        _ if material.is_translucent() => r#""BLEND""#.to_owned(),
        AlphaMode::Cutout { cutoff } => {
            format!(r#""MASK","alphaCutoff":{}"#, finite(cutoff).max(0.0))
        }
        AlphaMode::Painted | AlphaMode::Opaque | AlphaMode::Blend => r#""OPAQUE""#.to_owned(),
    };
    let light = if material.unlit {
        r#","extensions":{"KHR_materials_unlit":{}}"#
    } else {
        ""
    };
    format!(
        concat!(
            r#"{{"pbrMetallicRoughness":{{"baseColorFactor":[{}],"metallicFactor":{},"#,
            r#""roughnessFactor":{}}},"emissiveFactor":[{}],"doubleSided":{},"#,
            r#""alphaMode":{alpha_mode}{light}}}"#,
        ),
        listed([red, green, blue, alpha]),
        finite(material.metallic).clamp(0.0, 1.0),
        finite(material.roughness).clamp(0.04, 1.0),
        listed(material.emissive.map(finite)),
        material.double_sided,
        alpha_mode = alpha_mode,
        light = light,
    )
}

/// The file of the two chunks, and nothing where it would be longer than its header can say.
fn container(mut json: Vec<u8>, binary: &[u8]) -> Vec<u8> {
    json.resize(json.len().next_multiple_of(4), b' ');
    let Ok(total) = u32::try_from(28 + json.len() + binary.len()) else {
        return Vec::new();
    };
    // Each is shorter than the whole, whose length has been checked.
    let [json_length, binary_length] = [json.len(), binary.len()].map(|length| length as u32);
    let mut file = Vec::with_capacity(total as usize);
    for word in [GLB_MAGIC, GLB_VERSION_2, total, json_length, CHUNK_JSON] {
        file.extend_from_slice(&word.to_le_bytes());
    }
    file.extend_from_slice(&json);
    for word in [binary_length, CHUNK_BIN] {
        file.extend_from_slice(&word.to_le_bytes());
    }
    file.extend_from_slice(binary);
    file
}

impl Scene3d {
    /// Serializes a single [`Mesh3d`] and [`PbrMaterial`] into a standards-compliant
    /// binary glTF 2.0 (`.glb`) byte buffer. The joints and the morph targets of the mesh are not written, its
    /// colours are. Its second set of texture coordinates is not either, and every map is read at the first.
    #[must_use]
    pub fn encode_single_mesh_glb(
        mesh: &Mesh3d,
        material: &PbrMaterial,
        transform: Matrix4,
    ) -> Vec<u8> {
        let (vertices, indices) = (mesh.vertices(), mesh.indices());
        let mut binary = Binary::default();
        binary.push_run(vertices.iter().map(|v| v.position.map(f32::to_le_bytes)));
        binary.push_run(vertices.iter().map(|v| v.normal.map(f32::to_le_bytes)));
        binary.push_run(vertices.iter().map(|v| v.tangent.map(f32::to_le_bytes)));
        binary.push_run(vertices.iter().map(|v| v.uv.map(f32::to_le_bytes)));
        binary.push_run(indices.iter().map(|index| [index.to_le_bytes()]));

        let (mut attribute, mut accessor) = ("", String::new());
        if let Some(colors) = mesh.colors() {
            binary.push_run(colors.iter().map(|color| {
                let [red, green, blue, alpha] = color.shares().map(u16::to_le_bytes);
                [
                    [red[0], red[1], green[0], green[1]],
                    [blue[0], blue[1], alpha[0], alpha[1]],
                ]
            }));
            attribute = r#","COLOR_0":5"#;
            accessor = format!(
                r#",{{"bufferView":5,"componentType":5123,"normalized":true,"count":{},"type":"VEC4"}}"#,
                colors.len(),
            );
        }

        let matrix = if transform.m.iter().all(|part| part.is_finite()) {
            transform.m
        } else {
            Matrix4::IDENTITY.m
        };
        let (low, high) = mesh.bounds();
        let (low, high) = (listed(low.map(finite)), listed(high.map(finite)));
        let count = vertices.len();
        // A reader may take from a file only the extensions it lists.
        let used = if material.unlit {
            r#""extensionsUsed":["KHR_materials_unlit"],"#
        } else {
            ""
        };
        let json = format!(
            concat!(
                r#"{{"asset":{{"version":"2.0"}},{used}"scene":0,"scenes":[{{"nodes":[0]}}],"#,
                r#""nodes":[{{"mesh":0,"matrix":[{matrix}]}}],"materials":[{material}],"#,
                r#""meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1,"TANGENT":2,"#,
                r#""TEXCOORD_0":3{attribute}}},"indices":4,"material":0}}]}}],"#,
                r#""buffers":[{{"byteLength":{length}}}],"bufferViews":[{views}],"accessors":["#,
                r#"{{"bufferView":0,"componentType":5126,"count":{count},"type":"VEC3","#,
                r#""min":[{low}],"max":[{high}]}},"#,
                r#"{{"bufferView":1,"componentType":5126,"count":{count},"type":"VEC3"}},"#,
                r#"{{"bufferView":2,"componentType":5126,"count":{count},"type":"VEC4"}},"#,
                r#"{{"bufferView":3,"componentType":5126,"count":{count},"type":"VEC2"}},"#,
                r#"{{"bufferView":4,"componentType":5125,"count":{indices},"type":"SCALAR"}}{accessor}]}}"#,
            ),
            matrix = listed(matrix),
            material = material_json(material),
            used = used,
            length = binary.bytes.len(),
            views = binary.views.join(","),
            count = count,
            low = low,
            high = high,
            indices = indices.len(),
            attribute = attribute,
            accessor = accessor,
        );
        container(json.into_bytes(), &binary.bytes)
    }
}
