//! Widgets that report what a frame decided about their subtree: where it was
//! placed, and how much of it the clips above it leave, after the frame laid
//! it out and painted it.
//!
//! An observer wraps its child in a leader of its own ([`leader`]) and holds a
//! [`LeaderWatch`](flui_rendering::pipeline::LeaderWatch) on it, taken when its
//! state is created. The pipeline owner reads the watches whose leader stands
//! under what a frame changed, in the scene the frame applies, and queues one
//! post-frame delivery for a watch whose leader moved, so the owner that saw the
//! change is the one that reports it, and an observer whose subtree does not move
//! runs nothing.

mod geometry;
mod leader;
mod visibility;

pub use geometry::{GeometryObserver, GeometryObserverState, ObservedGeometry};
pub(crate) use leader::ObservedLeader;
pub use visibility::{
    ObservedVisibility, VisibilityObserver, VisibilityObserverState, VisibilityThresholds,
    VisibilityThresholdsError,
};
