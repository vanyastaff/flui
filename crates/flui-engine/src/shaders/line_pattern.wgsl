// The lines of a mesh by a pattern of dashes or arrows (`include/line_segment.wgsl`).
//
// A line holds a whole number of patterns, stretched or pressed to fit, and begins in the middle of a
// dash. Beside each point lies how far along its line it is and how long the line is, so a segment
// knows which part of the pattern is its own without the others.
//
// Prepended with `include/clip.wgsl` and what it reads, `include/coverage_premultiplied.wgsl`,
// `include/mesh_pen.wgsl` and `include/line_segment.wgsl`, and followed by the entry points of
// `include/fragment_folded.wgsl` and `include/fragment_isolated.wgsl`.
struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec2<f32>,
    // Of `Segment`.
    @location(1) @interpolate(flat) ends: vec4<f32>,
    @location(2) @interpolate(flat) beside: vec4<f32>,
    @location(3) @interpolate(flat) handicap: vec2<f32>,
    // How many patterns there are from the start of the line to each end of the segment, and how long one
    // is in device pixels: zero where the line is too short for any.
    @location(4) @interpolate(flat) pattern: vec3<f32>,
}

@vertex
fn vs_segment(
    @builtin(vertex_index) vertex: u32,
    @location(0) before: vec2<f32>,
    @location(1) start: vec2<f32>,
    @location(2) end: vec2<f32>,
    @location(3) after: vec2<f32>,
    // How far along the line, and how long that is, in units of the mesh.
    @location(4) length_at_start: vec2<f32>,
    @location(5) length_at_end: vec2<f32>,
) -> VertexOutput {
    let segment = placeSegment(vertex, before, start, end, after);
    let long = length_at_start.y;
    let count = floor(long / abs(pen.every) + 0.5);
    var pattern = vec3<f32>(0.0);
    if segment.is_drawn && count > 0.0 {
        let each = long / count;
        pattern = vec3<f32>(length_at_start.x / each, length_at_end.x / each, each * pen.scale);
    }
    return VertexOutput(
        segment.clip_position,
        segment.world_pos,
        segment.ends,
        segment.beside,
        segment.handicap,
        pattern,
    );
}

// What part of a pixel a dash `long` leaves, whose middle is `along` from the centre of the pixel.
fn dashCovers(along: f32, long: f32) -> f32 {
    let half = long * 0.5;
    return clamp(min(half, along + 0.5) - max(-half, along - 0.5), 0.0, 1.0);
}

// What part of a pixel an arrow leaves that points along `x`, with the pixel at `at` from its middle. It is
// four half widths long: a head as high as the line, and a thin shaft.
fn arrowCovers(at: vec2<f32>) -> f32 {
    let high = pen.half_width;
    let tip = 2.0 * high;
    let neck = 0.2 * high;
    let across = abs(at.y);
    // Off the slanted side of the head, and off its back.
    let slant = vec2<f32>(high, tip - neck);
    let head = max(dot(vec2<f32>(at.x - tip, across), slant) / length(slant), neck - at.x);
    let shaft = max(max(across - max(0.22 * high, 0.5), -tip - at.x), at.x - high);
    return clamp(0.5 - min(head, shaft), 0.0, 1.0);
}

fn shadeFragment(in: VertexOutput) -> ShadedFragment {
    let clip_alpha = clipAlpha(in.clip_position.xy, in.world_pos, pen.clip);
    // As `line_mesh.wgsl` has it.
    let pixel = in.clip_position.xy;
    let away = distanceTo(pixel, in.ends.xy, in.ends.zw);
    let covered = coveredBySegment(pixel, away, in.ends, in.beside, in.handicap);

    let way = in.ends.zw - in.ends.xy;
    let share = clamp(dot(pixel - in.ends.xy, way) / max(dot(way, way), 1e-20), 0.0, 1.0);
    let patterns = mix(in.pattern.x, in.pattern.y, share);
    let long = in.pattern.z;
    var marked: f32;
    if pen.dash > 0.0 {
        // A dash is stretched with its pattern.
        let along = (patterns - round(patterns)) * long;
        // Over a gap narrower than a pixel lies the next dash as well.
        let dash = pen.dash * long;
        let both = min(dashCovers(along, dash) + dashCovers(abs(along) - long, dash), 1.0);
        marked = covered * select(1.0, both, long > 0.0);
    } else {
        // Half a pattern from the ends, and the other way where `every` is below zero.
        let along = (fract(patterns) - 0.5) * long * sign(pen.every);
        marked = min(covered, select(0.0, arrowCovers(vec2<f32>(along, away)), long > 0.0));
    }
    return ShadedFragment(pen.color, marked * clip_alpha);
}
