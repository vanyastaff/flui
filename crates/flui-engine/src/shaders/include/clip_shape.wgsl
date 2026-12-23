/// The rounded shape that cuts a draw (`record::clip_slot::ClipSlot`).
///
/// It is measured in pixels along its own two axes: a coordinate of a point is
/// how many pixels it lies from a line of that axis through the origin of the
/// screen, whatever maps the shape to the screen. So a step to the next pixel
/// moves a coordinate by a unit vector's component, and what a point has over
/// a side is how many pixels it lies within it.
struct ClipShape {
    // Of the first side along each axis, the left and the top.
    first: vec2<f32>,
    // Of the last side along each axis, the right and the bottom.
    last: vec2<f32>,
    // Of the corners, clockwise from the top left. A square one has neither.
    radii_x: vec4<f32>,
    radii_y: vec4<f32>,
    // How both coordinates change by a pixel along the screen's x, then its y.
    axes: vec4<f32>,
    // Where each axis passes from the corners of its first side to those of its last.
    turn: vec2<f32>,
    // `CLIP_*` bits; 0 for no clip.
    kind: u32,
    // The blend mode of a path batch, read by `foldedBlendMode`.
    folded_mode: u32,
}

/// A corner is an `n = 4` superellipse in place of an ellipse.
const CLIP_SUPERELLIPSE: u32 = 2u;
/// `Clip::HardEdge`: a pixel is in or out by its centre.
const CLIP_HARD: u32 = 4u;
