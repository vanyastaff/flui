//! GPU passes that read a layer's offscreen texture and write a filtered one:
//! blur, color matrix, gamma, color LUT, blend mode, morphology, affine
//! resample, the image-source filter, the advanced blend composite, their
//! shared fullscreen pipeline and pass-encoding primitives, and the encoding
//! of one step of a filter chain.

pub(crate) mod advanced_blend;
pub(crate) mod blur;
pub(crate) mod chain;
pub(crate) mod color_chain;
pub(crate) mod color_matrix;
pub(crate) mod gamma;
pub(crate) mod image_source;
pub(crate) mod lut;
pub(crate) mod mode;
pub(crate) mod morphology;
pub(crate) mod pass;
pub(crate) mod program;
pub(crate) mod resample;
