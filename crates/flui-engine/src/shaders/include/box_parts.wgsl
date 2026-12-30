// The two parts a box is drawn in: the ring its edge lies in, and the middle, an octagon whose
// every pixel the box covers whole. A pixel of the middle takes the colour and pays nothing for
// the edge. A band covers no pixel of its middle, which is not drawn at all.
//
// `quad::BOX` (`replay/quad.rs`) names each corner by its place in the unit square plus twice its
// part, so the vertex layout is the plain quad's.

/// The parts a corner is named by: the outside of the ring, and the two points where the ring and
/// the middle meet at a corner of the box, one on its horizontal side and one on its vertical.
const BOX_PART_OUTSIDE: f32 = 0.0;
const BOX_PART_RING_VERTICAL: f32 = 2.0;
const BOX_PART_MIDDLE: f32 = 3.0;
const BOX_PART_MIDDLE_VERTICAL: f32 = 4.0;

/// Bit 3 of a box's `shape_flags`, set by the vertex stage: the pixel is one of the middle.
const BOX_FLAG_MIDDLE: u32 = 8u;

/// How far outside a box its edge is drawn, and how far inside it the middle begins, in device
/// pixels. The edge is a pixel wide and centred on the contour, so half a pixel would do for a
/// pixel's centre; a pass of four samples shades a pixel at its centre for a sample beside it.
const BOX_FRINGE: f32 = 1.5;

/// How far in from its sides the arc of a corner has its middle, in its radii:
/// `1 - 1 / sqrt(2)`.
const CORNER_DEPTH: f32 = 0.29289322;

/// A middle narrower than this or smaller than `BOX_MIDDLE_AREA`, in device pixels, is not worth
/// the pixels along its sides, which the card shades once for each part. The middle of a band,
/// which is not drawn, is worth it from `BAND_MIDDLE_AREA`.
const BOX_MIDDLE_SIDE: f32 = 8.0;
const BOX_MIDDLE_AREA: f32 = 1024.0;
const BAND_MIDDLE_AREA: f32 = 512.0;

/// The middle of a box: how far its sides lie in from the left, top, right and bottom of the box,
/// and how much of each side a corner (`[tl, tr, br, bl]`) cuts off.
struct BoxMiddle {
    insets: vec4<f32>,
    cuts: vec4<f32>,
}

/// The middle of a box whose edge, `width` wide, follows corners of circles or superellipses.
/// `fringe` is `BOX_FRINGE` in the units of the box.
///
/// A corner of radius `r` begins `r` in from each side. A chord between the points where the
/// middle's sides reach that far lies inside its arc, at every depth.
fn roundMiddle(radii: vec4<f32>, width: f32, fringe: f32) -> BoxMiddle {
    let inset = width + fringe;
    return BoxMiddle(vec4<f32>(inset), max(radii - inset, vec4<f32>(0.0)));
}

/// The rectangle inside a contour that lies `sides` in from the box, with corners of any radii on
/// each axis: the arc of a corner touches it, less the fringe, at the arc's middle. Cut by a
/// scissor it is a rectangle inside the contour still, which an octagon is not.
fn squareMiddle(sides: vec4<f32>, radii_x: vec4<f32>, radii_y: vec4<f32>, fringe: f32) -> BoxMiddle {
    let reach = vec4<f32>(
        max(radii_x.x, radii_x.w),
        max(radii_y.x, radii_y.y),
        max(radii_x.y, radii_x.z),
        max(radii_y.z, radii_y.w),
    );
    return BoxMiddle(sides + CORNER_DEPTH * reach + fringe, vec4<f32>(0.0));
}

/// `cuts` made so small that the two of each side leave a part of its `room`. The corners of a pill
/// meet, and a box the device grid made shorter than its two radii would have them cross, which
/// folds the middle over itself. The grid moves a side by at most half a pixel, and an arc leaves
/// its tangent by far less than the fringe there.
fn fittedCuts(cuts: vec4<f32>, room: vec2<f32>) -> vec4<f32> {
    let pairs = cuts + cuts.yzwx;
    let fit = room.xyxy / max(pairs, vec4<f32>(1e-6));
    return cuts * min(1.0, 0.999 * min(min(fit.x, fit.y), min(fit.z, fit.w)));
}

/// The scale of a box along each of its axes under the 2x2 map `linear`.
fn boxScale(linear: vec4<f32>) -> vec2<f32> {
    return max(vec2<f32>(length(linear.xy), length(linear.zw)), vec2<f32>(1e-18));
}

/// `BOX_FRINGE` in the units of a box under `linear`, in the direction in which it is widest.
/// Two sides lie nearer to each other under a skew than the box's scale says: by the area over
/// the length of the other side.
fn boxFringe(linear: vec4<f32>) -> f32 {
    let scale = boxScale(linear);
    // Its largest term first, as in `stepsThrough`: the area of a tiny map underflows.
    let widest = max(scale.x, scale.y);
    let turn = linear / widest;
    let area = abs(turn.x * turn.w - turn.y * turn.z);
    return BOX_FRINGE / (widest * max(area, 1e-12));
}

struct BoxCorner {
    /// The corner's place in the box, 0 to 1 and past them by the fringe.
    uv: vec2<f32>,
    /// `BOX_FLAG_MIDDLE`, or none.
    flags: u32,
}

/// The corner `named` of a box of `size` under `linear`. `is_band`: its middle is not covered.
///
/// A box too small to divide has the middle drawn over the whole of it, edge and all, as a quad
/// is, and a ring of no area.
fn boxCorner(
    named: vec2<f32>,
    size: vec2<f32>,
    linear: vec4<f32>,
    middle: BoxMiddle,
    is_band: bool,
) -> BoxCorner {
    let part = floor(named.x * 0.5);
    let corner = named - 2.0 * part;
    let unit = 1.0 / max(size, vec2<f32>(1e-6));
    let scale = boxScale(linear);
    let expand = BOX_FRINGE / scale * unit;

    let room = max(size - middle.insets.xy - middle.insets.zw, vec2<f32>(0.0));
    let extent = room * scale;
    let least_area = select(BOX_MIDDLE_AREA, BAND_MIDDLE_AREA, is_band);
    let is_divided =
        min(extent.x, extent.y) >= BOX_MIDDLE_SIDE && extent.x * extent.y >= least_area;

    var out: BoxCorner;
    out.uv = corner * (1.0 + 2.0 * expand) - expand;
    out.flags = 0u;
    if is_divided && part != BOX_PART_OUTSIDE {
        let is_right = corner.x > 0.5;
        let is_low = corner.y > 0.5;
        let fitted = fittedCuts(middle.cuts, room);
        let cuts = select(fitted.xy, fitted.wz, is_low);
        let cut = select(cuts.x, cuts.y, is_right);
        let is_vertical = part == BOX_PART_RING_VERTICAL || part == BOX_PART_MIDDLE_VERTICAL;
        let along = select(vec2<f32>(cut, 0.0), vec2<f32>(0.0, cut), is_vertical);
        let within = select(
            middle.insets.xy + along,
            size - middle.insets.zw - along,
            vec2<bool>(is_right, is_low),
        );
        let is_middle = part >= BOX_PART_MIDDLE;
        // The middle of a band is a polygon of no area.
        out.uv = select(within, size * 0.5, is_middle && is_band) * unit;
        out.flags = select(0u, BOX_FLAG_MIDDLE, is_middle);
    }
    return out;
}
