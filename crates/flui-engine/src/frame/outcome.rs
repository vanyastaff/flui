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

/// Why a slot whose image was presented draws the same scene once more: the image lacks
/// something its next draw may have.
///
/// # Examples
///
/// ```
/// use flui_engine::executor::RedrawOwed;
///
/// // A backend that left nothing out owes no draw.
/// let owed: Option<RedrawOwed> = None;
/// assert!(owed.is_none());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RedrawOwed {
    /// Glyphs that had no room on their page and have it now (ADR-0511 §2). One draw may lose
    /// to another slot's what it made room for, so a scene asks for one draw alone.
    Glyphs,
    /// Display lists or effect layers that were left out for a panic and are recorded from
    /// something else by now (ADR-0540 §2). They wait for their turn to be tried, and each draw
    /// of the scene that asks tries one at least, so it asks until none waits; or a partial frame
    /// drew one again, whose other pixels the next draw brings.
    Entries,
}
