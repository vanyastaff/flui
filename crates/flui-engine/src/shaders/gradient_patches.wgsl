// A gradient over a grid of coloured points (ADR-0571): the vertex stage reads the points out of the
// stops of the frame and places the vertices of each patch, so a draw carries no vertices at all.
//
// Prepended with `include/clip.wgsl` and what it reads, the gradient's stops at group 1 and
// `include/coverage_premultiplied.wgsl`, and followed by the entry points of
// `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`.
struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct GradientPatches {
    transform: vec4<f32>,
    // Where the origin of the points lands, the opacity, and `1.0` or `-1.0` as the sides of the
    // grid run around it, by rows, clockwise or not.
    placed: vec4<f32>,
    // The first texel of the points, the points in a row, the steps along the side of a patch and
    // how the colours are encoded, as `gradientEncoding` answers.
    grid: vec4<u32>,
    // The range every colour keeps in straight sRGB: `0.0..=1.0` and the points' own together.
    low: vec4<f32>,
    high: vec4<f32>,
    clip: ClipShape,
}

@group(2) @binding(0)
var<uniform> patches: GradientPatches;

// The texels of a point (`GridPoint`, `record/batches/mesh_gradients.rs`).
const POINT_TEXELS: u32 = 6u;

// How far inside a side no other side of its patch is: past half a pixel, where a side stops
// counting.
const FAR: f32 = 65536.0;

struct GridPoint {
    at: vec2<f32>,
    // The Bézier handles towards the neighbours, from the point. Where the grid has no neighbour:
    // how far the point is moved out, in device pixels.
    left: vec2<f32>,
    right: vec2<f32>,
    top: vec2<f32>,
    bottom: vec2<f32>,
    // How far the next point of the row and of the column stand.
    ways: vec2<f32>,
    color: vec4<f32>,
    // How the colour changes over a unit of the way along the row and along the column.
    across: vec4<f32>,
    down: vec4<f32>,
}

fn gridPoint(index: u32) -> GridPoint {
    let first = patches.grid.x + index * POINT_TEXELS;
    let place = gradientStopTexel(first);
    let sides = gradientStopTexel(first + 1u);
    let below = gradientStopTexel(first + 2u);
    return GridPoint(
        place.xy,
        place.zw,
        sides.xy,
        sides.zw,
        below.xy,
        below.zw,
        gradientStopTexel(first + 3u),
        gradientStopTexel(first + 4u),
        gradientStopTexel(first + 5u),
    );
}

// The weights at `t` of a cubic Bézier curve of the point at its start, of that point's handle, of
// the point at its end and of its handle; each is exactly nothing or one at an end, so two patches
// place the vertices of the side they share alike.
fn curveWeights(t: f32) -> vec4<f32> {
    let s = 1.0 - t;
    let near = 3.0 * s * s * t;
    let far = 3.0 * s * t * t;
    return vec4<f32>(s * s * s + near, near, t * t * t + far, far);
}

// How `curveWeights` changes at `t`.
fn curveSlopes(t: f32) -> vec4<f32> {
    let s = 1.0 - t;
    let near = 3.0 * s * (s - 2.0 * t);
    let far = 3.0 * t * (2.0 * s - t);
    return vec4<f32>(-6.0 * s * t, near, 6.0 * s * t, far);
}

// A patch in device pixels: its corners, by rows, and the handles that lie on its sides.
struct Patch {
    corner: array<vec2<f32>, 4>,
    across: array<vec2<f32>, 4>,
    down: array<vec2<f32>, 4>,
}

// The bicubic patch with no twist at its corners, at the weights `u` across and `v` down.
fn patchPlace(cut: Patch, u: vec4<f32>, v: vec4<f32>) -> vec2<f32> {
    let above = (u.x * v.x * cut.corner[0] + u.y * v.x * cut.across[0] + u.x * v.y * cut.down[0])
        + (u.z * v.x * cut.corner[1] + u.w * v.x * cut.across[1] + u.z * v.y * cut.down[1]);
    let below = (u.x * v.z * cut.corner[2] + u.y * v.z * cut.across[2] + u.x * v.w * cut.down[2])
        + (u.z * v.z * cut.corner[3] + u.w * v.z * cut.across[3] + u.z * v.w * cut.down[3]);
    return above + below;
}

// The unit normal of a side that runs along `along`; none of a side that is a point.
fn sideNormal(along: vec2<f32>) -> vec2<f32> {
    let long = length(along);
    return select(vec2<f32>(0.0), vec2<f32>(along.y, -along.x) / max(long, 1e-3), long > 1e-3);
}

