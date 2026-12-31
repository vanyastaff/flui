// Where a point lies along a gradient, shared by the boxes (`gradients/*.wgsl`) and by the
// glyphs and paths (`gradients/header.wgsl`) a gradient fills.
//
// Each answer is a parameter `t`, `0` at the first stop and `1` at the last, and the
// share of the paint the point takes: `0.0` where the gradient has no colour there.

// `t` where `share` of the point takes the gradient, taken by the tile mode
// (`pack_gradient_flags`): clamp `0`, repeat `1`, mirror `2`, decal `3`. A point the
// gradient has no colour at answers `t` of `0.0`, so no NaN reaches the stops.
fn tiledParameter(t: f32, share: f32, tile_mode: u32) -> vec2<f32> {
    var tiled = t;
    var kept = share;
    if (tile_mode == 1u) {
        tiled = t - floor(t);
    } else if (tile_mode == 2u) {
        let repeated = t - 2.0 * floor(t * 0.5);
        tiled = 1.0 - abs(repeated - 1.0);
    } else if (tile_mode == 3u && (t < 0.0 || t > 1.0)) {
        kept = 0.0;
    }
    return vec2<f32>(select(0.0, tiled, kept != 0.0), kept);
}

// CPU-derived affine coefficients avoid distant-endpoint subtraction.
fn linearParameter(p: vec2<f32>, coefficients: vec3<f32>) -> f32 {
    return dot(p, coefficients.xy) + coefficients.z;
}

// A finite solution must also describe a circle with nonnegative radius.
fn admissibleRoot(t: f32, r0: f32, dr: f32) -> bool {
    let radius = r0 + t * dr;
    return abs(t) <= 3.402823e38 && radius >= 0.0 && radius <= 3.402823e38;
}

// The second component is coverage: points outside the cone have no solution.
fn radialParameter(p: vec2<f32>, center: vec2<f32>, radius: f32, focal: vec4<f32>) -> vec2<f32> {
    let d = center - focal.xy;
    let dr = radius - focal.z;
    let q = p * focal.w - focal.xy;
    if (all(d == vec2<f32>(0.0)) && radius == 0.0 && focal.z == 0.0) {
        return vec2<f32>(0.0, 1.0);
    }
    let a = dot(d, d) - dr * dr;
    let b = -2.0 * (dot(q, d) + focal.z * dr);
    let c = dot(q, q) - focal.z * focal.z;
    if (a == 0.0) {
        if (b == 0.0) { return vec2<f32>(0.0); }
        let t = -c / b;
        return vec2<f32>(t, select(0.0, 1.0, admissibleRoot(t, focal.z, dr)));
    }
    let discriminant = b * b - 4.0 * a * c;
    if (discriminant < 0.0) { return vec2<f32>(0.0); }
    if (discriminant == 0.0) {
        let t = -b / (2.0 * a);
        return vec2<f32>(t, select(0.0, 1.0, admissibleRoot(t, focal.z, dr)));
    }
    // Avoid cancellation in one root; the other follows from their product.
    let root = sqrt(discriminant);
    let stable = -0.5 * (b + select(-root, root, b >= 0.0));
    let t0 = stable / a;
    let t1 = c / stable;
    let valid0 = admissibleRoot(t0, focal.z, dr);
    let valid1 = admissibleRoot(t1, focal.z, dr);
    if (valid0 && valid1) { return vec2<f32>(max(t0, t1), 1.0); }
    if (valid0) { return vec2<f32>(t0, 1.0); }
    if (valid1) { return vec2<f32>(t1, 1.0); }
    return vec2<f32>(0.0);
}

// Where the point `offset` from the centre lies in the sweep from `angles.x` to
// `angles.y`, clockwise from +X.
//
// CPU packing normalizes the start into [0, 2*PI) while preserving the signed span.
// When the sweep stays within [0, 2*PI], angles before the start yield t < 0 and
// angles past the end yield t > 1 (matching Skia and Impeller). When the sweep
// crosses the +X seam (its end above 2*PI or below 0), unwrap across the seam so
// full rotated turns and sectors straddling +X remain continuous.
fn sweepParameter(offset: vec2<f32>, angles: vec2<f32>) -> f32 {
    let two_pi = 6.28318530718;
    // The centre has no angle, and Direct3D answers NaN for it: the pixel would be lost. It is the +X one.
    let is_centre = all(offset == vec2<f32>(0.0));
    let raw_angle = atan2(offset.y, select(offset.x, 1.0, is_centre));
    var angle = select(raw_angle, raw_angle + two_pi, raw_angle < 0.0);
    let start_angle = angles.x;
    let end_angle = angles.y;
    let angle_range = end_angle - start_angle;
    if (abs(angle_range) <= 0.0001) {
        return 0.0;
    }
    if (end_angle > two_pi) {
        let cut = select(
            0.5 * ((end_angle - two_pi) + start_angle),
            start_angle,
            angle_range >= two_pi,
        );
        if (angle < cut) {
            angle = angle + two_pi;
        }
    } else if (end_angle < 0.0) {
        let cut = select(
            0.5 * (start_angle + end_angle + two_pi),
            start_angle,
            -angle_range >= two_pi,
        );
        if (angle > cut) {
            angle = angle - two_pi;
        }
    }
    return (angle - start_angle) / angle_range;
}
