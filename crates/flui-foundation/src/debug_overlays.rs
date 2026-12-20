//! [`DebugOverlays`]: the marks a window's raster side draws over a frame
//! to show what the frame itself did (ADR-0459 §4).
//!
//! The marks are drawn after the frame's work is measured, into the image the
//! window presents and never into what the raster side keeps, so a frame with
//! an overlay set has the damage, the content and the counters of the same
//! frame without it.

/// Which debug overlays a window's frames are drawn with; [`Self::NONE`] by
/// default.
///
/// ```
/// use flui_foundation::DebugOverlays;
///
/// let shown = DebugOverlays::DAMAGE | DebugOverlays::LAYER_BOUNDS;
/// assert!(shown.contains(DebugOverlays::DAMAGE));
/// assert!(!shown.contains(DebugOverlays::RECORDED));
/// assert!(DebugOverlays::default().is_empty());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct DebugOverlays(u8);

impl DebugOverlays {
    /// No overlay.
    pub const NONE: Self = Self(0);
    /// The frame's damage rectangles, outlined.
    pub const DAMAGE: Self = Self(1);
    /// Each chunk the frame recorded instead of replaying a kept recording,
    /// tinted with a colour that changes from one frame to the next.
    pub const RECORDED: Self = Self(1 << 1);
    /// The bounds of each offscreen layer the frame composited, outlined.
    pub const LAYER_BOUNDS: Self = Self(1 << 2);
    /// Every overlay.
    pub const ALL: Self = Self(Self::DAMAGE.0 | Self::RECORDED.0 | Self::LAYER_BOUNDS.0);

    /// Whether no overlay is set.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Whether every overlay of `other` is set here.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The overlays set here or in `other`.
    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The overlays set here and not in `other`.
    #[must_use]
    pub const fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl core::ops::BitOr for DebugOverlays {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        self.union(rhs)
    }
}

impl core::ops::BitOrAssign for DebugOverlays {
    fn bitor_assign(&mut self, rhs: Self) {
        *self = self.union(rhs);
    }
}

#[cfg(test)]
mod tests {
    use super::DebugOverlays;

    #[test]
    fn each_overlay_is_its_own_flag_and_all_holds_every_one() {
        let each = [
            DebugOverlays::DAMAGE,
            DebugOverlays::RECORDED,
            DebugOverlays::LAYER_BOUNDS,
        ];
        for (index, overlay) in each.iter().enumerate() {
            assert!(!overlay.is_empty());
            assert!(DebugOverlays::ALL.contains(*overlay));
            for (other_index, other) in each.iter().enumerate() {
                assert_eq!(overlay.contains(*other), index == other_index);
            }
        }
        assert_eq!(
            DebugOverlays::ALL.difference(DebugOverlays::RECORDED),
            DebugOverlays::DAMAGE | DebugOverlays::LAYER_BOUNDS
        );
        assert!(DebugOverlays::NONE.is_empty());
        assert!(DebugOverlays::ALL.contains(DebugOverlays::NONE));
    }
}
