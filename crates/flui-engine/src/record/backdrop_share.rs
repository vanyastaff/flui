//! Which filters of a backdrop group one run of their chain serves (ADR-0230).
//!
//! The filters of a group read one backdrop, so two that run one chain read the same pixels
//! wherever their boxes meet, and the chain run over a box that holds both gives each what its own
//! run would. One run spares the other's passes and the halo both read, and filters the pixels
//! between them: a row of cards shares, a bar at the top and one at the bottom do not.

use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;

use crate::record::{
    backdrop_plan::{Attachment, Draw, Geometry},
    command_ir::{BackdropOp, ImageFilterPass},
};

/// The pixels a chain reads in the time its passes take to start: what a run spared is worth
/// beside the pixels between two boxes.
pub(crate) const STARTING_PIXELS: f64 = 131_072.0;

/// The runs a filter is held against, the latest first: what bounds the work of a group whose
/// filters lie too far apart to share.
const HELD_AGAINST: usize = 32;

/// The runs of a group being planned.
#[derive(Debug, Default)]
pub(crate) struct SharedRuns {
    /// The runs that draw, in the order they were added.
    live: Vec<SharedRun>,
    /// For each filter added, the filter whose run took its own's place, itself while none has.
    serves: Vec<usize>,
    /// Where each filter's run stands among the frame's, once [`Self::settle`] placed it.
    places: Vec<u32>,
}

/// A run of a chain over the boxes of one filter or of several.
#[derive(Debug)]
pub(crate) struct SharedRun {
    /// The filter it was added for.
    pub(crate) filter: usize,
    /// The item whose chain it runs.
    pub(crate) item: usize,
    pub(crate) draw: Draw,
}

impl SharedRuns {
    /// Adds a run of the chain of `op_of(item)`, which draws `draw` on `attachment`, joins
    /// it with the runs it is cheaper together with, and answers the filter it was added for.
    pub(crate) fn add<'a>(
        &mut self,
        item: usize,
        draw: Draw,
        attachment: Attachment,
        op_of: impl Fn(usize) -> &'a BackdropOp,
    ) -> usize {
        let filter = self.serves.len();
        self.serves.push(filter);
        self.places.push(0);
        let mut added = SharedRun { filter, item, draw };
        let op = op_of(item);
        if op.chain.iter().all(is_the_same_in_every_frame) {
            // A run that grew may now be worth joining with one that the last filter was too far
            // from: the last card of a row closes it, and the row joins the one above.
            while let Some((at, draw)) = self.joined(&added, op, attachment, &op_of) {
                let other = self.live.remove(at);
                self.serves[added.filter] = other.filter;
                added = SharedRun { draw, ..other };
            }
        }
        self.live.push(added);
        filter
    }

    /// The live run `added` is cheaper together with and what the two draw.
    fn joined<'a>(
        &self,
        added: &SharedRun,
        op: &BackdropOp,
        attachment: Attachment,
        op_of: impl Fn(usize) -> &'a BackdropOp,
    ) -> Option<(usize, Draw)> {
        let held = self.live.iter().enumerate().rev().take(HELD_AGAINST);
        held.filter(|(_, other)| is_cheaper_together(&added.draw, &other.draw))
            .filter(|(_, other)| {
                let held = op_of(other.item);
                op.layer_clip_bounds == held.layer_clip_bounds && op.chain == held.chain
            })
            .find_map(|(at, other)| {
                let output = added.draw.output.union(&other.draw.output);
                Some((at, Geometry::drawn_over(op, output, attachment)?))
            })
    }

    /// Puts the runs `is_first` says yes to before the others, each part in its order, and answers how
    /// many they are.
    pub(crate) fn put_first(&mut self, mut is_first: impl FnMut(&SharedRun) -> bool) -> usize {
        let mut first = 0;
        for at in 0..self.live.len() {
            if is_first(&self.live[at]) {
                self.live[first..=at].rotate_right(1);
                first += 1;
            }
        }
        first
    }

    /// Hands each run that draws to `place`, which stands the first at `first` among the frame's
    /// and each next one after it.
    pub(crate) fn settle(&mut self, first: u32, mut place: impl FnMut(SharedRun)) {
        for (run, at) in self.live.drain(..).zip(first..) {
            self.places[run.filter] = at;
            place(run);
        }
    }

    /// Where the run that serves `filter` stands among the frame's.
    pub(crate) fn place(&self, mut filter: usize) -> u32 {
        while self.serves[filter] != filter {
            filter = self.serves[filter];
        }
        self.places[filter]
    }

    /// Forgets the group.
    pub(crate) fn clear(&mut self) {
        self.live.clear();
        self.serves.clear();
        self.places.clear();
    }
}

fn is_cheaper_together(one: &Draw, two: &Draw) -> bool {
    if one.read.is_none() || two.read.is_none() {
        return false;
    }
    let (one, two) = (one.copy.bounds(), two.copy.bounds());
    let area = |rect: Rect<f64>| rect.width() * rect.height();
    area(one.union(&two)) <= area(one) + area(two) + STARTING_PIXELS
}

/// Whether what `pass` draws at a pixel is the same whatever frame it draws. A mirrored backdrop
/// fills the rows past its frame, which the device may cut short inside the blur, a repeated one
/// has the period of what the frame reads, a program reads the box of its content, and a resample
/// the texels of a frame laid where its own demand starts. A new pass kind says here which it is.
fn is_the_same_in_every_frame(pass: &ImageFilterPass) -> bool {
    match pass {
        ImageFilterPass::Blur { tile_mode, .. } => match tile_mode {
            TileMode::Clamp | TileMode::Decal => true,
            TileMode::Mirror | TileMode::Repeat => false,
        },
        ImageFilterPass::Morph { .. }
        | ImageFilterPass::ColorMatrix(_)
        | ImageFilterPass::Lut(_) => true,
        ImageFilterPass::Program(_)
        | ImageFilterPass::Resample { .. }
        | ImageFilterPass::Projective(_) => false,
    }
}
