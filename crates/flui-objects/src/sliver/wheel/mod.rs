//! The list wheel's sliver: lazily built items of one extent around a cylinder, the centre one
//! under a magnifier (ADR-0544 §2).

mod geometry;
mod parameters;
mod render;

pub use geometry::{WheelGeometry, WheelPose};
pub use parameters::{
    WheelDiameterRatio, WheelItemExtent, WheelMagnification, WheelOffAxisFraction, WheelOpacity,
    WheelParameterError, WheelPerspective, WheelShape, WheelSqueeze,
};
pub use render::{RenderSliverWheel, WheelConfig};
