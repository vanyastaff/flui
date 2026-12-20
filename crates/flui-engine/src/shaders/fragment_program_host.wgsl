// Host wrapper for validated custom `FragmentProgram` shaders.
// Prepended with `include/clip.wgsl`, `include/clip_table.wgsl`, `include/coverage.wgsl`,
// followed by user `fn flui_fragment(frag_coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32>`
// and `include/fragment_folded.wgsl`.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct FragmentProgramHost {
    bounds: vec4<f32>,
    corner_radii: vec4<f32>,
    corner_radii_y: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // `[opacity, 0, 0, 0]`
    paint_meta: vec4<f32>,
    // `[clip_id, user_vec4_count, is_mesh, 0]`
    flags: vec4<u32>,
    user_vec4s: array<vec4<f32>, 256>,
}

@group(1) @binding(0)
var<uniform> flui_host: FragmentProgramHost;

fn flui_uniform(index: u32) -> vec4<f32> {
    return flui_host.user_vec4s[min(index, 255u)];
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) uv: vec2<f32>,
}

fn buildHostVertexOutput(local_pos: vec2<f32>, uv: vec2<f32>) -> VertexOutput {
    let world_pos = mat2x2<f32>(flui_host.transform.xy, flui_host.transform.zw) * local_pos + flui_host.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.uv = uv;
    return out;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let fringe_device = 1.5;
    let col0_len = max(length(flui_host.transform.xy), 1e-6);
    let col1_len = max(length(flui_host.transform.zw), 1e-6);
    let size_safe = max(flui_host.bounds.zw, vec2<f32>(1e-6));
    let expand = vec2<f32>(fringe_device / col0_len, fringe_device / col1_len) / size_safe;
    let exp_pos = unit * (1.0 + 2.0 * expand) - expand;
    return buildHostVertexOutput(exp_pos * flui_host.bounds.zw, clamp(exp_pos, vec2<f32>(0.0), vec2<f32>(1.0)));
}

@vertex
fn vs_mesh(@location(0) unit: vec2<f32>) -> VertexOutput {
    return buildHostVertexOutput(unit * flui_host.bounds.zw, clamp(unit, vec2<f32>(0.0), vec2<f32>(1.0)));
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = in.local_pos - flui_host.bounds.zw * 0.5;
    // The box's derivatives come before user code, which may branch, and `flui_fragment` runs
    // in uniform control flow, before `clipAlphaFromTable`'s discard and the box's field,
    // which branches per fragment, so user `dpdx`/`dpdy`/`fwidth` calls remain WebGPU/Tint
    // uniform.
    let box_derivatives = screenDerivatives(centered_pos);
    var user_color = clamp(flui_fragment(in.world_pos, in.uv), vec4<f32>(0.0), vec4<f32>(1.0));
    user_color.a = user_color.a * flui_host.paint_meta.x;

    let clip_alpha = clipAlphaFromTable(in.clip_position.xy, in.world_pos, flui_host.flags.x);
    var box_alpha = 1.0;
    if (flui_host.flags.z == 0u) {
        box_alpha = ellipticalRoundedBoxCoverage(
            centered_pos,
            box_derivatives,
            flui_host.bounds.zw * 0.5,
            flui_host.corner_radii,
            flui_host.corner_radii_y,
        );
    }

    var shaded: ShadedFragment;
    shaded.color = user_color;
    shaded.coverage = box_alpha * clip_alpha;
    return shaded;
}
