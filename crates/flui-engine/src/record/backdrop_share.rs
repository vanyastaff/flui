//! Which filters of a backdrop group one run of their chain serves (ADR-0230).
//!
//! The filters of a group read one backdrop, so two that run one chain read the same pixels
//! wherever their boxes meet, and the chain run over a box that holds both gives each what its own
//! run would. One run spares the other's passes and the halo both read, and filters the pixels
//! between them: a row of cards shares, a bar at the top and one at the bottom do not.

use flui_foundation::geometry::Rect;

use crate::record::{
    backdrop_plan::Draw,
    command_ir::{BackdropOp, ImageFilterPass},
};

/// The pixels a chain reads in the time its passes take to start: what a run spared is worth
/// beside the pixels it would have read.
const STARTING_PIXELS: f64 = 131_072.0;

/// The runs a filter is held against, the latest first: what bounds a group of any size.
const HELD_AGAINST: usize = 32;

/// A run of a chain over the boxes of one or more filters.
#[derive(Debug)]
pub(crate) struct SharedRun {
    /// The item whose chain it runs.
    pub(crate) item: usize,
    pub(crate) draw: Draw,
    /// Where it stands among the frame's runs once the group is lowered.
    pub(crate) place: u32,
    /// The run that took this one's place, itself while none has.
    serves: usize,
}

/// Adds a run of `items[item]`'s chain that draws `draw` and joins it with the runs it is cheaper
/// together with. `redrawn` plans one of `item`'s chain over another output, `None` where it has
/// no plan.
pub(crate) fn add<'a>(
    runs: &mut Vec<SharedRun>,
    item: usize,
    draw: Draw,
    op_of: impl Fn(usize) -> &'a BackdropOp,
    redrawn: impl Fn(&BackdropOp, Rect<f64>) -> Option<Draw>,
) {
    let mut added = runs.len();
    runs.push(SharedRun {
        item,
        draw,
        place: 0,
        serves: added,
    });
    if !op_of(item).chain.iter().all(is_the_same_in_every_frame) {
        return;
    }
    // A run that grew may now be worth joining with one that the last filter was too far from:
    // the last card of a row closes it, and the row joins the one above.
    'grown: loop {
        let live = (0..runs.len())
            .rev()
            .filter(|&at| at != added && runs[at].serves == at)
            .take(HELD_AGAINST);
        for other in live {
            let (one, two) = (&runs[added], &runs[other]);
            let (op, held) = (op_of(one.item), op_of(two.item));
            if op.layer_clip_bounds != held.layer_clip_bounds
                || !is_cheaper_together(&one.draw, &two.draw)
                || op.chain != held.chain
            {
                continue;
            }
            let output = one.draw.output.union(&two.draw.output);
            if let Some(draw) = redrawn(held, output) {
                runs[other].draw = draw;
                runs[added].serves = other;
                added = other;
                continue 'grown;
            }
        }
        return;
    }
}

/// The run that serves what `runs[at]` was added for.
pub(crate) fn serving(runs: &[SharedRun], mut at: usize) -> usize {
    while runs[at].serves != at {
        at = runs[at].serves;
    }
    at
}

fn is_cheaper_together(one: &Draw, two: &Draw) -> bool {
    if one.read.is_none() || two.read.is_none() {
        return false;
    }
    let (one, two) = (one.copy.bounds(), two.copy.bounds());
    let area = |rect: Rect<f64>| rect.width() * rect.height();
    area(one.union(&two)) <= area(one) + area(two) + STARTING_PIXELS
}

/// Whether what `pass` draws at a pixel is the same whatever frame it draws: a program reads the
/// box of its content, and a resample the texels of a frame laid where its own demand starts. A
/// new pass kind says here which it is.
fn is_the_same_in_every_frame(pass: &ImageFilterPass) -> bool {
    match pass {
        ImageFilterPass::Blur { .. }
        | ImageFilterPass::Morph { .. }
        | ImageFilterPass::ColorMatrix(_)
        | ImageFilterPass::Lut(_) => true,
        ImageFilterPass::Program(_)
        | ImageFilterPass::Resample { .. }
        | ImageFilterPass::Projective(_) => false,
    }
}