// The linear light of a colour as the points encode it, still multiplied by its alpha.
//
// The light is a smooth function of the place whatever the space the colours are mixed in, also where a
// channel leaves the range of sRGB, so a fragment may take it from between the vertices; the sRGB
// encoding, which bends without bound beside zero, may not be mixed so.
fn premultipliedLight(color: vec4<f32>, encoding: u32) -> vec4<f32> {
    let a = clamp(color.a, 0.0, 1.0);
    if (a <= 1e-6) {
        return vec4<f32>(0.0);
    }
    let straight = color.rgb / a;
    var light = straight;
    let color_space = encoding & 3u;
    if (color_space == 0u) {
        let far = abs(straight);
        let bent = pow((far + 0.055) / 1.055, vec3<f32>(2.4));
        light = sign(straight) * select(bent, far / 12.92, far <= vec3<f32>(0.04045));
    } else if (color_space == 2u) {
        light = oklabToLinearSrgb(straight);
    }
    return vec4<f32>(light * a, a);
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // Linear light, multiplied by its alpha.
    @location(1) light: vec4<f32>,
    // How many pixels inside each side of the grid: left, right, top, bottom.
    @location(2) inside: vec4<f32>,
}

@vertex
fn vs_patches(
    @builtin(vertex_index) vertex: u32,
    @builtin(instance_index) instance: u32,
) -> VertexOutput {
    let columns = patches.grid.y;
    let steps = patches.grid.z;
    let column = instance % (columns - 1u);
    let row = instance / (columns - 1u);
    // One strip a row of cells: its first and its last vertex stand twice, which joins the strips
    // by triangles of no area.
    let strip = 2u * steps + 4u;
    let along = clamp(vertex % strip, 1u, 2u * steps + 2u) - 1u;
    let cell = vec2<u32>(along / 2u, vertex / strip + along % 2u);
    let place = vec2<f32>(cell) / f32(steps);

    let first = row * columns + column;
    let a = gridPoint(first);
    let b = gridPoint(first + 1u);
    let c = gridPoint(first + columns);
    let d = gridPoint(first + columns + 1u);

    let linear = mat2x2<f32>(patches.transform.xy, patches.transform.zw);
    let cut = Patch(
        array<vec2<f32>, 4>(linear * a.at, linear * b.at, linear * c.at, linear * d.at),
        array<vec2<f32>, 4>(linear * a.right, linear * b.left, linear * c.right, linear * d.left),
        array<vec2<f32>, 4>(linear * a.bottom, linear * b.bottom, linear * c.top, linear * d.top),
    );
    let u = curveWeights(place.x);
    let v = curveWeights(place.y);
    var at = patchPlace(cut, u, v);

    // The sides of the whole grid are drawn a pixel further out, and each fragment told how far
    // inside of them it is.
    let borders = vec4<bool>(
        column == 0u,
        column + 2u == columns,
        row == 0u,
        (patches.grid.w >> 16u) == row + 2u,
    );
    // Where the colour is read, which goes on past a side as its cell does.
    var shade = place;
    var inside = vec4<f32>(FAR);
    if (any(borders)) {
        let start = curveWeights(0.0);
        let end = curveWeights(1.0);
        // The normals of the sides beside the vertex, inwards. A curve whose handle has no length
        // stands still at its end, so the way it goes is read a little inside.
        let slope_u = curveSlopes(clamp(place.x, 0.01, 0.99));
        let slope_v = curveSlopes(clamp(place.y, 0.01, 0.99));
        let facing = patches.placed.w;
        let left = facing * sideNormal(patchPlace(cut, start, slope_v));
        let right = -facing * sideNormal(patchPlace(cut, end, slope_v));
        let top = -facing * sideNormal(patchPlace(cut, slope_u, start));
        let bottom = facing * sideNormal(patchPlace(cut, slope_u, end));

        // A side that is one point ends nothing: the two beside it meet there, and move it.
        let sides = borders & vec4<bool>(
            any(left != vec2<f32>(0.0)),
            any(right != vec2<f32>(0.0)),
            any(top != vec2<f32>(0.0)),
            any(bottom != vec2<f32>(0.0)),
        );
        let first_in = vec2<bool>(cell.x == 0u, cell.y == 0u);
        let last_in = vec2<bool>(cell.x == steps, cell.y == steps);
        let on = borders & vec4<bool>(first_in.x, last_in.x, first_in.y, last_in.y);
        if (any(on)) {
            var out = -(left * f32(on.x) + right * f32(on.y) + top * f32(on.z)
                + bottom * f32(on.w));
            // Both patches beside a point of the grid move it alike: by the way it holds in place of
            // the handle out of the grid.
            if ((first_in.x || last_in.x) && (first_in.y || last_in.y)) {
                var held = a;
                if (last_in.x && last_in.y) {
                    held = d;
                } else if (last_in.x) {
                    held = b;
                } else if (last_in.y) {
                    held = c;
                }
                if (on.x) {
                    out = held.left;
                } else if (on.y) {
                    out = held.right;
                } else if (on.z) {
                    out = held.top;
                } else {
                    out = held.bottom;
                }
            }

            // The first cell goes a pixel further than its share of the patch.
            let step = 1.0 / f32(steps);
            let next_u = patchPlace(cut, curveWeights(select(step, 1.0 - step, on.y)), v);
            let next_v = patchPlace(cut, u, curveWeights(select(step, 1.0 - step, on.w)));
            let long = vec2<f32>(
                abs(dot(next_u - at, select(left, right, on.y))),
                abs(dot(next_v - at, select(top, bottom, on.w))),
            );
            // At a corner it goes along the diagonal, and so past each side by less than a pixel.
            let past = vec4<f32>(on & sides)
                * -vec4<f32>(dot(out, left), dot(out, right), dot(out, top), dot(out, bottom));
            shade += step * vec2<f32>(past.y - past.x, past.w - past.z)
                / max(long, vec2<f32>(1.0));
            at += out;
        }

        // How far the vertex is from each side: from the place on it at the same share of the patch.
        // Where the patch bends far around, that way may lead along the side or out of it, and a part
        // of its length says how deep the vertex lies.
        let to_left = at - patchPlace(cut, start, v);
        let to_right = at - patchPlace(cut, end, v);
        let to_top = at - patchPlace(cut, u, start);
        let to_bottom = at - patchPlace(cut, u, end);
        let away = vec4<f32>(
            dot(to_left, left),
            dot(to_right, right),
            dot(to_top, top),
            dot(to_bottom, bottom),
        );
        let deep = 0.25
            * vec4<f32>(length(to_left), length(to_right), length(to_top), length(to_bottom));
        inside = select(vec4<f32>(FAR), select(max(away, deep), away, on), sides);
    }

    // A colour goes by the same curves, its handles a third of the way at the slope of its point.
    let third = 1.0 / 3.0;
    let s = curveWeights(shade.x);
    let t = curveWeights(shade.y);
    let color = t.x * (s.x * a.color + s.y * third * a.ways.x * a.across
            + s.z * b.color - s.w * third * a.ways.x * b.across)
        + t.z * (s.x * c.color + s.y * third * c.ways.x * c.across
            + s.z * d.color - s.w * third * c.ways.x * d.across)
        + t.y * third * (s.x * a.ways.y * a.down + s.z * b.ways.y * b.down)
        - t.w * third * (s.x * a.ways.y * c.down + s.z * b.ways.y * d.down);

    let world_pos = at + patches.placed.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;
    let light = premultipliedLight(color, patches.grid.w & 7u);
    return VertexOutput(vec4<f32>(clip_x, clip_y, 0.0, 1.0), world_pos, light, inside);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, patches.clip);
    // What each side leaves of the pixel; the share of a box, as between two sides across lie two
    // down.
    let kept = clamp(in.inside + 0.5, vec4<f32>(0.0), vec4<f32>(1.0));
    let coverage = max(kept.x + kept.y - 1.0, 0.0) * max(kept.z + kept.w - 1.0, 0.0);
    // `linearToSrgbVec3` with no branch. This stage is kept this short on purpose: an Intel UHD 770
    // takes half as long again over a fragment that also finds the light (ADR-0571 §2).
    let light = in.light.rgb / max(in.light.a, 1e-6);
    let far = abs(light);
    let bent = 1.055 * pow(far, vec3<f32>(1.0 / 2.4)) - 0.055;
    let encoded = sign(light) * select(bent, 12.92 * far, far <= vec3<f32>(0.0031308));
    // A colour and its alpha go by curves of their own, which may leave more colour than the alpha
    // is for.
    let bounded = clamp(encoded, patches.low.rgb, patches.high.rgb);
    let straight = ditherGradientColor(vec4<f32>(bounded, in.light.a), in.clip_position.xy);
    let color = vec4<f32>(straight.rgb * straight.a, straight.a) * patches.placed.z;
    return ShadedFragment(color, coverage * clip_alpha);
}
