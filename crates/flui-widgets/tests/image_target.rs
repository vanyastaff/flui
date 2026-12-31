//! Standalone `image` test target kept for CI feature-gated runs.

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]
mod common;

#[path = "image.rs"]
mod image;

#[cfg(feature = "images")]
#[path = "image_background.rs"]
mod image_background;
