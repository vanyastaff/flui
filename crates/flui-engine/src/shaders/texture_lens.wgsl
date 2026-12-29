// A pane of glass that bends what lies behind it (ADR-0576): the filtered backdrop, read further
// inside the pane near its edge, with the light its rim returns.
//
// An instance of `texture_instanced.wgsl` that shows a pane holds its lens in what an image has its
// tint and the second level of its texels in (`record::lens::PaneLens`).

// The widths of the bevel and of the light on it, how much further inside the edge reads, all in
// device pixels.
struct Lens {
    bevel: f32,
    depth: f32,
    dispersion: f32,
    light: vec2<f32>,
    strength: f32,
    light_width: f32,
}

fn lensOf(in: VertexOutput) -> Lens {
    return Lens(in.tint.x, in.tint.y, in.tint.z, in.far.xy, in.far.z, in.far.w);
}

// Where a pixel stands in the pane: how far inside its edge, and the unit normal of the edge there,
// away from the pane, both in pixels of the screen.
struct Rim {
    inside: f32,
    outward: vec2<f32>,
}

// The norm that is 1 on the curve of a corner of these `radii`, at the point `past` the centre of its
// radius box towards the corner, and the gradient of that norm.
fn cornerNorm(past: vec2<f32>, radii: vec2<f32>, superellipse: bool) -> vec3<f32> {
    let u = past / radii;
    let square = u * u;
    let norm_squared = max(select(square.x + square.y, length(square), superellipse), 1e-20);
    let flat = select(vec2<f32>(1.0), square / norm_squared, superellipse);
    let norm = sqrt(norm_squared);
    return vec3<f32>(norm, u * flat / (norm * radii));
}

// `gradient`, over the axes of the shape, over those of the screen.
fn onScreen(shape: ClipShape, gradient: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(dot(gradient, shape.axes.xy), dot(gradient, shape.axes.zw));
}

// The corner of a pane a point belongs to.
struct PaneCorner {
    // How far the point lies inside the two sides of it.
    within: vec2<f32>,
    radii: vec2<f32>,
    // Whether it is the last one along each axis.
    after: vec2<bool>,
}

// No corner of a pane is longer than half of a side (`record::lens`), so the corner a point belongs to is
// that of the sides it is nearer to.
fn cornerOf(shape: ClipShape, position: vec2<f32>) -> PaneCorner {
    let at = shape.axes.xy * position.x + shape.axes.zw * position.y;
    let within_first = at - shape.first;
    let within_last = shape.last - at;
    let after = within_last < within_first;
    let across_x = select(shape.radii_x.xw, shape.radii_x.yz, after.x);
    let across_y = select(shape.radii_y.xw, shape.radii_y.yz, after.x);
    let radii = select(vec2<f32>(across_x.x, across_y.x), vec2<f32>(across_x.y, across_y.y), after.y);
    return PaneCorner(min(within_first, within_last), radii, after);
}

fn insideOf(shape: ClipShape, corner: PaneCorner) -> f32 {
    let within = corner.within;
    let past = corner.radii - within;
    let along_sides = min(within.x, within.y);
    // Either radius may be below what a number of the shader holds.
    if (all(corner.radii > vec2<f32>(0.0)) && all(past > vec2<f32>(0.0))) {
        let superellipse = (shape.kind & CLIP_SUPERELLIPSE) != 0u;
        let norm = cornerNorm(past, corner.radii, superellipse);
        // By the slope at the point itself, which on a corner longer than wide would tell more than a
        // side leaves, and break off where the corner ends.
        let estimate = (1.0 - norm.x) / max(length(onScreen(shape, norm.yz)), 1e-20);
        return min(estimate, along_sides);
    }
    return along_sides;
}

// The way out of the pane from a point of a rim `rim_width` wide. The normals of the shape itself break
// along the lines from its corners that no side is nearer to. Those of a shape whose corners are as
// round as the rim is wide do not, and the two agree along the sides.
fn outwardOf(shape: ClipShape, corner: PaneCorner, rim_width: f32) -> vec2<f32> {
    let superellipse = (shape.kind & CLIP_SUPERELLIPSE) != 0u;
    let half_size = 0.5 * (shape.last - shape.first);
    let wide = min(max(corner.radii, vec2<f32>(rim_width)), half_size);
    let turned = max(wide - corner.within, vec2<f32>(0.0));
    let slope = cornerNorm(turned, wide, superellipse).yz;
    let outward = onScreen(shape, select(-slope, slope, corner.after));
    return outward / max(length(outward), 1e-20);
}

