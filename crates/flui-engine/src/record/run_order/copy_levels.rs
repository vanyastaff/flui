//! The draws of a segment in the order that takes the fewest copies of what is drawn.
//!
//! A quad that reads what is under it ([`DrawRun::ReadingImage`]) needs a copy taken after everything
//! it lies on and before itself. A page of cards records each as a ground, such a quad and a label on
//! it, so in the recorded order every card needs a copy of its own. Draws that share no pixel give the
//! same image in any order, and only a draw that lies on another has to wait for it. So each draw has
//! a level, the number of copies taken before it: that of the highest draw under it, and one more
//! for a quad that reads. All quads of a level are drawn from one copy, as none of them lies on
//! another, whatever cuts them, and the page needs as many copies as its highest pile of such quads, which no order
//! goes below.

use super::{BLOCK, MAX_BLOCKS, cut_alike, extend};
use crate::record::{
    command_ir::{DrawRun, DrawSegment, RecordedRun},
    ink::PixelBox,
};

/// The most pieces a run is cut into: past them it is one piece of the highest level its draws have.
const MAX_PIECES: usize = 8;

/// The draws that wait for a copy, by the pixels each may change.
#[derive(Debug, Default)]
struct CopyWaiters {
    draws: Vec<(PixelBox, usize)>,
    /// What each [`BLOCK`] of them come to: a box around them and the highest level.
    blocks: Vec<(PixelBox, usize)>,
    /// The level of every draw that meets none of them.
    floor: usize,
}

impl CopyWaiters {
    fn clear(&mut self) {
        self.draws.clear();
        self.blocks.clear();
        self.floor = 0;
    }

    /// The highest level of what is drawn under `ink`.
    fn level_under(&self, ink: PixelBox) -> usize {
        let mut highest = self.floor;
        for (block, (around, level)) in self.blocks.iter().enumerate() {
            if *level > highest && around.meets(ink) {
                let draws = self.draws.iter().skip(block * BLOCK).take(BLOCK);
                let met = draws.filter(|(drawn, _)| drawn.meets(ink));
                highest = met.map(|(_, level)| *level).fold(highest, usize::max);
            }
        }
        highest
    }

    /// Adds a draw of `level`. Past as many as one draw is compared with, all that come after wait for
    /// the copies of every one before, which costs a copy and bounds the walk.
    fn add(&mut self, ink: PixelBox, level: usize) {
        if level <= self.floor {
            return;
        }
        if self.draws.len() == BLOCK * MAX_BLOCKS {
            let top = self.blocks.iter().map(|(_, level)| *level);
            self.floor = top.fold(level, usize::max);
            self.draws.clear();
            self.blocks.clear();
            return;
        }
        if self.draws.len().is_multiple_of(BLOCK) {
            self.blocks.push((PixelBox::EMPTY, 0));
        }
        self.draws.push((ink, level));
        if let Some((around, highest)) = self.blocks.last_mut() {
            *around = around.union(ink);
            *highest = level.max(*highest);
        }
    }
}

/// Draws that follow each other in one run and wait for the same copies.
#[derive(Debug)]
struct Piece {
    /// The level, whether it does not read, and its place in the recorded order: what the pieces are
    /// sorted by. Quads that read come first of their level: they lie on none of it.
    place: (usize, bool, usize),
    run: RecordedRun,
}

/// The scratch of [`Self::order`], kept between segments.
#[derive(Debug, Default)]
pub(super) struct CopyLevels {
    copy_waiters: CopyWaiters,
    /// The highest level of what is ordered so far.
    top: usize,
    /// The boxes of one run's draws.
    drawn: Vec<PixelBox>,
    pieces: Vec<Piece>,
    /// Where each quad over a texture goes in its arena.
    places: Vec<usize>,
}

impl CopyLevels {
    /// Puts the draws of `segment` in the order of their levels, each level in the recorded one, with
    /// the quads of a level that read next to each other: in one run, or in one for each stretch that one mask cuts, which
    /// share a copy. A run whose draws have several levels comes apart.
    pub(super) fn order(&mut self, segment: &mut DrawSegment) {
        let Some(first) = segment.runs.iter().position(|run| reads(&run.kind)) else {
            return;
        };
        self.copy_waiters.clear();
        self.top = 0;
        self.pieces.clear();
        for at in first..segment.runs.len() {
            let mut run = segment.runs[at].clone();
            run.shares_copy = false;
            self.raise(segment, run);
        }
        self.pieces.sort_unstable_by_key(|piece| piece.place);
        segment.runs.truncate_unbounded(first);
        self.lay_out_quads(segment);

        let mut last = None;
        for Piece { place, run } in self.pieces.drain(..) {
            // The quads of a level that read are the first of it.
            let (level, is_after_them, _) = place;
            let of = (!is_after_them).then_some(level);
            let ink = run.ink.unwrap_or(PixelBox::EVERYWHERE);
            segment.runs.push_unbounded(run);
            let at = segment.runs.len() - 1;
            if of.is_some() && of == last {
                if cut_alike(&segment.runs[at - 1], &segment.runs[at]) {
                    extend(&mut segment.runs, at - 1, at, ink);
                    segment.runs.truncate_unbounded(at);
                } else {
                    segment.runs[at].shares_copy = true;
                }
            }
            last = of;
        }
    }

