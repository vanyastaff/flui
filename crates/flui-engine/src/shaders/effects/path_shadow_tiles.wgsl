// The mask of a path shadow from the tiles of its path (ADR-0428 §2), after
// `include/path_coverage.wgsl`: a texel holds the share of it the path covers. `path_shadow.wgsl`
// has the mask of triangles and the blur.

struct TileMaskUniforms {
    // `[xx, xy, yx, yy]`: texels of the mask a tile unit takes along x and then along y.
    linear: vec4<f32>,
    // The texel tile space starts at.
    origin: vec2<f32>,
    // 2 / the mask's extent in texels.
    ndc_scale: vec2<f32>,
}

@group(0) @binding(0) var<uniform> placed: TileMaskUniforms;
@group(1) @binding(0) var path_sheet: texture_2d<f32>;

struct TileVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) in_reach: vec2<f32>,
    @location(1) @interpolate(flat) half_box: vec2<f32>,
    // The corners of a tile differ only in the corner bits, which the fragment stage does not
    // read.
    @location(2) @interpolate(flat) pieces: vec2<u32>,
}

@vertex
fn vs_mask_tiles(
    @location(0) position: vec2<f32>,
    @location(4) pieces: vec2<u32>,
) -> TileVarying {
    let along = placed.linear;
    let texel = along.xy * position.x + along.zw * position.y + placed.origin;
    let ndc = texel * placed.ndc_scale - vec2<f32>(1.0);
    var out: TileVarying;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.in_reach = pathCornerInReach(pieces);
    out.half_box = pathHalfBox(along, pieces);
    out.pieces = pieces;
    return out;
}

@fragment
fn fs_mask_tiles(in: TileVarying) -> @location(0) vec4<f32> {
    return vec4<f32>(pathCoverage(in.in_reach, in.half_box, in.pieces));
}
