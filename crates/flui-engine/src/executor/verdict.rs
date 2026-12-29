//! What a draw's error makes of its frame (ADR-0460 §2): one match over
//! [`Error`] gives the frame's status and what the error did to the slot's
//! surface, and one streak per slot raises a GPU fault that repeats.

use flui_foundation::GpuFault;

use super::{FrameStatus, SurfaceLoss};
use crate::error::{DeviceRequestRefusal, Error};

/// The status a frame that failed with `error` settles with, and what the
/// failure did to its slot's surface: the answer the host acts on.
///
/// The match names every variant, so a new one does not compile until it is
/// classified here. [`Error::Gpu`] answers [`FrameStatus::Retry`], which the
/// slot's [`FaultStreak`] may raise.
pub(super) fn status_of(error: &Error) -> (FrameStatus, SurfaceLoss) {
    match error {
        Error::SurfaceReplacementNeeded => (FrameStatus::NotShown, SurfaceLoss::Dropped),
        Error::DeviceLost | Error::DeviceRequestRefused { .. } => {
            (FrameStatus::DeviceLost, SurfaceLoss::Kept)
        }
        // A surface reconfigured once by the frame and still refused: its
        // next generation acquires again.
        Error::SurfaceLost | Error::SurfaceValidation => {
            (FrameStatus::SurfaceStale, SurfaceLoss::Lost)
        }
        Error::Timeout
        | Error::GpuBackpressure
        | Error::MissingRetainedSource
        | Error::Gpu { .. } => (FrameStatus::Retry, SurfaceLoss::Kept),
        // A suspended window's handle comes back; one its owner never
        // answers, or a reason this crate has not seen (`HandleError` is
        // `#[non_exhaustive]`), does not.
        Error::SurfaceTargetUnavailable { source } => match source {
            raw_window_handle::HandleError::Unavailable => (FrameStatus::Retry, SurfaceLoss::Kept),
            raw_window_handle::HandleError::NotSupported | _ => {
                (FrameStatus::Failed, SurfaceLoss::Kept)
            }
        },
        Error::UnsupportedMaskShader
        | Error::Unsupported { .. }
        | Error::InvalidFragmentShader { .. }
        | Error::RegisteredProgramLimit { .. }
        | Error::UnsupportedBackdropFilter { .. }
        | Error::UnsupportedImageFilter { .. }
        | Error::UnsupportedCoverageBlend { .. }
        | Error::CompositeBackdropUnavailable
        | Error::InvalidRenderTarget { .. }
        | Error::InvalidGeometry(_)
        | Error::ExternalTexture(_)
        | Error::PreparedResourceLimit { .. }
        | Error::PreparedResourceAllocation { .. }
        | Error::PreparedResourceOverflow
        | Error::GpuFaultPersists { .. }
        | Error::GpuErrorHandlerReplaced
        | Error::HostDeviceLimits { .. }
        | Error::DeviceDomainMismatch
        | Error::FrameAlreadyActive
        | Error::UnsupportedSurfaceColorConfiguration { .. }
        | Error::SurfaceCreation(_)
        | Error::SurfaceOnForeignDisplay
        | Error::IncompatibleSurface
        | Error::AdapterRequest(_)
        | Error::NoSupportedGpu { .. }
        | Error::DeviceCreation(_)
        | Error::InvalidTargetSize { .. }
        | Error::SlotIdentityExhausted
        | Error::ReadbackTimedOut { .. }
        // No retry and no rebuild lets a backend that cannot block wait.
        | Error::CannotWait => (FrameStatus::Failed, SurfaceLoss::Kept),
    }
}

/// The GPU fault `error` carries, when the device refused the frame's work.
pub(super) const fn fault_of(error: &Error) -> Option<GpuFault> {
    match error {
        Error::Gpu { fault, .. } => Some(*fault),
        _ => None,
    }
}

/// How many device rebuilds faulted frames may ask for, across every slot of
/// a context, before a frame of the context presents (ADR-0460 §2). Past it a
/// fault that repeats fails its frame and the device is kept.
///
/// Two: the first rebuild cures a device the faults left in a bad state, and
/// a second one that no presented frame follows shows the cause is what the
/// frames draw, which a third device would refuse again. Each rebuild asks
/// for a device, warms the pipelines again and repaints every window in full.
pub(crate) const FAULT_REBUILDS: u8 = 2;

/// The run of a slot's draws the device refused since the slot's last
/// presented draw: what escalates a fault that a reset painter does not cure
/// (ADR-0460 §2).
///
/// A draw of the slot counts whatever asked for it: a frame, a tick of its
/// tracked scene or a lent scene. A presented draw and a rebuilt device start
/// the run again. A draw that presents nothing (not shown, no damage, hidden,
/// refused for another cause than a fault) neither breaks the run nor
/// extends it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FaultStreak(u8);

