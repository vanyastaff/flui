//! Pixel comparison and the golden store (feature `pixels`, ADR-0400 §6).
//!
//! [`compare_rgba8`] is the metric of one adapter: the largest per-channel
//! difference between two RGBA8 frames, the count of pixels beyond a
//! tolerance, and a diff image. [`Likeness`] is the metric of two adapters
//! (ADR-0598). [`GoldenStore`] keeps a crate's reference frames as lossless
//! PNGs in one directory, beside the `goldens.toml` that names the adapter they were drawn on and the tolerance measured for it.
//! The store reads no environment: [`GoldenRun`] is the one place a run's
//! policy is read (whether it blesses, and what an adapter other than the
//! named one means for it), so every holder of goldens reads it alike.

mod diff;
mod golden;
mod likeness;
mod run;

pub use diff::{PixelDiff, SizeMismatch, compare_rgba8, try_compare_rgba8};
pub use golden::{
    AdapterIdentity, GoldenError, GoldenFrame, GoldenOutcome, GoldenStore, Mismatch, write_png,
};
pub use likeness::Likeness;
pub use run::{GoldenMatch, GoldenRun, HoldFailure};
