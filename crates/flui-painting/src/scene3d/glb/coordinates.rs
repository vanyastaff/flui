//! Where on its textures a material of a `.glb` puts a vertex.

use super::{
    GlbError,
    json::{JsonObject, JsonValue, extension, whole_number},
};

/// The texture coordinates a texture is read at: one of the sets of a vertex, moved as
/// `KHR_texture_transform` says.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Coordinates {
    set: usize,
    offset: [f64; 2],
    /// In radians, counter-clockwise.
    rotation: f64,
    scale: [f64; 2],
}

impl Default for Coordinates {
    fn default() -> Self {
        Self {
            set: 0,
            offset: [0.0; 2],
            rotation: 0.0,
            scale: [1.0; 2],
        }
    }
}

impl Coordinates {
    /// Those `texture`, a `textureInfo` of a material, states.
    pub(super) fn read(texture: &JsonObject) -> Result<Self, GlbError> {
        let stated = Self {
            set: whole_number(texture, "texCoord")?.unwrap_or(0),
            ..Self::default()
        };
        let Some(moved) = extension(texture, "KHR_texture_transform") else {
            return Ok(stated);
        };
        let numbers = |name, otherwise| match moved.get(name) {
            Some(stated) => stated.as_f64_n::<2>().ok_or(GlbError::MalformedChunk),
            None => Ok(otherwise),
        };
        let rotation = match moved.get("rotation") {
            Some(stated) => JsonValue::as_f64(stated).ok_or(GlbError::MalformedChunk)?,
            None => stated.rotation,
        };
        Ok(Self {
            set: whole_number(moved, "texCoord")?.unwrap_or(stated.set),
            offset: numbers("offset", stated.offset)?,
            rotation,
            scale: numbers("scale", stated.scale)?,
        })
    }

    /// The attribute of a primitive that holds the set.
    pub(super) fn attribute(&self) -> String {
        format!("TEXCOORD_{}", self.set)
    }

    /// Where the texture is read for vertices at `uvs` of the set: scaled, turned, then moved. The turn is that
    /// of the picture in the extension's example, as other readers have it. The GLSL beside it turns the other way.
    pub(super) fn place(&self, mut uvs: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
        let stays = Self {
            set: self.set,
            ..Self::default()
        };
        if *self != stays {
            let (sin, cos) = self.rotation.sin_cos();
            for uv in &mut uvs {
                let [u, v] = [0, 1].map(|axis| f64::from(uv[axis]) * self.scale[axis]);
                *uv = [
                    (cos * u + sin * v + self.offset[0]) as f32,
                    (cos * v - sin * u + self.offset[1]) as f32,
                ];
            }
        }
        uvs
    }
}
