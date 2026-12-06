// Per-encoded-use coverage in attachment coordinates. No sampler is required.
struct ClipMaskConsumer {
    origin_enabled: vec4<i32>,
};
@group(0) @binding(1) var final_clip_mask: texture_2d<f32>;
@group(0) @binding(2) var<uniform> final_clip_consumer: ClipMaskConsumer;

fn finalClipCoverage(attachment_pos: vec2<f32>) -> f32 {
    var coverage = 1.0;
    if final_clip_consumer.origin_enabled.z != 0 {
        let texel = vec2<i32>(floor(attachment_pos)) - final_clip_consumer.origin_enabled.xy;
        let extent = vec2<i32>(textureDimensions(final_clip_mask));
        coverage = 0.0;
        if all(texel >= vec2<i32>(0)) && all(texel < extent) {
            coverage = textureLoad(final_clip_mask, texel, 0).r;
        }
    }
    return coverage;
}

// Shared SDF helpers for the per-instance clip.
//
// This file is not a standalone shader: it is prepended to every shader that
// evaluates a clip (see `shaders.rs`), because WGSL has no include
// directive and module-scope declarations are order-independent.
//
// It exists because these three functions were inlined byte-for-byte into
// `rect_instanced`, `circle_instanced`, and `texture_instanced`, and each new
// clip-carrying shader added another copy. Copies of a distance function drift
// silently: the same `ClipRRect` would round a rect and a gradient by
// different amounts, with nothing failing.

/// Mask selecting the distance-function selector out of the packed clip lane.
const CLIP_KIND_MASK: u32 = 3u;

/// Bit 2 of the packed clip lane: set means `Clip::HardEdge`.
///
/// Kept next to the mask so the CPU-side packing (`RectInstance::with_clip`
/// and friends) and this unpacking cannot drift apart on a magic number.
const CLIP_HARD_BIT: u32 = 4u;

/// Rounded box SDF with per-corner radii.
///
/// `p` — point to test, centred at the origin.
/// `b` — half-extents (half width, half height).
/// `r` — corner radii [top-left, top-right, bottom-right, bottom-left].
fn sdRoundedBox(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    // Select radius based on quadrant (branchless).
    // r2 = (top, bottom) radii for the active horizontal side:
    //   right (p.x>0) → (tr=r.y, br=r.z); left → (tl=r.x, bl=r.w).
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    // r3 = bottom (p.y>0) → r2.y; top → r2.x.
    let r3 = select(r2.x, r2.y, p.y > 0.0);

    let q = abs(p) - b + vec2<f32>(r3);
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0))) - r3;
}

/// Rounded superellipse SDF (iOS-squircle, n=4) with per-corner radii.
///
/// Every clip-evaluating shader is prepended with this file.
/// `crate::tests::superellipse::generate_superellipse_path` walks the same
/// `n = 4` parametric form on the CPU, and
/// `the_squircle_sdf_agrees_with_the_cpu_path_across_the_whole_boundary` holds
/// this function and that one to each other pixel by pixel. Changing the
/// corner maths here without changing it there fails that test with a
/// coordinate.
fn sdRoundedSuperellipse(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> f32 {
    // (top, bottom) radii for the active side — see sdRoundedBox.
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);

    let q = abs(p) - b + vec2<f32>(r3);

    // Keep one initialized result and one return across the corner cases,
    // avoiding nested helper exits in the optimized FXC input.
    var distance = min(max(q.x, q.y), 0.0) + length(max(q, vec2<f32>(0.0)));
    // Inner rect: both components negative — the curve choice does not apply.
    if (q.x < 0.0 && q.y < 0.0) {
        distance = max(q.x, q.y) - r3;
    } else if (r3 > 0.0) {
        // Do not evaluate the corner division for a degenerate radius.
        let ax = max(q.x, 0.0) / r3;
        let ay = max(q.y, 0.0) / r3;
        let n_norm = sqrt(sqrt(ax * ax * ax * ax + ay * ay * ay * ay));
        distance = (n_norm - 1.0) * r3;
    }
    return distance;
}

