//! The device's error window: how a frame learns of the GPU errors its own
//! work raised (ADR-0460 §1).
//!
//! wgpu answers an allocation, an encoding or a submission it refuses through
//! the device's uncaptured-error handler, on the thread that made the call
//! (`wgpu-core/src/error.rs`), and keeps a command buffer's error until the
//! thread that submits it, so the errors of an encode worker's buffers reach
//! the frame's thread too. [`FrameErrors`] is that handler's record: a frame
//! opens a window ([`FrameErrors::open`]) on its thread, the handler keeps the
//! first error raised on that thread while it is open, and the frame reads it
//! ([`ErrorWindow::close`]) after its last submit and before it commits. An
//! error raised on another thread, or with no window open, is logged.
//!
//! A clean frame locks twice and allocates nothing: the message is the only
//! allocation, made on the error path.
//!
//! In a browser the handler runs from an event after the frame settled, so
//! no window sees it and the error is logged; ADR-0460 §1's error scopes for
//! wasm32 are not built yet ([`FaultReach::Unobserved`], `docs/gaps.md`).

use std::sync::Arc;
use std::thread::ThreadId;

use flui_foundation::{GpuFault, panic::contain_os_entry, sync::CrossThreadMutex};

use crate::error::Error;

/// The first GPU error a frame's thread raised while its window was open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedFault {
    pub(crate) fault: GpuFault,
    pub(crate) message: String,
}

impl From<CapturedFault> for Error {
    fn from(captured: CapturedFault) -> Self {
        Self::Gpu {
            fault: captured.fault,
            message: captured.message,
        }
    }
}

/// Whether a frame without a captured fault is known clean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultReach {
    /// Every error of the frame's work reaches the window.
    Observed,
    /// Some do not, so a frame there is not claimed clean: Metal reports no
    /// command buffer's execution error (wgpu 9545), and a browser's WebGPU
    /// answers each error from an event after the frame settled, when no
    /// window is open.
    Unobserved,
}

impl FaultReach {
    /// How far a device of `backend` reports its frames' errors.
    pub(crate) const fn of(backend: wgpu::Backend) -> Self {
        match backend {
            wgpu::Backend::Metal | wgpu::Backend::BrowserWebGpu => Self::Unobserved,
            _ => Self::Observed,
        }
    }
}

/// One device's record of the errors its frames raised, written only by the
/// handler [`FrameErrors::install`] gives the device.
#[derive(Debug)]
pub(crate) struct FrameErrors {
    /// ADR-0323 §2's `handle`: wgpu calls the device's handler on whichever
    /// thread raised the error, which need not be the owner's.
    state: CrossThreadMutex<ErrorState>,
    reach: FaultReach,
}

#[derive(Debug, Default)]
struct ErrorState {
    /// The frame whose errors are kept, while one is open.
    open: Option<OpenWindow>,
    /// The fault of a window that closed while its frame unwound, for the
    /// owner of the frame to take once (`RasterBackend::take_unwound_fault`).
    unwound: Option<GpuFault>,
    /// Every error the handler saw, kept for a test that reads what wgpu
    /// refused (`RefusedCalls`).
    #[cfg(all(test, feature = "testing"))]
    log: Vec<String>,
    /// Faults the next frame's window records as it opens, in order
    /// ([`FrameErrors::arm`]).
    #[cfg(test)]
    armed: Vec<GpuFault>,
}

#[derive(Debug)]
struct OpenWindow {
    thread: ThreadId,
    first: Option<CapturedFault>,
    /// Errors after the first, counted and not kept: each is downstream of it.
    later: u32,
}

