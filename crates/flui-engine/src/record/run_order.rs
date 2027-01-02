//! The runs of a recorded segment, joined past the runs they do not meet
//! (ADR-0488), the one order every pass draws them in (ADR-0510).
//!
//! Recording starts a run wherever the kind of draw changes, so a list whose
//! rows each draw a card, a picture and a title records three runs a row. Two
//! draws that share no pixel give the same image in either order, so a run
//! that meets none of the runs drawn since the last one of its kind is drawn
//! with that one, and the list comes to three runs. Where it does meet one, the
//! last of its kind is drawn with it instead, if that one meets none of them:
//! the title of a page, recorded before its cards, draws with the titles on them.
//!
//! A run joins only the last run of its kind. The kind's instances therefore
//! keep the order they were recorded in: joining moves no instance, and every
//! range and offset into an arena stays as it was. Placed glyphs in a colour and in
//! a gradient lie in one arena and are one kind here: the pipeline that draws the
//! second draws the first too (ADR-0509 §5). Letters on the device grid are a kind
//! of their own.
//!
//! Where quads read what is under them, the draws are put in an order that takes few copies first ([`copy_levels`]).
//!
//! What cuts a draw is mostly in the draw itself, a scissor and the slot it
//! names, so runs under different clips join as well ([`cut_alike`]).

mod copies;
mod copy_levels;

use crate::{
    device::samples::SingleCoverage,
    record::{
        clip_chain::ClipForm,
        command_ir::{DrawRun, DrawSegment, RecordedRun, shared_scissors::SpanShare},
        ink::PixelBox,
    },
};
use flui_painting::paint::BlendMode;

/// The runs one block of [`PlacedBoxes::blocks`] bounds.
const BLOCK: usize = 16;

/// The blocks one span of [`PlacedBoxes::spans`] bounds.
const SPAN: usize = 8;

/// The most blocks one run is compared with, which bounds the walk by the
/// number of runs. A run that finds none of its kind within them starts a new
/// one.
const MAX_BLOCKS: usize = 64;

/// How many kinds of run there are ([`kind_index`]).
const KINDS: usize = 16;

/// A run already in its place.
#[derive(Clone, Copy, Debug)]
struct OrderedRun {
    ink: PixelBox,
    /// The place it is drawn at.
    place: usize,
}

/// What consecutive placed runs come to together: [`BLOCK`] of them, or [`SPAN`] blocks.
#[derive(Clone, Copy, Debug)]
struct Block {
    ink: PixelBox,
    /// The last place one of them is drawn at.
    last_place: usize,
}

impl Block {
    const EMPTY: Self = Self {
        ink: PixelBox::EMPTY,
        last_place: 0,
    };

    fn take_in(&mut self, run: OrderedRun) {
        self.ink = self.ink.union(run.ink);
        self.last_place = self.last_place.max(run.place);
    }

    /// Whether `ink` meets none of them that is drawn after `place`, as far as their box tells.
    fn is_apart(&self, place: usize, ink: PixelBox) -> bool {
        self.last_place <= place || !self.ink.meets(ink)
    }
}

/// The last run of one kind.
#[derive(Clone, Copy, Debug)]
struct Latest {
    /// Its place in the segment's runs.
    place: usize,
    /// The runs placed before it: none of them is drawn after it.
    since: usize,
    /// Whether its draws share their pass ([`joins`]).
    joins: bool,
    /// How many copies are taken before it.
    copies: usize,
    /// What its draws may change.
    ink: PixelBox,
}

/// What is placed already, with the boxes a later draw is compared with.
#[derive(Debug, Default)]
struct PlacedBoxes {
    ordered_runs: Vec<OrderedRun>,
    blocks: Vec<Block>,
    spans: Vec<Block>,
}

impl PlacedBoxes {
    fn clear(&mut self) {
        self.ordered_runs.clear();
        self.blocks.clear();
        self.spans.clear();
    }

    /// How many are placed.
    const fn len(&self) -> usize {
        self.ordered_runs.len()
    }

    fn place(&mut self, run: OrderedRun) {
        let at = self.ordered_runs.len();
        self.ordered_runs.push(run);
        for (bounds, size) in [(&mut self.blocks, BLOCK), (&mut self.spans, BLOCK * SPAN)] {
            if at.is_multiple_of(size) {
                bounds.push(Block::EMPTY);
            }
            if let Some(last) = bounds.last_mut() {
                last.take_in(run);
            }
        }
    }

    /// Whether `ink` meets nothing drawn after `place`, before which `since`
    /// were placed.
    fn apart_since(&self, since: usize, place: usize, ink: PixelBox) -> bool {
        let oldest = since / BLOCK;
        if self.blocks.len() - oldest > MAX_BLOCKS {
            return false;
        }
        (oldest / SPAN..self.spans.len()).rev().all(|span| {
            if self.spans[span].is_apart(place, ink) {
                return true;
            }
            let first = oldest.max(span * SPAN);
            let end = self.blocks.len().min((span + 1) * SPAN);
            (first..end).rev().all(|at| {
                let end = self.ordered_runs.len().min((at + 1) * BLOCK);
                self.blocks[at].is_apart(place, ink)
                    || (self.ordered_runs[at * BLOCK..end].iter()).all(|ordered_run| {
                        ordered_run.place <= place || !ordered_run.ink.meets(ink)
                    })
            })
        })
    }
}

/// The scratch of [`Self::join`], kept between segments.
#[derive(Debug, Default)]
pub(crate) struct RunOrder {
    boxes: PlacedBoxes,
    copies: copies::CopyOrder,
    /// The boxes of one run's draws.
    drawn: Vec<PixelBox>,
    levels: copy_levels::CopyLevels,
    /// What the spans of one arena share.
    shares: Vec<SpanShare>,
    /// Leaves [`Self::name_what_cuts`] out.
    #[cfg(test)]
    pub(crate) keeps_every_slot: bool,
    /// Leaves [`Self::share_scissors`] out.
    #[cfg(test)]
    pub(crate) keeps_every_scissor: bool,
}

