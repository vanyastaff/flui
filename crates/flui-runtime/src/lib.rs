//! The frame runtime of FLUI (ADR-0083 §1).
//!
//! This crate is where a UI runtime and its per-presentation frame machinery live,
//! below the hosts that drive it: the runners, the platform wiring and the
//! raster executor host stay in `flui-app`, which is its only normal dependent. It is
//! internal: nothing here is an embedder API (ADR-0027 §9) except the
//! host-injection seam in [`execution`] and the frame-failure vocabulary in
//! [`frame_failure`], which `flui-app` and the `flui` facade re-export and
//! which therefore carry the Stable promise (ADR-0089 §1). It names no
//! platform backend, windowing, GPU or engine type: a window is a
//! `flui_platform::PlatformWindow`, and a frame leaves through a
//! [`FrameSink`](sink::FrameSink) the host implements.
//!
//! - [`agent`]: the development agent's service (ADR-0288) — the conversation
//!   a driver holds with the app, written once for every transport;
//! - [`capability`]: the registry presentations acquire platform capabilities
//!   from, and the queue a provider's answers reach the owner through
//!   (ADR-0152);
//! - [`dev_agent`]: the host half of the development-agent seam — the hooks
//!   an event loop owns, attached when it starts, handed each window with
//!   content, detached when it ends, each contained (ADR-0095 §3, ADR-0288 §7);
//! - [`input_lowering`]: an action sequence lowered into the input a window takes, once for the
//!   agent's injection and for the [`HostInput`] rows a host with no agent delivers
//!   (ADR-0400 §2);
//! - [`ui_runtime`]: `UiRuntime`, the owner-affine UI runtime — the presentations it
//!   hosts, their frame transaction, input routing, lifecycle and command
//!   inbox;
//! - [`owner`]: the owner-local lifetime and publication of UI runtimes, and the
//!   dispatchers a host's owner turn reaches them through;
//! - [`owner_turn`]: the close, quit and session-end steps every host's owner
//!   turn runs, so a runner and the headless host answer them alike;
//! - [`presentation`]: one presentation's owner-thread state (a UI runtime keeps
//!   its presentations in a private, mount-ordered forest);
//! - [`frame_failure`]: what a contained frame failure reports and how the
//!   application's handler observes it, including sampling provenance and
//!   whether an admitted presentation attempt was rejected;
//! - [`frame_rate_demand`]: the refresh rate a presentation asks its display
//!   for (ADR-0236);
//! - [`renderer_binding`]: the per-presentation rendering binding over a
//!   pipeline owner;
//! - [`execution`]: the loop-scoped background execution services (ADR-0047)
//!   — the compute and IO lanes, their bounded admission and shutdown, and
//!   the host-injection seam — which only the host constructs;
//! - [`pump`]: what a UI runtime's frame transaction reads and reports — the
//!   [`FrameClockSource`](pump::FrameClockSource) it samples once per frame
//!   and the [`FrameOutcome`](pump::FrameOutcome) the host paces from;
//! - [`settledness`]: what keeps an application from being idle at one instant, the one list a
//!   host's loop wakes for, a settle reads and the agent's settled waits are answered from
//!   (ADR-0400 §3);
//! - [`sink`]: the [`FrameSink`](sink::FrameSink) a frame is submitted
//!   through, and the [`SubmitVerdict`](sink::SubmitVerdict) the UI runtime
//!   classifies;
//! - [`window_system`]: what a host's windows are drawn in, a platform's
//!   window system or a browser's page, which the policies that differ
//!   between them read;
//! - `testing` (with the `testing` feature): a scripted sink and a
//!   presentation's scene totals, for driving a UI runtime headlessly.

#![deny(unsafe_code)]
#![cfg_attr(
    test,
    allow(
        clippy::disallowed_methods,
        reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
    )
)]
pub mod agent;
mod build_overlay;
pub mod capability;
pub mod dev_agent;
mod epoch;
pub mod execution;
pub mod frame_failure;
pub mod frame_rate_demand;
mod held_input;
mod host_input;
pub mod input_lowering;
mod input_record;
mod input_tap;
mod lifecycle_state;
mod media_query_root;
mod occluded_frame;
mod overlay_style;
pub mod owner;
pub mod owner_turn;
mod performance_overlay;
pub mod presentation;
mod presentation_forest;
mod presentation_scene;
pub mod pump;
mod recording_wire;
mod render_owners;
pub mod renderer_binding;
mod runtime_services;
mod semantics_host;
pub mod settledness;
pub mod sink;
pub mod snapshot;
mod system_navigation;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
pub mod ui_runtime;
pub mod window_system;

#[cfg(test)]
mod table_test;
pub use host_input::{HostInput, ShownFrame};
pub use input_record::{
    DeadlineRow, DecisionRow, InputRecord, InputRow, PreferencesRow, RecordedMember,
    RecordedSequence, RecordedSurface, RecordingStart, RecordingWindow, platform_input_time,
};
pub use input_tap::{
    InputTap, InputTapFactory, InputTapHandle, InputTaps, RecordingIncomplete, TapFailure,
    TapFailureSite,
};
pub use recording_wire::Privacy;

/// The input recording's wire conversions: the seam `flui-testing`'s recording format
/// frames and replays through. Not part of an application's API and carries no semver promise.
#[doc(hidden)]
pub mod __runtime {
    #[cfg(feature = "testing")]
    pub use crate::recording_wire::record_from_wire;
    pub use crate::recording_wire::{
        WireError, device_from_wire, device_to_wire, preferences_row_from_wire,
        preferences_row_to_wire, profiles_from_wire, profiles_to_wire, record_to_wire,
    };
}
