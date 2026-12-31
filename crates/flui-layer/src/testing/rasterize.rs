//! The seam a golden draws through: a layer tree in, the product renderer's
//! pixels out (ADR-0400 §6).
//!
//! The test kit sits above the engine and may not name it, and the engine
//! may not name the kit, so the contract lives here, below both:
//! `flui-engine`'s `testing` feature implements it for its
//! `HeadlessRenderer`, the kit's `golden` feature draws a held frame through
//! it, and the facade's `golden` feature hands the one to the other.

use crate::{LayerTree, TrackTime};

/// The adapter a [`Rasterize`] draws on, as its renderer reports it: the
/// fields a golden record names (ADR-0400 §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RasterAdapter<'a> {
    /// The adapter's name; for Mesa's lavapipe it carries the compiler's
    /// version and the vector width it generates code for.
    pub name: &'a str,
    /// The driver's version string.
    pub driver_info: &'a str,
    /// The graphics API the frame is drawn through (`vulkan`, `metal`, …).
    pub backend: &'a str,
}

impl<'a> RasterAdapter<'a> {
    /// An adapter by its reported name, driver info and backend.
    #[must_use]
    pub const fn new(name: &'a str, driver_info: &'a str, backend: &'a str) -> Self {
        Self {
            name,
            driver_info,
            backend,
        }
    }
}

/// Why a [`Rasterize`] drew no frame, in the renderer's own words.
pub type RasterizeError = Box<dyn std::error::Error + Send + Sync>;

/// Draws a layer tree into pixels with the renderer an application presents
/// through.
pub trait Rasterize {
    /// The adapter the frames are drawn on.
    fn adapter(&self) -> RasterAdapter<'_>;

    /// Draws `tree` into a target of `size` device pixels, its tracks sampled
    /// at `at`, and returns it as tightly packed RGBA8, top row first:
    /// `size.0 * size.1 * 4` bytes.
    ///
    /// # Errors
    ///
    /// When the renderer refuses the size or cannot draw or read back the
    /// frame.
    fn rasterize(
        &self,
        tree: &LayerTree,
        size: (u32, u32),
        at: TrackTime,
    ) -> Result<Vec<u8>, RasterizeError>;
}
