// A level of an image interpolated by the sampler, over texels that are
// premultiplied or opaque (ADR-0501 §3).
//
// Each level is fetched at its own clamp, half a texel inside the texels the
// draw may read of it, so a crop, a sprite or a slot of an atlas page takes
// nothing from its neighbours at any level.
//
// Needs `cubic.wgsl` beside it.

fn read_level(in: VertexOutput, uv: vec2<f32>, clamps: vec4<f32>, level: i32) -> vec4<f32> {
    let at = clamp(uv, clamps.xy, clamps.zw);
    return textureSampleLevel(texture_view, texture_sampler, at, f32(level));
}

// The Mitchell cubic of level zero in nine fetches for its sixteen texels: along
// each axis the two middle weights are positive, so one fetch between the two
// texels, nearer the heavier, weighs both. The outer ones are negative and are
// fetched at their centres.
fn read_cubic(in: VertexOutput, uv: vec2<f32>) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(texture_view, 0));
    let position = uv * size - vec2<f32>(0.5);
    let cell = floor(position);
    let t = position - cell;
    let wx = mitchell_weights(t.x, MITCHELL_B, MITCHELL_C);
    let wy = mitchell_weights(t.y, MITCHELL_B, MITCHELL_C);
    let middle = vec2<f32>(wx.y + wx.z, wy.y + wy.z);
    let weight_x = vec3<f32>(wx.x, middle.x, wx.w);
    let weight_y = vec3<f32>(wy.x, middle.y, wy.w);
    let at_x = (cell.x + vec3<f32>(-0.5, 0.5 + wx.z / middle.x, 2.5)) / size.x;
    let at_y = (cell.y + vec3<f32>(-0.5, 0.5 + wy.z / middle.y, 2.5)) / size.y;
    var sum = vec4<f32>(0.0);
    var span = unit_span();
    for (var row = 0; row < 3; row = row + 1) {
        for (var column = 0; column < 3; column = column + 1) {
            let texel = read_level(in, vec2<f32>(at_x[column], at_y[row]), in.near, 0);
            sum = sum + texel * (weight_x[column] * weight_y[row]);
            span = span_with(span, texel);
        }
    }
    return clamp_to_span(sum, span);
}