/// What one more faulted draw makes of its frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Escalation {
    /// The frame settles with this status; a [`FrameStatus::DeviceLost`]
    /// spends one of the context's [`FAULT_REBUILDS`].
    Settles(FrameStatus),
    /// The run asks for a rebuild past [`FAULT_REBUILDS`]: the frame fails and
    /// the device is kept, and this is the first such frame since the
    /// context last presented, whose slot holds why.
    Persists,
}

impl FaultStreak {
    /// Counts one more faulted draw and answers what it settles as: the first
    /// retries, the second fails on the dropped-frame backoff (ADR-0334), and
    /// any later one loses the device while `rebuilds` allows another
    /// rebuild, and fails otherwise.
    pub(super) fn escalate(&mut self, rebuilds: &mut FaultRebuilds) -> Escalation {
        self.0 = self.0.saturating_add(1);
        match self.0 {
            0 | 1 => Escalation::Settles(FrameStatus::Retry),
            2 => Escalation::Settles(FrameStatus::Failed),
            _ if rebuilds.asked < rebuilds.allowed => {
                rebuilds.asked += 1;
                Escalation::Settles(FrameStatus::DeviceLost)
            }
            _ if rebuilds.told => Escalation::Settles(FrameStatus::Failed),
            _ => {
                rebuilds.told = true;
                Escalation::Persists
            }
        }
    }

    /// A draw was presented, or the device rebuilt: the next fault is the
    /// first.
    pub(super) fn reset(&mut self) {
        self.0 = 0;
    }
}

/// The device rebuilds the context's faulted draws asked for since a draw of
/// the context last presented, bounded by [`FAULT_REBUILDS`]: a fault every
/// frame raises, whatever device draws it, ends in failed frames instead of
/// a rebuild after every third one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FaultRebuilds {
    /// How many may be asked for before a draw is presented.
    allowed: u8,
    /// Rebuilds asked for.
    asked: u8,
    /// Whether a slot was told the bound was reached.
    told: bool,
}

impl FaultRebuilds {
    /// Those of a context whose device can be replaced on request: [`FAULT_REBUILDS`]. Of one
    /// lent by an application (`refusal`) none: the engine would lose a device that works, the
    /// application would replace it, and the count would begin again (ADR-0554 §6).
    pub(super) fn of(refusal: Option<DeviceRequestRefusal>) -> Self {
        let allowed = match refusal {
            Some(DeviceRequestRefusal::HostDevice) => 0,
            _ => FAULT_REBUILDS,
        };
        Self {
            allowed,
            asked: 0,
            told: false,
        }
    }

    /// A draw of the context presented: its faults are cured, and the next
    /// run may ask for rebuilds again.
    pub(super) fn presented(&mut self) {
        self.asked = 0;
        self.told = false;
    }

