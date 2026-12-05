//! Unit and GPU readback test suites for `flui-engine`.

pub(crate) mod blend_oracle;
#[cfg(feature = "testing")]
pub(crate) mod readback_dump;
pub(crate) mod superellipse;
pub(crate) mod support;

mod clip_layer_readback;
mod coverage_blend_readback;
mod damage_readback;
mod gradient_blend_readback;
mod layer_blend;
mod layer_effect;
mod paragraph_readback;
mod version_readback;

#[cfg(feature = "testing")]
mod aa_oracle;
#[cfg(feature = "testing")]
mod blur_filter;
#[cfg(feature = "testing")]
mod color_matrix_filter;
#[cfg(feature = "testing")]
mod compositing_readback;
#[cfg(feature = "testing")]
mod morphology_filter;
#[cfg(feature = "testing")]
mod p1_shaders_and_luts;
#[cfg(feature = "testing")]
mod p1_textures_and_hdr;
#[cfg(feature = "testing")]
mod p2_spatial_3d;
