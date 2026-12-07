//! What a window slot presents to: the owned window target, the surface lease
//! over it, the factory that makes surfaces, the colour, latency and pacing a
//! surface is configured with, and the acquire-and-present protocol.

pub(crate) mod color;
pub(crate) mod factory;
mod lease;
pub(crate) mod pacing;
pub(crate) mod present;
pub(crate) mod slot;
pub(crate) mod target;

pub use crate::executor::SurfaceState;
pub use color::SurfaceColor;
pub use factory::{PendingSurface, SurfaceFactory};
pub use pacing::FrameLatency;