    /// How many rebuilds the faults of a run asked for before it persists.
    pub(super) fn allowed(self) -> u8 {
        self.allowed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each variant's status and surface loss; a variant that moves is a
    /// decision, which this table records.
    #[test]
    fn status_of_answers_each_variants_status() {
        use FrameStatus::{DeviceLost, Failed, NotShown, Retry, SurfaceStale};
        use SurfaceLoss::{Dropped, Kept, Lost};

        let boxed = || -> Box<dyn std::error::Error + Send + Sync> { "refused".into() };
        let cases: Vec<(Error, FrameStatus, SurfaceLoss)> = vec![
            (Error::SurfaceReplacementNeeded, NotShown, Dropped),
            (Error::DeviceLost, DeviceLost, Kept),
            (
                Error::DeviceRequestRefused {
                    cause: DeviceRequestRefusal::Overdue,
                },
                DeviceLost,
                Kept,
            ),
            (Error::CannotWait, Failed, Kept),
            (Error::SurfaceLost, SurfaceStale, Lost),
            (Error::SurfaceValidation, SurfaceStale, Lost),
            (Error::Timeout, Retry, Kept),
            (Error::GpuBackpressure, Retry, Kept),
            (Error::MissingRetainedSource, Retry, Kept),
            (
                Error::Gpu {
                    fault: GpuFault::OutOfMemory,
                    message: String::new(),
                },
                Retry,
                Kept,
            ),
            (
                Error::SurfaceTargetUnavailable {
                    source: raw_window_handle::HandleError::Unavailable,
                },
                Retry,
                Kept,
            ),
            (
                Error::SurfaceTargetUnavailable {
                    source: raw_window_handle::HandleError::NotSupported,
                },
                Failed,
                Kept,
            ),
            (Error::UnsupportedMaskShader, Failed, Kept),
            (Error::Unsupported { feature: "" }, Failed, Kept),
            (
                Error::InvalidFragmentShader {
                    label: String::new(),
                    reason: String::new(),
                },
                Failed,
                Kept,
            ),
            (
                Error::UnsupportedBackdropFilter { reason: "" },
                Failed,
                Kept,
            ),
            (Error::UnsupportedImageFilter { reason: "" }, Failed, Kept),
            (
                Error::UnsupportedCoverageBlend {
                    mode: flui_painting::paint::BlendMode::Multiply,
                },
                Failed,
                Kept,
            ),
            (Error::CompositeBackdropUnavailable, Failed, Kept),
            (Error::InvalidRenderTarget { reason: "" }, Failed, Kept),
            (
                Error::InvalidGeometry(crate::error::GeometryError::InvalidExtent),
                Failed,
                Kept,
            ),
            (
                Error::ExternalTexture(crate::error::ExternalTextureError::InvalidOpacity),
                Failed,
                Kept,
            ),
            (
                Error::PreparedResourceLimit {
                    resource: "",
                    requested: 2,
                    limit: 1,
                },
                Failed,
                Kept,
            ),
            (
                Error::PreparedResourceAllocation {
                    resource: "",
                    source: Vec::<u8>::new()
                        .try_reserve(usize::MAX)
                        .expect_err("a reservation of usize::MAX bytes is refused"),
                },
                Failed,
                Kept,
            ),
            (Error::PreparedResourceOverflow, Failed, Kept),
            (
                Error::GpuFaultPersists {
                    fault: GpuFault::Validation,
                    rebuilds: FAULT_REBUILDS,
                },
                Failed,
                Kept,
            ),
            (Error::GpuErrorHandlerReplaced, Failed, Kept),
            (
                Error::HostDeviceLimits {
                    missing: Vec::new(),
                },
                Failed,
                Kept,
            ),
            (Error::DeviceDomainMismatch, Failed, Kept),
            (Error::FrameAlreadyActive, Failed, Kept),
            (
                Error::UnsupportedSurfaceColorConfiguration {
                    supported: Vec::new(),
                },
                Failed,
                Kept,
            ),
            (Error::SurfaceCreation(boxed()), Failed, Kept),
            (Error::SurfaceOnForeignDisplay, Failed, Kept),
            (Error::IncompatibleSurface, Failed, Kept),
            (Error::AdapterRequest(boxed()), Failed, Kept),
            (Error::NoSupportedGpu { tried: Vec::new() }, Failed, Kept),
            (Error::DeviceCreation(boxed()), Failed, Kept),
            (
                Error::InvalidTargetSize {
                    width: 0,
                    height: 0,
                },
                Failed,
                Kept,
            ),
            (Error::SlotIdentityExhausted, Failed, Kept),
            (
                Error::ReadbackTimedOut {
                    waited: std::time::Duration::ZERO,
                },
                Failed,
                Kept,
            ),
        ];
        for (error, status, loss) in cases {
            let answered = status_of(&error);
            assert!(
                answered == (status, loss),
                "{error:?}: expected {status:?}, got {:?}",
                answered.0
            );
        }
    }

    /// A fault escalates draw by draw, each step past the second spending a
    /// rebuild while the context has one, and a reset run starts again.
    #[test]
    fn a_fault_streak_escalates_to_a_lost_device_while_rebuilds_remain() {
        use Escalation::{Persists, Settles};
        use FrameStatus::{DeviceLost, Failed, Retry};

        let mut rebuilds = FaultRebuilds::of(None);
        let mut streak = FaultStreak::default();
        let mut run = || std::array::from_fn::<_, 3, _>(|_| streak.escalate(&mut rebuilds));
        assert_eq!(
            run(),
            [Settles(Retry), Settles(Failed), Settles(DeviceLost)]
        );
        assert_eq!(
            run(),
            [Settles(DeviceLost), Persists, Settles(Failed)],
            "the second rebuild is the last, and the slot is told once"
        );

        let mut rebuilds = FaultRebuilds::of(None);
        let mut streak = FaultStreak::default();
        for _ in 0..FAULT_REBUILDS {
            streak.reset();
            let _ = [(); 3].map(|()| streak.escalate(&mut rebuilds));
        }
        streak.reset();
        let spent = [(); 3].map(|()| streak.escalate(&mut rebuilds));
        assert_eq!(spent, [Settles(Retry), Settles(Failed), Persists]);
        rebuilds.presented();
        streak.reset();
        let cured = [(); 3].map(|()| streak.escalate(&mut rebuilds));
        assert_eq!(
            cured,
            [Settles(Retry), Settles(Failed), Settles(DeviceLost)],
            "a presented draw gives the rebuilds back"
        );
    }
}