/// Outward unit normal of `sdRoundedBox` at `p`, in the same local space.
///
/// Past a corner's centre the field is the distance to that centre, so the
/// normal points away from it; elsewhere it is the axis of the nearer side.
fn sdRoundedBoxNormal(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> vec2<f32> {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    let outer = max(q, vec2<f32>(0.0));
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let unsigned = select(side, outer / max(length(outer), 1e-20), max(q.x, q.y) > 0.0);
    return unsigned * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

/// Outward unit normal of `sdRoundedSuperellipse` at `p`, in local space.
///
/// On the `n = 4` corner curve `ax^4 + ay^4 = 1`, the gradient direction is
/// `(ax^3, ay^3)`, normalised via `outer / max(outer.x, outer.y)` first so
/// cubing never underflows or overflows in `f32`.
fn sdRoundedSuperellipseNormal(p: vec2<f32>, b: vec2<f32>, r: vec4<f32>) -> vec2<f32> {
    let r2 = select(vec2<f32>(r.x, r.w), vec2<f32>(r.y, r.z), p.x > 0.0);
    let r3 = select(r2.x, r2.y, p.y > 0.0);
    let q = abs(p) - b + vec2<f32>(r3);
    let outer = max(q, vec2<f32>(0.0));
    let u = outer / max(max(outer.x, outer.y), 1e-20);
    let u3 = u * u * u;
    let grad = select(outer, u3, r3 > 0.0);
    let corner = grad / max(length(grad), 1e-20);
    let side = select(vec2<f32>(0.0, 1.0), vec2<f32>(1.0, 0.0), q.x > q.y);
    let unsigned = select(side, corner, max(q.x, q.y) > 0.0);
    return unsigned * select(vec2<f32>(-1.0), vec2<f32>(1.0), p >= vec2<f32>(0.0));
}

/// Convert an SDF distance to coverage with ~1 device pixel of antialiasing.
///
/// `p` is the local point `dist` was measured at and `normal` the field's
/// local unit gradient there. The band's half-width is how far the distance
/// moves per device pixel: the normal carried through `dpdx(p)`/`dpdy(p)`,
/// which are exact on every driver because `p` is affine in the fragment
/// position. The L2 length gives a rotated or sheared edge one device pixel,
/// not the ~1.41× of L1/fwidth.
///
/// Differentiating `dist` itself instead breaks where the field creases: a
/// box's interior distance is `max(q.x, q.y)`, which switches axis inside
/// each corner, so the fragments of one 2×2 quad straddle the crease and a
/// driver with fine derivatives (lavapipe, llvmpipe) reads a √2 slope there
/// and takes ~6 % off a corner pixel the rect covers fully.
fn sdfToAlpha(dist: f32, p: vec2<f32>, normal: vec2<f32>) -> f32 {
    let slope = vec2<f32>(dot(normal, dpdx(p)), dot(normal, dpdy(p)));
    // The floor keeps `smoothstep`'s edges apart where `p` is constant (an
    // inactive clip evaluates a fixed point), which WGSL leaves undefined.
    let edge_width = max(length(slope) * 0.5, 1e-6);
    return 1.0 - smoothstep(-edge_width, edge_width, dist);
}

/// Coverage from the SDF clip; 1.0 when no clip is attached.
///
/// `clip_bounds` is `[x, y, w, h]` and `clip_radii` is `[tl, tr, br, bl]`, both
/// in CLIP-LOCAL space — the shape the caller asked for, untransformed.
/// `device_to_local` maps a device-space fragment position into that space:
/// `[a, b, c, d]` columns first, `local_origin.xy` the translation.
///
/// Evaluating in local space is what lets a rotated or non-uniformly scaled
/// clip be exact. Device-space bounds cannot express a rotation at all, and a
/// scaled circular corner is an ellipse that one radius per corner cannot
/// hold — so the old form refused rotations and clamped scaled radii.
///
/// AA survives the change: `sdfToAlpha` measures the distance field's rate of
/// change per SCREEN pixel via `dpdx`/`dpdy`, so it picks up the mapping's
/// Jacobian automatically and the band stays ~1 device pixel wide.
///
/// `clip_kind` selects the distance function: 0 = none, 2 = rounded
/// superellipse, anything else = rounded rect (the safe default for a kind
/// this shader has not learned about yet).
///
/// The layer's `Clip` mode rides in bit 2 of the same value
/// ([`CLIP_HARD_BIT`]): clear feathers the boundary (`Clip::AntiAlias`), set
/// thresholds it (`Clip::HardEdge`). Packed rather than carried as its own
/// varying so no shader has to grow an interpolant, and every existing call
/// site keeps its arity.
///
/// It is separate from the instance's own `aliased` lane on purpose — that one
/// is the *paint's* `anti_alias`, and a shape drawn with a hard edge inside a
/// smooth clip must still get the smooth clip. The two are
/// independent for the same reason: the clip mode belongs to the clip layer,
/// the anti-alias flag to the paint.
///
/// The whole evaluation lives here rather than being pasted into each fragment
/// shader for the same reason the distance functions do: every clip-capable
/// primitive must agree on what a clip means, and a pasted copy is free to
/// disagree silently.
fn clipAlpha(
    attachment_pos: vec2<f32>,
    world_pos: vec2<f32>,
    clip_bounds: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_kind_packed: u32,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
) -> f32 {
    let clip_kind = clip_kind_packed & CLIP_KIND_MASK;
    let clip_hard = (clip_kind_packed & CLIP_HARD_BIT) != 0u;
    let clip_active = clip_kind != 0u && clip_bounds.z > 0.0 && clip_bounds.w > 0.0;

    // Everything below runs for EVERY fragment, clipped or not, and the
    // choice is made afterwards with `select`. `sdfToAlpha` takes
    // screen-space derivatives, and WebGPU's uniformity analysis (Tint, in
    // every browser) admits a derivative only in uniform control flow: the
    // clip kind and mode arrive per instance, so a branch on them is
    // non-uniform, and a derivative inside it fails module creation — which
    // is what made every clip-capable pipeline invalid in the browser on
    // 2026-09-21 while native naga accepted the same source. An inactive
    // clip evaluates a unit box at the origin so the arithmetic stays finite
    // (the superellipse divides by its corner radius) and the derivatives a
    // neighbouring fragment reads are never NaN.
    let local = vec2<f32>(
        device_to_local.x * world_pos.x + device_to_local.z * world_pos.y + local_origin.x,
        device_to_local.y * world_pos.x + device_to_local.w * world_pos.y + local_origin.y,
    );
    let clip_center = clip_bounds.xy + clip_bounds.zw * 0.5;
    let clip_p = select(vec2<f32>(0.0), local - clip_center, clip_active);
    let clip_half = select(vec2<f32>(1.0), clip_bounds.zw * 0.5, clip_active);
    let radii = select(vec4<f32>(0.0), clip_radii, clip_active);

    let clip_dist = select(
        sdRoundedBox(clip_p, clip_half, radii),
        sdRoundedSuperellipse(clip_p, clip_half, radii),
        clip_kind == 2u,
    );

    // `Clip::HardEdge`: inside or out, no partial coverage. The half-open
    // rule matches the SDF's own sign convention — a fragment exactly on
    // the boundary is inside. `Clip::AntiAlias` feathers the boundary.
    let hard_alpha = select(0.0, 1.0, clip_dist <= 0.0);
    let clip_normal = select(
        sdRoundedBoxNormal(clip_p, clip_half, radii),
        sdRoundedSuperellipseNormal(clip_p, clip_half, radii),
        clip_kind == 2u,
    );
    let soft_alpha = sdfToAlpha(clip_dist, clip_p, clip_normal);
    let alpha = select(1.0, select(soft_alpha, hard_alpha, clip_hard), clip_active);
    var coverage = alpha;
    var clipped_out = clip_active && alpha <= 0.0;

    // Resolve derivatives before any mask-dependent discard or early return.
    if final_clip_consumer.origin_enabled.z != 0 {
        coverage = finalClipCoverage(attachment_pos);
        clipped_out = coverage <= 0.0;
    }

    // Fully clipped-out fragments are DISCARDED, not merely made
    // transparent.
    //
    // Returning zero alpha is enough for `SrcOver` — nothing is
    // contributed either way — but not for a destination-destructive mode.
    // A TRANSPARENT SOURCE still zeroes or replaces the destination there:
    // `Clear` is `(Zero, Zero)`, `Src` is `(One, Zero)`, `SrcIn` is
    // `(DstAlpha, Zero)`, and `DstIn` is `(Zero, SrcAlpha)` — which does
    // read source alpha, and reads it as zero, scaling the destination to
    // nothing. So `alpha = 0` is not equivalent to being clipped, and a
    // full-surface `Clear` through a rounded clip wiped the clip's whole
    // bounding box, corners included.
    //
    // The threshold is exactly zero, not "small". At any partial coverage
    // the fragment must still reach the blender: `sdfToAlpha` feathers the
    // edge, and discarding a fringe fragment because its coverage is
    // merely low would harden every anti-aliased clip.
    if clipped_out {
        discard;
    }
    return coverage;
}
