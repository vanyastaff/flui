/// The shape that cuts a draw, a box of round or square corners
/// (`record::clip_slot::ClipSlot`).
///
/// It is measured in pixels along its own two axes: a coordinate of a point is
/// how many pixels it lies from a line of that axis through the origin of the
/// screen, whatever maps the shape to the screen. So a step to the next pixel
/// moves a coordinate by a unit vector's component, and what a point has over
/// a side is how many pixels it lies within it.
struct ClipShape {
    // Of the first side along each axis.
    first: vec2<f32>,
    // Of the last side along each axis.
    last: vec2<f32>,
    // Of the corners: of both first sides, then in turn around the box from the
    // last side of the first axis. A square one has neither.
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
    // How both coordinates change by a pixel along the screen's x, then its y.
    axes: vec4<f32>,
    // Where the second axis passes from the corner of its first side to that of
    // its last: beside the first side of the first axis, and beside the last.
    turn_down: vec2<f32>,
    // Where the first axis passes from the corners of its first side to those of its last.
    turn_across: f32,
    // `CLIP_*` bits, 0 for no clip; from `CLIP_MODE_SHIFT` up the blend mode of a
    // path batch, read by `foldedBlendMode`.
    kind: u32,
    // The box in which the shape covers each pixel whole (`isInMiddle`).
    middle: vec4<f32>,
}

/// Any shape at all.
const CLIP_ROUNDED: u32 = 1u;
/// A corner is an `n = 4` superellipse in place of an ellipse.
const CLIP_SUPERELLIPSE: u32 = 2u;
/// `Clip::HardEdge`: a pixel is in or out by its centre.
const CLIP_HARD: u32 = 4u;
/// Where the blend mode of a path batch stands in `kind`.
const CLIP_MODE_SHIFT: u32 = 8u;
