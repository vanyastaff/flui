//! # `flui_testing`
//!
//! The workspace's test support. Its frames are the product frame
//! transaction: [`HeadlessHost`](host::HeadlessHost) hosts a UI runtime over a headless window and
//! sink, and each [`pump`](host::HeadlessHost::pump) advances the host's virtual
//! clock and runs `UiRuntime::pump` at the new instant (ADR-0083 §4). Every
//! deadline-driven gesture (long-press, the press-delay of double-tap) and
//! every animation therefore runs on one virtual timeline, so tests are
//! deterministic with **no wall-clock `thread::sleep`**.
//!
//! A host is an ordinary value, not a process-global binding: many can exist
//! at once, so test suites run in parallel without contending on shared
//! state. Two presentations that need independent clocks are two hosts.
//!
//! - [`widgets::lay_out`] mounts a widget tree in a host and adds geometry,
//!   layer and semantics probes; [`scenario::Tester`] is the application test API
//!   (ADR-0400), and [`tester::Tester`], which it replaces, is deprecated;
//!   [`fixture`] holds the views a scenario writes around what it lays out.
//! - [`replay`] scripts pointer input as data on virtual time;
//!   [`HeadlessHost::run_script`](host::HeadlessHost::run_script) and [`LaidOut::replay`](widgets::LaidOut::replay)
//!   deliver it to the UI runtime's input path.
//!
//! ### What a frame cost
//!
//! [`Frame::report`](crate::frame::Frame::report) is the [`FrameReport`] of the
//! frames of a scenario tester's last [`pump`](scenario::Tester::pump), and
//! [`scenario::Tester::measure`] what the steps it runs cost on the heap and in
//! instructions. A report holds the build owner's report (distinct
//! elements rebuilt, builds run, the per-reason split), the pipeline's phase
//! counters differenced across the frame and what its scene patch cost.
//! `flui-widgets`' `perf` test target drives a fixed app through idle,
//! scroll, text-change and full-reassemble frames, asserts budgets on those
//! reports, and — when `FLUI_PERF_BASELINE` is `check` — holds each
//! scenario's counts to the checked-in baseline; it still counts them with
//! the deprecated `LaidOut::pump_report`, which counts a frame alike.
//!
//! ## Example
//!
//! A long press is a contact held past a deadline on the host's virtual
//! clock: the same script held for less time is not one.
//!
//! ```
//! use std::{cell::Cell, rc::Rc, time::Duration};
//!
//! use flui_foundation::geometry::Offset;
//! use flui_painting::styling::Color;
//! use flui_testing::replay::{PointerScript, ScriptError, TouchScript};
//! use flui_testing::host::{HeadlessHost, HeadlessWindow};
//! use flui_widgets::{ColoredBox, GestureDetector};
//!
//! let mut host = HeadlessHost::new(HeadlessWindow::new(200, 200));
//! let fired = Rc::new(Cell::new(false));
//! let in_callback = Rc::clone(&fired);
//! host.attach(
//!     &GestureDetector::new()
//!         .on_long_press(move |_| in_callback.set(true))
//!         .child(ColoredBox::new(Color::RED)),
//! )
//! .expect("the host has no root yet");
//! let _ = host.pump(Duration::from_millis(16));
//!
//! let press = |hold: Duration| -> Result<PointerScript, ScriptError> {
//!     TouchScript::new("press")
//!         .down(1, Offset::new(100.0, 100.0))
//!         .wait(hold)
//!         .frame()
//!         .up(1)
//!         .build()
//! };
//!
//! // 300 ms of virtual time: the long-press deadline has not elapsed.
//! host.run_script(&press(Duration::from_millis(300))?);
//! assert!(!fired.get());
//!
//! // Held for 800 ms, the frame inside the hold fires the deadline.
//! host.run_script(&press(Duration::from_millis(800))?);
//! assert!(fired.get());
//! # Ok::<(), ScriptError>(())
//! ```

#![deny(unsafe_code)]
// Every public item is documented; keep it that way.
#![deny(missing_docs)]

mod seam;

pub mod a11y;
pub mod agent_service;
pub mod backend_conformance;
pub mod close_conformance;
pub mod control_cost;
pub mod drop_ledger;
pub mod find;
pub mod fixture;
pub mod frame;
pub mod gesture_alternatives;
#[cfg(feature = "golden")]
pub mod golden;
pub mod heap;
pub mod host;
pub mod motion;
// The log capture lives in its subscriber's crate (`flui_log::testing`); this
// path keeps its name for the kit's consumers.
/// Waiting for what is outside the application, for a test whose crate reaches the foundation
/// layer only through this kit.
#[cfg(not(target_arch = "wasm32"))]
pub use flui_foundation::testing::{NotInTime, eventually, try_eventually};
pub use flui_log::testing as log_capture;
pub mod ownership;
pub mod perf;
pub mod portal_exports;
pub mod recording;
pub mod replay;
pub mod scenario;
pub mod tester;
pub mod text_store_host;
pub mod text_store_kit;
pub mod widgets;
pub mod window_commands;
pub mod window_conformance;
pub mod window_handler;

mod frame_report;
pub(crate) use frame_report::ReportSection;
pub use frame_report::{FrameReport, ProbeReport, SceneReport, raster_counters};

/// Takes what the last frame's publication found wrong: a tree with a defect or
/// with several nodes that claim focus, an edit the tree refused, a custom action
/// without a label, a semantics attribute its node's role
/// does not support, left unpublished, or (in debug
/// builds) siblings sharing an identifier. A test should fail on them, where an
/// application only logs them; `HeadlessHost::pump` takes them for every open
/// window after each frame and fails a frame that failed nothing else. It
/// reads what the pipeline recorded, not the report queue, so a reporting
/// subscriber that drains the queue, replaces the semantics owner or disables
/// semantics hides nothing from it.
pub(crate) fn take_semantics_findings(
    pipeline: &flui_rendering::pipeline::PipelineCell,
) -> Vec<flui_semantics::SemanticsDiagnostic> {
    use flui_rendering::pipeline::PipelineOwner;
    use flui_semantics::SemanticsDiagnostic;

    let mut findings = pipeline.with_mut(PipelineOwner::take_unchecked_semantics_diagnostics);
    // Withheld text runs report an exhausted identity space, not an author
    // error; a test that exhausts it reads the report queue.
    findings.retain(|finding| !matches!(finding, SemanticsDiagnostic::TextRunsWithheld(_)));
    findings
}