// How much further inside a point reads that lies `inside` the edge: the bevel is a quarter of a
// circle, steep at the edge and level where the flat of the pane begins.
fn bendAt(lens: Lens, inside: f32) -> f32 {
    let t = saturate(inside / lens.bevel);
    return lens.depth * (1.0 - sqrt(t * (2.0 - t)));
}

// The reads of a bent pixel, enough for each to be of a pixel of the backdrop where the rim
// squeezes it most.
const LENS_READS: i32 = 8;

fn backdropAt(in: VertexOutput, uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(texture_view, texture_sampler, clamp(uv, in.near.xy, in.near.zw), 0.0);
}

// The backdrop as the lens bends it. A pixel is the mean of the stretch its own width shows; that of
// red begins nearer to the pixel and that of blue further, and the reads are shared by all three.
fn bentBackdrop(in: VertexOutput, lens: Lens, rim: Rim, across: vec2<f32>, down: vec2<f32>) -> vec4<f32> {
    let inside = max(rim.inside, 0.0);
    let bend = bendAt(lens, inside);
    let nearer = max(inside - 0.5, 0.0);
    let further = inside + 0.5;
    let stretch = abs(1.0 + (bendAt(lens, further) - bendAt(lens, nearer)) / (further - nearer));
    let middles = bend * (1.0 + lens.dispersion * vec3<f32>(-1.0, 0.0, 1.0));
    let first = middles.x - 0.5 * stretch;
    let span = middles.z + 0.5 * stretch - first;
    let inward = -(across * rim.outward.x + down * rim.outward.y);
    // One read answers where the colours lie together within a pixel.
    if (span <= 1.0 && middles.z - middles.x < 0.1) {
        return backdropAt(in, in.uv + inward * bend);
    }
    let step = span / f32(LENS_READS);
    let half_width = 0.5 * max(stretch, step);
    var color = vec4<f32>(0.0);
    var weights = vec4<f32>(0.0);
    for (var read = 0; read < LENS_READS; read = read + 1) {
        let begins = first + f32(read) * step;
        let overlap = max(
            min(middles + half_width, vec3<f32>(begins + step)) - max(middles - half_width, vec3<f32>(begins)),
            vec3<f32>(0.0),
        );
        let weight = vec4<f32>(overlap, overlap.y);
        color = color + weight * backdropAt(in, in.uv + inward * (begins + 0.5 * step));
        weights = weights + weight;
    }
    return color / weights;
}

// The share of white the rim returns: the most where it faces the light, less where the light
// leaves the glass across from it.
fn rimLight(lens: Lens, rim: Rim) -> f32 {
    let facing = dot(rim.outward, lens.light);
    let returned = select(0.45, 1.0, facing > 0.0) * facing * facing;
    return lens.strength * returned * (1.0 - smoothstep(0.0, lens.light_width, rim.inside));
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    // wgsl-uniformity: the derivatives are taken before the clip may discard the pixel.
    let across = dpdx(in.uv);
    let down = dpdy(in.uv);
    let lens = lensOf(in);
    let shape = clip_table.entries[min(u32(in.tint.w), CLIP_ENTRIES - 1u)];
    let corner = cornerOf(shape, in.world_pos);
    let rim = Rim(insideOf(shape, corner), outwardOf(shape, corner, lens.bevel));
    let color = bentBackdrop(in, lens, rim, across, down);
    // The light may lie over a wider rim than the bevel, whose bend it leaves as it is.
    let lit_width = max(lens.bevel, lens.light_width);
    let light = rimLight(lens, Rim(rim.inside, outwardOf(shape, corner, lit_width)));
    return (color * (1.0 - light) + vec4<f32>(light)) * imageCoverage(in, in.position.xy);
}
