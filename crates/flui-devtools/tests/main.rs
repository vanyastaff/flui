//! flui-devtools' integration tests, compiled as modules of one binary. The
//! frame-profile test keeps its own `[[test]]` target: it re-runs itself in a
//! child process (see `Cargo.toml`).

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
mod capture_sinks;
mod dev_tree_observer;
mod gesture_inspector;
mod produced_frames;
mod profiler;
mod timeline;
mod tree_observer_inspector;
