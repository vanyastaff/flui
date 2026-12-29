//! The size of a child comes with its layout, and the limit of a room is no number: it may be the
//! content.

use flui_foundation::geometry::Axis;
use flui_rendering::layout::{Kid, Room};

fn child_width(child: &Kid<'_>) -> f64 {
    child.size().width
}

fn widest(room: Room) -> f64 {
    room.limit(Axis::Horizontal)
}

fn main() {}
