//! The raster side's half of the damage contract (ADR-0304 §7): the version
//! whose image it holds, and whether a publication's damage applies to it.

use super::{DamageRegion, FullReason, ResyncReason};
use flui_painting::paint::TextureId;

use crate::scene::{RedrawScratch, ScenePublication, SceneVersionId, SurfaceKey};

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
pub struct DamageBaseline {
    mode: DamageMode,
    shown_version: Option<ShownVersion>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ShownVersion {
    version: SceneVersionId,
    surface: SurfaceKey,
}

impl DamageBaseline {
    /// A raster side that holds nothing yet.
    #[must_use]
    pub fn new(mode: DamageMode) -> Self {
        Self {
            mode,
            shown_version: None,
        }
    }

    /// Switches damage on or off.
    pub fn set_mode(&mut self, mode: DamageMode) {
        self.mode = mode;
    }

    /// The damage to draw `publication` with on `surface`, whose external textures of `textures`
    /// have a new image or were retired since the last frame drawn.
    ///
    /// Beside what the publication damaged, the new images change the pixels of what draws them and
    /// of nothing else ([`SceneVersion::texture_damage`], ADR-0304 §9). Damage already full has
    /// nothing to add and reads no texture; the union is held to the threshold the publication's own
    /// damage was. It works in `scratch`, which the caller keeps between frames.
    ///
    /// [`SceneVersion::texture_damage`]: crate::SceneVersion::texture_damage
    #[must_use]
    pub fn damage_for(
        &self,
        publication: &ScenePublication,
        surface: SurfaceKey,
        textures: impl IntoIterator<Item = TextureId>,
        scratch: &mut RedrawScratch,
    ) -> DamageRegion {
        let own = self.publication_damage(publication, surface);
        if let DamageRegion::Full(_) = own {
            return own;
        }
        match publication
            .scene
            .texture_damage(textures, surface.size, scratch)
        {
            DamageRegion::Unchanged => own,
            users => self.mode.thresholded(own.union(users), surface.size),
        }
    }

    /// What `publication` itself damages in the image shown.
    fn publication_damage(
        &self,
        publication: &ScenePublication,
        surface: SurfaceKey,
    ) -> DamageRegion {
        let DamageMode::On { .. } = self.mode else {
            return DamageRegion::Full(FullReason::DamageOff);
        };
        if surface.size.0 == 0 || surface.size.1 == 0 {
            return DamageRegion::Full(FullReason::SurfaceChanged);
        }
        let Some(base) = publication.base else {
            return publication.damage;
        };
        let Some(shown_version) = self.shown_version else {
            return DamageRegion::Full(FullReason::Resync(ResyncReason::RasterReset));
        };
        if shown_version.surface != surface {
            return DamageRegion::Full(FullReason::SurfaceChanged);
        }
        if base.lineage() != shown_version.version.lineage()
            || base.seq() > shown_version.version.seq()
        {
            return DamageRegion::Full(FullReason::Resync(ResyncReason::BaseMismatch));
        }
        self.mode.thresholded(publication.damage, surface.size)
    }

    /// The image of `version`, drawn on `surface`, is on
    /// screen.
    pub fn set_shown(&mut self, version: SceneVersionId, surface: SurfaceKey) {
        self.shown_version = Some(ShownVersion { version, surface });
    }

    /// The raster side lost what it held: a device or surface reset.
    pub fn forget(&mut self) {
        self.shown_version = None;
    }

    /// The version whose image is on screen, if any.
    #[must_use]
    pub fn shown_version(&self) -> Option<SceneVersionId> {
        self.shown_version
            .map(|shown_version| shown_version.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::{DamageRect, Region};

    #[test]
    fn nan_full_above_falls_back_to_full_damage() {
        let base = DamageBaseline::new(DamageMode::On {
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
            base.mode.thresholded(region, (100, 100)),
            DamageRegion::Full(FullReason::AboveThreshold)
        );
    }
}
