//! Pixel comparison and the golden store (feature `pixels`, ADR-0400 §6).
//!
//! [`compare_rgba8`] is the one pixel metric: the largest per-channel
//! difference between two RGBA8 frames, the count of pixels beyond a
//! tolerance, and a diff image. [`GoldenStore`] keeps a crate's reference
//! frames as lossless PNGs in one directory, beside the `goldens.toml` that
//! names the adapter they were drawn on and the tolerance measured for it.
//! The store reads no environment: whether a run blesses, and what an
//! adapter other than the named one means for the run, are the caller's.

mod diff;
mod golden;

pub use diff::{PixelDiff, SizeMismatch, compare_rgba8, try_compare_rgba8};
pub use golden::{AdapterIdentity, GoldenError, GoldenFrame, GoldenOutcome, GoldenStore, Mismatch};
