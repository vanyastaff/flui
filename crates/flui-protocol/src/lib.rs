//! The typed vocabulary FLUI shares with tests, devtools and agents.
//!
//! Two vocabularies live here, and they are deliberately separate:
//!
//! - [`semantics`]: FLUI's own [`SemanticsRole`](semantics::SemanticsRole) and [`SemanticsAction`](semantics::SemanticsAction),
//!   the accessibility vocabulary. flui-semantics builds its tree
//!   from them and re-exports them.
//! - [`wire`]: the agent-protocol names of ADR-0080 — [`Role`](wire::Role),
//!   [`ActionName`](wire::ActionName) and [`CheckedState`](wire::CheckedState), which an agent
//!   reads in every reply and which the `serde` and `schemars` features serialize and describe.
//!
//! On the wire vocabulary sits the driver protocol of ADR-0238, in ADR-0080's shapes:
//!
//! - [`client`]: the [`Connection`](client::Connection) a test drives one window through, at every
//!   depth, and the [`CallError`](client::CallError) a call fails with;
//! - [`method`]: the table of every operation, [`METHODS`](method::METHODS), each a sealed [`Method`](method::Method) with its
//!   wire name, the side that serves it, its effect class, its MCP [`Tier`](method::Tier) and its typed
//!   parameters and output;
//! - [`session`]: the [`Hello`](session::Hello) that opens a connection, launching and attaching, the
//!   target's [`Capabilities`](session::Capabilities) and its windows;
//! - [`app`]: what an application was configured with, [`AppConfigReading`](app::AppConfigReading);
//! - [`tree`]: handles ([`ElementId`](tree::ElementId) `e12`, [`WindowId`](tree::WindowId) `w3`, [`ElementRef`](tree::ElementRef) `w3/e12`), a
//!   [`Node`](tree::Node), the [`Tree`](tree::Tree) a read returns at a [`TreeRevision`](tree::TreeRevision), the [`ReadQuery`](tree::ReadQuery) that
//!   scopes it and the one-line [`outline`](tree::outline);
//! - [`locator`]: the [`Locator`](locator::Locator) a caller writes instead of holding a handle, and the
//!   [`Target`](locator::Target) an action takes;
//! - [`act`]: semantics actions, the [`Effect`](act::Effect) an action had and the [`Actionability`](act::Actionability)
//!   facts checked before pointer input;
//! - [`arguments`]: what an operation lets its caller set, [`ActionForm`](arguments::ActionForm), the
//!   [`ArgumentValues`](arguments::ArgumentValues) a call gives and what is [wrong](arguments::WrongArguments) with them;
//! - [`input`]: the [`InputPath`](input::InputPath), the per-device [`ActionSequence`](input::ActionSequence), the gestures and the
//!   input [`Journal`](input::Journal);
//! - [`snapshot`]: what an action reads back, down to a [`SnapshotDelta`](snapshot::SnapshotDelta);
//! - [`wait`]: the [`Condition`](wait::Condition)s a wait holds out for and its [`WaitOutcome`](wait::WaitOutcome);
//! - [`events`]: the [`Event`](events::Event)s a subscriber streams;
//! - [`dialog`]: what a window asks a person, and a driver's answer;
//! - [`emulation`]: the preferences a client sets for a window in the place of the host's;
//! - [`clock`] and [`overlay`]: `clock.set`'s animation clock and the build status `overlay.show_build_status` and the frame overlays `overlay.set_debug_overlays` draw over a window;
//! - [`log`]: the [`LogEntry`](log::LogEntry)s for the failures a window contained, in its bounded
//!   journal (`window.log`) and as `window.log_entry_added` events;
//! - [`trail`]: the application's code that ran, [`TrailEntry`](trail::TrailEntry) by entry (`app.trail`, and the
//!   `trail` of an act's answer);
//! - [`inspect`]: the owned snapshot of an inspected tree, [`InspectNode`](inspect::InspectNode), with typed
//!   [`InspectValue`](inspect::InspectValue) fields (ADR-0242);
//! - [`window`], [`perf`] and [`audit`]: a window's pixels, list and
//!   [`Environment`](window::Environment), frame performance and audits, each with
//!   its [`Verdict`](verdict::Verdict) where it judges;
//! - [`launch`]: the environment variables and intent extras that tell an app where its agent
//!   listens, and the exit code of an app whose driver went;
//! - [`envelope`]: the lines of a conversation, a client's [`Greeting`](envelope::Greeting) and [`Request`](envelope::Request)s and every
//!   [`ServerLine`](envelope::ServerLine) an app answers with;
//! - [`framing`]: how a transport frames lines and binary payloads ([`Frame`](framing::Frame));
//! - [`endpoint`]: how a local endpoint's pipe or socket is polled ([`PolledStream`](endpoint::PolledStream)),
//!   alike on every host, and, behind the `testing` feature, `testing::ScriptedPipe`, a stream
//!   that answers from a script for tests of it (ADR-0243);
//! - [`error`]: the fixed [`ErrorCode`](error::ErrorCode)s, [`Retry`](error::Retry) and the [`ErrorObject`](error::ErrorObject) that carries them;
//! - [`check`]: `app.check`, which that tool serves too: an exploration that also measures, and answers one
//!   [`CheckReport`](check::CheckReport) with a score;
//! - [`explore`]: `app.explore`, which the tool that started the app serves at its own endpoint: the
//!   application is built, started afresh and used as somebody would who tries everything, and an
//!   [`ExploreReport`](explore::ExploreReport) says what went wrong;
//! - [`input_recording`]: the schema of an input recording, the `HostInput` stream
//!   a UI runtime applied with its gesture decisions and preferences (ADR-0215 §2), which
//!   `flui-runtime` converts to and from the event vocabulary and a reader such as the driver
//!   reads without it;
//! - [`native_recording`]: the schema of a native recording, the journal of a
//!   backend's pointer registry before translation (ADR-0215 §4), which the core writes and
//!   a reader such as the driver reads without it;
//! - [`process`]: `app.process`, which the tool that started the app serves at its own
//!   endpoint: whether the app's process runs, how it ended and the tail of its standard
//!   error, which outlive the process and its own endpoint;
//! - [`record`]: `recording.start` and `recording.stop`, a driver's recording of a window's UI runtime
//!   in the input recording's format, sent to it row by row as `recording.row` events;
//! - [`references`]: `references.*`, the files that a run of the tests would change, which the
//!   driver serves with no app;
//! - [`reload`]: `app.reload`, which the tool that started the app serves at its own endpoint:
//!   a rebuild applied at a [`ReloadTier`](reload::ReloadTier) and its [`ReloadReport`](reload::ReloadReport),
//!   and the [`ProcessOutcome`](reload::ProcessOutcome) of each build the app loaded, which its
//!   agent streams as the `app.reloaded` event;
//! - [`report`]: a run's one [`Report`](report::Report), its checks and their one verdict;
//! - [`version`]: the [`PROTOCOL_VERSION`](version::PROTOCOL_VERSION) the schema is published under,
//!   versioned apart from this crate, and the rule for changing it.
//!
//! Each vocabulary enum is `#[non_exhaustive]` and carries an `ALL` slice
//! generated from the same list as the enum, so a consumer that needs every
//! variant (a mapping test, a list of supported actions) walks `ALL` instead
//! of an exhaustive `match` it could no longer write from outside this crate
//! (ADR-0089 §3).
//!
//! The crate is a contract crate (ADR-0095 §1): no upstream type appears in
//! its signatures and it depends on no runtime, platform or OS crate.

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::unreachable
    )
)]

