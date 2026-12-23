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

/// Distance and unit outward normal `(d, n.x, n.y)` of a clip's shape of `kind`
/// at `p` from its centre.
fn clipField(
    kind: u32,
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    radii_y: vec4<f32>,
) -> vec3<f32> {
    var field = vec3<f32>(0.0);
    if kind == 1u {
        field = vec3<f32>(
            sdRoundedBox(p, half_size, radii),
            sdRoundedBoxNormal(p, half_size, radii),
        );
    } else if kind == 2u {
        field = vec3<f32>(
            sdRoundedSuperellipse(p, half_size, radii),
            sdRoundedSuperellipseNormal(p, half_size, radii),
        );
    } else {
        field = ellipticalRoundedBoxField(p, half_size, radii, radii_y);
    }
    return field;
}

/// The area a clip's shape covers of the pixel whose centre is `p` from the
/// shape's and whose sides are `pixel`, in the shape's space.
///
/// Each quarter of the pixel takes the area the nearest side leaves of it, and
/// no more than the four sides of the box leave: exact along a straight side,
/// at a square corner on the axes and for a band thinner than a pixel. At a
/// round corner the side stands for the curve, and over half a pixel's width it
/// leaves a quarter of the error it would over a whole one. The nearest side is
/// found in the shape's space, so where a mapping squeezes a corner sharp the
/// chain takes a mask (`ClipSlotLayout::is_as_near_as_a_mask`).
fn clipShapeArea(
    kind: u32,
    p: vec2<f32>,
    half_size: vec2<f32>,
    radii: vec4<f32>,
    radii_y: vec4<f32>,
    pixel: ScreenDerivatives,
) -> f32 {
    let quarter = ScreenDerivatives(0.5 * pixel.dx, 0.5 * pixel.dy);
    var area = 0.0;
    for (var index = 0u; index < 4u; index++) {
        let side = vec2<f32>(f32(index & 1u), f32(index >> 1u)) - 0.5;
        let at = p + side.x * quarter.dx + side.y * quarter.dy;
        let field = clipField(kind, at, half_size, radii, radii_y);
        // The part of the quarter between the box's two sides on each axis.
        let nearer = abs(at) - half_size;
        let farther = -abs(at) - half_size;
        let across = edgeArea(nearer.x, quarter, vec2<f32>(1.0, 0.0))
            + edgeArea(farther.x, quarter, vec2<f32>(1.0, 0.0)) - 1.0;
        let down = edgeArea(nearer.y, quarter, vec2<f32>(0.0, 1.0))
            + edgeArea(farther.y, quarter, vec2<f32>(0.0, 1.0)) - 1.0;
        area += min(
            edgeArea(field.x, quarter, field.yz),
            max(across, 0.0) * max(down, 0.0),
        );
    }
    return 0.25 * area;
}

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
/// and `device_to_local` maps them into clip-local space, so an edge feathers
/// across the device pixels it crosses, each by the area the shape covers of it
/// (`clipShapeArea`): what the samples of a coverage mask count.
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

        let to_local = mat2x2<f32>(device_to_local.xy, device_to_local.zw);
        let clip_half = clip_bounds.zw * 0.5;
        let clip_p = to_local * world_pos + local_origin.xy - (clip_bounds.xy + clip_half);
        // The pixel's sides in the shape's space, taken from derivatives of
        // uniform control flow, and how far it reaches from its centre there.
        let pixel = ScreenDerivatives(
            to_local * world_derivatives.dx,
            to_local * world_derivatives.dy,
        );
        let reach = 0.5 * (abs(pixel.dx) + abs(pixel.dy));

        // A pixel inside the box and level with no corner is inside the shape,
        // as nearly all of a large one are, and pays for no field.
        let beyond = abs(clip_p) - clip_half;
        let radii_y = select(clip_radii, clip_radii_y, clip_kind == 3u);
        let corner = vec2<f32>(
            max(max(clip_radii.x, clip_radii.y), max(clip_radii.z, clip_radii.w)),
            max(max(radii_y.x, radii_y.y), max(radii_y.z, radii_y.w)),
        );
        let level = beyond > -(corner + reach);
        if any(beyond > -reach) || all(level) {
            let dist = clipField(clip_kind, clip_p, clip_half, clip_radii, clip_radii_y).x;
            // Past this distance no point of the pixel is on the edge. The
            // distance to a superellipse is one of first order, up to a fifth
            // longer than the true one inside it.
            let clear = 1.2 * length(reach);
            if clip_hard || abs(dist) >= clear {
                // `Clip::HardEdge`, or a pixel clear of the edge: inside or
                // out, no partial coverage. The half-open rule matches the
                // SDF's own sign convention: a centre on the boundary is inside.
                coverage = select(0.0, 1.0, dist <= 0.0);
            } else {
                coverage = clipShapeArea(
                    clip_kind,
                    clip_p,
                    clip_half,
                    clip_radii,
                    clip_radii_y,
                    pixel,
                );
            }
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
    // the fragment must still reach the blender: `edgeArea` feathers the
    // edge, and discarding a fringe fragment because its coverage is
    // merely low would harden every anti-aliased clip.
    if coverage <= 0.0 {
        discard;
    }
    return coverage;
}
