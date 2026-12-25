//! Gradient and shadow descriptors consumed by the painter's
//! instanced-batch pipelines.
//!
//! Nothing here is public: a gradient reaches the engine as a `Shader` on a
//! `Paint` and a shadow as `DrawOp::Shadow` or `DrawOp::BoxShadow`; the batches build these payloads
//! from those.

pub(crate) mod gradient;
pub(crate) mod gradient_header;
pub(crate) mod shadow;

pub(crate) use gradient::GradientStop;
pub(crate) use gradient::{LinearGradientInstance, RadialGradientInstance, SweepGradientInstance};
pub(crate) use shadow::ShadowInstance;
pub(crate) use shadow::ShadowParams;
