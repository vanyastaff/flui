// The number of each blend mode `fragment_weighted.wgsl` weighs: `blend_mode_number` of the mode
// (`shaders/blend_mode.rs`). A shader with `blend_math.wgsl` in it declares them already.

const BLEND_CLEAR: u32 = 0u;
const BLEND_SRC: u32 = 1u;
const BLEND_DST: u32 = 2u;
const BLEND_DST_OVER: u32 = 4u;
const BLEND_SRC_IN: u32 = 5u;
const BLEND_DST_IN: u32 = 6u;
const BLEND_SRC_OUT: u32 = 7u;
const BLEND_DST_OUT: u32 = 8u;
const BLEND_DST_ATOP: u32 = 10u;
const BLEND_XOR: u32 = 11u;
const BLEND_MODULATE: u32 = 13u;
const BLEND_MULTIPLY: u32 = 24u;
