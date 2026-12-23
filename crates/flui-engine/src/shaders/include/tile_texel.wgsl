// Which texel a tile mode names, for the shaders that load texels: a fragment
// program's slots (`include/tiled_image.wgsl`) and the straight texels of an
// image shader (`image_shader.wgsl`).

// The texel of a tap at `index` along an axis of `size` texels under the tile
// mode `mode` (`0` clamp, `1` repeat, `2` mirror, `3` decal), or `-1` for a
// decal tap outside the image, which reads transparent.
fn tileTexel(index: i32, size: i32, mode: u32) -> i32 {
    if (mode == 1u) {
        return ((index % size) + size) % size;
    }
    if (mode == 2u) {
        let period = 2 * size;
        let m = ((index % period) + period) % period;
        return select(m, period - 1 - m, m >= size);
    }
    if (mode == 3u) {
        return select(index, -1, index < 0 || index >= size);
    }
    return clamp(index, 0, size - 1);
}
