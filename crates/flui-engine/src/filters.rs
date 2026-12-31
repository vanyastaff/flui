//! GPU passes that read the input of an image filter or a copy of a backdrop and write a filtered one:
//! blur, a matrix of colours, color LUT, morphology, affine
//! resample, the image-source filter, their
//! shared fullscreen pipeline and pass-encoding primitives, and the encoding
//! of one step of a filter chain.

pub(crate) mod blur;
pub(crate) mod color_matrix;
pub(crate) mod lut;
pub(crate) mod morphology;
pub(crate) mod pass;
pub(crate) mod pass_set;
pub(crate) mod program;
pub(crate) mod resample;
pub(crate) mod sheet;