#[macro_use]
mod vocabulary;
#[cfg(feature = "serde")]
mod bounded;
#[cfg(feature = "serde")]
mod skip;

pub mod act;
pub mod app;
pub mod arguments;
pub mod audit;
pub mod check;
pub mod client;
pub mod clock;
pub mod dialog;
pub mod emulation;
pub mod endpoint;
pub mod envelope;
pub mod error;
pub mod events;
pub mod explore;
pub mod framing;
pub mod geometry;
pub mod input;
pub mod input_recording;
pub mod inspect;
pub mod launch;
pub mod layout;
pub mod locator;
pub mod log;
pub mod method;
pub mod native_recording;
pub mod overlay;
pub mod perf;
pub mod process;
pub mod record;
pub mod references;
pub mod reload;
pub mod report;
pub mod semantics;
pub mod session;
pub mod snapshot;
#[cfg(any(test, feature = "testing"))]
#[allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test support panics when a scripted pipe runs out of steps"
)]
pub mod testing;
pub mod timeline;
pub mod trail;
pub mod tree;
pub mod verdict;
pub mod version;
pub mod wait;
pub mod window;
pub mod wire;
mod words;

/// The FLUI framework release-train version (`[workspace.package].version`).
///
/// Crates versioned apart from the train (such as `flui-cli` at `0.1.1` beside
/// the `0.1.0` framework release) read this constant when targeting the
/// framework crates rather than their own `CARGO_PKG_VERSION`.
pub const TRAIN_VERSION: &str = env!("CARGO_PKG_VERSION");
