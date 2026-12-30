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
//! On wasm32 the WebGL2 backend is wgpu-core in the page, which raises its
//! errors in the call as natively, so its frames see them. A browser's
//! WebGPU answers each error from an event after the frame settled, so each
//! frame there pushes the three WebGPU error scopes (`error_scopes`) and
//! corrects the settled frame when a scope answers with a fault (ADR-0460 §1).

use std::cell::Cell;
use std::sync::Arc;
use std::thread::ThreadId;

use flui_foundation::{GpuFault, panic::contain_os_entry, sync::CrossThreadMutex};

use crate::error::Error;

thread_local! {
    /// How many GPU errors the calls of this thread raised, whichever device's record took them.
    static RAISED_HERE: Cell<u32> = const { Cell::new(0) };
}

/// How many GPU errors this thread's calls have raised so far: a create between two equal
/// answers was not refused.
///
/// It counts what a device's handler hears, in the call that raised it. An error an open
/// [`ErrorScopes`](crate::device::error_scopes::ErrorScopes) takes, as a browser's WebGPU
/// frames do, is not among them.
pub(crate) fn raised_on_this_thread() -> u32 {
    RAISED_HERE.get()
}

/// The first GPU error a frame's thread raised while its window was open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CapturedFault {
    pub(crate) fault: GpuFault,
    pub(crate) message: String,
}

impl CapturedFault {
    /// Classifies `error` by its kind and keeps wgpu's message.
    pub(crate) fn from_wgpu(error: &wgpu::Error) -> Self {
        let fault = match error {
            wgpu::Error::OutOfMemory { .. } => GpuFault::OutOfMemory,
            wgpu::Error::Validation { .. } => GpuFault::Validation,
            wgpu::Error::Internal { .. } => GpuFault::Internal,
        };
        Self {
            fault,
            message: error.to_string(),
        }
    }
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
    /// Every error of the frame's work reaches the frame's outcome: through
    /// the error window before commit, or through browser WebGPU's three
    /// error scopes after it (ADR-0460 §1).
    Observed,
    /// Some do not, so a frame there is not claimed clean: Metal reports no
    /// command buffer's execution error (wgpu 9545).
    Unobserved,
}

impl FaultReach {
    /// How far a device of `backend` reports its frames' errors. `Gl` is the
    /// same on wasm32, where WebGL2 runs wgpu-core in the page and its errors
    /// are raised in the call; `BrowserWebGpu` pushes the three error scopes
    /// around each frame's submission scope.
    pub(crate) const fn of(backend: wgpu::Backend) -> Self {
        match backend {
            wgpu::Backend::Metal => Self::Unobserved,
            _ => Self::Observed,
        }
    }
}

/// One context's record of the errors its frames raised on a device, written only by the
/// handler [`FrameErrors::install`] gives the device or, on a device an application lent, by its
/// watch ([`FrameErrors::unattached`]).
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
    /// An isolated substep on the frame's thread (such as post-composition
    /// debug overlays, ADR-0459 §4) whose GPU errors drop only that substep
    /// without faulting the enclosing frame's [`ErrorWindow`].
    diverted: Option<OpenWindow>,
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
    /// Whether the device dropped this record's handler for another one: a
    /// second record installed on the device took its errors.
    displaced: bool,
}

/// The device's uncaptured-error handler: it writes its record, and marks the
/// record displaced once wgpu drops it, which it does when another handler
/// replaces it (or the device goes).
struct Handler(Arc<FrameErrors>);

