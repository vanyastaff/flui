// Draws the tiles of a clip mask, worked out ahead of it
// (`replay::clip_mask::tiles`): a rectangle, and the coverage of its pixels.

struct Tile {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) coverage: vec4<u32>,
};

@vertex fn vs_main(
    @builtin(vertex_index) index: u32,
    @location(0) ends: vec4<f32>,
    @location(1) coverage: vec4<u32>,
) -> Tile {
    let right = (index & 1u) != 0u;
    let bottom = (index & 2u) != 0u;
    let corner = vec2<f32>(select(ends.x, ends.z, right), select(ends.y, ends.w, bottom));
    return Tile(vec4<f32>(corner, 0.0, 1.0), coverage);
}

@fragment fn fs_main(tile: Tile) -> @location(0) f32 {
    // A tile starts at a multiple of 4 pixels, so a pixel's place in it is what
    // its position leaves of one. A wide tile holds one coverage throughout.
    let at = vec2<u32>(tile.position.xy) & vec2<u32>(3u);
    return f32((tile.coverage[at.y] >> (at.x * 8u)) & 255u) / 255.0;
}