impl FrameErrors {
    /// The record of `device`'s errors, installed as its uncaptured-error
    /// handler in place of any earlier one: a device has one domain, whose
    /// handler is the record's only writer.
    pub(crate) fn install(device: &wgpu::Device) -> Arc<Self> {
        let errors = Arc::new(Self {
            state: CrossThreadMutex::new(ErrorState::default()),
            reach: FaultReach::of(device.adapter_info().backend),
        });
        let writer = Arc::clone(&errors);
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| writer.record(&error)));
        if errors.reach() == FaultReach::Unobserved {
            tracing::info!(
                target: "flui.gpu",
                "this backend reports some GPU errors to no frame (Metal: wgpu 9545; a browser: after the frame): a frame without a fault is not known clean",
            );
        }
        errors
    }

    /// Whether a frame without a fault is known clean on this device.
    pub(crate) fn reach(&self) -> FaultReach {
        self.reach
    }

    /// Opens an error window on the calling thread. The window closes when
    /// the returned value is closed or dropped, an unwind included.
    pub(crate) fn open(self: &Arc<Self>) -> ErrorWindow {
        let stale = {
            let mut state = self.state.lock();
            debug_assert!(
                state.open.is_none(),
                "BUG: a device's frames open one error window at a time"
            );
            state.open = Some(OpenWindow {
                thread: std::thread::current().id(),
                first: None,
                later: 0,
            });
            state.unwound.take()
        };
        if let Some(fault) = stale {
            contain_os_entry("wgpu frame fault", || {
                tracing::warn!(target: "flui.gpu", %fault, "a fault of an unwound frame was never taken");
            });
        }
        ErrorWindow {
            errors: Some(Arc::clone(self)),
        }
    }

    /// Opens the window of a frame (`DeviceDomain::begin_frame_scope`): as
    /// [`Self::open`], and in a test it records the faults armed for the
    /// next frame (`arm`, a test's call).
    pub(crate) fn open_frame(self: &Arc<Self>) -> ErrorWindow {
        let window = self.open();
        #[cfg(test)]
        {
            let armed = std::mem::take(&mut self.state.lock().armed);
            for fault in armed {
                let _recorded = self.inject(fault);
            }
        }
        window
    }

    /// Has the next frame's window record `fault` as it opens, after any
    /// fault armed before it: a test reaches a window frame's verdict with
    /// it, where no call of the test runs inside the frame.
    #[cfg(test)]
    pub(crate) fn arm(&self, fault: GpuFault) {
        self.state.lock().armed.push(fault);
    }

    /// The uncaptured-error handler: wgpu calls it from inside its own calls,
    /// on the thread that raised `error`.
    fn record(&self, error: &wgpu::Error) {
        let fault = match error {
            wgpu::Error::OutOfMemory { .. } => GpuFault::OutOfMemory,
            wgpu::Error::Validation { .. } => GpuFault::Validation,
            wgpu::Error::Internal { .. } => GpuFault::Internal,
        };
        let thread = std::thread::current().id();
        let kept = {
            let mut state = self.state.lock();
            #[cfg(all(test, feature = "testing"))]
            state.log.push(error.to_string());
            match state.open.as_mut() {
                Some(window) if window.thread == thread && window.first.is_none() => {
                    window.first = Some(CapturedFault {
                        fault,
                        message: error.to_string(),
                    });
                    true
                }
                Some(window) if window.thread == thread => {
                    window.later = window.later.saturating_add(1);
                    true
                }
                Some(_) | None => false,
            }
        };
        if !kept {
            // A subscriber is user code, and this runs inside wgpu's call.
            contain_os_entry("wgpu uncaptured error", || {
                tracing::error!(
                    %error,
                    "wgpu uncaptured error (validation / out-of-memory / internal)",
                );
            });
        }
    }

    /// Records `fault` into the window open on the calling thread, as the
    /// handler records an error wgpu raised there; answers whether a window
    /// was open to take it.
    #[cfg(test)]
    pub(crate) fn inject(&self, fault: GpuFault) -> bool {
        let thread = std::thread::current().id();
        let mut state = self.state.lock();
        match state.open.as_mut() {
            Some(window) if window.thread == thread => {
                if window.first.is_none() {
                    window.first = Some(CapturedFault {
                        fault,
                        message: format!("injected {fault} fault"),
                    });
                } else {
                    window.later = window.later.saturating_add(1);
                }
                true
            }
            Some(_) | None => false,
        }
    }

    /// The fault a window closed with while its frame unwound, taken once.
    pub(crate) fn take_unwound(&self) -> Option<GpuFault> {
        self.state.lock().unwound.take()
    }

    /// The fault a window closed with while its frame unwound, left for
    /// [`Self::take_unwound`].
    pub(crate) fn unwound(&self) -> Option<GpuFault> {
        self.state.lock().unwound
    }

    /// Every error the handler saw since the last call, in order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().log)
    }

    fn close(&self) -> Option<CapturedFault> {
        let window = self.state.lock().open.take()?;
        if window.later > 0
            && let Some(first) = &window.first
        {
            let (fault, later) = (first.fault, window.later);
            contain_os_entry("wgpu frame fault", || {
                tracing::debug!(target: "flui.gpu", %fault, later, "errors after the frame's first fault");
            });
        }
        window.first
    }
}

