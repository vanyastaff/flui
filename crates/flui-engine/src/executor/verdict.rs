//! What a draw's error makes of its frame (ADR-0460 §2): one match over
//! [`Error`] gives the frame's status and what the error did to the slot's
//! surface, and one streak per slot raises a GPU fault that repeats.

use flui_foundation::GpuFault;

use super::{FrameStatus, SurfaceLoss};
use crate::error::Error;

/// The status a frame that failed with `error` settles with, and what the
/// failure did to its slot's surface: the answer the host acts on.
///
/// The match names every variant, so a new one does not compile until it is
/// classified here. [`Error::Gpu`] answers [`FrameStatus::Retry`], which the
/// slot's [`FaultStreak`] may raise.
pub(super) fn status_of(error: &Error) -> (FrameStatus, SurfaceLoss) {
    match error {
        Error::SurfaceReplacementNeeded => (FrameStatus::NotShown, SurfaceLoss::Dropped),
        Error::DeviceLost | Error::GpuUnavailable | Error::GpuProgress { .. } => {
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
        | Error::InvalidFragmentShader { .. }
        | Error::UnsupportedBackdropFilter { .. }
        | Error::UnsupportedImageFilter { .. }
        | Error::UnsupportedCoverageBlend { .. }
        | Error::CompositeBackdropUnavailable
        | Error::InvalidRenderTarget { .. }
        | Error::ContentFormatNotMultisampled { .. }
        | Error::InvalidGeometry(_)
        | Error::ExternalTexture(_)
        | Error::PreparedResourceLimit { .. }
        | Error::PreparedResourceAllocation { .. }
        | Error::PreparedResourceOverflow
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
        | Error::ReadbackTimedOut { .. } => (FrameStatus::Failed, SurfaceLoss::Kept),
    }
}

/// The GPU fault `error` carries, when the device refused the frame's work.
pub(super) const fn fault_of(error: &Error) -> Option<GpuFault> {
    match error {
        Error::Gpu { fault, .. } => Some(*fault),
        _ => None,
    }
}

/// How many frames of a slot settled in a row with a [`GpuFault`]: what
/// escalates a fault that a reset painter does not cure (ADR-0460 §2).
///
/// A shown frame and a rebuilt device start it again.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct FaultStreak(u8);

impl FaultStreak {
    /// Counts one more faulted frame and answers its status: the first
    /// retries, the second fails on the dropped-frame backoff (ADR-0334), and
    /// any later one loses the device, whose rebuild ADR-0267 bounds.
    pub(super) fn escalate(&mut self) -> FrameStatus {
        self.0 = self.0.saturating_add(1);
        match self.0 {
            0 | 1 => FrameStatus::Retry,
            2 => FrameStatus::Failed,
            _ => FrameStatus::DeviceLost,
        }
    }

    /// A frame was shown, or the device rebuilt: the next fault is the first.
    pub(super) fn reset(&mut self) {
        self.0 = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each variant's status and surface loss, as the executor's classification
    /// gave them before this match replaced it; a variant that moves is a
    /// decision, not a refactor.
    #[test]
    fn status_of_keeps_every_variants_classify_status() {
        use FrameStatus::{DeviceLost, Failed, NotShown, Retry, SurfaceStale};
        use SurfaceLoss::{Dropped, Kept, Lost};

        let boxed = || -> Box<dyn std::error::Error + Send + Sync> { "refused".into() };
        let cases: Vec<(Error, FrameStatus, SurfaceLoss)> = vec![
            (Error::SurfaceReplacementNeeded, NotShown, Dropped),
            (Error::DeviceLost, DeviceLost, Kept),
            (Error::GpuUnavailable, DeviceLost, Kept),
            (
                Error::GpuProgress {
                    source: wgpu::PollError::Timeout,
                },
                DeviceLost,
                Kept,
            ),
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
                Error::ContentFormatNotMultisampled {
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
                Failed,
                Kept,
            ),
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

    /// A fault escalates frame by frame, and a shown frame starts it again.
    #[test]
    fn a_fault_streak_retries_then_fails_then_loses_the_device() {
        let mut streak = FaultStreak::default();
        assert_eq!(streak.escalate(), FrameStatus::Retry);
        assert_eq!(streak.escalate(), FrameStatus::Failed);
        assert_eq!(streak.escalate(), FrameStatus::DeviceLost);
        assert_eq!(streak.escalate(), FrameStatus::DeviceLost);
        streak.reset();
        assert_eq!(streak.escalate(), FrameStatus::Retry);
    }
}
