//! Widgets that report what a frame decided about their subtree: where it was
//! placed, after the frame laid it out and painted it.
//!
//! An observer wraps its child in a leader of its own ([`leader`]) and holds a
//! [`LeaderWatch`](flui_rendering::pipeline::LeaderWatch) on it, taken when its
//! state is created. The pipeline owner compares each live watch against every
//! scene a frame applies and queues one post-frame delivery for a watch whose
//! leader changed, so the owner that saw the change is the one that reports it,
//! and an observer whose subtree does not move runs nothing.

mod geometry;
mod leader;

pub use geometry::{GeometryObserver, GeometryObserverState, ObservedGeometry};
