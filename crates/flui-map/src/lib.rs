//! A map inside a FLUI interface: tiles of any server, the gestures of a map, and the words its
//! source asks for (ADR-0613).
//!
//! FLUI draws the map itself, so it is the same on every system, and what lies on it never lags.
//! The application holds a [`Map`], which says where it is looked at from; a [`MapView`] shows it
//! with the tiles of a [`TileSource`].
//!
//! | Name | What it is |
//! |---|---|
//! | [`GeoPoint`], [`GeoBounds`] | a place on the earth, and a part of it between two |
//! | [`MapCamera`], [`Zoom`] | what a map is looked at from |
//! | [`Map`] | the map: where it is, and where it is told to go |
//! | [`TileSource`], [`Attribution`] | the server of the pictures, and whom the map names for them |
//! | [`MapView`] | the widget |
//! | [`MapMarker`] | any widget that stands at a place of it |
//!
//! # Whose tiles
//!
//! No server is built in, since every one has its terms. The one of OpenStreetMap is
//! `https://tile.openstreetmap.org/{z}/{x}/{y}.png`; it is run by volunteers, and
//! [asks](https://operations.osmfoundation.org/policies/tiles/) for its words on the map, for a
//! client that names itself, and for no loading ahead of time. An application with users needs a
//! server it has a contract with.

/// Counts what a pan asks of the heap (`sheet`).
#[cfg(test)]
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

mod camera;
mod flight;
mod geo;
mod grid;
mod loader;
mod map;
mod markers;
mod picture;
mod rules;
mod sheet;
mod source;
mod tiles;
mod view;

pub use camera::{MapCamera, Zoom};
pub use geo::{GeoBounds, GeoError, GeoPoint};
pub use map::Map;
pub use markers::MapMarker;
pub use source::{Attribution, TileSource, TileSourceError};
pub use view::{MapTap, MapView, MapViewState};
