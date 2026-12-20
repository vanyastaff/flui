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
/// in CLIP-LOCAL space, the shape the caller asked for, untransformed.
/// `device_to_local` maps a device-space fragment position into that space:
/// `[a, b, c, d]` columns first, `local_origin.xy` the translation.
///
/// Evaluating in local space is what lets a rotated or non-uniformly scaled
/// clip be exact. Device-space bounds cannot express a rotation at all, and a
/// scaled circular corner is an ellipse that one radius per corner cannot
/// hold, so the old form refused rotations and clamped scaled radii.
///
/// AA survives the change: the caller takes `world_derivatives`
/// (`screenDerivatives(world_pos)`) in uniform control flow before branching,
/// and `device_to_local` maps those derivatives into clip-local space for
/// `sdfToAlpha` (which takes no derivatives of its own), keeping the band
/// about one device pixel wide.
///
/// `clip_kind` selects the distance function: 0 = none, 1 = circular rounded
/// rect, 2 = rounded superellipse, 3 = elliptical rounded rect.
///
/// The layer's `Clip` mode rides in bit 2 of the same value
/// ([`CLIP_HARD_BIT`]): clear feathers the boundary (`Clip::AntiAlias`), set
/// thresholds it (`Clip::HardEdge`).
///
/// It is separate from the instance's own `aliased` lane on purpose: that one
/// is the paint's `anti_alias`, and a shape drawn with a hard edge inside a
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
    world_derivatives: ScreenDerivatives,
    clip_bounds: vec4<f32>,
    clip_radii: vec4<f32>,
    clip_radii_y: vec4<f32>,
    clip_kind_packed: u32,
    device_to_local: vec4<f32>,
    local_origin: vec4<f32>,
) -> f32 {
    // Keep a single return and a single discard at exit: mixing early returns
    // with `discard` triggers FXC D3DCompile error 0x80004005 (`warning X4000`
    // / "argument pulled into unrelated predicate") on Direct3D 12.
    var coverage = 1.0;
    let clip_kind = clip_kind_packed & CLIP_KIND_MASK;
    if final_clip_consumer.origin_enabled.z != 0 {
        coverage = finalClipCoverage(attachment_pos);
    } else if clip_kind != 0u && clip_bounds.z > 0.0 && clip_bounds.w > 0.0 {
        let clip_hard = (clip_kind_packed & CLIP_HARD_BIT) != 0u;

        // `world_derivatives` was taken in uniform control flow at entry, and
        // `sdfToAlpha` takes no derivatives of its own, so inactive clips skip
        // this branch and active clips evaluate only their own `clip_kind` field.
        let to_local = mat2x2<f32>(device_to_local.xy, device_to_local.zw);
        let local = to_local * world_pos + local_origin.xy;
        let clip_half = clip_bounds.zw * 0.5;
        let clip_p = local - (clip_bounds.xy + clip_half);

        var clip_dist = 0.0;
        var clip_normal = vec2<f32>(0.0);
        if clip_kind == 1u {
            clip_dist = sdRoundedBox(clip_p, clip_half, clip_radii);
            if !clip_hard {
                clip_normal = sdRoundedBoxNormal(clip_p, clip_half, clip_radii);
            }
        } else if clip_kind == 2u {
            clip_dist = sdRoundedSuperellipse(clip_p, clip_half, clip_radii);
            if !clip_hard {
                clip_normal = sdRoundedSuperellipseNormal(clip_p, clip_half, clip_radii);
            }
        } else {
            let elliptical_field = ellipticalRoundedBoxField(clip_p, clip_half, clip_radii, clip_radii_y);
            clip_dist = elliptical_field.x;
            clip_normal = elliptical_field.yz;
        }

        // `Clip::HardEdge`: inside or out, no partial coverage. The half-open
        // rule matches the SDF's own sign convention: a fragment on the boundary
        // is inside. `Clip::AntiAlias` feathers the boundary.
        if clip_hard {
            coverage = select(0.0, 1.0, clip_dist <= 0.0);
        } else {
            let clip_derivatives = ScreenDerivatives(
                to_local * world_derivatives.dx,
                to_local * world_derivatives.dy,
            );
            coverage = sdfToAlpha(clip_dist, clip_derivatives, clip_normal);
        }
    }

    // Fully clipped-out fragments are DISCARDED, not merely made
    // transparent.
    //
    // Returning zero alpha is enough for `SrcOver` because nothing is
    // contributed either way, but not for a destination-destructive mode.
    // A TRANSPARENT SOURCE still zeroes or replaces the destination there:
    // `Clear` is `(Zero, Zero)`, `Src` is `(One, Zero)`, `SrcIn` is
    // `(DstAlpha, Zero)`, and `DstIn` is `(Zero, SrcAlpha)`, which reads
    // source alpha as zero and scales the destination to nothing. So
    // `alpha = 0` is not equivalent to being clipped, and a full-surface
    // `Clear` through a rounded clip wiped the clip's whole bounding box,
    // corners included.
    //
    // The threshold is zero, not "small". At any partial coverage
    // the fragment must still reach the blender: `sdfToAlpha` feathers the
    // edge, and discarding a fringe fragment because its coverage is
    // merely low would harden every anti-aliased clip.
    if coverage <= 0.0 {
        discard;
    }
    return coverage;
}
