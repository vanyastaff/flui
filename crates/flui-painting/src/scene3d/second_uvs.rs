//! The second set of texture coordinates of a mesh, and the maps read at it (ADR-0611).

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use rustc_hash::FxHasher;

use super::{mesh::MeshError, texture_wrap::TextureWrap};

/// A map of a [`PbrMaterial`](super::PbrMaterial) that may be read at the
/// [second set](super::Mesh3d::with_second_uvs) of texture coordinates. The base colour is always read at the first,
/// [`Vertex3d::uv`](super::Vertex3d::uv).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MaterialMap {
    /// [`PbrMaterial::metallic_roughness_texture`](super::PbrMaterial::metallic_roughness_texture).
    MetallicRoughness,
    /// [`PbrMaterial::normal_texture`](super::PbrMaterial::normal_texture). The tangents of the mesh have to go along
    /// the set this one is read at, as those a `.glb` leaves to be computed do: neither
    /// [`with_second_uvs`](super::Mesh3d::with_second_uvs) nor the material turns them.
    Normal,
    /// [`PbrMaterial::emissive_texture`](super::PbrMaterial::emissive_texture).
    Emissive,
    /// [`PbrMaterial::occlusion_texture`](super::PbrMaterial::occlusion_texture).
    Occlusion,
}

/// Some of the maps of a material.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MaterialMaps(u8);

impl MaterialMaps {
    /// Whether `map` is among them.
    #[must_use]
    pub const fn contains(self, map: MaterialMap) -> bool {
        self.0 & (1 << map as u8) != 0
    }

    /// These and `map`.
    #[must_use]
    pub const fn with(self, map: MaterialMap) -> Self {
        Self(self.0 | 1 << map as u8)
    }
}

impl FromIterator<MaterialMap> for MaterialMaps {
    fn from_iter<T: IntoIterator<Item = MaterialMap>>(maps: T) -> Self {
        maps.into_iter().fold(Self::default(), Self::with)
    }
}

/// The maps a material reads at the [second set](super::Mesh3d::with_second_uvs) of texture coordinates of a mesh, and
/// what they show past their sides and from near. The two are theirs alone: those of the material are for the maps at
/// the first set, which these are too on a mesh without a second.
///
/// ```
/// use flui_painting::scene3d::{MaterialMap, PbrMaterial, SecondMaps, TextureWrap};
///
/// // Bricks that repeat, under a shade that lies over the wall once.
/// let shade = SecondMaps::new([MaterialMap::Occlusion]).wrap(TextureWrap::Clamp, TextureWrap::Clamp);
/// let wall = PbrMaterial::default().at_second_uvs(shade);
/// assert_eq!(wall.second_maps.wrap, [TextureWrap::Clamp; 2]);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SecondMaps {
    /// Which maps they are.
    pub maps: MaterialMaps,
    /// What they show past their sides along `u` and along `v`: the picture again, unless told otherwise.
    pub wrap: [TextureWrap; 2],
    /// Whether their texels stay squares with hard sides from near.
    pub pixelated: bool,
}

impl SecondMaps {
    /// `maps`, which repeat and whose texels are mixed.
    #[must_use]
    pub fn new(maps: impl IntoIterator<Item = MaterialMap>) -> Self {
        Self {
            maps: maps.into_iter().collect(),
            ..Self::default()
        }
    }

    /// Sets what the maps show past their sides along `u` and along `v`.
    #[must_use]
    pub const fn wrap(mut self, along_u: TextureWrap, along_v: TextureWrap) -> Self {
        self.wrap = [along_u, along_v];
        self
    }

    /// Sets whether the texels of the maps stay squares with hard sides from near.
    #[must_use]
    pub const fn pixelated(mut self, pixelated: bool) -> Self {
        self.pixelated = pixelated;
        self
    }
}

impl Default for SecondMaps {
    fn default() -> Self {
        Self {
            maps: MaterialMaps::default(),
            wrap: [TextureWrap::Repeat; 2],
            pixelated: false,
        }
    }
}

impl From<MaterialMaps> for SecondMaps {
    fn from(maps: MaterialMaps) -> Self {
        Self {
            maps,
            ..Self::default()
        }
    }
}

impl<const N: usize> From<[MaterialMap; N]> for SecondMaps {
    fn from(maps: [MaterialMap; N]) -> Self {
        Self::new(maps)
    }
}

/// One pair of coordinates for each vertex of a mesh.
#[derive(Clone, Debug)]
pub(super) struct SecondUvs {
    uvs: Arc<[[f32; 2]]>,
    content_hash: u64,
}

impl SecondUvs {
    /// `uvs` for a mesh of `vertices` vertices.
    pub(super) fn try_new(uvs: Vec<[f32; 2]>, vertices: usize) -> Result<Self, MeshError> {
        if uvs.len() != vertices {
            return Err(MeshError::UvCount {
                uvs: uvs.len(),
                vertices,
            });
        }
        if !uvs.as_flattened().iter().all(|part| part.is_finite()) {
            return Err(MeshError::NonFiniteAttribute);
        }
        let mut hasher = FxHasher::default();
        for part in uvs.as_flattened() {
            // `-0.0` equals `0.0`.
            (part + 0.0).to_bits().hash(&mut hasher);
        }
        Ok(Self {
            uvs: Arc::from(uvs),
            content_hash: hasher.finish(),
        })
    }

    pub(super) fn uvs(&self) -> &[[f32; 2]] {
        &self.uvs
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }
}
