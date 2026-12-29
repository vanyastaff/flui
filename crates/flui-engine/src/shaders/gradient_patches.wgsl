// A gradient over a grid of coloured points (ADR-0569): the vertex stage reads the points out of the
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
    // Where the origin of the points lands, and the opacity.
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
    // The Bézier handles towards the neighbours, from the point.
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

fn cross2(a: vec2<f32>, b: vec2<f32>) -> f32 {
    return a.x * b.y - a.y * b.x;
}

// The unit normal of a side that runs along `along`, or along `chord` where that is no way at all;
// none of a side that is a point.
fn sideNormal(along: vec2<f32>, chord: vec2<f32>) -> vec2<f32> {
    let run = select(chord, along, dot(along, along) > 1e-6);
    let long = length(run);
    return select(vec2<f32>(0.0), vec2<f32>(run.y, -run.x) / max(long, 1e-3), long > 1e-3);
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // As the points encode it, multiplied by its alpha.
    @location(1) color: vec4<f32>,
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
    // Where the colour is read, which goes on past a side as far as its vertices are moved.
    var shade = place;
    var inside = vec4<f32>(FAR);
    if (any(borders)) {
        let start = curveWeights(0.0);
        let end = curveWeights(1.0);
        let turn = cross2(cut.corner[3] - cut.corner[0], cut.corner[2] - cut.corner[1]);
        let facing = select(1.0, -1.0, turn < 0.0);
        let slope_u = curveSlopes(place.x);
        let slope_v = curveSlopes(place.y);
        // The normals of the sides beside the vertex, inwards.
        let left = facing
            * sideNormal(patchPlace(cut, start, slope_v), cut.corner[2] - cut.corner[0]);
        let right = -facing
            * sideNormal(patchPlace(cut, end, slope_v), cut.corner[3] - cut.corner[1]);
        let top = -facing
            * sideNormal(patchPlace(cut, slope_u, start), cut.corner[1] - cut.corner[0]);
        let bottom = facing
            * sideNormal(patchPlace(cut, slope_u, end), cut.corner[3] - cut.corner[2]);

        let on = borders
            & vec4<bool>(cell.x == 0u, cell.x == steps, cell.y == 0u, cell.y == steps);
        let across = left * f32(on.x) + right * f32(on.y);
        let down = top * f32(on.z) + bottom * f32(on.w);
        // A corner stands a pixel off both its sides, unless they run so close to one line that
        // it would be far away.
        let sine = cross2(across, down);
        if (abs(sine) > 0.25) {
            at -= vec2<f32>(down.y - across.y, across.x - down.x) / sine;
        } else {
            at -= across + down;
        }
        // How much of the patch a pixel is there, at most a cell.
        let least = f32(steps);
        let speed_u = abs(dot(patchPlace(cut, slope_u, v), across));
        let speed_v = abs(dot(patchPlace(cut, u, slope_v), down));
        shade += vec2<f32>(f32(on.y) - f32(on.x), f32(on.w) - f32(on.z))
            / max(vec2<f32>(speed_u, speed_v), vec2<f32>(least));

        let away = vec4<f32>(
            dot(at - patchPlace(cut, start, v), left),
            dot(at - patchPlace(cut, end, v), right),
            dot(at - patchPlace(cut, u, start), top),
            dot(at - patchPlace(cut, u, end), bottom),
        );
        inside = select(
            vec4<f32>(FAR),
            select(max(away, vec4<f32>(1.0)), vec4<f32>(-1.0), on),
            borders,
        );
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
    return VertexOutput(vec4<f32>(clip_x, clip_y, 0.0, 1.0), world_pos, color, inside);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, patches.clip);
    // What each side leaves of the pixel; the share of a box, as between two sides across lie two
    // down.
    let kept = clamp(in.inside + 0.5, vec4<f32>(0.0), vec4<f32>(1.0));
    let coverage = max(kept.x + kept.y - 1.0, 0.0) * max(kept.z + kept.w - 1.0, 0.0);
    let mixed = GradientMix(in.color, patches.low.rgb, patches.high.rgb);
    let straight = ditherGradientColor(
        decodeGradientColor(mixed, patches.grid.w & 7u),
        in.clip_position.xy,
    );
    let color = vec4<f32>(straight.rgb * straight.a, straight.a) * patches.placed.z;
    return ShadedFragment(color, coverage * clip_alpha);
}
