//! The record side of the painter: the command IR a frame is recorded into,
//! the batchers and instance types that fill it, the state stacks and clips
//! that stamp it, and the caches that let an unchanged chunk keep its IR.

pub(crate) mod backdrop_plan;
pub(crate) mod backdrop_share;
pub(crate) mod batches;
pub(crate) mod blur_plan;
pub(crate) mod budget;
pub(crate) mod cache;
pub(crate) mod card_window;
pub(crate) mod clip_chain;
pub(crate) mod clip_contour;
pub(crate) mod clip_geometry;
pub(crate) mod clip_slot;
pub(crate) mod clip_table;
pub(crate) mod command_ir;
pub(crate) mod compositor;
pub(crate) mod ctm;
pub(crate) mod effects;
pub(crate) mod fault;
pub(crate) mod filter_chain;
pub(crate) mod frame_text;
pub(crate) mod glyph_quad;
pub(crate) mod gpu_pages;
pub(crate) mod homography;
pub(crate) mod image_source;
pub(crate) mod ink;
pub(crate) mod instancing;
pub(crate) mod layer_place;
pub(crate) mod layer_share;
pub(crate) mod lens;
pub(crate) mod morph_plan;
pub(crate) mod opaque_place;
pub(crate) mod path_cache;
pub(crate) mod path_shape;
pub(crate) mod path_tiles;
pub(crate) mod pixel_shift;
pub(crate) mod plane_map;
pub(crate) mod ramps;
pub(crate) mod resample;
pub(crate) mod run_order;
pub(crate) mod spatial;
pub(crate) mod stage_geometry;
pub(crate) mod state_stack;
mod tallied_map;
mod tessellator;
pub(crate) mod texel_read;
pub(crate) mod vertex;
