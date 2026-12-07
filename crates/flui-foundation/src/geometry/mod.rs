//! Geometry values for FLUI: points, offsets, sizes, rectangles, insets, radii and matrices.
//!
//! A logical length is a plain `f64`: `10.0` is ten logical pixels. The types are generic
//! only over their scalar, which defaults to `f64`; `i32` instantiations are the device-pixel
//! grid ([`DevicePoint`], [`DeviceSize`], [`DeviceRect`]). There are no unit wrappers
//! (ADR-0098): the scalar type itself keeps logical and device values apart.
//!
//! | Type | Meaning |
//! |------|---------|
//! | [`Point`] | a position |
//! | [`Offset`] | a displacement; `Point - Point = Offset` |
//! | [`Size`] | width and height |
//! | [`Rect`] | axis-aligned rectangle stored as `min`/`max` corners |
//! | [`Edges`] / [`EdgeInsets`] | per-side insets |
//! | [`RRect`] / [`Radius`] | rounded rectangle with elliptical corners |
//! | [`Matrix4`] | 4×4 transform (glam inside) |
//! | [`Angle`] | plane angle in radians; whole turns are kept |

// Math-crate idiom: single-letter coordinate names are the domain's vocabulary.
#![expect(
    clippy::many_single_char_names,
    reason = "single-letter coordinate names are the geometry domain's vocabulary"
)]
// The crate root re-enables all of `clippy::pedantic`; value types follow the workspace's
// relaxations instead: exact float comparison is how the tests pin results, and builder-style
// value methods are pure by construction.
#![expect(
    clippy::float_cmp,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::doc_markdown,
    clippy::similar_names,
    clippy::cast_possible_truncation,
    clippy::missing_errors_doc,
    reason = "the workspace-wide relaxations, restored under the crate root's `clippy::pedantic`"
)]
#![deny(missing_docs)]

pub mod angle;
pub mod axis;
pub mod axis_direction;
pub mod bounds;
pub mod circle;
pub mod corner;
pub mod corners;
pub mod edges;
/// Error types for geometry operations.
pub mod error;
pub mod keys;
pub mod lerp;
pub mod matrix4;
mod matrix4_decompose;
pub mod offset;
pub mod point;
pub mod rect;
pub mod relative_rect;
/// Quarter-turn rotations.
pub mod rotation;
pub mod rrect;
pub mod rsuperellipse;
pub mod size;
pub mod snap;
pub mod traits;
pub mod transform;
pub mod vector;
pub mod window_metrics;

/// The largest difference, in logical pixels, that layout treats as rounding
/// error rather than a real overflow or correction.
pub const PRECISION_ERROR_TOLERANCE: f64 = 1e-10;

/// Common imports.
pub mod prelude {
    pub use super::axis::Axis;
    pub use super::traits::{
        Along, CoordinateSpace, DeviceCoord, FloatUnit, GeometryOps, Half, IsZero, NumericUnit,
        Sign,
    };
    pub use super::{
        bounds::Bounds,
        circle::Circle,
        error::GeometryError,
        offset::Offset,
        point::{Point, point},
        rect::{Rect, rect},
        rrect::{RRect, Radius},
        size::{Size, size},
        vector::{Vec2, vec2},
    };
}

pub use angle::Angle;
pub use axis::Axis;
pub use axis_direction::AxisDirection;
pub use bounds::{Bounds, bounds};
pub use circle::Circle;
pub use corner::Corner;
pub use corners::{Corners, corners};
pub use edges::{Edges, edges};
pub use error::GeometryError;
/// `#[derive(Lerp)]`: a struct interpolates field by field, each field by its
/// own [`Lerp`], and `t` of exactly 0 or 1 returns a clone of that endpoint.
///
/// ```
/// use flui_foundation::geometry::{Lerp, Offset};
///
/// #[derive(Clone, Debug, PartialEq, Lerp)]
/// struct Shadow {
///     offset: Offset<f64>,
///     blur: f64,
/// }
///
/// let from = Shadow { offset: Offset::new(0.0, 0.0), blur: 0.0 };
/// let to = Shadow { offset: Offset::new(4.0, 8.0), blur: 2.0 };
/// assert_eq!(from.lerp_to(&to, 0.5), Shadow { offset: Offset::new(2.0, 4.0), blur: 1.0 });
/// ```
pub use flui_macros::Lerp;
pub use keys::{canonical_bits, canonical_bits_f64};
pub use lerp::{Lerp, MaybeLerp};
pub use matrix4::Matrix4;
pub use offset::Offset;
pub use point::{Point, point};
pub use rect::{Rect, rect};
pub use relative_rect::RelativeRect;
pub use rotation::QuarterTurns;
pub use rrect::{RRect, Radius};
pub use rsuperellipse::RSuperellipse;
pub use size::{Size, size};
pub use snap::{
    DevicePixelRatio, cover, cover_device, device_extent, device_rect_covering, device_size,
    resolve_stroke_width, snap, snap_device, snap_device_edges, snap_device_point, snap_edges,
    snap_point,
};
pub use traits::{
    Along, ApproxEq, CoordinateSpace, DeviceCoord, Double, FloatUnit, GeometryOps, Half, IsZero,
    NumericUnit, Sign,
};
pub use transform::Transform;
pub use vector::{Vec2, vec2};
pub use window_metrics::{WindowMetrics, WindowMetricsError};

/// A point on the device-pixel grid.
pub type DevicePoint = Point<i32>;

/// A size on the device-pixel grid.
pub type DeviceSize = Size<i32>;

/// A rectangle on the device-pixel grid.
pub type DeviceRect = Rect<i32>;

/// Padding and margin insets in logical pixels.
pub type EdgeInsets = Edges<f64>;
