import package::blend_math::blend_porter_duff_covered;

// `value.x` is `shaders::blend_mode_number` of a Porter-Duff mode; `value.yz`
// is the origin of the composited region in target texels.
struct Mode { value: vec4<u32>, };
override clamp_plus: bool = true;
@group(0) @binding(0) var paint: texture_2d<f32>;
@group(0) @binding(1) var coverage: texture_2d<f32>;
@group(0) @binding(2) var destination: texture_2d<f32>;
@group(0) @binding(3) var<uniform> mode: Mode;
@vertex fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u);
    let y = f32(index & 2u);
    return vec4<f32>(x*2.0-1.0, y*2.0-1.0, 0.0, 1.0);
}
@fragment fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let pixel = vec2<i32>(position.xy) - vec2<i32>(mode.value.yz);
    // P is coverage-weighted premultiplied paint; C is geometry independently
    // of paint alpha. Division would lose transparent-paint coverage.
    let p = textureLoad(paint, pixel, 0);
    let c = textureLoad(coverage, pixel, 0).r;
    let d = textureLoad(destination, pixel, 0);
    return blend_porter_duff_covered(mode.value.x, p, c, d, clamp_plus);
}
