//! Doubles for the scenario tester's own unit tests (ADR-0243): what the tester asks of its
//! connection, which no test through the public API can see.

use std::any::Any;
use std::path::Path;
use std::time::Duration;

use flui_protocol::client::{
    ActionReport, CallError, ClockReading, Connection, EndChecks, FrameCaptureWrite,
};
use flui_protocol::input::ActionSequence;
use flui_protocol::locator::LocateParams;
use flui_protocol::method::WindowMethod;
use flui_protocol::report::UnpassedCheck;
use flui_protocol::tree::WindowId;
use flui_protocol::wait::{Condition, WaitOutcome};

/// A connection that forwards every request to `inner` and records the `max_matches` of each
/// `element.locate` it carries, in order.
pub(crate) struct RecordingConnection<C> {
    inner: C,
    located: Vec<Option<u32>>,
}

impl<C> RecordingConnection<C> {
    pub(crate) fn new(inner: C) -> Self {
        Self {
            inner,
            located: Vec::new(),
        }
    }

    /// The `max_matches` of each locate request so far.
    pub(crate) fn located(&self) -> &[Option<u32>] {
        &self.located
    }
}

impl<C: Connection> Connection for RecordingConnection<C> {
    fn window(&mut self) -> Result<WindowId, CallError> {
        self.inner.window()
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        if let Some(locate) = (&params as &dyn Any).downcast_ref::<LocateParams>() {
            self.located.push(locate.max_matches);
        }
        self.inner.call::<M>(params)
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.inner.wait(condition, limit)
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        self.inner.perform(actions)
    }

    fn now(&self) -> ClockReading {
        self.inner.now()
    }

    fn end_checks(&self) -> EndChecks {
        self.inner.end_checks()
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        self.inner.finish(checks)
    }

    fn write_frame_capture(&mut self, step: u64, directory: &std::path::Path) -> FrameCaptureWrite {
        self.inner.write_frame_capture(step, directory)
    }
}

/// A connection that forwards every request to `inner` but reads no frame in process, as a
/// device's connection does: it keeps the default of [`Connection::write_frame_capture`] and can make
/// no end check.
pub(crate) struct FramelessConnection<C> {
    inner: C,
}

impl<C> FramelessConnection<C> {
    pub(crate) fn new(inner: C) -> Self {
        Self { inner }
    }
}

impl<C: Connection> Connection for FramelessConnection<C> {
    fn window(&mut self) -> Result<WindowId, CallError> {
        self.inner.window()
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.inner.call::<M>(params)
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.inner.wait(condition, limit)
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        self.inner.perform(actions)
    }

    fn now(&self) -> ClockReading {
        self.inner.now()
    }

    fn end_checks(&self) -> EndChecks {
        EndChecks::none()
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        self.inner.finish(checks)
    }
}

/// A connection that forwards every request to `inner` and panics when asked to write a capture,
/// as a connection whose hook fails does.
pub(crate) struct PanickingCapture<C> {
    inner: C,
}

impl<C> PanickingCapture<C> {
    pub(crate) fn new(inner: C) -> Self {
        Self { inner }
    }
}

impl<C: Connection> Connection for PanickingCapture<C> {
    fn window(&mut self) -> Result<WindowId, CallError> {
        self.inner.window()
    }

    fn call<M: WindowMethod>(&mut self, params: M::Params) -> Result<M::Output, CallError> {
        self.inner.call::<M>(params)
    }

    fn wait(&mut self, condition: &Condition, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.inner.wait(condition, limit)
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<ActionReport, CallError> {
        self.inner.perform(actions)
    }

    fn now(&self) -> ClockReading {
        self.inner.now()
    }

    fn end_checks(&self) -> EndChecks {
        self.inner.end_checks()
    }

    fn finish(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        self.inner.finish(checks)
    }

    fn write_frame_capture(&mut self, _step: u64, _directory: &Path) -> FrameCaptureWrite {
        panic!("the capture hook failed")
    }
}

/// A connection to an application that shows no window: every request answers the same error.
pub(crate) struct WindowlessConnection {
    error: CallError,
}

impl WindowlessConnection {
    pub(crate) fn new(error: CallError) -> Self {
        Self { error }
    }
}

impl Connection for WindowlessConnection {
    fn window(&mut self) -> Result<WindowId, CallError> {
        Err(self.error.clone())
    }

    fn call<M: WindowMethod>(&mut self, _params: M::Params) -> Result<M::Output, CallError> {
        Err(self.error.clone())
    }

    fn wait(&mut self, _condition: &Condition, _limit: Duration) -> Result<WaitOutcome, CallError> {
        Err(self.error.clone())
    }

    fn perform(&mut self, _actions: &ActionSequence) -> Result<ActionReport, CallError> {
        Err(self.error.clone())
    }

    fn now(&self) -> ClockReading {
        ClockReading::new(Duration::ZERO, false)
    }

    fn finish(&mut self, _checks: &EndChecks) -> Vec<UnpassedCheck> {
        Vec::new()
    }
}