impl Drop for Handler {
    fn drop(&mut self) {
        self.0.state.lock().displaced = true;
    }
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
    /// handler. wgpu keeps one handler a device, so a record installed later
    /// on the same device takes the errors from this one, which then reads
    /// [`Self::displaced`]: a second domain on a device shares the first's
    /// record instead (`DeviceDomain::sharing_errors`).
    pub(crate) fn install(device: &wgpu::Device) -> Arc<Self> {
        let errors = Self::unattached(device);
        let handler = Handler(Arc::clone(&errors));
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            let _kept = handler.0.record(&error);
        }));
        errors
    }

    /// The record of one context's errors on a `device` whose handler is the
    /// application's: what the device's watch takes for this context
    /// ([`DeviceWatch::takes`](crate::device::watch::DeviceWatch::takes)) is
    /// written here.
    pub(crate) fn unattached(device: &wgpu::Device) -> Arc<Self> {
        let errors = Arc::new(Self {
            state: CrossThreadMutex::new(ErrorState::default()),
            reach: FaultReach::of(device.adapter_info().backend),
        });
        if errors.reach() == FaultReach::Unobserved {
            tracing::info!(
                target: "flui.gpu",
                "this backend reports some GPU errors to no frame (Metal: wgpu 9545): a frame without a fault is not known clean",
            );
        }
        errors
    }

    /// Whether a frame without a fault is known clean on this device.
    pub(crate) fn reach(&self) -> FaultReach {
        self.reach
    }

    /// Whether the device's handler is no longer this record's: a record
    /// installed later on the device took it, so no window of this one sees
    /// an error and a frame on it would read clean whatever it raised.
    pub(crate) fn displaced(&self) -> bool {
        self.state.lock().displaced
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
                tracing::warn!(target: "flui.gpu", { fault.public = %fault }, "a fault of an unwound frame was never taken");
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
    /// on the thread that raised `error`. Answers whether a window open on
    /// that thread took it.
    pub(crate) fn record(&self, error: &wgpu::Error) -> bool {
        RAISED_HERE.set(RAISED_HERE.get().wrapping_add(1));
        #[cfg(all(test, feature = "testing"))]
        self.state.lock().log.push(error.to_string());
        self.keep(error)
    }

    /// Has the window open on the calling thread close with a fault, for a
    /// submission the device refused whose error reached no handler of the
    /// engine's. A fault the window has already names the cause better.
    pub(crate) fn note_refused_submission(&self) {
        let thread = std::thread::current().id();
        if let Some(window) = self.state.lock().open.as_mut()
            && window.thread == thread
        {
            window.first.get_or_insert_with(|| CapturedFault {
                fault: GpuFault::Validation,
                message: "the device refused the frame's submission".to_owned(),
            });
        }
    }

    /// Keeps `error` in the window open on the calling thread: the first by
    /// its kind, the later ones counted. Answers whether a window took it;
    /// one none took is logged.
    fn keep(&self, error: &wgpu::Error) -> bool {
        let thread = std::thread::current().id();
        let kept = {
            let mut state = self.state.lock();
            if let Some(diverted) = state.diverted.as_mut()
                && diverted.thread == thread
            {
                if diverted.first.is_none() {
                    diverted.first = Some(CapturedFault::from_wgpu(error));
                } else {
                    diverted.later = diverted.later.saturating_add(1);
                }
                true
            } else {
                match state.open.as_mut() {
                    Some(window) if window.thread == thread && window.first.is_none() => {
                        window.first = Some(CapturedFault::from_wgpu(error));
                        true
                    }
                    Some(window) if window.thread == thread => {
                        window.later = window.later.saturating_add(1);
                        true
                    }
                    Some(_) | None => false,
                }
            }
        };
        if !kept {
            // A subscriber is user code, and this runs inside wgpu's call.
            contain_os_entry("wgpu uncaptured error", || {
                tracing::error!(
                    // A device log redacts text its field does not publish (`flui_log::privacy`):
                    // these are wgpu's and the driver's words about GPU objects, whose labels are
                    // the engine's or name an application's fragment program, never its content.
                    error.public = %error,
                    "wgpu uncaptured error (validation / out-of-memory / internal)",
                );
            });
        }
        kept
    }

    /// Keeps a wgpu error of `fault`'s kind raised on the calling thread, as
    /// the handler keeps one wgpu hands it, without logging it as a call
    /// wgpu refused; answers whether a window was open to take it.
    #[cfg(test)]
    pub(crate) fn inject(&self, fault: GpuFault) -> bool {
        self.keep(&wgpu_error(fault, &format!("injected {fault} fault")))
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

    /// Keeps `fault`, already read from its frame's window, for
    /// [`Self::take_unwound`]: the frame's cleanup panicked after the read,
    /// so the frame unwinds and the fault still decides its status.
    pub(crate) fn keep_unwound(&self, fault: GpuFault) {
        self.state.lock().unwound = Some(fault);
    }

    /// Every error the handler saw since the last call, in order.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().log)
    }

    /// Diverts GPU errors raised on the calling thread while the returned guard
    /// lives so a non-fatal substep (such as post-composition debug overlays,
    /// ADR-0459 §4) cannot fault the enclosing frame's [`ErrorWindow`].
    pub(crate) fn divert(&self) -> DivertedWindow<'_> {
        let mut state = self.state.lock();
        debug_assert!(
            state.diverted.is_none(),
            "BUG: diverted GPU error scopes do not nest"
        );
        state.diverted = Some(OpenWindow {
            thread: std::thread::current().id(),
            first: None,
            later: 0,
        });
        drop(state);
        DivertedWindow { errors: Some(self) }
    }

    fn close_diverted(&self) -> Option<CapturedFault> {
        self.state.lock().diverted.take()?.first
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

/// A wgpu error of `fault`'s kind, as wgpu hands one to the device's handler.
#[cfg(test)]
pub(crate) fn wgpu_error(fault: GpuFault, description: &str) -> wgpu::Error {
    let source = Box::new(std::io::Error::other(description.to_owned()));
    match fault {
        GpuFault::OutOfMemory => wgpu::Error::OutOfMemory { source },
        GpuFault::Validation => wgpu::Error::Validation {
            source,
            description: description.to_owned(),
        },
        _ => wgpu::Error::Internal {
            source,
            description: description.to_owned(),
        },
    }
}

/// A frame's open error window ([`FrameErrors::open`]).
#[derive(Debug)]
#[must_use = "a window closed unread loses the frame's fault"]
pub(crate) struct ErrorWindow {
    errors: Option<Arc<FrameErrors>>,
}

/// An isolated substep's diverted GPU error window ([`FrameErrors::divert`]).
pub(crate) struct DivertedWindow<'a> {
    errors: Option<&'a FrameErrors>,
}

