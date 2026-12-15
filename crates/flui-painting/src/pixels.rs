//! Pixel comparison and the golden store (feature `pixels`, ADR-0400 §6).
//!
//! [`compare_rgba8`] is the one pixel metric: the largest per-channel
//! difference between two RGBA8 frames, the count of pixels beyond a
//! tolerance, and a diff image. [`GoldenStore`] keeps a crate's reference
//! frames as lossless PNGs in one directory, beside the `goldens.toml` that
//! names the adapter they were drawn on and the tolerance measured for it.
//! The store reads no environment: [`GoldenRun`] is the one place a run's
//! policy is read (whether it blesses, and what an adapter other than the
//! named one means for it), so every holder of goldens reads it alike.

mod diff;
mod golden;
mod run;

pub use diff::{PixelDiff, SizeMismatch, compare_rgba8, try_compare_rgba8};
pub use golden::{
    AdapterIdentity, GoldenError, GoldenFrame, GoldenOutcome, GoldenStore, Mismatch, write_png,
};
pub use run::{GoldenRun, Held, HoldFailure};