impl RunOrder {
    /// Has each draw of `segment` name the one shape of its clip that cuts it, or none
    /// ([`DrawSegment::name_what_cuts`]), while each run is still under one chain.
    pub(crate) fn name_what_cuts(&mut self, segment: &mut DrawSegment) {
        debug_assert!(
            segment
                .runs
                .iter()
                .all(|run| !has_a_slot(run) || segment.draws_carry_a_slot(&run.kind)),
            "BUG: a draw recorded under a chain of the form Slot carries it"
        );
        #[cfg(test)]
        if self.keeps_every_slot {
            return;
        }
        segment.name_what_cuts(&mut self.drawn);
    }

    /// Joins each run of `segment` with the last run of its kind where one of
    /// the two meets none of the runs drawn between them, so the segment draws
    /// the same pixels in fewer runs.
    pub(crate) fn join(&mut self, segment: &mut DrawSegment) {
        if !repeats_a_kind(&segment.runs) {
            return;
        }
        self.levels.order(segment);
        self.boxes.clear();
        let mut latest: [Option<Latest>; KINDS] = [None; KINDS];
        let mut copies = 0;
        let mut kept = 0;
        let mut moved = false;
        for index in 0..segment.runs.len() {
            let run = &segment.runs[index];
            let kind = kind_index(&run.kind);
            let ink = run.ink.unwrap_or_else(|| segment.ink_of(&run.kind));
            debug_assert!(
                segment.holds_ink(&run.kind, ink),
                "BUG: a run kept a box its draws have outgrown"
            );
            copies += usize::from(run.takes_a_copy());
            let joins = joins(segment, &run.kind);
            let last = latest[kind].as_mut().filter(|last| {
                let first = &segment.runs[last.place];
                last.joins
                    && joins
                    && follows(first, run)
                    && cut_alike(first, run)
                    && (last.copies == copies || !are_smoothed(segment, [first, run]))
            });
            if let Some(last) = last {
                let joined = last.ink.union(ink);
                if self.boxes.apart_since(last.since, last.place, ink) {
                    // Back to where the last of its kind is drawn.
                    extend(&mut segment.runs, last.place, index, ink);
                    last.ink = joined;
                    let place = last.place;
                    self.boxes.place(OrderedRun { ink, place });
                    continue;
                }
                if self.boxes.apart_since(last.since, last.place, last.ink) {
                    // The last of its kind goes on to where this run is drawn,
                    // and leaves an empty run behind.
                    extend(&mut segment.runs, last.place, index, ink);
                    segment.runs.swap(last.place, index);
                    segment.runs[last.place].kind = segment.runs[last.place].kind.with_range(0..0);
                    moved = true;
                    // Two boxes: what lies between them in neither may still
                    // join. One that goes on again is one box up to here.
                    let before = last.ink;
                    *last = Latest {
                        place: kept,
                        since: self.boxes.len(),
                        joins,
                        copies,
                        ink: joined,
                    };
                    segment.runs.swap(kept, index);
                    for ink in [before, ink] {
                        self.boxes.place(OrderedRun { ink, place: kept });
                    }
                    kept += 1;
                    continue;
                }
            }
            latest[kind] = Some(Latest {
                place: kept,
                since: self.boxes.len(),
                joins,
                copies,
                ink,
            });
            segment.runs.swap(kept, index);
            self.boxes.place(OrderedRun { ink, place: kept });
            kept += 1;
        }
        if moved {
            let mut held = 0;
            for at in 0..kept {
                if !segment.runs[at].kind.range().is_empty() {
                    segment.runs.swap(held, at);
                    held += 1;
                }
            }
            kept = held;
        }
        segment.runs.truncate(&mut segment.budget, kept);
    }

    /// Brings the copies of a shape in each run of paths next to each other
    /// ([`copies`]), after [`Self::join`] has brought the runs together.
    pub(crate) fn gather_copies(&mut self, segment: &mut DrawSegment) {
        self.copies.gather(segment);
    }

    /// Has neighbours of `segment` share a scissor that leaves each what its own did
    /// ([`DrawSegment::share_scissors`]).
    pub(crate) fn share_scissors(&mut self, segment: &mut DrawSegment) {
        #[cfg(test)]
        if self.keeps_every_scissor {
            return;
        }
        segment.share_scissors(&mut self.shares);
    }

    /// Frees the scratch.
    pub(crate) fn release(&mut self) {
        *self = Self::default();
    }
}

/// Gives the draws of the run at `next`, of `ink`, to the run at `last`.
pub(in crate::record) fn extend(runs: &mut [RecordedRun], last: usize, next: usize, ink: PixelBox) {
    let run = &runs[next];
    let (joining, steps) = (run.kind.clone(), run.single_coverage_steps);
    let slot = has_a_slot(run).then(|| run.clip.clone());
    let first = &mut runs[last];
    first.kind = first.kind.joined_by(&joining);
    first.single_coverage_steps += steps;
    first.reach_further(Some(ink));
    if let Some(clip) = slot {
        first.clip = clip;
        first.form = ClipForm::Slot;
    }
}

/// Whether some kind has two runs, without which no run can join another.
fn repeats_a_kind(runs: &[RecordedRun]) -> bool {
    let mut seen = [false; KINDS];
    runs.iter()
        .any(|run| std::mem::replace(&mut seen[kind_index(&run.kind)], true))
}

const fn kind_index(run: &DrawRun) -> usize {
    match run {
        DrawRun::Rect(_) => 0,
        DrawRun::EllipticalRect(_) => 1,
        DrawRun::Arc(_) => 2,
        DrawRun::Shadow(_) => 3,
        DrawRun::LinearGradient(_) => 4,
        DrawRun::RadialGradient(_) => 5,
        DrawRun::SweepGradient(_) => 6,
        DrawRun::Tess(_) => 7,
        DrawRun::ResidentMesh(_) => 8,
        DrawRun::CachedImage(_) => 9,
        DrawRun::ExternalImage(_) => 10,
        DrawRun::Glyph(_) => 11,
        DrawRun::PathTiles(_) => 12,
        DrawRun::ShaderFill(_) => 13,
        DrawRun::PlacedGlyph(_) | DrawRun::GradientGlyph(_) => 14,
        DrawRun::ReadingImage(_) => 15,
    }
}

