//! Frame presentation outcome (ADR-0068 §2, ADR-0458 §3 M15).

/// Disposition of a frame render request.
///
/// # Examples
///
/// ```
/// use flui_engine::executor::PresentOutcome;
///
/// assert!(PresentOutcome::Presented.is_presented());
/// assert!(!PresentOutcome::NoDamage.is_withheld());
/// assert!(PresentOutcome::NotShown.is_withheld());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "every site that classifies a frame names each disposition, and a new one must not compile until each does"
)]
pub enum PresentOutcome {
    /// The frame reached `present()`.
    Presented,
    /// Nothing was owed: the backend had no damage to paint.
    NoDamage,
    /// Content was owed and could not be shown (occluded, released, or unwound).
    NotShown,
}

impl PresentOutcome {
    /// Whether the frame reached the screen.
    #[must_use]
    pub const fn is_presented(self) -> bool {
        matches!(self, Self::Presented)
    }

    /// Whether the frame owed content it never managed to show, and so
    /// needs a retry rather than being counted as finished.
    #[must_use]
    pub const fn is_withheld(self) -> bool {
        matches!(self, Self::NotShown)
    }

    /// Whether the executor hands the frame's raster counters to the owner:
    /// a frame that reached the screen or owed nothing. A backend makes a
    /// report of the painter's work only for such a frame, so the work of
    /// one that was not shown waits for the next delivered report.
    pub(crate) const fn delivers_counters(self) -> bool {
        matches!(self, Self::Presented | Self::NoDamage)
    }
}
