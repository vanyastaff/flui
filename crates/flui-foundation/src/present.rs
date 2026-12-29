//! How an application asks a window to present, and what the surface granted
//! (ADR-0462).
//!
//! The application states an intent, [`SwapMode`]; the engine's slot resolves
//! it against what the window's surface offers and who paces the surface, and
//! each frame that presented reports the mode it was presented with, a
//! [`PresentGrant`]. The types live here, below the platform crate whose frame
//! request carries the grant and the engine that makes it.

/// What an application asks of how a window's finished frames reach the
/// screen. The engine grants the closest mode the window's surface offers and
/// never fails a configuration for a mode the surface lacks.
///
/// # Examples
///
/// ```
/// use flui_foundation::SwapMode;
///
/// assert_eq!(SwapMode::default(), SwapMode::Paced);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SwapMode {
    /// Each frame waits for the display's refresh: no tearing, and the
    /// present paces production. The default.
    #[default]
    Paced,
    /// A frame on time waits for the refresh; a late one is shown at once and
    /// may tear.
    Adaptive,
    /// The newest finished frame is shown at the refresh, without tearing;
    /// an older finished frame is dropped.
    Newest,
    /// Each frame is shown at once and may tear.
    Tearing,
}

/// The most frames a window's swapchain holds between the application and the screen
/// (ADR-0347).
///
/// A `Fifo` present blocks the producer when the swapchain is full; this sets how full that is.
/// A backend that does not honour the bound (wgpu on GL) keeps ignoring it.
///
/// # Examples
///
/// ```
/// use flui_foundation::FrameLatency;
///
/// assert_eq!(FrameLatency::default(), FrameLatency::Balanced);
/// assert_eq!(FrameLatency::Balanced.frames(), 2);
/// assert_eq!(FrameLatency::Low.frames(), 1);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FrameLatency {
    /// At most two frames in flight, and one where that is enough: a frame whose work fits a display
    /// period is seen at the next refresh, and a window whose frames take longer keeps a second one
    /// ahead of the display, so that it misses no more of them than it must. The desktop hosts start
    /// each frame as late as the window's frames before it allow, and a rare long one shows the one
    /// before it for a refresh more (ADR-0514).
    #[default]
    Balanced,
    /// One frame in flight, always: the displayed frame is the newest one, at the cost of missing
    /// every other vsync when a frame's work exceeds the display period.
    Low,
}

impl FrameLatency {
    /// The `desired_maximum_frame_latency` this setting asks the swapchain for.
    #[must_use]
    pub const fn frames(self) -> u32 {
        match self {
            Self::Balanced => 2,
            Self::Low => 1,
        }
    }
}

/// The present mode a window's swapchain was configured with: the engine's
/// answer to a [`SwapMode`].
///
/// # Examples
///
/// ```
/// use flui_foundation::PresentedMode;
///
/// assert!(PresentedMode::Fifo.waits_for_refresh());
/// assert!(!PresentedMode::Mailbox.waits_for_refresh());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PresentedMode {
    /// A queue the display takes one frame from at each refresh.
    Fifo,
    /// As `Fifo`, and a frame that missed its refresh is shown at once.
    FifoRelaxed,
    /// The newest frame replaces the one waiting, shown at the refresh.
    Mailbox,
    /// Shown at once.
    Immediate,
}

impl PresentedMode {
    /// Whether a present in this mode waits for the refresh once the swap chain is
    /// full, so the chain's room paces production: `Fifo` and `FifoRelaxed`. A host
    /// paces `Mailbox` and `Immediate` by the refresh period instead (ADR-0462 §2).
    #[must_use]
    pub const fn waits_for_refresh(self) -> bool {
        match self {
            Self::Fifo | Self::FifoRelaxed => true,
            Self::Mailbox | Self::Immediate => false,
        }
    }
}

/// What a frame was presented with: the mode the application asked for, the
/// mode the surface granted, and whether the swapchain may tear.
///
/// # Examples
///
/// ```
/// use flui_foundation::{PresentGrant, PresentedMode, SwapMode};
///
/// let grant = PresentGrant::new(SwapMode::Tearing, PresentedMode::Fifo, false);
/// assert_eq!(grant.requested, SwapMode::Tearing);
/// assert_eq!(grant.mode, PresentedMode::Fifo);
/// assert!(!grant.may_tear);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct PresentGrant {
    /// The mode the application asked for, as the slot holds it now.
    pub requested: SwapMode,
    /// The mode the surface was configured with.
    pub mode: PresentedMode,
    /// Whether the swapchain allows tearing: `Immediate` and `FifoRelaxed` on
    /// a surface the display paces. It says what the swapchain allows, not
    /// what the screen showed: a compositor decides that for a window it
    /// composites.
    pub may_tear: bool,
}

impl PresentGrant {
    /// The grant of `mode` for a request of `requested`.
    #[must_use]
    pub const fn new(requested: SwapMode, mode: PresentedMode, may_tear: bool) -> Self {
        Self {
            requested,
            mode,
            may_tear,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::PresentedMode;

    /// The modes whose present waits for the refresh are the two queues; a
    /// host paces the other two itself (ADR-0462 §2).
    ///
    /// Red-check: move `FifoRelaxed` into the arm that does not wait.
    /// ```diff
    /// src/present.rs
    /// -            Self::Fifo | Self::FifoRelaxed => true,
    /// -            Self::Mailbox | Self::Immediate => false,
    /// +            Self::Fifo => true,
    /// +            Self::FifoRelaxed | Self::Mailbox | Self::Immediate => false,
    /// ```
    #[test]
    fn only_the_queued_modes_wait_for_the_refresh() {
        for (mode, waits) in [
            (PresentedMode::Fifo, true),
            (PresentedMode::FifoRelaxed, true),
            (PresentedMode::Mailbox, false),
            (PresentedMode::Immediate, false),
        ] {
            assert_eq!(mode.waits_for_refresh(), waits, "{mode:?}");
        }
    }
}
