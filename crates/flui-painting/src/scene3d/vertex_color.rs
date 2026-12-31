//! The colours of the vertices of a mesh (ADR-0607).

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use rustc_hash::FxHasher;

use super::mesh::MeshError;
use crate::styling::{Color, srgb_to_linear};

/// What the base colour of a surface is multiplied by at a vertex of a [`Mesh3d`](super::Mesh3d), between
/// nothing and all of it. Between vertices it goes evenly from one to the other, in linear light.
///
/// ```
/// use flui_painting::{scene3d::VertexColor3d, styling::Color};
///
/// assert_eq!(VertexColor3d::from(Color::WHITE), VertexColor3d::WHITE);
/// assert_eq!(VertexColor3d::linear([1.0, 1.0, 1.0, 1.0]), VertexColor3d::WHITE);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct VertexColor3d([u16; 4]);

impl VertexColor3d {
    /// The base colour as it is.
    pub const WHITE: Self = Self([u16::MAX; 4]);

    /// The shares of linear red, green and blue and of alpha, each taken to `0.0..=1.0`.
    #[must_use]
    pub fn linear(shares: [f32; 4]) -> Self {
        // One that is no number becomes nothing.
        Self(shares.map(|share| (share.clamp(0.0, 1.0) * 65_535.0).round() as u16))
    }

    /// The shares of linear red, green and blue and of alpha, of 65 535 each.
    #[must_use]
    pub const fn shares(self) -> [u16; 4] {
        self.0
    }

    /// The share of alpha.
    pub(super) fn alpha(self) -> f32 {
        f32::from(self.0[3]) / 65_535.0
    }
}

/// The colour an `sRGB` one shows alone on a white surface.
impl From<Color> for VertexColor3d {
    fn from(color: Color) -> Self {
        let [red, green, blue, alpha] = color.to_rgba_f32_array();
        let [red, green, blue] = [red, green, blue].map(srgb_to_linear);
        Self::linear([red, green, blue, alpha])
    }
}

/// One colour for each vertex of a mesh.
#[derive(Clone, Debug)]
pub(super) struct VertexColors {
    colors: Arc<[VertexColor3d]>,
    content_hash: u64,
    /// Whether one of them lets through less than all of the alpha.
    translucent: bool,
}

impl VertexColors {
    /// `colors` for a mesh of `vertices` vertices.
    pub(super) fn try_new(colors: Vec<VertexColor3d>, vertices: usize) -> Result<Self, MeshError> {
        if colors.len() != vertices {
            return Err(MeshError::ColorCount {
                colors: colors.len(),
                vertices,
            });
        }
        let mut hasher = FxHasher::default();
        colors.hash(&mut hasher);
        let translucent = colors.iter().any(|color| color.0[3] < u16::MAX);
        Ok(Self {
            colors: Arc::from(colors),
            content_hash: hasher.finish(),
            translucent,
        })
    }

    pub(super) fn colors(&self) -> &[VertexColor3d] {
        &self.colors
    }

    pub(super) const fn are_translucent(&self) -> bool {
        self.translucent
    }

    pub(super) const fn content_hash(&self) -> u64 {
        self.content_hash
    }
}
