// path_shadow.wgsl
//
// A path's drop shadow as three passes over one tile (`replay/path_shadow.rs`):
// `vs_mask`/`fs_mask` rasterize the silhouette's triangles into an `R8Unorm`
// coverage mask, and `vs_fullscreen`/`fs_blur` run one axis of a normalized
// Gaussian over it, into another `R8Unorm` tile or into the premultiplied
// white tile the composite tints. `fs_blur` reads with `textureLoad`, so a
// texel past the tile reads as zero and no derivative is taken.

struct MaskUniforms {
    // Device-pixel position of the tile's top-left corner.
    origin: vec2<f32>,
    // 2 / the tile's extent in device pixels.
    ndc_scale: vec2<f32>,
}

struct BlurUniforms {
    // Texel step between taps: (1, 0) across a row, (0, 1) down a column.
    step: vec2<i32>,
    // Taps on each side of the centre texel.
    radius: i32,
    // 1 / (2 sigma^2), sigma in texels of the tile.
    inv_two_sigma_sq: f32,
    // 0 = Normal, 1 = Solid, 2 = Outer, 3 = Inner (BlurStyle).
    blur_style: u32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> blur: BlurUniforms;
@group(0) @binding(1) var source: texture_2d<f32>;
@group(0) @binding(2) var<uniform> mask: MaskUniforms;
@group(0) @binding(3) var original_mask: texture_2d<f32>;

@vertex
fn vs_mask(@location(0) position: vec2<f32>) -> @builtin(position) vec4<f32> {
    let ndc = (position - mask.origin) * mask.ndc_scale - vec2<f32>(1.0);
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

// One triangle that covers the whole target.
@vertex
fn vs_fullscreen(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let x = f32((index << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(index & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

@fragment
fn fs_blur(@builtin(position) fragment: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(source));
    let centre = vec2<i32>(floor(fragment.xy));
    var sum = 0.0;
    var total = 0.0;
    for (var tap = -blur.radius; tap <= blur.radius; tap++) {
        let weight = exp(-f32(tap * tap) * blur.inv_two_sigma_sq);
        total += weight;
        let at = centre + blur.step * tap;
        if (all(at >= vec2<i32>(0)) && all(at < size)) {
            sum += weight * textureLoad(source, at, 0).r;
        }
    }
    let blurred = sum / total;
    var alpha = blurred;
    if (blur.blur_style != 0u) {
        let shape = textureLoad(original_mask, centre, 0).r;
        if (blur.blur_style == 1u) {
            alpha = shape + blurred * (1.0 - shape);
        } else if (blur.blur_style == 2u) {
            alpha = blurred * (1.0 - shape);
        } else {
            alpha = blurred * shape;
        }
    }
    return vec4<f32>(alpha);
}
