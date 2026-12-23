// A level of an image weighed texel by texel, for a texture the sampler may not
// interpolate (ADR-0501 §3): its colour is straight, so a transparent texel would
// lend its own to its neighbours. Each texel is premultiplied before it is weighed.
//
// Four texels are read without a loop: one whose bound the instance gives, over
// weights indexed by its counter, took a UHD 770 twice as long.
//
// Needs `cubic.wgsl` and `include/cubic_fetch.wgsl` beside it.

// The texels between the first and the last one's centre in `clamps`, of a level of
// `size` texels.
struct Window {
    first: vec2<i32>,
    last: vec2<i32>,
}

fn window_of(clamps: vec4<f32>, size: vec2<f32>) -> Window {
    // Half a texel past the index.
    return Window(vec2<i32>(clamps.xy * size), vec2<i32>(clamps.zw * size));
}

fn premultiplied_texel(texel: vec2<i32>, window: Window, level: i32) -> vec4<f32> {
    let straight = textureLoad(texture_view, clamp(texel, window.first, window.last), level);
    return vec4<f32>(straight.rgb * straight.a, straight.a);
}

fn read_level(in: VertexOutput, uv: vec2<f32>, clamps: vec4<f32>, level: i32) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(texture_view, level));
    let window = window_of(clamps, size);
    if (read_kernel(in.read) == KERNEL_NEAREST) {
        return premultiplied_texel(vec2<i32>(floor(uv * size)), window, level);
    }
    let position = uv * size - vec2<f32>(0.5);
    let cell = floor(position);
    let t = position - cell;
    let base = vec2<i32>(cell);
    let top = mix(
        premultiplied_texel(base, window, level),
        premultiplied_texel(base + vec2<i32>(1, 0), window, level),
        t.x,
    );
    let bottom = mix(
        premultiplied_texel(base + vec2<i32>(0, 1), window, level),
        premultiplied_texel(base + vec2<i32>(1, 1), window, level),
        t.x,
    );
    return mix(top, bottom, t.y);
}

// The Mitchell cubic of level zero, a row of four texels at a time.
fn read_cubic(in: VertexOutput, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(texture_view, 0));
    let window = window_of(in.near, size);
    let position = uv * size - vec2<f32>(0.5);
    let cell = floor(position);
    let t = position - cell;
    let base = vec2<i32>(cell);
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    var sum = vec4<f32>(0.0);
    var span = unit_span();
    for (var row = 0; row < 4; row = row + 1) {
        let start = base + vec2<i32>(-1, row - 1);
        let texels = array<vec4<f32>, 4>(
            premultiplied_texel(start, window, 0),
            premultiplied_texel(start + vec2<i32>(1, 0), window, 0),
            premultiplied_texel(start + vec2<i32>(2, 0), window, 0),
            premultiplied_texel(start + vec2<i32>(3, 0), window, 0),
        );
        let line = texels[0] * wx.x + texels[1] * wx.y + texels[2] * wx.z + texels[3] * wx.w;
        sum = sum + line * wy[row];
        span = span_with(span_with(span, texels[0]), texels[1]);
        span = span_with(span_with(span, texels[2]), texels[3]);
    }
    return clamp_to_span(sum, span);
}