/// Whether every draw of `run` stays in the pass its
/// neighbours share: another blend than source-over may take a pass
/// of its own, and the run it joined would follow it there. A quad over a texture made outside
/// is recorded only where it takes none.
fn joins(segment: &DrawSegment, run: &DrawRun) -> bool {
    match run {
        DrawRun::LinearGradient(_) | DrawRun::RadialGradient(_) | DrawRun::SweepGradient(_) => {
            segment
                .gradient_spans(run)
                .all(|(_, span)| span.blend == BlendMode::SrcOver)
        }
        DrawRun::Tess(range) => segment.tess_batches[range.clone()]
            .iter()
            .all(|batch| batch.pipeline_key.blend_mode() == BlendMode::SrcOver),
        DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => segment.resident_mesh_batches
            [range.clone()]
        .iter()
        .all(|batch| batch.pipeline_key.blend_mode() == BlendMode::SrcOver),
        DrawRun::CachedImage(range) => segment.cached_images[range.clone()]
            .iter()
            .all(|draw| draw.mode == BlendMode::SrcOver),
        DrawRun::ShaderFill(range) => segment.shader_fills[range.clone()]
            .iter()
            .all(|fill| fill.blend == BlendMode::SrcOver),
        DrawRun::Rect(_)
        | DrawRun::EllipticalRect(_)
        | DrawRun::Arc(_)
        | DrawRun::Shadow(_)
        | DrawRun::ExternalImage(_)
        | DrawRun::Glyph(_)
        | DrawRun::PlacedGlyph(_)
        | DrawRun::GradientGlyph(_) => true,
        // `CopyLevels` has joined those that may be one run.
        DrawRun::ReadingImage(_) => false,
    }
}

/// Whether `next` can extend `last`, a run of its kind: the instances after its
/// own, and no more single-coverage steps than one pass can count
/// (ADR-0481 §2). The fills of shaders that take a step share no pass with
/// those that take none ([`FillPass`](super::command_ir::FillPass)).
fn follows(last: &RecordedRun, next: &RecordedRun) -> bool {
    let [before, after] = [last, next].map(|run| run.single_coverage_steps);
    last.kind.range().end == next.kind.range().start
        && usize::from(before) + usize::from(after) <= SingleCoverage::MAX_STEPS_PER_PASS
        && (!matches!(next.kind, DrawRun::ShaderFill(_)) || (before > 0) == (after > 0))
}

/// Whether one run can hold the draws of both: each is cut by its own scissor and slot, whatever
/// their chains are, or both read the mask of one chain. The run then holds the chain of a draw
/// with a slot, if it has one, which says that its draws are asked for theirs.
pub(in crate::record) fn cut_alike(last: &RecordedRun, next: &RecordedRun) -> bool {
    match [last, next].map(|run| run.form == ClipForm::Mask) {
        [false, false] => true,
        [true, true] => last.clip == next.clip,
        _ => false,
    }
}

/// Whether four samples smooth the edges of a draw of `runs`. Shapes that share an edge leave no seam where
/// one pass smooths both, and the image a copy is taken of holds none of its samples: those with no quad that
/// reads recorded between them stay in one pass, and none moves over a copy.
fn are_smoothed(segment: &DrawSegment, runs: [&RecordedRun; 2]) -> bool {
    (runs.iter()).any(|run| segment.run_draws_tessellated_edges(&run.kind))
}

