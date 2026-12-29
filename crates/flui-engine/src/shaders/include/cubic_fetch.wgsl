// The Mitchell cubic of `cubic.wgsl` read by a sampler, three fetches along an axis for its
// four taps. Shared by the image draws (`texture_sampled.wgsl`) and the read of a tiled image
// (`include/tiled_read.wgsl`), before which the assemblies in `shaders.rs` put this file.

/// Where three fetches along an axis read the four taps of a cubic, in texels of the
/// level: `cell` is the index of the texel whose centre is at or before the sample. The two
/// middle weights are positive, so one fetch between the two texels, nearer the
/// heavier, weighs both; the outer ones are negative and are fetched at their centres.
fn cubic_places(cell: f32, weights: vec4<f32>) -> vec3<f32> {
    return cell + vec3<f32>(-0.5, 0.5 + weights.z / (weights.y + weights.z), 2.5);
}

/// The weights of the fetches at [`cubic_places`].
fn cubic_fetch_weights(weights: vec4<f32>) -> vec3<f32> {
    return vec3<f32>(weights.x, weights.y + weights.z, weights.w);
}
