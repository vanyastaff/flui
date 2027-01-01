//! Damage: which pixels of a frame changed since the image the raster side
//! holds.
//!
//! The scene owner produces it as the footprint of each patch (ADR-0304 §4),
//! closed over what filters read (`SceneVersion::close_damage`); a [`DamageBaseline`] decides
//! whether a publication's damage applies to the image the raster side
//! holds, under the [`DamageMode`] it repaints by. Damage cannot come from
//! which render objects repainted, because the objects that always repaint
//! cover the screen (ADR-0061); it comes from which scene nodes a patch
//! changed.
//!
//! The comparison of two layer trees that came before the retained scene,
//! `LayerDiffer` over `BoundaryStamp`s, stays behind the `testing` feature as
//! the oracle a patch's footprint must cover (ADR-0304 §11).

mod baseline;
pub(crate) mod closure;
#[cfg(any(test, feature = "testing"))]
mod differ;
mod region;
pub(crate) mod sweep;
#[cfg(test)]
mod tests;

pub use baseline::DamageBaseline;
#[cfg(any(test, feature = "testing"))]
pub use closure::{Closure, Closures, MAX_CLOSURE_ROUNDS, close_over, read_closure};
#[cfg(any(test, feature = "testing"))]
pub use differ::LayerDiffer;
pub use region::{DamageRect, DamageRegion, FullReason, NonFiniteError, Region, ResyncReason};

/// Whether the raster side draws damage, and when a region is large
/// enough that a full repaint is cheaper.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum DamageMode {
    /// Retain nothing and report every frame as
    /// [`DamageRegion::Full`] for
    /// [`FullReason::DamageOff`], without
    /// reading the region: every frame pays for a full render.
    Off,
    /// Draw each frame's damage.
    On {
        /// The fraction of the surface above which a damaged rectangle is
        /// reported as `Full` instead: a partial repaint of most of the
        /// surface saves little and pays for a retained target and a blit.
        full_above: f64,
    },
}

impl Default for DamageMode {
    /// On, with `full_above` at one half. The threshold is a starting
    /// hypothesis the `damage_retained_target` bench group measures
    /// (ADR-0087 §4), not a tuned value.
    fn default() -> Self {
        Self::On { full_above: 0.5 }
    }
}

impl DamageMode {
    /// `damage` as a raster side of this mode draws it on a surface of
    /// `surface` pixels: `Full(AboveThreshold)` when a region covers more than
    /// the mode's fraction of the surface, `Full(DamageOff)` with damage off,
    /// and as it is otherwise.
    #[must_use]
    pub fn thresholded(self, damage: DamageRegion, surface: (u32, u32)) -> DamageRegion {
        let Self::On { full_above } = self else {
            return DamageRegion::Full(FullReason::DamageOff);
        };
        match damage {
            DamageRegion::Region(region) => {
                let surface_area = f64::from(surface.0) * f64::from(surface.1);
                #[expect(
                    clippy::cast_precision_loss,
                    reason = "an area compared against a fraction of the surface"
                )]
                let area = region.area() as f64;
                if area <= full_above * surface_area {
                    DamageRegion::Region(region)
                } else {
                    DamageRegion::Full(FullReason::AboveThreshold)
                }
            }
            other => other,
        }
    }
}