/// Whether a draw of `run` may name a slot.
fn has_a_slot(run: &RecordedRun) -> bool {
    run.form == ClipForm::Slot
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{
        paint::{BlendMode, Path},
        styling::Color,
    };

    use super::{MAX_BLOCKS, RunOrder};
    use crate::{
        device::samples::SingleCoverage,
        pixel_space::RootRect,
        record::{
            budget::RecordingBudget,
            cache::{CaptureWindow, ChunkRecording, SpliceAmbient},
            clip_chain::{ClipChain, ClipForm, ClipOp},
            clip_geometry::{ValidatedAffine, ValidatedClip},
            clip_slot::ClipSlot,
            command_ir::{
                DrawRun, DrawSegment, RecordError, ResidentMeshBatch, ResidentMeshDraw,
                ScissorRect, TessEdges, TessellatedBatch,
            },
            glyph_quad::GlyphInstance,
            ink::PixelBox,
            instancing::{GlyphPage, GlyphPageKind, RectInstance},
            pixel_shift::PixelOrigin,
            vertex::Vertex,
        },
        resources::{
            generation::GenerationMint, glyph_atlas::GlyphPlacements, recency::RecencyList,
        },
        shaders::keys::PipelineKey,
    };

    /// One draw of a test, by the box of whole pixels that holds it.
    #[derive(Clone, Copy, Debug)]
    enum Draw {
        Glyph([u16; 4]),
        /// The largest circle at the box's top left corner.
        Circle([u16; 4]),
        /// The triangle over the box's top left half, tessellated.
        Path([u16; 4]),
        /// As [`Self::Path`], in another blend, so a batch of its own in one run.
        PathUnder([u16; 4]),
        /// A resident mesh, a unit square, scaled to the box.
        Mesh([u16; 4]),
        /// As [`Self::Mesh`], in another blend.
        MeshUnder([u16; 4]),
    }

    impl Draw {
        fn meets(self, other: Self) -> bool {
            let ([x, y, w, h], [ox, oy, ow, oh]) = (self.area(), other.area());
            x < ox + ow && ox < x + w && y < oy + oh && oy < y + h
        }

        fn area(self) -> [u16; 4] {
            match self {
                Self::Glyph(area)
                | Self::Path(area)
                | Self::PathUnder(area)
                | Self::Mesh(area)
                | Self::MeshUnder(area) => area,
                Self::Circle([x, y, width, height]) => {
                    let across = width.min(height);
                    [x, y, across, across]
                }
            }
        }
    }

    fn record(segment: &mut DrawSegment, draw: Draw, scissor: ScissorRect) {
        let [x, y, width, height] = draw.area().map(f32::from);
        let blend = match draw {
            Draw::PathUnder(_) | Draw::MeshUnder(_) => BlendMode::DstOver,
            _ => BlendMode::SrcOver,
        };
        let run = match draw {
            Draw::Glyph(_) => {
                let [_, _, width, height] = draw.area().map(u32::from);
                let page = GlyphPage::new(GlyphPageKind::Mask);
                let glyph = GlyphInstance::new([x, y], [width, height], [0, 0], page, [1.0; 4])
                    .expect("a test's box is small");
                let _ = segment.glyph_batch.add_budgeted(&mut segment.budget, glyph);
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.glyph_scissors,
                    scissor,
                );
                DrawRun::Glyph(segment.glyph_batch.len() - 1..segment.glyph_batch.len())
            }
            Draw::Circle(_) => {
                let radius = f64::from(width.min(height)) / 2.0;
                let centre = [f64::from(x) + radius, f64::from(y) + radius];
                let circle = RectInstance::disc([radius, 0.0, 0.0, radius], centre, Color::WHITE)
                    .expect("a circle on whole pixels packs");
                let _ = segment.rect_batch.add_budgeted(&mut segment.budget, circle);
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.rect_scissors,
                    scissor,
                );
                DrawRun::Rect(segment.rect_batch.len() - 1..segment.rect_batch.len())
            }
            Draw::Path(_) | Draw::PathUnder(_) => {
                let area = [x, y, width, height];
                record_path(segment, area, scissor, blend, &ClipChain::default());
                return;
            }
            Draw::Mesh(_) | Draw::MeshUnder(_) => {
                record_mesh(segment, [x, y, width, height], scissor, blend);
                return;
            }
        };
        segment.record_run(run, &ClipChain::default());
    }

    /// The places in `draws` the runs of `segment` draw, in the order they do.
    fn drawn(segment: &DrawSegment, draws: &[Draw]) -> Vec<usize> {
        let places = |glyphs: bool| {
            draws
                .iter()
                .enumerate()
                .filter(|(_, draw)| matches!(draw, Draw::Glyph(_)) == glyphs)
                .map(|(place, _)| place)
                .collect::<Vec<_>>()
        };
        let (glyphs, circles) = (places(true), places(false));
        segment
            .runs
            .iter()
            .flat_map(|run| match &run.kind {
                DrawRun::Glyph(range) => glyphs[range.clone()].to_vec(),
                DrawRun::Rect(range) => circles[range.clone()].to_vec(),
                other => panic!("no test draw records {other:?}"),
            })
            .collect()
    }

    fn joined(draws: &[Draw], scissor: impl Fn(usize) -> ScissorRect) -> DrawSegment {
        let mut segment = DrawSegment::new();
        for (place, draw) in draws.iter().enumerate() {
            record(&mut segment, *draw, scissor(place));
        }
        RunOrder::default().join(&mut segment);
        segment
    }

    /// Whatever the boxes, each draw is drawn once and two draws that share a
    /// pixel keep the order they were recorded in.
    #[test]
    fn draws_that_meet_keep_their_order() {
        let mut numbers = crate::tests::support::Numbers::new(0x9E37_79B9_7F4A_7C15);
        let mut below = |bound: u16| numbers.below(u32::from(bound)) as u16;
        let mut saved = 0;
        // From crowded scenes, where most draws meet, to sparse ones.
        for side in [24, 64, 256, 1024] {
            for _ in 0..16 {
                let draws: Vec<Draw> = (0..160)
                    .map(|_| {
                        let area = [below(side), below(side), 1 + below(16), 1 + below(16)];
                        if below(2) == 0 {
                            Draw::Glyph(area)
                        } else {
                            Draw::Circle(area)
                        }
                    })
                    .collect();
                let segment = joined(&draws, |_| None);
                let order = drawn(&segment, &draws);
                let mut every = order.clone();
                every.sort_unstable();
                assert_eq!(every, (0..draws.len()).collect::<Vec<_>>());
                for (at, &later) in order.iter().enumerate() {
                    for &earlier in &order[..at] {
                        assert!(
                            earlier < later || !draws[earlier].meets(draws[later]),
                            "{:?} (draw {earlier}) went before {:?} (draw {later})",
                            draws[earlier],
                            draws[later],
                        );
                    }
                }
                saved += draws.len() - segment.runs.len();
            }
        }
        assert!(saved > 5_000, "only {saved} runs of 10 240 were joined");
    }

    /// A kind that is painted over another draws once, after it: the last run of
    /// the kind goes on to the later one, and no empty run is left where it was.
    /// It stays where it is when a draw between them covers it.
    ///
    /// Red-check: with the last run kept in place, the circles are two runs.
    /// ```diff
    /// src/record/run_order.rs
    /// -                if self.boxes.apart_since(last.since, last.place, last.ink) {
    /// +                if false {
    /// ```
    ///
    /// Red-check: with the run it leaves behind kept, there are three.
    /// ```diff
    /// src/record/run_order.rs
    /// -        if moved {
    /// +        if false {
    /// ```
    #[test]
    fn a_run_goes_on_to_the_next_of_its_kind() {
        let over = Draw::Circle([48, 0, 8, 8]);
        for (glyph, order) in [
            (Draw::Glyph([40, 0, 32, 32]), vec![1, 0, 2]),
            (Draw::Glyph([0, 0, 64, 32]), vec![0, 1, 2]),
        ] {
            let draws = [Draw::Circle([0, 0, 8, 8]), glyph, over];
            let segment = joined(&draws, |_| None);
            assert_eq!(drawn(&segment, &draws), order, "{glyph:?}");
            let moves = order[0] == 1;
            assert_eq!(segment.runs.len(), if moves { 2 } else { 3 }, "{glyph:?}");
        }
    }

    /// A run that goes on to a later one keeps its own box apart from that one's:
    /// what lies between the title of a page and the first title below it, in
    /// neither, still joins.
    ///
    /// Red-check: with one box around both, the cards and the titles after the
    /// first are runs of their own, four in place of two.
    /// ```diff
    /// src/record/run_order.rs
    /// -                    for ink in [before, ink] {
    /// +                    for ink in [before.union(ink)] {
    /// ```
    #[test]
    fn a_run_that_goes_on_meets_nothing_between_its_draws() {
        let draws = [
            Draw::Glyph([0, 0, 200, 10]),
            Draw::Circle([4, 20, 40, 40]),
            Draw::Glyph([8, 34, 20, 8]),
            Draw::Circle([104, 20, 40, 40]),
            Draw::Glyph([108, 34, 20, 8]),
        ];
        let segment = joined(&draws, |_| None);
        assert_eq!(drawn(&segment, &draws), [1, 3, 0, 2, 4]);
        assert_eq!(segment.runs.len(), 2);
    }

    /// The part of a draw its scissor cuts away meets nothing.
    #[test]
    fn a_scissor_bounds_what_a_draw_meets() {
        // The circle covers both glyphs; under the scissor it covers neither.
        let draws = [
            Draw::Glyph([0, 0, 8, 8]),
            Draw::Circle([0, 0, 40, 40]),
            Draw::Glyph([20, 0, 8, 8]),
        ];
        assert_eq!(joined(&draws, |_| None).runs.len(), 3);
        let below = Some(RootRect::new(0, 16, 40, 24));
        let cut = joined(&draws, |place| below.filter(|_| place == 1));
        assert_eq!(cut.runs.len(), 2);
    }

    /// A run whose reach is not known stays between the runs around it.
    #[test]
    fn a_run_of_unknown_reach_meets_every_other() {
        let draws = [
            Draw::Glyph([0, 0, 8, 8]),
            Draw::Circle([400, 400, 8, 8]),
            Draw::Glyph([20, 0, 8, 8]),
        ];
        let mut segment = DrawSegment::new();
        for draw in draws {
            record(&mut segment, draw, None);
        }
        segment.rect_batch.instances[0].transform_translate[0] = f32::NAN;
        RunOrder::default().join(&mut segment);
        assert_eq!(segment.runs.len(), 3);
    }

    /// The triangle over the top left half of a box `[x, y, width, height]`,
    /// drawn with `mode` under `scissor` and `clip`.
    fn record_path(
        segment: &mut DrawSegment,
        [x, y, width, height]: [f32; 4],
        scissor: ScissorRect,
        mode: BlendMode,
        clip: &ClipChain,
    ) {
        let vertex = segment.vertices.len() as u32;
        let index = segment.indices.len() as u32;
        for corner in [[x, y], [x + width, y], [x, y + height]] {
            let corner = Vertex::new(corner, [1.0; 4], [0.0; 2]);
            segment.vertices.push(&mut segment.budget, corner);
        }
        for corner in vertex..vertex + 3 {
            segment.indices.push(&mut segment.budget, corner);
        }
        segment.push_tess_batch(
            TessellatedBatch {
                pipeline_key: PipelineKey::with_blend(mode),
                scissor,
                index_start: index,
                index_count: 3,
                clip: clip.slot().unwrap_or(ClipSlot::NONE),
                single_coverage: SingleCoverage::NotNeeded,
                edges: TessEdges::Free,
            },
            clip,
            None,
        );
    }

    /// A resident mesh, the unit square, scaled to a box `[x, y, width, height]`
    /// and drawn under `scissor`. Every call draws the same mesh.
    fn record_mesh(
        segment: &mut DrawSegment,
        [x, y, width, height]: [f32; 4],
        scissor: ScissorRect,
        blend: BlendMode,
    ) {
        let instance = segment.resident_mesh_instances.len() as u32;
        segment.resident_mesh_instances.push(
            &mut segment.budget,
            ResidentMeshDraw {
                affine: [width, 0.0, 0.0, height, x, y],
                color: [1.0; 4],
            },
        );
        segment.push_resident_mesh_batch(
            ResidentMeshBatch {
                slot: RecencyList::new().push_newest(()),
                generation: GenerationMint::default().next().expect("a fresh mint"),
                geometry: crate::record::command_ir::PathGeometry::Mesh,
                fill: crate::record::command_ir::PathFill::Color,
                mesh_bounds: [0.0, 0.0, 1.0, 1.0],
                pipeline_key: PipelineKey::with_blend(blend),
                scissor,
                clip: ClipSlot::NONE,
                instance_start: instance,
                instance_count: 1,
                single_coverage: SingleCoverage::NotNeeded,
            },
            &ClipChain::default(),
            None,
        );
    }

    /// A recording of `draws` under `scissor`, made at the origin after draws
    /// of another chunk.
    fn recording_of(draws: &[Draw], scissor: ScissorRect) -> ChunkRecording {
        let others = [
            Draw::Glyph([500, 500, 8, 8]),
            Draw::Circle([500, 500, 8, 8]),
        ];
        recording_after(&others, |segment| {
            for draw in draws {
                record(segment, *draw, scissor);
            }
        })
    }

    /// A recording of what `chunk` draws, made at the origin after `before`.
    fn recording_after(before: &[Draw], chunk: impl FnOnce(&mut DrawSegment)) -> ChunkRecording {
        let mut segment = DrawSegment::new();
        for draw in before {
            record(&mut segment, *draw, None);
        }
        let mark = segment.mark();
        chunk(&mut segment);
        segment
            .capture_since(
                &mark,
                ClipSlot::NONE,
                None,
                PixelOrigin::from_bounded(0.0, 0.0),
                &CaptureWindow::around((1000, 1000), None),
                GlyphPlacements::default(),
            )
            .expect("the draws replay alone")
    }

    fn splice(
        segment: &mut DrawSegment,
        recording: &ChunkRecording,
        (x, y): (f64, f64),
        scissor: ScissorRect,
    ) {
        let ambient = SpliceAmbient {
            scissor,
            shown: scissor,
            clip: ClipSlot::NONE,
            chain: &ClipChain::default(),
            origin: PixelOrigin::from_bounded(x, y),
        };
        segment.splice(recording, &ambient, &mut Vec::new());
    }

    /// Every run of a spliced recording holds its box, so sealing the segment
    /// measures none of them: the box is the one a measurement would find
    /// where the run is drawn now, under the scissor it is drawn under now,
    /// whatever scissor it was recorded under.
    ///
    /// Red-check: measure the recording's runs with `ink_of`, and one recorded
    /// while an edge of the viewport cut it keeps the cut box where nothing
    /// cuts it.
    /// ```diff
    /// src/record/cache/capture.rs
    /// -                ink: self.ink_under_no_scissor(&run),
    /// +                ink: self.ink_of(&run),
    /// ```
    #[test]
    fn a_spliced_run_holds_the_box_a_measurement_finds() {
        let draws = [
            Draw::Circle([10, 10, 20, 20]),
            Draw::Glyph([12, 12, 8, 8]),
            Draw::Path([40, 10, 8, 8]),
            Draw::Mesh([50, 10, 8, 8]),
            Draw::Circle([60, 12, 9, 9]),
        ];
        let across = Some(RootRect::new(15, 0, 60, 18));
        for recorded_under in [None, across] {
            let recording = recording_of(&draws, recorded_under);
            for (at, scissor) in [
                ((0.0, 0.0), None),
                ((0.0, 0.0), across),
                ((7.0, -3.0), None),
                ((7.0, -3.0), across),
            ] {
                let mut segment = DrawSegment::new();
                splice(&mut segment, &recording, at, scissor);
                let row = format!("at {at:?} under {scissor:?}, recorded under {recorded_under:?}");
                assert_eq!(segment.runs.len(), 5, "{row}");
                for run in &segment.runs {
                    let measured = segment.ink_of(&run.kind);
                    assert_eq!(run.ink, Some(measured), "{:?} {row}", run.kind);
                }
            }
        }
    }

    /// A recording whose first draws extended a batch of the chunk before it,
    /// so that none of its own runs names them, holds their box too: the run
    /// they join where they are spliced is measured again for none of it.
    ///
    /// Red-check: with `grown_batch` left `None` no run draws the paths.
    /// ```diff
    /// src/record/cache/capture.rs
    /// -            grown_batch,
    /// +            grown_batch: None,
    /// ```
    ///
    /// Red-check: with `grown_resident_batch` left `None` none draws the meshes.
    /// ```diff
    /// src/record/cache/capture.rs
    /// -            grown_resident_batch,
    /// +            grown_resident_batch: None,
    /// ```
    #[test]
    fn a_spliced_run_holds_the_box_of_draws_that_grew_a_batch() {
        for draw in [Draw::Path, Draw::Mesh] {
            let recording = recording_after(&[draw([500, 500, 8, 8])], |segment| {
                record(segment, draw([10, 10, 20, 20]), None);
            });
            let mut segment = DrawSegment::new();
            for at in [(0.0, 0.0), (30.0, 5.0)] {
                splice(&mut segment, &recording, at, None);
                let [run] = &*segment.runs else {
                    panic!("one run at {at:?}: {:?}", segment.runs.len());
                };
                assert_eq!(
                    run.ink,
                    Some(segment.ink_of(&run.kind)),
                    "{:?} at {at:?}",
                    run.kind,
                );
            }
        }
    }

    /// A mesh that starts far from the target and ends inside it lands where
    /// its far position rounds to, not where its near edge would, so a
    /// recording that moves one keeps no box of it once it starts, before the
    /// move or after it, 2^20 pixels out. Drawn where it was recorded it is
    /// the mesh it was.
    ///
    /// Red-check: with every box moved, however far `farthest` is, a moved mesh
    /// keeps the box of where it was recorded, moved.
    /// ```diff
    /// src/record/cache/capture.rs
    /// -            Some(by) if self.farthest + by.longest() < NEAR => ink.shifted(by),
    /// +            Some(by) if self.farthest + by.longest() < f32::INFINITY => ink.shifted(by),
    /// ```
    ///
    /// Red-check: put the bound at 2^21.
    /// ```diff
    /// src/record/pixel_shift.rs
    /// -pub(crate) const NEAR: f32 = (1_u32 << 20) as f32;
    /// +pub(crate) const NEAR: f32 = (1_u32 << 21) as f32;
    /// ```
    ///
    /// Red-check: leave the move out of the bound.
    /// ```diff
    /// src/record/cache/capture.rs
    /// -            Some(by) if self.farthest + by.longest() < NEAR => ink.shifted(by),
    /// +            Some(by) if self.farthest < NEAR => ink.shifted(by),
    /// ```
    #[test]
    fn a_mesh_from_far_off_the_target_is_measured_where_it_lands() {
        const BOUND: f32 = 1_048_576.0;
        for (from, by, holds) in [
            (20_000_000.0, 0.0, true),
            (20_000_000.0, 3.0, false),
            (BOUND, 3.0, false),
            (BOUND - 10.0, 3.0, true),
            (BOUND - 10.0, -20.0, false),
        ] {
            let recording = recording_after(&[], |segment| {
                record_mesh(
                    segment,
                    [-from, 0.0, 100.0 + from, 8.0],
                    None,
                    BlendMode::SrcOver,
                );
            });
            let row = format!("from {from} by {by}");
            let mut segment = DrawSegment::new();
            splice(&mut segment, &recording, (by, 0.0), None);
            let [run] = &*segment.runs else {
                panic!("one run {row}: {}", segment.runs.len());
            };
            let drawn = segment.ink_of(&run.kind);
            assert!(drawn.right >= 80.0, "{drawn:?} ends in the target");
            assert_eq!(run.ink, holds.then_some(drawn), "{row}");
        }
    }

    /// A mesh whose last pixel has just left the top of its scissor still
    /// reaches over it by what its bottom edge rounds by, less than any sample
    /// lies in: the box it is spliced with is empty and holds what it draws.
    ///
    /// Red-check: compare the edges alone in `holds_ink`, and the debug check
    /// of `RunOrder::join` refuses the empty box.
    /// ```diff
    /// src/record/ink.rs
    /// -        let slack = |edge: f32| SAMPLE + edge.abs() * f32::EPSILON;
    /// +        let slack = |edge: f32| edge * 0.0;
    /// ```
    #[test]
    fn a_run_that_rounds_over_the_edge_of_its_scissor_holds_nothing() {
        let recording = recording_after(&[], |segment| {
            record_mesh(segment, [0.0, 900.4, 8.0, 99.6], None, BlendMode::SrcOver);
            record(segment, Draw::Glyph([0, 1000, 8, 8]), None);
            record(segment, Draw::Mesh([20, 1000, 8, 8]), None);
            record(segment, Draw::Glyph([40, 1000, 8, 8]), None);
        });
        let mut segment = DrawSegment::new();
        let window = Some(RootRect::new(0, 0, 100, 100));
        splice(&mut segment, &recording, (0.0, -1000.0), window);
        let [mesh, ..] = &*segment.runs else {
            panic!("no run is spliced");
        };
        assert_eq!(mesh.ink, Some(PixelBox::EMPTY));
        assert_ne!(
            segment.ink_of(&mesh.kind),
            PixelBox::EMPTY,
            "precondition: the bottom edge rounds over the scissor's"
        );
        RunOrder::default().join(&mut segment);
        assert_eq!(segment.runs.len(), 2, "each kind is drawn once");
    }

    /// A draw added to a spliced run, by recording it or by splicing another
    /// recording after it, moves nothing that meets it before it.
    #[test]
    fn a_spliced_run_that_grows_meets_what_its_new_draws_meet() {
        for draw in [Draw::Glyph, Draw::Path, Draw::Mesh] {
            for spliced in [false, true] {
                let mut segment = DrawSegment::new();
                record(&mut segment, Draw::Circle([0, 0, 8, 8]), None);
                splice(
                    &mut segment,
                    &recording_of(&[draw([100, 0, 8, 8])], None),
                    (0.0, 0.0),
                    None,
                );
                let grown = draw([0, 0, 8, 8]);
                if spliced {
                    splice(
                        &mut segment,
                        &recording_of(&[grown], None),
                        (0.0, 0.0),
                        None,
                    );
                } else {
                    record(&mut segment, grown, None);
                }
                record(&mut segment, Draw::Circle([0, 0, 8, 8]), None);
                assert_eq!(segment.runs.len(), 3, "{grown:?} grows the run before it");

                RunOrder::default().join(&mut segment);
                assert_eq!(
                    segment.runs.len(),
                    3,
                    "the last circle is drawn over {grown:?}, spliced: {spliced}",
                );
            }
        }
    }

    /// The runs of `segment`, and what the batches of triangles they name draw,
    /// for a comparison of two segments.
    fn commands(segment: &DrawSegment) -> Vec<String> {
        let corner = |&index: &u32| segment.vertices[index as usize].position;
        let paths = segment.tess_batches.iter().map(|batch| {
            let first = batch.index_start as usize;
            let indices = &segment.indices[first..first + batch.index_count as usize];
            let corners: Vec<_> = indices.iter().map(corner).collect();
            format!(
                "path {:?} {:?} {corners:?}",
                batch.pipeline_key, batch.scissor
            )
        });
        let meshes = segment.resident_mesh_batches.iter().map(|batch| {
            let (first, count) = (batch.instance_start as usize, batch.instance_count as usize);
            let places: Vec<_> = segment.resident_mesh_instances[first..first + count]
                .iter()
                .map(|draw| draw.affine)
                .collect();
            format!(
                "mesh {:?} {:?} {places:?}",
                batch.pipeline_key, batch.scissor
            )
        });
        let runs = segment.runs.iter().map(|run| format!("{:?}", run.kind));
        runs.chain(paths).chain(meshes).collect()
    }

    /// Whatever a chunk draws and wherever it was recorded, splicing its recording
    /// after other draws leaves the runs and the batches that recording it there
    /// leaves: over every chunk of up to four draws of both kinds of triangles in two
    /// blends, of glyphs the scissor leaves and hides, and of circles, after each.
    #[test]
    fn a_splice_leaves_the_runs_recording_there_leaves() {
        const HIDDEN: u16 = 900;
        let window = Some(RootRect::new(0, 0, 200, 200));
        let kinds = [
            Draw::Path([10, 10, 8, 8]),
            Draw::PathUnder([10, 30, 8, 8]),
            Draw::Mesh([30, 10, 8, 8]),
            Draw::MeshUnder([30, 30, 8, 8]),
            Draw::Circle([50, 10, 8, 8]),
            Draw::Glyph([70, 10, 8, 8]),
            Draw::Glyph([70, HIDDEN, 8, 8]),
        ];
        let prefixes: Vec<Vec<Draw>> = std::iter::once(Vec::new())
            .chain(kinds[..5].iter().map(|&draw| vec![draw]))
            .chain([vec![kinds[0], kinds[1]], vec![kinds[1], kinds[2]]])
            .collect();
        let mut chunks: Vec<Vec<Draw>> = vec![Vec::new()];
        let mut compared = 0;
        for _ in 0..4 {
            chunks = chunks
                .iter()
                .flat_map(|chunk| {
                    kinds.map(|draw| chunk.iter().copied().chain([draw]).collect::<Vec<_>>())
                })
                .collect();
            for chunk in &chunks {
                for recorded_after in &prefixes {
                    let recording = recording_after(recorded_after, |segment| {
                        for &draw in chunk {
                            record(segment, draw, None);
                        }
                    });
                    for before in &prefixes {
                        let mut spliced = DrawSegment::new();
                        let mut recorded = DrawSegment::new();
                        for &draw in before {
                            record(&mut spliced, draw, window);
                            record(&mut recorded, draw, window);
                        }
                        splice(&mut spliced, &recording, (0.0, 0.0), window);
                        for &draw in chunk.iter().filter(|draw| draw.area()[1] != HIDDEN) {
                            record(&mut recorded, draw, window);
                        }
                        assert_eq!(
                            commands(&spliced),
                            commands(&recorded),
                            "{chunk:?} recorded after {recorded_after:?}, spliced after {before:?}",
                        );
                        compared += 1;
                    }
                }
            }
        }
        assert_eq!(compared, (7 + 49 + 343 + 2_401) * 8 * 8);
    }

    /// A splice fills the table of stops to its last place, and one stop more
    /// refuses the whole recording, as recording its draws there would.
    #[test]
    fn a_splice_past_the_end_of_the_stops_is_refused() {
        const LIMIT: usize = crate::record::batches::GRADIENT_STOPS_PER_SEGMENT;
        let push = |segment: &mut DrawSegment, count: usize| {
            let stop: crate::record::effects::GradientStop = bytemuck::Zeroable::zeroed();
            let DrawSegment {
                budget,
                current_gradient_stops,
                ..
            } = segment;
            current_gradient_stops.extend(budget, std::iter::repeat_n(stop, count));
        };
        let recording = recording_after(&[], |segment| {
            push(segment, 2);
            record(segment, Draw::Path([10, 10, 8, 8]), None);
        });
        for (held, refused) in [(LIMIT - 2, false), (LIMIT - 1, true)] {
            let mut segment = DrawSegment::new();
            segment.budget = RecordingBudget::new(1 << 30, 1 << 30);
            push(&mut segment, held);
            splice(&mut segment, &recording, (0.0, 0.0), None);
            let error = segment.budget.error();
            if refused {
                assert!(
                    matches!(
                        error,
                        Some(RecordError::Limit { requested, limit, .. })
                            if requested == LIMIT + 1 && limit == LIMIT
                    ),
                    "{error:?}"
                );
                assert_eq!(segment.current_gradient_stops.len(), held);
                assert!(segment.runs.is_empty() && segment.tess_batches.is_empty());
            } else {
                assert!(error.is_none(), "{error:?}");
                assert_eq!(segment.current_gradient_stops.len(), LIMIT);
                assert_eq!(segment.runs.len(), 1);
            }
        }
    }

    /// Two paths apart, with a glyph apart from both between them, join under
    /// one clip chain, and under two where each is a scissor or a slot, which
    /// the paths' batches name themselves. They stay as recorded where one of
    /// them reads a mask or takes another blend.
    ///
    /// Red-check: with `cut_alike` true of a mask, the clip that is one joins.
    /// ```diff
    /// src/record/run_order.rs
    /// -    match [last, next].map(|run| run.form == ClipForm::Mask) {
    /// +    match [last, next].map(|_| false) {
    /// ```
    #[test]
    fn a_run_joins_one_whose_clip_is_in_its_draws_and_of_its_blend() {
        let open = ClipChain::default();
        let card = Rect::from_xywh(0.0, 0.0, 200.0, 200.0);
        let under = |shape: ValidatedClip, angle: f64| {
            let turned = glam::DMat4::from_rotation_z(angle);
            open.append(
                shape,
                ValidatedAffine::try_new(turned).expect("finite"),
                ClipOp::Intersect,
                false,
                &mut RecordingBudget::default_frame(),
            )
            .expect("the link records")
        };
        let rect = || ValidatedClip::rect(card).expect("a rect");
        let (scissor, slot) = (under(rect(), 0.0), under(rect(), 0.3));
        let mut triangle = Path::new();
        triangle.move_to(Point::new(0.0, 0.0));
        triangle.line_to(Point::new(200.0, 0.0));
        triangle.line_to(Point::new(0.0, 200.0));
        triangle.close();
        let mask = under(ValidatedClip::path(&triangle, 8).expect("a path"), 0.0);
        for (blend, clip, form, runs) in [
            (BlendMode::SrcOver, &open, ClipForm::Unclipped, 2),
            (BlendMode::SrcOver, &scissor, ClipForm::Scissor, 2),
            (BlendMode::SrcOver, &slot, ClipForm::Slot, 2),
            (BlendMode::SrcOver, &mask, ClipForm::Mask, 3),
            (BlendMode::Plus, &open, ClipForm::Unclipped, 3),
        ] {
            assert_eq!(clip.form(), form, "precondition");
            let mut segment = DrawSegment::new();
            record_path(
                &mut segment,
                [0.0, 0.0, 8.0, 8.0],
                None,
                BlendMode::SrcOver,
                &open,
            );
            record(&mut segment, Draw::Glyph([20, 0, 8, 8]), None);
            record_path(&mut segment, [40.0, 0.0, 8.0, 8.0], None, blend, clip);
            RunOrder::default().join(&mut segment);
            assert_eq!(segment.runs.len(), runs, "{blend:?} under {form:?}");
        }
    }

    /// Joining looks back a bounded number of runs, so a page of any length
    /// costs each run the same, and comes to one run of each kind per bound.
    #[test]
    fn a_long_page_joins_within_the_bound() {
        let rows = 4 * super::BLOCK * MAX_BLOCKS;
        let draws: Vec<Draw> = (0..rows)
            .flat_map(|row| {
                let y = u16::try_from(row * 10).expect("the page fits a u16");
                [Draw::Glyph([0, y, 8, 8]), Draw::Circle([20, y, 8, 8])]
            })
            .collect();
        let runs = joined(&draws, |_| None).runs.len();
        assert!(
            (2..=32).contains(&runs),
            "{} runs came to {runs}",
            draws.len()
        );
    }
}
