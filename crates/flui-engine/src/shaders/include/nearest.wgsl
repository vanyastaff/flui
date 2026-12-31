// The texel a place falls in, for an image and a tiled one under `FilterQuality::None`. The nearest filter of a layer
// (`effects/resample.wgsl`) breaks the tie the same way, at places nothing interpolates.

/// How far before the line between two texels a place counts as past it, in texels: 1/128. A picture moved by
/// half a pixel, or drawn at half its size, has the middle of every pixel on such a line, and there cards differ:
/// in the last bits of what they interpolate, and by the 1/256 of a pixel they round the corners of a quad to.
const NEAREST_PAST_LINE: f32 = 0.0078125;

fn nearestTexelAt(place: vec2<f32>) -> vec2<f32> {
    return floor(place + vec2<f32>(NEAREST_PAST_LINE));
}
