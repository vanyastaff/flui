//! The present mode a surface is configured with: the application's
//! [`SwapMode`] resolved against who paces the surface and what it offers
//! (ADR-0462 §1, ADR-0356).
//!
//! A surface the display paces takes the mode the application asked for where
//! the surface offers it, else the next of its row, down to `Fifo`, which
//! every surface offers. Under `Fifo` and `FifoRelaxed` on X11 and Win32 the
//! blocking `get_current_texture()`/`present()` pair of a slot's frame paces
//! production at the display's cadence (ADR-0353). That is a per-backend fact,
//! not a property of `Fifo`: on the native AppKit host `queue.present()`
//! returns in ~42 µs and AppKit's display pass sets the cadence. A window
//! granted `Mailbox` or `Immediate` is paced by its host at the refresh period
//! instead (ADR-0462 §2), since an uncapped present on a wake-driven loop spins
//! (~30 000 frames a second, observed).
//!
//! No mode cures Windows' live-resize wobble: `Fifo` blocks on vsync and
//! ghosts a stale frame during the modal resize loop, as `Mailbox` stretches
//! the in-flight one. The wobble is inherent to flip-model DWM compositing; the
//! fix is `DXGI_SCALING_NONE`, which wgpu 31 does not expose.
//!
//! A Wayland surface is paced by its compositor whatever the application
//! asked: the host arms a frame callback with every present
//! (`SurfaceTarget::pre_present_notify`) and asks for the next frame only once
//! the compositor answers it, or once its grace runs out. A compositor answers
//! no callback for a surface it does not draw (minimized, on a hidden
//! workspace, covered), and a `Fifo` swapchain on Wayland waits for exactly
//! that answer: Mesa's, below `wp_fifo_v1`, waits in `vkQueuePresentKHR` until
//! the previous present's callback comes, with no bound, so the present after
//! the grace would block the owner thread until the window is shown again. A
//! compositor-paced surface therefore presents without that wait, in
//! `Mailbox`, else `Immediate`; the host's callback still holds it to one
//! frame per compositor refresh, so nothing spins. Without
//! `wp_tearing_control_v1`, which wgpu does not set, its `Immediate` does not
//! tear.
//!
//! A configuration or a present the surface refuses under a mode other than
//! `Fifo` drops that mode for the rest of the slot's life ([`SwapChoice`]),
//! and the slot configures the next mode of its row.
//!
//! Who paces a surface is its target's word
//! ([`SurfaceTarget::frame_pacing`](flui_platform::SurfaceTarget::frame_pacing)),
//! read once when the surface is made and kept by its lease for every
//! configuration after (`SurfaceLease::pacing`).

use flui_foundation::present::{PresentGrant, PresentedMode, SwapMode};
use flui_platform::FramePacing;
use wgpu::PresentMode;

/// The most frames a window's swapchain holds between the application and the screen
/// (ADR-0347).
///
/// A `Fifo` present blocks the producer when the swapchain is full; this sets how full that is.
/// A backend that does not honour the bound (wgpu on GL) keeps ignoring it.
///
/// # Examples
///
/// ```
/// use flui_engine::FrameLatency;
///
/// assert_eq!(FrameLatency::default(), FrameLatency::Balanced);
/// assert_eq!(FrameLatency::Balanced.frames(), 2);
/// assert_eq!(FrameLatency::Low.frames(), 1);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FrameLatency {
    /// Two frames in flight: a frame whose own work is longer than what is left of the display
    /// period after the previous frame's release still makes the next vsync. Throughput over
    /// input latency, and the measured default.
    #[default]
    Balanced,
    /// One frame in flight: the displayed frame is the newest one, at the cost of missing every
    /// other vsync when a frame's work exceeds the display period.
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

/// The modes a request of `mode` tries on a surface paced by `pacing`, in
/// order; each ends in `Fifo`.
fn row(mode: SwapMode, pacing: FramePacing) -> &'static [PresentMode] {
    use PresentMode::{Fifo, FifoRelaxed, Immediate, Mailbox};
    if pacing == FramePacing::Compositor {
        return &[Mailbox, Immediate, Fifo];
    }
    match mode {
        SwapMode::Adaptive => &[FifoRelaxed, Fifo],
        SwapMode::Newest => &[Mailbox, Fifo],
        SwapMode::Tearing => &[Immediate, Mailbox, Fifo],
        // A mode this engine does not know yet presents as `Paced` does.
        SwapMode::Paced | _ => &[Fifo],
    }
}

