//! The seam a test's window is drawn through: the frames a window presents in, the image its
//! renderer keeps out (ADR-0406 §5).
//!
//! It is declared here for the reason [`Rasterize`](super::Rasterize) is: the test kit that
//! owns the window and the engine that draws it may not name each other.

use flui_foundation::RasterCounters;

use super::{RasterAdapter, RasterizeError};
use crate::{DamageRegion, SceneVersion, TextureUpdates};

/// One frame of a window, as the raster side is handed it.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct WindowFrame<'a> {
    /// The scene to draw.
    pub version: &'a SceneVersion,
    /// What to draw over the image kept, as [`DamageBaseline`](crate::DamageBaseline) composed it.
    pub damage: DamageRegion,
    /// The external textures with a new image and the ones retired since the frame before.
    pub textures: &'a TextureUpdates,
}

impl<'a> WindowFrame<'a> {
    /// A frame that draws `damage` of `version` with the images of `textures`.
    #[must_use]
    pub const fn new(
        version: &'a SceneVersion,
        damage: DamageRegion,
        textures: &'a TextureUpdates,
    ) -> Self {
        Self {
            version,
            damage,
            textures,
        }
    }
}

/// The image a renderer keeps: tightly packed RGBA8, top row first.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RasterImage {
    /// Device pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// `width * height * 4` bytes.
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for RasterImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RasterImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl RasterImage {
    /// The image of `width` by `height` pixels in `rgba`; `None` when `rgba` is not
    /// `width * height * 4` bytes.
    #[must_use]
    pub fn try_new(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        let bytes = u64::from(width)
            .checked_mul(u64::from(height))?
            .checked_mul(4)?;
        (u64::try_from(rgba.len()).ok()? == bytes).then_some(Self {
            width,
            height,
            rgba,
        })
    }
}

/// The renderer of one window of a fixed size, which keeps from one frame to the next what the
/// renderer an application presents through keeps.
pub trait Present {
    /// The adapter the frames are drawn on.
    fn adapter(&self) -> RasterAdapter<'_>;

    /// Draws `frame` over the image kept, and answers what the raster side did for it.
    ///
    /// Every motion track of the scene is drawn where it comes to rest, whatever moment the frame
    /// was presented at: an image kept and one drawn from nothing are of one moment.
    ///
    /// # Errors
    ///
    /// When the frame does not draw. What is kept is then unknown: the next frame's damage is
    /// full.
    fn present(&mut self, frame: WindowFrame<'_>) -> Result<RasterCounters, RasterizeError>;

    /// Draws `frame` as [`Self::present`] does, and answers what the raster side recorded to draw
    /// it, as text: a line an item in the order they are drawn, each ended by a line feed.
    ///
    /// The text is of what is drawn, never of where the renderer keeps it, so a renderer that kept
    /// nothing answers one text for one scene.
    ///
    /// # Errors
    ///
    /// As [`Self::present`].
    fn present_recorded(&mut self, frame: WindowFrame<'_>) -> Result<String, RasterizeError>;

    /// The image kept after the last frame drawn.
    ///
    /// # Errors
    ///
    /// When no frame was drawn, or the image cannot be read back.
    fn kept(&self) -> Result<RasterImage, RasterizeError>;
}
