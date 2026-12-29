// path_shadow.wgsl
//
// The drop shadows of paths as three passes over the tiles that lie side by side in a sheet
// (`replay/path_shadow.rs`): `vs_mask`/`fs_mask` rasterize the triangles of a silhouette no tiles
// draw (`path_shadow_tiles.wgsl`) into an `R8Unorm` coverage mask, and `vs_blur`/`fs_blur` run one
// line of a normalized Gaussian over each tile, into another `R8Unorm` sheet or into the
// premultiplied white one whose tiles a quad tints. `fs_blur` reads with `textureLoad`, so no
// derivative is taken, and a texel past the tile reads as zero, whatever lies there.

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var original_mask: texture_2d<f32>;

@vertex
fn vs_mask(
    // On the device.
    @location(0) position: vec2<f32>,
    // `MaskPlace`: the texels of the sheet a pixel takes along x and then along y, the texel the
    // device starts at, and 2 / the sheet's extent in texels.
    @location(5) linear: vec4<f32>,
    @location(6) origin: vec2<f32>,
    @location(7) ndc_scale: vec2<f32>,
) -> @builtin(position) vec4<f32> {
    let texel = linear.xy * position.x + linear.zw * position.y + origin;
    let ndc = texel * ndc_scale - vec2<f32>(1.0);
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@fragment
fn fs_mask() -> @location(0) vec4<f32> {
    return vec4<f32>(1.0);
}

struct BlurVarying {
    @builtin(position) position: vec4<f32>,
    // The first texel of the tile and its extent.
    @location(0) @interpolate(flat) tile: vec4<i32>,
    // From one tap to the next: a whole texel along one axis, at most as much along the other.
    @location(1) @interpolate(flat) tap_step: vec2<f32>,
    // Taps on each side of the centre texel.
    @location(2) @interpolate(flat) radius: i32,
    // 0 = Normal, 1 = Solid, 2 = Outer, 3 = Inner (BlurStyle).
    @location(3) @interpolate(flat) blur_style: i32,
    // 1 / (2 sigma^2), sigma in texels of the tile.
    @location(4) @interpolate(flat) inv_two_sigma_sq: f32,
}

// The two triangles of a tile.
@vertex
fn vs_blur(
    @builtin(vertex_index) index: u32,
    @location(0) tile: vec4<i32>,
    @location(1) tap_step: vec2<f32>,
    @location(2) radius_and_style: vec2<i32>,
    @location(3) inv_two_sigma_sq: f32,
) -> BlurVarying {
    let corner = vec2<i32>(vec2<u32>(0x32u >> index, 0x2cu >> index) & vec2<u32>(1u));
    let texel = vec2<f32>(tile.xy + corner * tile.zw);
    let ndc = texel * (2.0 / vec2<f32>(textureDimensions(source))) - vec2<f32>(1.0);
    var out: BlurVarying;
    out.position = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.tile = tile;
    out.tap_step = tap_step;
    out.radius = radius_and_style.x;
    out.blur_style = radius_and_style.y;
    out.inv_two_sigma_sq = inv_two_sigma_sq;
    return out;
}

// The coverage of texel `at`, zero outside `tile`.
fn coverageOf(at: vec2<i32>, tile: vec4<i32>) -> f32 {
    if (any(at < tile.xy) || any(at >= tile.xy + tile.zw)) {
        return 0.0;
    }
    return textureLoad(source, at, 0).r;
}

// The coverage at `place`, which lies on a texel along one axis and may lie between two along
// the other.
fn coverageAt(place: vec2<f32>, tile: vec4<i32>) -> f32 {
    let before = floor(place);
    let past = place - before;
    let near = coverageOf(vec2<i32>(before), tile);
    if (all(past == vec2<f32>(0.0))) {
        return near;
    }
    return mix(near, coverageOf(vec2<i32>(ceil(place)), tile), max(past.x, past.y));
}

@fragment
fn fs_blur(in: BlurVarying) -> @location(0) vec4<f32> {
    let centre = floor(in.position.xy);
    var sum = 0.0;
    var total = 0.0;
    for (var tap = -in.radius; tap <= in.radius; tap++) {
        let weight = exp(-f32(tap * tap) * in.inv_two_sigma_sq);
        total += weight;
        sum += weight * coverageAt(centre + in.tap_step * f32(tap), in.tile);
    }
    let blurred = sum / total;
    var alpha = blurred;
    if (in.blur_style != 0) {
        let shape = textureLoad(original_mask, vec2<i32>(centre), 0).r;
        if (in.blur_style == 1) {
            alpha = shape + blurred * (1.0 - shape);
        } else if (in.blur_style == 2) {
            alpha = blurred * (1.0 - shape);
        } else {
            alpha = blurred * shape;
        }
    }
    return vec4<f32>(alpha);
}
