//! What a window slot presents to: the owned window target, the surface lease
//! over it, the factory that makes surfaces, the colour, latency and pacing a
//! surface is configured with, and the acquire-and-present protocol.

mod acquire;
pub(crate) mod configuration;
pub(crate) mod factory;
pub(crate) mod layers;
mod lease;
pub(crate) mod pacing;
pub(crate) mod present;
#[cfg(feature = "testing")]
pub(crate) mod scripted;
pub(crate) mod slot;
pub(crate) mod swap_chain;
pub(crate) mod target;

pub(crate) use crate::device::color;
pub use color::SurfaceColor;
pub use factory::{PendingSurface, SurfaceFactory};
pub use pacing::FrameLatency;

/// Whether a window slot has a surface to present to. An offscreen slot's
/// target is always attached.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceState {
    /// The slot has an attached surface.
    Attached,
    /// The slot dropped its surface: the owner makes a new one with its
    /// [`SurfaceFactory`] and sends it in a
    /// `RasterCommand::Restore`. Until one is restored the slot's frames
    /// settle not shown.
    NeedsRestore,
    /// The owner sent a surface the executor has not answered yet: the
    /// owner sends no other until it does.
    Restoring,
    /// The newest surface the owner sent was rejected, and the slot has
    /// none: a frame has nowhere to go until the owner sends another.
    Rejected,
    /// The owner released the surface (the platform took the window's
    /// surface away): the slot wants none until the owner restores one when
    /// the platform gives the window back, and its frames settle not shown.
    Released,
}
