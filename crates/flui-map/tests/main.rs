//! flui-map's root `tests/*.rs` files, compiled as modules of one binary.

mod common;

#[path = "clusters.rs"]
mod clusters;
#[path = "gestures.rs"]
mod gestures;
#[path = "markers.rs"]
mod markers;
#[path = "over.rs"]
mod over;
#[path = "shapes.rs"]
mod shapes;
mod sharing;
#[path = "tiles.rs"]
mod tiles;
#[path = "words.rs"]
mod words;
