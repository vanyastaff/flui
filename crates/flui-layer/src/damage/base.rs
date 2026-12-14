//! The raster side's half of the damage contract (ADR-0304 §7): the version
//! whose image it holds, and whether a publication's damage applies to it.

use super::{DamageRegion, FullReason, ResyncReason};
use crate::scene::{ScenePublication, SceneVersionId, SurfaceKey};

use super::DamageMode;

/// The version a raster side shows, and the policy it repaints by.
///
/// A [`ScenePublication`] carries the damage since the version the producer
/// last heard was shown. That damage applies to an image of that version or
/// of a later one of the same lineage, on the same surface (size and
/// configuration generation, so a recreated surface of an unchanged size
/// holds no image to repair): the
/// changes since a later version are a subset of it. Anything else is drawn
/// in full, for the reason it names.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RasterBase {
    mode: DamageMode,
    shown: Option<Shown>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shown {
    version: SceneVersionId,
    surface: SurfaceKey,
}

impl RasterBase {
    /// A raster side that holds nothing yet.
    #[must_use]
    pub fn new(mode: DamageMode) -> Self {
        Self { mode, shown: None }
    }

    /// Switches damage on or off.
    pub fn set_mode(&mut self, mode: DamageMode) {
        self.mode = mode;
    }

    /// The damage to draw `publication` with on `surface`.
    #[must_use]
    pub fn damage_for(&self, publication: &ScenePublication, surface: SurfaceKey) -> DamageRegion {
        let DamageMode::On { .. } = self.mode else {
            return DamageRegion::Full(FullReason::DamageOff);
        };
        if surface.size.0 == 0 || surface.size.1 == 0 {
            return DamageRegion::Full(FullReason::SurfaceChanged);
        }
        let Some(base) = publication.base else {
            return publication.damage;
        };
        let Some(shown) = self.shown else {
            return DamageRegion::Full(FullReason::Resync(ResyncReason::RasterReset));
        };
        if shown.surface != surface {
            return DamageRegion::Full(FullReason::SurfaceChanged);
        }
        if base.lineage() != shown.version.lineage() || base.seq() > shown.version.seq() {
            return DamageRegion::Full(FullReason::Resync(ResyncReason::BaseMismatch));
        }
        self.thresholded(publication.damage, surface.size)
    }

    /// `damage` as this raster side draws it on a surface of `surface`
    /// pixels: `Full(AboveThreshold)` when a region covers more than the
    /// mode's fraction of the surface, `Full(DamageOff)` with damage off,
    /// and as it is otherwise. [`Self::damage_for`] answers a publication's
    /// own damage through it; the raster side asks it again of what it adds
    /// to that damage (a texture frame's, ADR-0304 §9).
    #[must_use]
    pub fn thresholded(&self, damage: DamageRegion, surface: (u32, u32)) -> DamageRegion {
        let DamageMode::On { full_above } = self.mode else {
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

    /// The image of `version`, drawn on `surface`, is on
    /// screen.
    pub fn shown(&mut self, version: SceneVersionId, surface: SurfaceKey) {
        self.shown = Some(Shown { version, surface });
    }

    /// The raster side lost what it held: a device or surface reset.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    /// The version whose image is on screen, if any.
    #[must_use]
    pub fn shown_version(&self) -> Option<SceneVersionId> {
        self.shown.map(|shown| shown.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::{DamageRect, Region};

    #[test]
    fn nan_full_above_falls_back_to_full_damage() {
        let base = RasterBase::new(DamageMode::On {
            full_above: f64::NAN,
        });
        let rect = DamageRect::try_covering(
            flui_foundation::geometry::Rect::from_ltrb(0.0, 0.0, 10.0, 10.0),
            (100, 100),
        )
        .expect("finite rect")
        .expect("non-empty rect");
        let region = DamageRegion::Region(Region::new(rect));
        assert_eq!(
            base.thresholded(region, (100, 100)),
            DamageRegion::Full(FullReason::AboveThreshold)
        );
    }
}
