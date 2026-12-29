// Tiled-image addressing and sampling: `fragment_program_host.wgsl` reads its
// slots by it (`flui_image`, ADR-0467 §1).
// Requires `cubic.wgsl` before it in the assembly.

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
    var span = unit_span();
    for (var j = 0; j < 4; j = j + 1) {
        let ty = tileTexel(base.y + j - 1, size.y, tile_y);
        var row = vec4<f32>(0.0);
        for (var i = 0; i < 4; i = i + 1) {
            let tx = tileTexel(base.x + i - 1, size.x, tile_x);
            if (tx >= 0 && ty >= 0) {
                let coord = origin + vec2<i32>(tx, ty);
                let texel = textureLoad(tex, coord, 0);
                let premultiplied = vec4<f32>(texel.rgb * texel.a, texel.a);
                span = span_with(span, premultiplied);
                row = row + premultiplied * wx[i];
            }
        }
        sum = sum + row * wy[j];
    }
    let premultiplied = clamp_to_span(sum, span);
    if (premultiplied.a <= 0.0) {
        return vec4<f32>(0.0);
    }
    return vec4<f32>(premultiplied.rgb / premultiplied.a, premultiplied.a);
}

// Premultiplied 2x2 bilinear read at level zero for a straight-RGBA tiled
// texture slot: what `image_shader.wgsl` reads of a level, across atlas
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
    use_bicubic: bool,
    use_nearest: bool,
) -> vec4<f32> {
    let tex_size = vec2<f32>(textureDimensions(tex, 0));
    let img_size = max(round((atlas_uv.zw - atlas_uv.xy) * tex_size), vec2<f32>(1.0));
    if (use_nearest) {
        // The texel is tiled as a sampler's address mode tiles it: by its index, so a point
        // on the side between two texels is in the later one, in a mirrored tile too.
        let index = vec2<i32>(floor(raw_uv * img_size));
        let size = vec2<i32>(img_size);
        let texel = vec2<i32>(tileTexel(index.x, size.x, tile_x), tileTexel(index.y, size.y, tile_y));
        if (any(texel < vec2<i32>(0))) {
            return vec4<f32>(0.0);
        }
        let place = round(atlas_uv.xy * tex_size) + vec2<f32>(texel) + 0.5;
        return textureSampleLevel(tex, samp, place / tex_size, 0.0);
    }
    if (use_bicubic) {
        return bicubicSampleTexture(tex, raw_uv * img_size, img_size, atlas_uv, tile_x, tile_y);
    }
    return bilinearSampleTexture(tex, raw_uv * img_size, img_size, atlas_uv, tile_x, tile_y);
}