    /// Cuts `run` into pieces of one level each.
    fn raise(&mut self, segment: &DrawSegment, mut run: RecordedRun) {
        let range = run.kind.range();
        let reads = reads(&run.kind);
        let whole = run.ink.unwrap_or_else(|| segment.ink_of(&run.kind));
        // One pass smooths what four samples do between two quads that read (`are_smoothed`).
        if segment.run_draws_tessellated_edges(&run.kind) {
            run.ink = Some(whole);
            self.push(run, self.top);
            return;
        }
        // The steps by which the draws of a run keep their coverage apart are counted together.
        let is_one = range.len() < 2 || run.single_coverage_steps > 0;
        if !reads {
            let level = self.copy_waiters.level_under(whole);
            if is_one || level == self.copy_waiters.floor {
                run.ink = Some(whole);
                self.push(run, level);
                return;
            }
        }
        let before = self.pieces.len();
        let mut drawn = std::mem::take(&mut self.drawn);
        segment.ink_of_each(&run.kind, &mut drawn);
        if drawn.len() != range.len() {
            // Boxes that are not finite, or several to a draw.
            drawn.clear();
            drawn.push(whole);
        }
        let is_whole = drawn.len() < range.len();
        for (at, &ink) in range.clone().zip(&drawn) {
            let level = self.copy_waiters.level_under(ink) + usize::from(reads);
            let kind = if is_whole {
                run.kind.clone()
            } else {
                run.kind.with_range(at..at + 1)
            };
            if at > range.start
                && !reads
                && let Some(piece) = self.pieces.last_mut()
                && piece.place.0 == level
            {
                piece.run.kind = piece.run.kind.joined_by(&kind);
                piece.run.reach_further(Some(ink));
                self.copy_waiters.add(ink, level);
                continue;
            }
            let (kind, ink) = (kind, Some(ink));
            self.push(
                RecordedRun {
                    kind,
                    ink,
                    ..run.clone()
                },
                level,
            );
        }
        self.drawn = drawn;
        if !reads && self.pieces.len() - before > MAX_PIECES {
            let levels = self.pieces.drain(before..).map(|piece| piece.place.0);
            let highest = levels.fold(0, usize::max);
            run.ink = Some(whole);
            self.push(run, highest);
        }
    }

    fn push(&mut self, run: RecordedRun, level: usize) {
        self.copy_waiters
            .add(run.ink.unwrap_or(PixelBox::EVERYWHERE), level);
        self.top = self.top.max(level);
        let place = (level, !reads(&run.kind), self.pieces.len());
        self.pieces.push(Piece { place, run });
    }

    /// Has the arena of quads over textures hold those that do not read and then those that do, both in
    /// the order they are drawn in: a run can then go on with the next one of its kind.
    fn lay_out_quads(&mut self, segment: &mut DrawSegment) {
        let images = &mut segment.external_images;
        self.places.clear();
        self.places.resize(images.len(), usize::MAX);
        let mut next = 0;
        for reading in [false, true] {
            let pieces = self.pieces.iter_mut().map(|piece| &mut piece.run);
            for run in segment.runs.iter_mut().chain(pieces) {
                if let DrawRun::ExternalImage(range) | DrawRun::ReadingImage(range) = &run.kind
                    && reads(&run.kind) == reading
                {
                    let range = range.clone();
                    run.kind = run.kind.with_range(next..next + range.len());
                    for place in &mut self.places[range] {
                        *place = next;
                        next += 1;
                    }
                }
            }
        }
        // No run draws the ones left.
        for place in &mut self.places {
            if *place == usize::MAX {
                *place = next;
                next += 1;
            }
        }
        for at in 0..images.len() {
            while self.places[at] != at {
                let to = self.places[at];
                images.swap(at, to);
                self.places.swap(at, to);
            }
        }
    }
}

const fn reads(run: &DrawRun) -> bool {
    matches!(run, DrawRun::ReadingImage(_))
}
