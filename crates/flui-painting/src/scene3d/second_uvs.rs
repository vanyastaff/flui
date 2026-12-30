//! The second set of texture coordinates of a mesh, and the maps read at it (ADR-0611).

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use rustc_hash::FxHasher;

use super::mesh::MeshError;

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
