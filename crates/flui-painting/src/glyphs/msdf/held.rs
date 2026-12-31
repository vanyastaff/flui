//! Whether a field draws the outline it was made from.
//!
//! A field is exact at its texels and mixed between them, and where a stroke or the gap beside one is about a
//! texel wide the mix cuts it off. No property of a face foretells that, so the field is read back where its
//! outline runs: there it has to be a half.

use zeno::Point;

use super::{FlatSegment, lerp_pt, texels::FieldBox};

/// How far a field may draw an edge from its outline, in the texels of a field of the canonical size: half a
/// pixel of a letter of 480 pixels.
const STRAY: f32 = 0.05;

/// How long a piece of the outline may stray farther, in texels of the field. Two contours that meet in a point
/// or run into each other always do so there, for two texels or so; a stroke that is lost strays
/// along its length.
const PIECE: f32 = 3.0;

/// How much of a piece each texel takes back that lies where it should. The edge of a thin slanted stroke is
/// right wherever it passes a texel and strays between them, and is one piece for all that.
const BACK: f32 = 0.5;

/// How far apart the outline is looked at, in texels of the field.
const STEP: f32 = 0.5;

/// Whether `texels`, the field of `outline` in `field`, draws each edge where it is but for pieces of up to
/// [`PIECE`]; `fineness` texels are one of the canonical size.
pub(super) fn is_held(
    outline: &[FlatSegment],
    texels: &[[u8; 4]],
    field: &FieldBox,
    fineness: f32,
) -> bool {
    let stray = STRAY * fineness * field.inv_range * 255.0;
    let mut piece = 0.0f32;
    let mut last: Option<&FlatSegment> = None;
    for segment in outline {
        // A contour the union has turned round keeps the order of its segments, and so runs from its end.
        let follows = |last: &FlatSegment| joins(last.p1, segment.p0) || joins(last.p0, segment.p1);
        if !last.is_some_and(follows) {
            piece = 0.0;
        }
        last = Some(segment);
        let steps = (segment.len / STEP).ceil().max(1.0);
        let step_len = segment.len / steps;
        for step in 0..steps as usize {
            let at = lerp_pt(segment.p0, segment.p1, (step as f32 + 0.5) / steps);
            if (drawn(texels, field, at) - 127.5).abs() > stray {
                piece += step_len;
            } else {
                piece = (piece - BACK * step_len).max(0.0);
            }
            if piece > PIECE {
                return false;
            }
        }
    }
    true
}

fn joins(one: Point, other: Point) -> bool {
    one.x == other.x && one.y == other.y
}

/// What the shader reads at `at`: the channels mixed between the texels, then their median. The outline lies
/// at least two texels inside its field, but a font may set it so far out that a coordinate is rounded by
/// more than that, so what is read is kept inside.
fn drawn(texels: &[[u8; 4]], field: &FieldBox, at: Point) -> f32 {
    let across = (at.x - field.left as f32 - 0.5).clamp(0.0, field.width as f32 - 1.0);
    let down = (field.top as f32 - at.y - 0.5).clamp(0.0, field.height as f32 - 1.0);
    let col = (across as usize).min(field.width - 2);
    let row = (down as usize).min(field.height - 2);
    let (part_x, part_y) = (across - col as f32, down - row as f32);
    let nw = row * field.width + col;
    let around = [nw, nw + 1, nw + field.width, nw + field.width + 1].map(|at| texels[at]);
    let [red, green, blue] = std::array::from_fn(|channel| {
        let [nw, ne, sw, se] = around.map(|texel| f32::from(texel[channel]));
        let (north, south) = ((ne - nw).mul_add(part_x, nw), (se - sw).mul_add(part_x, sw));
        (south - north).mul_add(part_y, north)
    });
    red.min(green).max(red.max(green).min(blue))
}
