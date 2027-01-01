//! Trait definitions for render objects.
//!
//! This module defines the core render object traits:
//! - `RenderObject` - Base trait for all render objects (dynamic, stored in
//!   RenderTree)
//! - `RenderBox` - 2D box layout with Arity-based child management
//! - `RenderSliver` - Scrollable content layout

mod content_fit;
mod paint_effects;
mod paint_filter;
mod render_box;
mod render_object;
mod render_sliver;

pub use content_fit::{ContentFit, UnfitPart, UnfitText};
pub use flui_layer::TransformMotion;
pub(crate) use paint_effects::with_move;
pub use paint_effects::{
    PaintClip, PaintEffects, PaintOpacity, PaintTransform, read_path_clip, resolve_path_clip,
};
pub use paint_filter::PaintFilter;
pub(crate) use paint_filter::filter_moved;
pub use render_box::*;
pub use render_object::*;
pub use render_sliver::*;
