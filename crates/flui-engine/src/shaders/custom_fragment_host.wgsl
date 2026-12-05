// Host wrapper for validated custom `FragmentProgram` shaders.
// Prepended with `common/clip.wgsl`, `common/clip_table.wgsl`, `common/coverage.wgsl`,
// followed by user `fn flui_fragment(frag_coord: vec2<f32>, uv: vec2<f32>) -> vec4<f32>`
// and `common/fragment_folded.wgsl`.

struct Viewport {
    size: vec2<f32>,
    root_origin: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

struct CustomFragmentHost {
    bounds: vec4<f32>,
    corner_radii: vec4<f32>,
    transform: vec4<f32>,
    transform_translate: vec4<f32>,
    // `[opacity, 0, 0, 0]`
    paint_meta: vec4<f32>,
    // `[clip_id, user_vec4_count, 0, 0]`
    flags: vec4<u32>,
    user_vec4s: array<vec4<f32>, 256>,
}

@group(1) @binding(0)
var<uniform> flui_host: CustomFragmentHost;

fn flui_uniform(index: u32) -> vec4<f32> {
    return flui_host.user_vec4s[min(index, 255u)];
}

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    @location(1) local_pos: vec2<f32>,
    @location(2) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VertexOutput {
    let ux = array<f32, 6>(0.0, 1.0, 0.0, 1.0, 1.0, 0.0);
    let uy = array<f32, 6>(0.0, 0.0, 1.0, 0.0, 1.0, 1.0);
    let unit = vec2<f32>(ux[vi], uy[vi]);
    let local_pos = unit * flui_host.bounds.zw;
    let local_abs = local_pos + flui_host.bounds.xy;
    let world_pos = mat2x2<f32>(flui_host.transform.xy, flui_host.transform.zw) * local_abs + flui_host.transform_translate.xy;
    let clip_x = ((world_pos.x - viewport.root_origin.x) / viewport.size.x) * 2.0 - 1.0;
    let clip_y = 1.0 - ((world_pos.y - viewport.root_origin.y) / viewport.size.y) * 2.0;

    var out: VertexOutput;
    out.clip_position = vec4<f32>(clip_x, clip_y, 0.0, 1.0);
    out.world_pos = world_pos;
    out.local_pos = local_pos;
    out.uv = unit;
    return out;
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let centered_pos = (in.local_pos / flui_host.bounds.zw - 0.5) * flui_host.bounds.zw;
    let dist = sdRoundedBox(centered_pos, flui_host.bounds.zw * 0.5, flui_host.corner_radii);
    let box_alpha = sdfToAlpha(
        dist,
        centered_pos,
        sdRoundedBoxNormal(centered_pos, flui_host.bounds.zw * 0.5, flui_host.corner_radii),
    );
    let clip_alpha = clipAlphaFromTable(in.clip_position.xy, in.world_pos, flui_host.flags.x);

    var user_color = clamp(flui_fragment(in.world_pos, in.uv), vec4<f32>(0.0), vec4<f32>(1.0));
    user_color.a = user_color.a * flui_host.paint_meta.x;

    var shaded: ShadedFragment;
    shaded.color = user_color;
    shaded.coverage = box_alpha * clip_alpha;
    return shaded;
}
