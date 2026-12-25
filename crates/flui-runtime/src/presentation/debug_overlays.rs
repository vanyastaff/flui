//! The frame a presentation owes its window when [`DebugOverlays`] change on an
//! already-published scene (ADR-0459 §4): the held version republished with no
//! scene damage so the raster side redraws or clears the overlay pass.

use flui_foundation::{DebugOverlays, FrameEpoch};

use super::PresentationState;

/// Whether a presentation's window shows the [`DebugOverlays`] asked of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum DebugOverlayDebt {
    /// The last shown frame was submitted under the current overlay flags.
    #[default]
    InSync,
    /// The flags changed after a scene was applied and no frame carrying them
    /// is currently in flight: work for the frame gates, and a republication of
    /// the held version for a frame that paints nothing.
    Owed,
    /// Frames `first..=latest` were submitted under the changed flags; settled
    /// once any frame from `first` on is shown, or reverted to [`Self::Owed`]
    /// when `latest` settles unshown.
    Submitted {
        first: FrameEpoch,
        latest: FrameEpoch,
    },
}

impl PresentationState {
    /// Ask for `overlays` over this presentation's frames.
    pub(crate) fn set_debug_overlays(&self, overlays: DebugOverlays) {
        if self.debug_overlays.replace(overlays) != overlays && self.scene.has_applied() {
            self.debug_overlay_debt.set(DebugOverlayDebt::Owed);
        }
    }

    /// The overlays asked for over this presentation's frames.
    pub(crate) fn debug_overlays(&self) -> DebugOverlays {
        self.debug_overlays.get()
    }

    /// Whether [`Self::set_debug_overlays`] changed the flags on a published
    /// scene and no frame carrying them is in flight or shown.
    pub(crate) fn owes_debug_overlays(&self) -> bool {
        self.debug_overlay_debt.get() == DebugOverlayDebt::Owed
    }

    /// Record that frame `epoch` is being submitted under the current overlay
    /// flags.
    pub(crate) fn carry_debug_overlays(&self, epoch: FrameEpoch) {
        match self.debug_overlay_debt.get() {
            DebugOverlayDebt::InSync => {}
            DebugOverlayDebt::Owed => {
                self.debug_overlay_debt.set(DebugOverlayDebt::Submitted {
                    first: epoch,
                    latest: epoch,
                });
            }
            DebugOverlayDebt::Submitted { first, latest } => {
                self.debug_overlay_debt.set(DebugOverlayDebt::Submitted {
                    first,
                    latest: latest.max(epoch),
                });
            }
        }
    }

    /// Frame `epoch` was shown or finished with nothing to present: the debt
    /// ends when it was submitted at or after the overlay change.
    pub(crate) fn debug_overlays_shown(&self, epoch: FrameEpoch) {
        if let DebugOverlayDebt::Submitted { first, .. } = self.debug_overlay_debt.get()
            && epoch >= first
        {
            self.debug_overlay_debt.set(DebugOverlayDebt::InSync);
        }
    }

    /// Frame `epoch` settled without being shown (refused, failed, device lost,
    /// withheld, or unwound before settlement): revert to [`DebugOverlayDebt::Owed`]
    /// once no newer in-flight frame carries the current flags.
    pub(crate) fn debug_overlays_unshown(&self, epoch: FrameEpoch) {
        if let DebugOverlayDebt::Submitted { latest, .. } = self.debug_overlay_debt.get()
            && epoch >= latest
        {
            self.debug_overlay_debt.set(DebugOverlayDebt::Owed);
        }
    }
}