/// A frame's open error window ([`FrameErrors::open`]).
#[derive(Debug)]
#[must_use = "a window closed unread loses the frame's fault"]
pub(crate) struct ErrorWindow {
    errors: Option<Arc<FrameErrors>>,
}

impl ErrorWindow {
    /// Closes the window and answers the first error the frame's thread
    /// raised while it was open.
    pub(crate) fn close(mut self) -> Option<CapturedFault> {
        self.errors.take()?.close()
    }

    /// Closes the window of a frame that unwound and was caught before the
    /// window dropped: its fault, when one was captured, is kept for the
    /// owner of the frame, whose status it decides
    /// ([`FrameErrors::take_unwound`]).
    pub(crate) fn close_unwound(mut self) {
        if let Some(errors) = self.errors.take() {
            close_unread(&errors, true);
        }
    }
}

impl Drop for ErrorWindow {
    fn drop(&mut self) {
        if let Some(errors) = self.errors.take() {
            close_unread(&errors, std::thread::panicking());
        }
    }
}

/// Closes a window nobody read: the frame unwound, or a caller-owned frame
/// finished without asking. The fault of an unwound frame is kept for its
/// owner, and logged either way.
fn close_unread(errors: &FrameErrors, unwound: bool) {
    let Some(captured) = errors.close() else {
        return;
    };
    if unwound {
        errors.state.lock().unwound = Some(captured.fault);
    }
    contain_os_entry("wgpu frame fault", || {
        tracing::error!(
            target: "flui.gpu",
            fault = %captured.fault,
            message = %captured.message,
            "a frame's GPU fault was not read before its window closed",
        );
    });
}

#[cfg(all(test, feature = "testing", not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// The first error raised on the window's thread is kept; a later one is
    /// counted, and one raised on another thread is not the frame's.
    #[test]
    fn a_window_keeps_the_first_fault_of_its_own_thread() {
        let Some((device, _queue)) = crate::tests::support::try_test_device_and_queue(
            "a window keeps the first fault of its thread",
        ) else {
            return;
        };
        let errors = FrameErrors::install(&device);
        let window = errors.open();
        let elsewhere = Arc::clone(&errors);
        std::thread::spawn(move || {
            assert!(
                !elsewhere.inject(GpuFault::Internal),
                "another thread's fault is not the frame's"
            );
        })
        .join()
        .expect("the other thread ran");
        assert!(errors.inject(GpuFault::OutOfMemory));
        assert!(errors.inject(GpuFault::Validation));
        let captured = window.close().expect("the frame raised a fault");
        assert_eq!(captured.fault, GpuFault::OutOfMemory);
        assert!(!errors.inject(GpuFault::Validation), "the window closed");
    }

    /// Metal reports no command buffer's execution error (wgpu 9545) and a
    /// browser answers after the frame, so their frames are not claimed
    /// clean; every other backend's are.
    #[test]
    fn metal_and_the_browser_leave_a_frames_errors_unobserved() {
        for (backend, reach) in [
            (wgpu::Backend::Metal, FaultReach::Unobserved),
            (wgpu::Backend::BrowserWebGpu, FaultReach::Unobserved),
            (wgpu::Backend::Vulkan, FaultReach::Observed),
            (wgpu::Backend::Dx12, FaultReach::Observed),
            (wgpu::Backend::Gl, FaultReach::Observed),
            (wgpu::Backend::Noop, FaultReach::Observed),
        ] {
            assert_eq!(FaultReach::of(backend), reach, "{backend:?}");
        }
    }
}
