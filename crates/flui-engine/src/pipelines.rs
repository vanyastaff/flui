//! What the pipelines of each kind of draw are made from: the shape's per
//! blend mode, geometry and sample count, the runs', the gradients', the
//! textures', an application's programs' with the table of the registered
//! ones, and the driver's pipeline cache kept between runs. The set a painter
//! finds them through is `replay`'s, the device's table `device`'s, and the
//! threads that build ahead `gpu_context`'s.

pub(crate) mod effects;
pub(crate) mod external_yuv;
pub(crate) mod fragment_program;
pub(crate) mod registered;
pub(crate) mod runs;
pub(crate) mod samplers;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod store;
pub(crate) mod textures;
pub(crate) mod unit_quad;
pub(crate) mod variants;