/// What a slot's surface may be configured with: the mode the application
/// asked for, and the modes the slot's surfaces refused, which it does not try
/// again for the rest of its life. A surface made again for the slot (a
/// restore, a rebuilt device) and a resize keep both, so a refused mode never
/// comes back.
#[derive(Debug, Clone, Default)]
pub(crate) struct SwapChoice {
    requested: SwapMode,
    /// The modes refused, never `Fifo`.
    refused: Vec<PresentMode>,
    /// What the test's surface refuses in place of what wgpu answers.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) scripted: Option<ScriptedRefusals>,
}

/// The modes a test's surface refuses to configure or present in.
#[cfg(all(test, feature = "testing"))]
#[derive(Debug, Clone, Default)]
pub(crate) struct ScriptedRefusals {
    pub(crate) configure: Vec<PresentMode>,
    pub(crate) present: Vec<PresentMode>,
}

impl SwapChoice {
    /// The choice of a slot whose application asked for `requested`.
    pub(crate) fn new(requested: SwapMode) -> Self {
        Self {
            requested,
            ..Self::default()
        }
    }

    /// Ask for `requested` from now on; the modes refused stay refused.
    pub(crate) fn set_requested(&mut self, requested: SwapMode) {
        self.requested = requested;
    }

    /// The mode a surface paced by `pacing` and offering `offered` is
    /// configured with: the first of the request's row the surface offers and
    /// did not refuse, and `Fifo`, which wgpu offers on every surface, at the
    /// end of each row.
    pub(crate) fn resolve(&self, pacing: FramePacing, offered: &[PresentMode]) -> PresentMode {
        row(self.requested, pacing)
            .iter()
            .copied()
            .find(|&mode| {
                mode == PresentMode::Fifo
                    || (offered.contains(&mode) && !self.refused.contains(&mode))
            })
            .unwrap_or(PresentMode::Fifo)
    }

    /// The surface refused `mode`: the slot never configures it again. `Fifo`
    /// is the end of every row and is never dropped.
    pub(crate) fn refuse(&mut self, mode: PresentMode) {
        if mode != PresentMode::Fifo && !self.refused.contains(&mode) {
            self.refused.push(mode);
        }
    }

    /// The grant of a surface paced by `pacing` and configured in `mode`.
    pub(crate) fn grant(&self, mode: PresentMode, pacing: FramePacing) -> PresentGrant {
        let presented = presented_mode(mode);
        let may_tear = pacing != FramePacing::Compositor
            && matches!(
                presented,
                PresentedMode::Immediate | PresentedMode::FifoRelaxed
            );
        PresentGrant::new(self.requested, presented, may_tear)
    }

    /// Whether a test's script says the surface refuses `mode` at `step`;
    /// `None` where no script answers for the surface.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn scripted_refusal(&self, mode: PresentMode, step: Step) -> Option<bool> {
        let script = self.scripted.as_ref()?;
        let refused = match step {
            Step::Configure => &script.configure,
            Step::Present => &script.present,
        };
        Some(refused.contains(&mode))
    }
}

/// Which call of a surface a refusal answers.
#[cfg(all(test, feature = "testing"))]
#[derive(Debug, Clone, Copy)]
pub(crate) enum Step {
    Configure,
    Present,
}

