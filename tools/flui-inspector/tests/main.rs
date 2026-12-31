//! The suites of the inspector.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

mod app;
mod inspecting;
mod playing;
mod time_line;
mod window;
