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

/// The part of the outline that may stray farther. Two contours that meet in a point or run into each other
/// always do so there, however fine the field is.
const PART: f32 = 0.04;

/// How far apart the outline is looked at, in texels.
const STEP: f32 = 0.5;

/// Whether `texels`, the field of `outline` in `field`, draws all of it but [`PART`] where it is; `fineness`
/// texels are one of the canonical size.
pub(super) fn is_held(
    outline: &[FlatSegment],
    texels: &[[u8; 4]],
    field: &FieldBox,
    fineness: f32,
) -> bool {
    let stray = STRAY * fineness * field.inv_range * 255.0;
    let (mut length, mut astray) = (0.0f32, 0.0f32);
    for segment in outline {
        let steps = (segment.len / STEP).ceil().max(1.0);
        for step in 0..steps as usize {
            let at = lerp_pt(segment.p0, segment.p1, (step as f32 + 0.5) / steps);
            length += segment.len / steps;
            if (drawn(texels, field, at) - 127.5).abs() > stray {
                astray += segment.len / steps;
            }
        }
    }
    astray <= PART * length
}

/// What the shader reads at `at`: the channels mixed between the texels, then their median. The outline lies
/// at least two texels inside its field.
fn drawn(texels: &[[u8; 4]], field: &FieldBox, at: Point) -> f32 {
    let across = at.x - field.left as f32 - 0.5;
    let down = field.top as f32 - at.y - 0.5;
    let (col, row) = (across.floor(), down.floor());
    let (part_x, part_y) = (across - col, down - row);
    let nw = row as usize * field.width + col as usize;
    let around = [nw, nw + 1, nw + field.width, nw + field.width + 1].map(|at| texels[at]);
    let [red, green, blue] = std::array::from_fn(|channel| {
        let [nw, ne, sw, se] = around.map(|texel| f32::from(texel[channel]));
        let (north, south) = ((ne - nw).mul_add(part_x, nw), (se - sw).mul_add(part_x, sw));
        (south - north).mul_add(part_y, north)
    });
    red.min(green).max(red.max(green).min(blue))
}
