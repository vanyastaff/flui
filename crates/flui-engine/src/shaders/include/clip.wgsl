// What a clip leaves of a pixel, by the shape its draw carries or by
// the mask bound to it. Every primitive that can be clipped reads this one
// definition, so all of them agree on what a clip means.

/// False in a pipeline whose draws nothing cuts but their scissor: the compiler folds the clip to 1. A
/// fragment pays for the clip's registers even where it never reads them.
override may_be_clipped: bool = true;

/// The part of a pixel a straight line leaves on its inner side, and the
/// length of the line within the pixel.
struct LineCut {
    inside: f32,
    chord: f32,
}

/// The pixel cut by a line `distance` from its centre, negative inside, where
/// `run` is how the distance changes along each screen axis, a unit vector.
///
/// Exact at every angle: the line leaves a trapezoid of the pixel on its far
/// side, or a triangle once it passes a corner.
fn cutByLine(distance: f32, run: vec2<f32>) -> LineCut {
    let steep = max(abs(run.x), abs(run.y));
    let slow = min(abs(run.x), abs(run.y));
    // From the line to the last corner it leaves.
    let left = max(0.5 * (steep + slow) - abs(distance), 0.0);
    let chord = min(1.0 / steep, left / max(steep * slow, 1e-12));
    let less = select(0.5 * left * chord, 0.5 - abs(distance) * chord, left > slow);
    return LineCut(select(less, 1.0 - less, distance < 0.0), chord);
}

/// The area `shape` covers of the pixel at `position`, or for a hard clip
/// whether it holds the pixel's centre.
///
/// Beside the corners the area is what the two nearest sides leave. In a
/// corner it is what the tangent nearest the pixel leaves, less the sliver
/// between the tangent and the curve: a curve of the bend `k` falls `k x^2 / 2`
/// away from its tangent at `x` from where they touch, `k c^3 / 24` in all
/// over a chord `c`. It holds while no corner bends to much less than a pixel
/// (`ClipSlot::placed` draws a smaller one square).
///
/// `position` is the centre of the pixel but for the few `f32` its interpolation
/// rounds off. A pass begins on a whole pixel, so the centre itself is known,
/// and two hard shapes that share a side ask about one point whatever their
/// draws are.
fn clipShapeCoverage(shape: ClipShape, position: vec2<f32>) -> f32 {
    let centre = floor(position) + vec2<f32>(0.5);
    let at = shape.axes.xy * centre.x + shape.axes.zw * centre.y;
    let within_first = at - shape.first;
    let within_last = shape.last - at;
    let is_last = at.x > shape.turn_across;
    let after = vec2<bool>(is_last, at.y > select(shape.turn_down.x, shape.turn_down.y, is_last));
    // The corner on this side of both axes, and the pixel from its centre.
    let across_x = select(shape.radii_x.xw, shape.radii_x.yz, after.x);
    let across_y = select(shape.radii_y.xw, shape.radii_y.yz, after.x);
    let radii = select(
        vec2<f32>(across_x.x, across_y.x),
        vec2<f32>(across_x.y, across_y.y),
        after.y,
    );
    let past = radii - select(within_first, within_last, after);
    let hard = (shape.kind & CLIP_HARD) != 0u;
    // Either side may be the nearer of a corner's end, whichever `after`.
    let within = min(within_first, within_last);
    let holds_centre = all(within >= vec2<f32>(0.0));

    var coverage = 1.0;
    if radii.x > 0.0 && all(past > vec2<f32>(0.0)) {
        // The corner is the curve `|u| = 1` in its own norm. Its gradient there
        // is `u * flat / |u|` for either norm.
        let superellipse = (shape.kind & CLIP_SUPERELLIPSE) != 0u;
        // Past this many radii a pixel is outside, and its fourth power fits.
        let u = min(past / radii, vec2<f32>(1e4));
        let square = u * u;
        let norm_squared = select(square.x + square.y, length(square), superellipse);
        let flat = select(vec2<f32>(1.0), square / norm_squared, superellipse);
        let norm = sqrt(norm_squared);
        let gradient = u * flat / (norm * radii);
        let outward = select(-gradient, gradient, after);
        // The same in the screen's pixels.
        let slope = vec2<f32>(dot(outward, shape.axes.xy), dot(outward, shape.axes.zw));
        let steepness = length(slope);
        let normal = slope / steepness;
        let along = (shape.axes.zw * normal.x - shape.axes.xy * normal.y) / radii;
        let bend = select(1.0, 3.0, superellipse) * dot(flat, along * along) / steepness;
        let cut = cutByLine((norm - 1.0) / steepness, normal);
        // The corner may reach the opposite side of the box, as in a quarter
        // circle, and end in the pixel that side cuts.
        let opposite = saturate(0.5 + select(within_last, within_first, after));
        coverage = select(
            max(cut.inside - bend * cut.chord * cut.chord * cut.chord / 24.0, 0.0)
                * opposite.x * opposite.y,
            // A centre on an open side is out by one `f32`, which the norm of a
            // wide corner rounds off.
            select(0.0, 1.0, holds_centre && norm <= 1.0),
            hard,
        );
    } else {
        if hard {
            coverage = select(0.0, 1.0, holds_centre);
        } else if any(within < vec2<f32>(0.7072)) {
            // A side of the box is within the half diagonal of a pixel. A box
            // thinner than the pixel leaves no more of it than its own width.
            let size = shape.last - shape.first;
            let across = min(cutByLine(-within.x, shape.axes.xz).inside, size.x);
            let down = min(cutByLine(-within.y, shape.axes.yw).inside, size.y);
            coverage = across * down;
        }
    }
    return coverage;
}

/// Where a point of the screen lies from the `middle` of a shape of these `axes`: within 1 of 0
/// on both, it is in the middle (`isInMiddle`).
fn placeInShape(axes: vec4<f32>, middle: vec4<f32>, position: vec2<f32>) -> vec2<f32> {
    return (axes.xy * position.x + axes.zw * position.y) * middle.xy + middle.zw;
}

/// Whether a pixel is in the middle of its clip, which covers it whole. Most of what a clip
/// holds is, and none of it needs the shape. A place that is no number is not within 1.
fn isInMiddle(place: vec2<f32>) -> bool {
    return all(abs(place) < vec2<f32>(1.0));
}

/// Coverage of the clip bound to a draw, or of the shape it carries; 1 under
/// neither.
///
/// A pixel the clip leaves nothing of is discarded, not only made transparent:
/// a transparent source still zeroes or replaces the destination under a
/// destination-destructive mode (`Clear`, `Src`, `SrcIn`, `DstIn`), so a
/// full-surface `Clear` through a rounded clip would wipe the clip's whole
/// bounding box. The threshold is zero, not small: a pixel of any partial
/// coverage must reach the blender.
///
/// It keeps a single return and a single discard at its exit: early returns
/// beside a `discard` are an error of FXC's (`0x80004005`, "argument pulled
/// into unrelated predicate") on Direct3D 12.
fn clipAlpha(attachment_pos: vec2<f32>, world_pos: vec2<f32>, shape: ClipShape) -> f32 {
    var coverage = 1.0;
    if may_be_clipped {
        if readsClipMask() {
            coverage = finalClipCoverage(attachment_pos);
        } else if !isInMiddle(placeInShape(shape.axes, shape.middle, world_pos)) {
            coverage = clipShapeCoverage(shape, world_pos);
        }
    }
    if may_be_clipped && coverage <= 0.0 {
        discard;
    }
    return coverage;
}
