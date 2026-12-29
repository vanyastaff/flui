//! Paint-effect widgets — wrap a child with a visual effect (color, decoration,
//! opacity) or a compositing boundary without changing its layout. Each is a
//! thin [`RenderView`](flui_view::prelude::RenderView) over a `flui-objects`
//! proxy.

mod annotated_region;
mod backdrop_filter;
mod blend_group;
mod color_filtered;
mod colored_box;
mod custom_paint;
mod decorated_box;
mod drifting_mesh_gradient;
mod ignore_pointer;
mod image_filtered;
mod mask;
mod mesh_gradient_box;
mod opacity;
pub(crate) mod repaint_boundary;
mod repeating_decorated_box;

pub use annotated_region::AnnotatedRegion;
pub use backdrop_filter::{BackdropFilter, BackdropGroup, BackdropGroupState};
pub use blend_group::BlendGroup;
pub use color_filtered::ColorFiltered;
pub use colored_box::ColoredBox;
pub use custom_paint::CustomPaint;
pub use decorated_box::DecoratedBox;
pub use drifting_mesh_gradient::{DriftingMeshGradient, DriftingMeshGradientState};
pub use ignore_pointer::IgnorePointer;
pub use image_filtered::ImageFiltered;
pub use mask::Mask;
pub use mesh_gradient_box::MeshGradientBox;
pub use opacity::Opacity;
pub use repaint_boundary::RepaintBoundary;
pub use repeating_decorated_box::{RepeatingDecoratedBox, RepeatingDecoratedBoxState};
