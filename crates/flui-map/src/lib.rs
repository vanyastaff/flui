//! A map inside a FLUI interface: tiles of any server, pictures or shapes, the gestures of a map,
//! its words, and those its source asks for (ADR-0613, ADR-0624, ADR-0628).
//!
//! FLUI draws the map itself, so it is the same on every system, and what lies on it never lags.
//! The application holds a [`Map`], which says where it is looked at from; a [`MapView`] shows it
//! with the tiles of a [`TileSource`] or a [`VectorSource`].
//!
//! | Name | What it is |
//! |---|---|
//! | [`GeoPoint`], [`GeoBounds`] | a place on the earth, and a part of it between two |
//! | [`MapCamera`], [`Zoom`] | what a map is looked at from |
//! | [`Map`] | the map: where it is, and where it is told to go |
//! | [`TileSource`], [`Attribution`] | the server of the pictures, and whom the map names for them |
//! | [`VectorSource`] | a server of shapes, which the map draws itself |
//! | [`MapStyle`], [`MapLayer`], [`MapPalette`] | which of them it draws, which names it writes, and in what colours |
//! | [`MapPlace`] | a kind of place that has an icon |
//! | [`MapView`] | the widget |
//! | [`MapMarker`] | any widget that stands at a place of it |
//! | [`MapShape`], [`MapGeometry`] | a route, an area or a great many dots, and how they are drawn |
//! | [`MapClusters`], [`MapCluster`] | places that stand as one until the map is near enough |
//!
//! # Whose tiles
//!
//! No server is built in, since every one has its terms. The one of OpenStreetMap is
//! `https://tile.openstreetmap.org/{z}/{x}/{y}.png`; it is run by volunteers, and
//! [asks](https://operations.osmfoundation.org/policies/tiles/) for its words on the map, for a
//! client that names itself, and for no loading ahead of time. Its tiles of shapes are at
//! `https://vector.openstreetmap.org/shortbread_v1/{z}/{x}/{y}.mvt`, by
//! [terms](https://operations.osmfoundation.org/policies/vector/) much the same. An application with users needs a
//! server it has a contract with.

/// Counts what a pan asks of the heap (`sheet`).
#[cfg(test)]
#[global_allocator]
static ALLOCATOR: flui_foundation::testing::heap::CountingAllocator =
    flui_foundation::testing::heap::CountingAllocator;

mod camera;
mod clusters;
mod cut;
mod flight;
mod geo;
mod grid;
mod loader;
mod map;
mod markers;
mod mvt;
mod names;
mod palette;
mod picture;
mod places;
mod room;
mod rules;
mod shapes;
mod sheet;
mod source;
mod streets;
mod style;
mod tiles;
mod turns;
mod view;
mod words;

#[cfg(test)]
#[path = "../tests/common/tile_writer.rs"]
mod tile_writer;

pub use camera::{MapCamera, Zoom};
pub use clusters::{MapCluster, MapClusters};
pub use geo::{GeoBounds, GeoError, GeoPoint};
pub use map::Map;
pub use markers::MapMarker;
pub use palette::MapPalette;
pub use places::MapPlace;
pub use shapes::{MapGeometry, MapGeometryError, MapShape};
pub use source::{Attribution, MapSource, TileSource, TileSourceError, VectorSource};
pub use style::{ByZoom, MapLayer, MapStyle, MapValue};
pub use view::{MapTap, MapView, MapViewState};
