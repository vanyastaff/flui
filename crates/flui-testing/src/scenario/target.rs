//! [`Target`]: what a [`Tester`](super::Tester) runs over (ADR-0400 §1).

use std::time::Duration;

use flui_protocol::client::{CallError, ClockReading, Connection, EndChecks};
use flui_protocol::input::ActionSequence;
use flui_protocol::method::WindowSnapshot;
use flui_protocol::report::UnpassedCheck;
use flui_protocol::tree::{ReadParams, WindowId};
use flui_protocol::wait::{Condition, WaitOutcome};

use super::headless::{Headless, UnobservedWindow};

pub(super) mod sealed {
    use std::time::Duration;

    use flui_protocol::client::{CallError, ClockReading, EndChecks};
    use flui_protocol::input::ActionSequence;
    use flui_protocol::report::UnpassedCheck;
    use flui_protocol::tree::WindowId;
    use flui_protocol::wait::WaitOutcome;

    /// What the tester's own bookkeeping asks of its target, whatever its depth: the clock a
    /// diagnosis names, the wait for settledness, a sequence played as it was built, the end of
    /// the test, and the outline a diagnosis shows.
    pub trait Ends {
        /// The target's clock, as [`Connection::now`](flui_protocol::client::Connection::now)
        /// reads it.
        fn reading(&self) -> ClockReading;
        /// Wait, at most `limit`, for nothing to keep the window busy (ADR-0400 §3), as
        /// [`Connection::wait`](flui_protocol::client::Connection::wait) answers
        /// `Condition::Settled`: an answer that ran out names every cause still holding it.
        ///
        /// # Errors
        ///
        /// [`CallError`] when the target can no longer answer, as after the end of the test.
        fn settle(&mut self, limit: Duration) -> Result<WaitOutcome, CallError>;
        /// Play `actions` on the window as they were built, aimed and checked by nothing, as
        /// [`Connection::perform`](flui_protocol::client::Connection::perform) does: it returns
        /// once the input has played and the frames it ran are drained.
        ///
        /// # Errors
        ///
        /// [`CallError`] when the window refuses the sequence, with the error object the agent
        /// answers it with, or cannot answer.
        fn perform(&mut self, actions: &ActionSequence) -> Result<(), CallError>;
        /// The checks the end of a test asks of the target: every one its connection says it can
        /// make ([`Connection::end_checks`](flui_protocol::client::Connection::end_checks)).
        fn checks(&self) -> EndChecks {
            EndChecks::default()
        }
        /// The end of the test: what the target can check and release (ADR-0400 §7).
        fn end(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck>;
        /// The window's outline a diagnosis shows, cut to its first lines.
        fn outline(&mut self, window: WindowId) -> String;
        /// Write the window's frame capture to `directory`, its header naming `step`, as
        /// [`Connection::write_frame_capture`](flui_protocol::client::Connection::write_frame_capture)
        /// does (ADR-0406 §2).
        #[cfg(not(target_arch = "wasm32"))]
        fn write_capture(
            &mut self,
            step: u64,
            directory: &std::path::Path,
        ) -> flui_protocol::client::FrameCaptureWrite;
    }
}

/// What a [`Tester`](super::Tester) runs over: every [`Connection`], and
/// [`Headless<UnobservedWindow>`](Headless), the in-process host with no agent attached, which
/// resolves no locator and is therefore no `Connection` (ADR-0400 §1).
///
/// The verbs that find, aim and expect need a `Connection`; the virtual clock's need a
/// [`VirtualClock`](super::VirtualClock); a tester of any target keeps its journal and its
/// report, settles and runs the end of its test. The trait is sealed: a depth is a `Connection`,
/// and the one target that is not is the kit's.
pub trait Target: sealed::Ends {}

impl<C: Connection> Target for C {}

impl Target for Headless<UnobservedWindow> {}

impl<C: Connection> sealed::Ends for C {
    fn reading(&self) -> ClockReading {
        self.now()
    }

    fn settle(&mut self, limit: Duration) -> Result<WaitOutcome, CallError> {
        self.wait(&Condition::Settled, limit)
    }

    fn perform(&mut self, actions: &ActionSequence) -> Result<(), CallError> {
        Connection::perform(self, actions).map(|_performed| ())
    }

    fn checks(&self) -> EndChecks {
        self.end_checks()
    }

    fn end(&mut self, checks: &EndChecks) -> Vec<UnpassedCheck> {
        self.finish(checks)
    }

    fn outline(&mut self, window: WindowId) -> String {
        match self.call::<WindowSnapshot>(ReadParams::new(window)) {
            Ok(tree) => super::tester::excerpt(&tree),
            Err(error) => format!("(the semantics tree could not be read: {error})"),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_capture(
        &mut self,
        step: u64,
        directory: &std::path::Path,
    ) -> flui_protocol::client::FrameCaptureWrite {
        self.write_frame_capture(step, directory)
    }
}
