//! What a build with debug assertions checks of a bounded drawing: that its ink stayed in the
//! bound its painter stated (ADR-0490 §4).

use flui_foundation::geometry::{Matrix4, Rect};

use crate::display_list::{DrawCommand, DrawOp, InkedArea};

/// How far ink may lie past its bound: more than a layout and a painter that add the same lengths
/// in another order differ by, and far under a pixel.
const TOLERANCE: f64 = 0.05;

/// Panics where one of `drawing`, the commands made under the bound `stated` where the canvas
/// stood at `transform`, surely inks a place outside it.
///
/// Silent of a command under a clip or a layer among them, which may hide it, and of one under a
/// turn, whose ink does not touch the sides of its box, but for a fill of the whole canvas, which a
/// turn leaves everywhere.
///
/// The panic names the painter's fault, so it is no `BUG:` of this crate's
/// (`docs/PANIC-POLICY.md`).
pub(super) fn refuse_ink_outside<'list>(
    drawing: impl Iterator<Item = DrawCommand<'list>>,
    stated: Rect<f64>,
    transform: &Matrix4,
) {
    let bound = transform.transform_rect(&stated);
    if !bound.is_finite() {
        return;
    }
    let bound = bound.expand(TOLERANCE);
    // Whether a clip or a layer is open, and whether one was around each save that is.
    let (mut hidden, mut around) = (false, Vec::new());
    for command in drawing {
        match command.op {
            DrawOp::Save => around.push(hidden),
            DrawOp::SaveLayer { .. } => around.push(std::mem::replace(&mut hidden, true)),
            DrawOp::Restore | DrawOp::RestoreLayer => hidden = around.pop().unwrap_or(true),
            DrawOp::ClipRect { .. }
            | DrawOp::ClipRRect { .. }
            | DrawOp::ClipRSuperellipse { .. }
            | DrawOp::ClipPath { .. } => hidden = true,
            _ if hidden => {}
            op => {
                let inked_area = command.surely_inks();
                let stays = match inked_area {
                    InkedArea::Everywhere => false,
                    InkedArea::Within(ink) if stands_upright(command.transform) => {
                        bound.contains_rect(&command.transform.transform_rect(&ink))
                    }
                    InkedArea::Within(_) | InkedArea::Unknown => true,
                };
                assert!(
                    stays,
                    "draw_within({stated:?}) draws outside its bounds: {op:?} inks \
                     {inked_area:?} under {:?}",
                    command.transform
                );
            }
        }
    }
}

/// Whether the plane part of `matrix` moves and scales alone, by no zero factor.
fn stands_upright(matrix: &Matrix4) -> bool {
    let [x_x, x_y, _, _, y_x, y_y, ..] = matrix.m;
    x_y == 0.0 && y_x == 0.0 && x_x != 0.0 && y_y != 0.0
}
