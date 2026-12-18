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

// Shared clip evaluation over `include/sdf.wgsl` (prepended ahead of this file in `shaders.rs`).
//
// Evaluates the attachment-space `final_clip_mask` and per-instance analytic `ClipRRect` /
// `ClipRSuperellipse` coverage in clip-local space.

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
/// `clip_kind` selects the distance function: 0 = none, 1 = circular rounded
/// rect, 2 = rounded superellipse, 3 = elliptical rounded rect.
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
    clip_radii_y: vec4<f32>,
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
    let radii_y = select(vec4<f32>(0.0), clip_radii_y, clip_active);
    // Taken before the fields: `ellipticalRoundedBoxField` and
    // `sdRoundedSuperellipse` branch per fragment.
    let clip_derivatives = screenDerivatives(clip_p);

    let elliptical_field = ellipticalRoundedBoxField(clip_p, clip_half, radii, radii_y);
    let clip_dist = select(
        select(
            sdRoundedBox(clip_p, clip_half, radii),
            sdRoundedSuperellipse(clip_p, clip_half, radii),
            clip_kind == 2u,
        ),
        elliptical_field.x,
        clip_kind == 3u,
    );

    // `Clip::HardEdge`: inside or out, no partial coverage. The half-open
    // rule matches the SDF's own sign convention — a fragment exactly on
    // the boundary is inside. `Clip::AntiAlias` feathers the boundary.
    let hard_alpha = select(0.0, 1.0, clip_dist <= 0.0);
    let clip_normal = select(
        select(
            sdRoundedBoxNormal(clip_p, clip_half, radii),
            sdRoundedSuperellipseNormal(clip_p, clip_half, radii),
            clip_kind == 2u,
        ),
        elliptical_field.yz,
        clip_kind == 3u,
    );
    let soft_alpha = sdfToAlpha(clip_dist, clip_derivatives, clip_normal);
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