impl DivertedWindow<'_> {
    /// Closes the diverted window and answers the first GPU error raised on the
    /// calling thread while it was open.
    pub(crate) fn close(mut self) -> Option<CapturedFault> {
        self.errors.take()?.close_diverted()
    }
}

impl Drop for DivertedWindow<'_> {
    fn drop(&mut self) {
        if let Some(errors) = self.errors.take() {
            let _ = errors.close_diverted();
        }
    }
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
            { fault.public = %captured.fault, detail.public = %captured.message },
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

    /// A record no device holds, written through its handler as wgpu would.
    fn unattached() -> Arc<FrameErrors> {
        Arc::new(FrameErrors {
            state: CrossThreadMutex::new(ErrorState::default()),
            reach: FaultReach::Observed,
        })
    }

    /// The handler names each kind of wgpu error by its fault, keeps the
    /// first error of the window with its message, and counts the later
    /// ones without keeping them.
    ///
    /// Red-check: drop the `first.is_none()` guard and the window closes with the
    /// last error.
    /// ```diff
    /// src/device/frame_errors.rs
    /// -                    Some(window) if window.thread == thread && window.first.is_none() => {
    /// +                    Some(window) if window.thread == thread => {
    /// ```
    ///
    /// Red-check: swap two arms of the kind match and a row names the other fault.
    /// ```diff
    /// src/device/frame_errors.rs
    /// -            wgpu::Error::OutOfMemory { .. } => GpuFault::OutOfMemory,
    /// -            wgpu::Error::Validation { .. } => GpuFault::Validation,
    /// +            wgpu::Error::OutOfMemory { .. } => GpuFault::Validation,
    /// +            wgpu::Error::Validation { .. } => GpuFault::OutOfMemory,
    /// ```
    #[test]
    fn the_handler_keeps_the_first_error_by_its_kind_and_counts_the_rest() {
        for (first, then) in [
            (GpuFault::OutOfMemory, GpuFault::Validation),
            (GpuFault::Validation, GpuFault::Internal),
            (GpuFault::Internal, GpuFault::OutOfMemory),
        ] {
            let errors = unattached();
            let window = errors.open();
            assert!(errors.record(&wgpu_error(first, "the first")));
            assert!(errors.record(&wgpu_error(then, "a later one")));
            assert!(errors.record(&wgpu_error(then, "another")));
            let later = errors.state.lock().open.as_ref().map(|open| open.later);
            assert_eq!(later, Some(2), "{first:?}");
            let captured = window.close().expect("the window took the first");
            assert_eq!(captured.fault, first);
            let message = match first {
                GpuFault::OutOfMemory => "Out of Memory",
                _ => "the first",
            };
            assert_eq!(captured.message, message, "{first:?}");
            assert!(
                !errors.record(&wgpu_error(then, "after the frame")),
                "a closed window takes nothing"
            );
        }
    }

    /// A second record installed on a device takes its handler: the first
    /// reads displaced, and its domain refuses a frame with a typed error
    /// instead of reading every frame clean. A domain that shares the
    /// first's record is not displaced.
    ///
    /// Red-check: mark nothing when wgpu drops a handler and the first domain
    /// opens its frame.
    /// ```diff
    /// src/device/frame_errors.rs
    /// -        self.0.state.lock().displaced = true;
    /// ```
    #[test]
    fn a_second_record_on_a_device_displaces_the_first() {
        use crate::device::domain::{DeviceDomain, DomainError, PreparedIrLimits};

        let Some((device, queue)) =
            crate::tests::support::try_test_device_and_queue("a second record displaces")
        else {
            return;
        };
        let first = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
        let shared = DeviceDomain::sharing_errors(&first, PreparedIrLimits::default());
        assert!(!first.frame_errors().displaced());
        drop(
            shared
                .begin_frame_scope()
                .expect("a shared record opens frames"),
        );

        let second = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
        assert!(first.frame_errors().displaced());
        assert!(!second.frame_errors().displaced());
        assert!(matches!(
            first.begin_frame_scope(),
            Err(DomainError::ErrorHandlerReplaced)
        ));
        drop(
            second
                .begin_frame_scope()
                .expect("the new record opens frames"),
        );
    }

    /// Metal reports no command buffer's execution error (wgpu 9545), so its
    /// frames are not claimed clean; every other backend's are, WebGL2 (`Gl`)
    /// and browser WebGPU (`BrowserWebGpu`, through its error scopes) included.
    #[test]
    fn metal_leaves_a_frames_errors_unobserved_and_browser_webgpu_is_observed() {
        for (backend, reach) in [
            (wgpu::Backend::Metal, FaultReach::Unobserved),
            (wgpu::Backend::BrowserWebGpu, FaultReach::Observed),
            (wgpu::Backend::Vulkan, FaultReach::Observed),
            (wgpu::Backend::Dx12, FaultReach::Observed),
            (wgpu::Backend::Gl, FaultReach::Observed),
            (wgpu::Backend::Noop, FaultReach::Observed),
        ] {
            assert_eq!(FaultReach::of(backend), reach, "{backend:?}");
        }
    }
}
