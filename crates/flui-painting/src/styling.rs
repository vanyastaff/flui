//! Styling types for Flui.
//!
//! This module contains types for colors, borders, shadows, and other visual
//! styling.

// Colour maths: r, g, b, a, h, s, l, v are the domain's names.
#![expect(
    clippy::many_single_char_names,
    reason = "r, g, b, a, h, s, l, v are the colour maths' domain names"
)]

mod border;
mod border_radius;
mod box_border;
mod box_decoration_paint;
mod box_shadow_paint;
mod broken_border;
mod color;
mod color_ramp;
mod decoration;
mod gradient;
mod hsl_hsv;
mod lerp_retained;
mod logical;
mod mesh_gradient;
mod opaque_color;
mod physical_model;
mod resolved_border;
mod shadow;
mod sides;
mod table_border;
mod table_border_paint;

pub use border::{BorderPosition, BorderSide, BorderStyle};
pub use border_radius::{BorderRadius, BorderRadiusDirectional, BorderRadiusExt};
pub use box_border::{Border, BorderDirectional, BoxBorder};
pub use box_decoration_paint::DecorationPaintOptions;
pub(crate) use box_decoration_paint::resolve_gradient;
pub use color::{
    Color, LinearRgba, Oklab, ParseColorError, PremultipliedOklab, linear_to_srgb, srgb_to_linear,
};
pub use color_ramp::{ColorRamp, ColorStop, EmptyColorRamp, GradientAlpha, GradientColorSpace};
pub use decoration::{BoxDecoration, Decoration, DecorationImage, FillAndBorder};
pub(crate) use gradient::valid_bounds;
pub use gradient::{Gradient, LinearGradient, RadialGradient, SweepGradient};
pub use hsl_hsv::{HslColor, HsvColor};
pub use logical::DecorationGeometry;
pub use mesh_gradient::{MeshGradient, MeshGradientError, MeshHandles, MeshPoint};
pub use opaque_color::{OpaqueColor, TranslucentColor};
pub use physical_model::{Elevation, MaterialType, PhysicalShape};
pub use resolved_border::ResolvedBorder;
pub use shadow::{BoxShadow, Shadow, ShadowQuality};
pub use sides::{BorderGeometry, BorderRadiusGeometry, Logical, Physical, Sides};
pub use table_border::TableBorder;