/// The [`PresentedMode`] of `mode`. The engine never configures wgpu's `Auto`
/// modes, which name the mode wgpu picks.
fn presented_mode(mode: PresentMode) -> PresentedMode {
    match mode {
        PresentMode::Fifo | PresentMode::AutoVsync => PresentedMode::Fifo,
        PresentMode::FifoRelaxed => PresentedMode::FifoRelaxed,
        PresentMode::Mailbox => PresentedMode::Mailbox,
        PresentMode::Immediate | PresentMode::AutoNoVsync => PresentedMode::Immediate,
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::present::{PresentedMode, SwapMode};
    use flui_platform::FramePacing::{Compositor, Display};
    use wgpu::PresentMode::{AutoNoVsync, AutoVsync, Fifo, FifoRelaxed, Immediate, Mailbox};

    use super::SwapChoice;

    /// Each backend's offer, as ADR-0462 reads wgpu 31: `Fifo` alone (WebGPU,
    /// GL on Linux), Metal's, Direct3D 12's with and without `Immediate`,
    /// Vulkan's every mode, and GL's `Auto` modes.
    const FIFO_ALONE: &[wgpu::PresentMode] = &[Fifo];
    const METAL: &[wgpu::PresentMode] = &[Fifo, Immediate];
    const DX12: &[wgpu::PresentMode] = &[Fifo, Mailbox, Immediate];
    const DX12_NO_TEARING: &[wgpu::PresentMode] = &[Fifo, Mailbox];
    const VULKAN: &[wgpu::PresentMode] = &[Fifo, FifoRelaxed, Mailbox, Immediate];
    const GL: &[wgpu::PresentMode] = &[Fifo, AutoVsync, AutoNoVsync];

    /// Every swap mode on every offer and both pacings resolves to the first
    /// mode of its row the surface offers; a surface its compositor paces
    /// takes ADR-0356's order whatever was asked.
    ///
    /// Red-check: let a compositor-paced surface follow the request and its
    /// `Paced` row answers `Fifo`; drop `FifoRelaxed` from `Adaptive`'s row
    /// and Vulkan's adaptive row answers `Fifo`.
    #[test]
    fn a_swap_mode_resolves_against_the_pacing_and_the_offered_modes() {
        use SwapMode::{Adaptive, Newest, Paced, Tearing};
        let rows = [
            (Paced, Display, [Fifo, Fifo, Fifo, Fifo, Fifo, Fifo]),
            (
                Adaptive,
                Display,
                [Fifo, Fifo, Fifo, Fifo, FifoRelaxed, Fifo],
            ),
            (
                Newest,
                Display,
                [Fifo, Fifo, Mailbox, Mailbox, Mailbox, Fifo],
            ),
            (
                Tearing,
                Display,
                [Fifo, Immediate, Immediate, Mailbox, Immediate, Fifo],
            ),
        ];
        let offers = [FIFO_ALONE, METAL, DX12, DX12_NO_TEARING, VULKAN, GL];
        for (mode, pacing, expected) in rows {
            for (offered, expected) in offers.iter().zip(expected) {
                assert_eq!(
                    SwapChoice::new(mode).resolve(pacing, offered),
                    expected,
                    "{mode:?} on {offered:?}"
                );
            }
        }
        for mode in [Paced, Adaptive, Newest, Tearing] {
            for (offered, expected) in offers
                .iter()
                .zip([Fifo, Immediate, Mailbox, Mailbox, Mailbox, Fifo])
            {
                assert_eq!(
                    SwapChoice::new(mode).resolve(Compositor, offered),
                    expected,
                    "{mode:?} on a compositor-paced {offered:?}"
                );
            }
        }
    }

    /// A refused mode is skipped for good, the request changing or not; `Fifo`
    /// is never refused.
    ///
    /// Red-check: let `refuse` drop `Fifo` and the last resolve finds no mode.
    #[test]
    fn a_refused_mode_is_skipped_for_the_life_of_the_choice() {
        let mut choice = SwapChoice::new(SwapMode::Tearing);
        choice.refuse(Immediate);
        assert_eq!(choice.resolve(Display, DX12), Mailbox);
        choice.set_requested(SwapMode::Newest);
        choice.refuse(Mailbox);
        assert_eq!(choice.resolve(Display, DX12), Fifo);
        choice.set_requested(SwapMode::Tearing);
        choice.refuse(Fifo);
        assert_eq!(choice.resolve(Display, DX12), Fifo);
    }

    /// A grant names the request, the mode and whether the swapchain may
    /// tear: `Immediate` and `FifoRelaxed` where the display paces the
    /// surface, never where a compositor does.
    #[test]
    fn a_grant_may_tear_only_where_the_display_paces() {
        let choice = SwapChoice::new(SwapMode::Tearing);
        for (mode, pacing, presented, may_tear) in [
            (Immediate, Display, PresentedMode::Immediate, true),
            (FifoRelaxed, Display, PresentedMode::FifoRelaxed, true),
            (Mailbox, Display, PresentedMode::Mailbox, false),
            (Fifo, Display, PresentedMode::Fifo, false),
            (Immediate, Compositor, PresentedMode::Immediate, false),
        ] {
            let grant = choice.grant(mode, pacing);
            assert_eq!(grant.requested, SwapMode::Tearing);
            assert_eq!(grant.mode, presented, "{mode:?}");
            assert_eq!(grant.may_tear, may_tear, "{mode:?} {pacing:?}");
        }
    }
}
