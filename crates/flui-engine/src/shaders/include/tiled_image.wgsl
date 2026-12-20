// Shared tiled-image addressing and sampling for `image_shader.wgsl` and
// `fragment_program_host.wgsl` (`flui_image`, ADR-0467 §1).
// Requires `cubic.wgsl` before it in the assembly.

fn tileCoord(t: f32, mode: u32) -> f32 {
    if (mode == 1u) {
        return t - floor(t);
    }
    if (mode == 2u) {
        let m = t - 2.0 * floor(t * 0.5);
        return 1.0 - abs(m - 1.0);
    }
    return clamp(t, 0.0, 1.0);
}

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

// Maps normalised `raw_uv` through `tile_x`/`tile_y` into `atlas_uv`, returning
// `vec3(final_u, final_v, decal_mask)`.
fn tiledAtlasUv(
    raw_uv: vec2<f32>,
    img_size: vec2<f32>,
    atlas_uv: vec4<f32>,
    tile_x: u32,
    tile_y: u32,
    is_standalone: bool,
) -> vec3<f32> {
    var decal_mask: f32 = 1.0;
    if (tile_x == 3u && (raw_uv.x < 0.0 || raw_uv.x > 1.0)) {
        decal_mask = 0.0;
    }
    if (tile_y == 3u && (raw_uv.y < 0.0 || raw_uv.y > 1.0)) {
        decal_mask = 0.0;
    }
    let tiled_uv = vec2<f32>(
        tileCoord(raw_uv.x, tile_x),
        tileCoord(raw_uv.y, tile_y),
    );
    // Sub-rect atlas entries clamp half a texel inside the tile to prevent neighbour bleed;
    // standalone textures skip half-texel clamping along Repeat axes.
    let half_texel = vec2<f32>(0.5) / img_size;
    let clamp_lo = select(
        half_texel,
        vec2<f32>(0.0),
        vec2<bool>(is_standalone && tile_x == 1u, is_standalone && tile_y == 1u),
    );
    let clamp_hi = vec2<f32>(1.0) - clamp_lo;
    let mapped_uv = clamp(tiled_uv, clamp_lo, clamp_hi);
    let final_uv = mix(atlas_uv.xy, atlas_uv.zw, mapped_uv);
    return vec3<f32>(final_uv, decal_mask);
}

// 4x4 Mitchell bicubic read at level zero for a straight-RGBA tiled texture slot.
fn bicubicSampleTexture(
    tex: texture_2d<f32>,
    img_px: vec2<f32>,
    img_size: vec2<f32>,
    atlas_uv: vec4<f32>,
    tile_x: u32,
    tile_y: u32,
) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(tex, 0));
    let origin = vec2<i32>(round(atlas_uv.xy * tex_size));
    let size = vec2<i32>(img_size);
    let position = img_px - vec2<f32>(0.5);
    let cell = floor(position);
    let base = vec2<i32>(cell);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    var sum = vec4<f32>(0.0);
    for (var j = 0; j < 4; j = j + 1) {
        let ty = tileTexel(base.y + j - 1, size.y, tile_y);
        var row = vec4<f32>(0.0);
        for (var i = 0; i < 4; i = i + 1) {
            let tx = tileTexel(base.x + i - 1, size.x, tile_x);
            if (tx >= 0 && ty >= 0) {
                let coord = origin + vec2<i32>(tx, ty);
                let texel = textureLoad(tex, coord, 0);
                row = row + vec4<f32>(texel.rgb * texel.a, texel.a) * wx[i];
            }
        }
        sum = sum + row * wy[j];
    }
    let premultiplied = clamp_premultiplied(sum);
    if (premultiplied.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(premultiplied.rgb / premultiplied.a, premultiplied.a);
}

// Premultiplied 2x2 bilinear read at level zero for a straight-RGBA tiled
// texture slot, matching `image_shader.wgsl`'s `bilinearImage` across atlas
// seams and every `TileMode`.
fn bilinearSampleTexture(
    tex: texture_2d<f32>,
    img_px: vec2<f32>,
    img_size: vec2<f32>,
    atlas_uv: vec4<f32>,
    tile_x: u32,
    tile_y: u32,
) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(tex, 0));
    let origin = vec2<i32>(round(atlas_uv.xy * tex_size));
    let size = max(vec2<i32>(img_size), vec2<i32>(1));
    let position = img_px - vec2<f32>(0.5);
    let cell = floor(position);
    let base = vec2<i32>(cell);
    let weight = position - cell;
    var rows = array<vec4<f32>, 2>(vec4<f32>(0.0), vec4<f32>(0.0));
    for (var j = 0; j < 2; j = j + 1) {
        let ty = tileTexel(base.y + j, size.y, tile_y);
        var taps = array<vec4<f32>, 2>(vec4<f32>(0.0), vec4<f32>(0.0));
        if (ty >= 0) {
            for (var i = 0; i < 2; i = i + 1) {
                let tx = tileTexel(base.x + i, size.x, tile_x);
                if (tx >= 0) {
                    let coord = origin + vec2<i32>(tx, ty);
                    let texel = textureLoad(tex, coord, 0);
                    taps[i] = vec4<f32>(texel.rgb * texel.a, texel.a);
                }
            }
        }
        rows[j] = mix(taps[0], taps[1], weight.x);
    }
    let pm = mix(rows[0], rows[1], weight.y);
    if (pm.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(pm.rgb / pm.a, pm.a);
}

// Explicit-LOD tiled texture sample, legal in non-uniform control flow.
fn sampleTiledTextureLevel(
    tex: texture_2d<f32>,
    samp: sampler,
    raw_uv: vec2<f32>,
    atlas_uv: vec4<f32>,
    tile_x: u32,
    tile_y: u32,
    is_standalone: bool,
    use_bicubic: bool,
    use_nearest: bool,
) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(tex, 0));
    let img_size = max(round((atlas_uv.zw - atlas_uv.xy) * tex_size), vec2<f32>(1.0));
    let mapped = tiledAtlasUv(raw_uv, img_size, atlas_uv, tile_x, tile_y, is_standalone);
    if (mapped.z <= 0.0) {
        return vec4<f32>(0.0);
    }
    if (use_nearest) {
        return textureSampleLevel(tex, samp, mapped.xy, 0.0);
    }
    if (use_bicubic) {
        return bicubicSampleTexture(tex, raw_uv * img_size, img_size, atlas_uv, tile_x, tile_y);
    }
    return bilinearSampleTexture(tex, raw_uv * img_size, img_size, atlas_uv, tile_x, tile_y);
}
