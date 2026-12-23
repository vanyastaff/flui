//! The runs of a recorded segment, joined past the runs they do not meet
//! (ADR-0488).
//!
//! Recording starts a run wherever the kind of draw changes, so a list whose
//! rows each draw a card, a picture and a title records three runs a row. Two
//! draws that share no pixel give the same image in either order, so a run
//! that meets none of the runs drawn since the last one of its kind is drawn
//! with that one, and the list comes to three runs.
//!
//! A run joins only the last run of its kind. The kind's instances therefore
//! keep the order they were recorded in: joining moves no instance, and every
//! range and offset into an arena stays as it was.

use crate::{
    device::samples::SingleCoverage,
    record::{
        command_ir::{DrawRun, DrawSegment, RecordedRun, ScissorRect},
        ink::Reach,
    },
};
use flui_painting::paint::BlendMode;

/// The runs one block of [`RunOrder::blocks`] bounds.
const BLOCK: usize = 16;

/// The most blocks one run is compared with, which bounds the walk by the
/// number of runs. A run that finds none of its kind within them starts a new
/// one.
const MAX_BLOCKS: usize = 64;

/// How many kinds of run there are ([`kind_index`]).
const KINDS: usize = 13;

/// A box in device pixels.
#[derive(Clone, Copy, Debug)]
struct PixelBox {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl PixelBox {
    const EMPTY: Self = Self {
        left: f32::INFINITY,
        top: f32::INFINITY,
        right: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };
    /// The box of a run whose reach is not known: it meets every other.
    const EVERYWHERE: Self = Self {
        left: f32::NEG_INFINITY,
        top: f32::NEG_INFINITY,
        right: f32::INFINITY,
        bottom: f32::INFINITY,
    };

    fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// The whole pixels the box touches.
    fn rounded_out(self) -> Self {
        Self {
            left: self.left.floor(),
            top: self.top.floor(),
            right: self.right.ceil(),
            bottom: self.bottom.ceil(),
        }
    }

    /// The part of the box a draw under `scissor` may write.
    fn within(self, scissor: ScissorRect) -> Self {
        let Some(scissor) = scissor else {
            return self;
        };
        let cut = Self {
            left: self.left.max(scissor.x as f32),
            top: self.top.max(scissor.y as f32),
            right: self.right.min(scissor.right() as f32),
            bottom: self.bottom.min(scissor.bottom() as f32),
        };
        if cut.left < cut.right && cut.top < cut.bottom {
            cut
        } else {
            Self::EMPTY
        }
    }

    /// Whether the two share a pixel.
    fn meets(self, other: Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }
}

/// A run already in its place.
#[derive(Clone, Copy, Debug)]
struct Placed {
    ink: PixelBox,
    /// The place it is drawn at.
    place: usize,
}

/// What [`BLOCK`] consecutive placed runs come to together.
#[derive(Clone, Copy, Debug)]
struct Block {
    ink: PixelBox,
    /// The last place one of them is drawn at.
    last_place: usize,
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
}

/// The scratch of [`Self::join`], kept between segments.
#[derive(Debug, Default)]
pub(crate) struct RunOrder {
    placed: Vec<Placed>,
    blocks: Vec<Block>,
}

impl RunOrder {
    /// Joins each run of `segment` to the last run of its kind when it meets
    /// none of the runs drawn after that one, so the segment draws the same
    /// pixels in fewer runs.
    ///
    /// A segment early-Z has every batch for stays as recorded: that pass
    /// draws each kind once by itself, whatever clips its runs are under, and
    /// it tells which kinds must go first from the reach of each run alone.
    pub(crate) fn join(&mut self, segment: &mut DrawSegment) {
        if !repeats_a_kind(&segment.runs) || segment.early_z_has_a_batch_for_all() {
            return;
        }
        self.placed.clear();
        self.blocks.clear();
        let mut latest: [Option<Latest>; KINDS] = [None; KINDS];
        let mut kept = 0;
        for index in 0..segment.runs.len() {
            let run = &segment.runs[index];
            let kind = kind_index(&run.kind);
            let ink = ink(segment, &run.kind);
            let joins = joins(segment, &run.kind);
            let joined = latest[kind].filter(|last| {
                last.joins
                    && joins
                    && follows(&segment.runs[last.place], run)
                    && self.apart_since(*last, ink)
            });
            let place = if let Some(last) = joined {
                let (end, steps) = (run.kind.range().end, run.single_coverage_steps);
                let first = &mut segment.runs[last.place];
                first.kind = first.kind.with_range(first.kind.range().start..end);
                first.single_coverage_steps += steps;
                last.place
            } else {
                latest[kind] = Some(Latest {
                    place: kept,
                    since: self.placed.len(),
                    joins,
                });
                segment.runs.swap(kept, index);
                kept += 1;
                kept - 1
            };
            self.place(Placed { ink, place });
        }
        segment.runs.truncate(&mut segment.budget, kept);
    }

    /// Frees the scratch.
    pub(crate) fn release(&mut self) {
        *self = Self::default();
    }

    fn place(&mut self, run: Placed) {
        if self.placed.len().is_multiple_of(BLOCK) {
            self.blocks.push(Block {
                ink: PixelBox::EMPTY,
                last_place: 0,
            });
        }
        self.placed.push(run);
        if let Some(block) = self.blocks.last_mut() {
            block.ink = block.ink.union(run.ink);
            block.last_place = block.last_place.max(run.place);
        }
    }

    /// Whether `ink` meets no run drawn after `last`.
    fn apart_since(&self, last: Latest, ink: PixelBox) -> bool {
        let oldest = last.since / BLOCK;
        if self.blocks.len() - oldest > MAX_BLOCKS {
            return false;
        }
        (oldest..self.blocks.len()).rev().all(|at| {
            let block = self.blocks[at];
            if block.last_place <= last.place || !block.ink.meets(ink) {
                return true;
            }
            let start = at * BLOCK;
            let end = self.placed.len().min(start + BLOCK);
            self.placed[start..end]
                .iter()
                .all(|run| run.place <= last.place || !run.ink.meets(ink))
        })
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
        DrawRun::Circle(_) => 2,
        DrawRun::Arc(_) => 3,
        DrawRun::Shadow(_) => 4,
        DrawRun::LinearGradient(_) => 5,
        DrawRun::RadialGradient(_) => 6,
        DrawRun::SweepGradient(_) => 7,
        DrawRun::Tess(_) => 8,
        DrawRun::ResidentMesh(_) => 9,
        DrawRun::CachedImage(_) => 10,
        DrawRun::ExternalImage(_) => 11,
        DrawRun::Glyph(_) => 12,
    }
}

/// The pixels `run` may change.
fn ink(segment: &DrawSegment, run: &DrawRun) -> PixelBox {
    let mut held = PixelBox::EMPTY;
    let known = segment.visit_boxes(
        run,
        Reach::Ink,
        &mut |[left, top, right, bottom], scissor| {
            let drawn = PixelBox {
                left,
                top,
                right,
                bottom,
            };
            held = held.union(drawn.within(scissor));
        },
    );
    known.map_or(PixelBox::EVERYWHERE, |()| held.rounded_out())
}

/// Whether every draw of `run` composites source-over in the pass its
/// neighbours share: another blend or an image's own filter may take a pass
/// of its own, and the run it joined would follow it there.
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
        DrawRun::ResidentMesh(range) => segment.resident_mesh_batches[range.clone()]
            .iter()
            .all(|batch| batch.pipeline_key.blend_mode() == BlendMode::SrcOver),
        DrawRun::CachedImage(range) => segment.cached_images[range.clone()]
            .iter()
            .all(|draw| draw.mode == BlendMode::SrcOver && draw.filter.is_none()),
        DrawRun::Rect(_)
        | DrawRun::EllipticalRect(_)
        | DrawRun::Circle(_)
        | DrawRun::Arc(_)
        | DrawRun::Shadow(_)
        | DrawRun::ExternalImage(_)
        | DrawRun::Glyph(_) => true,
    }
}

/// Whether `next` can extend `last`, a run of its kind: the same clip, the
/// instances after its own, and no more single-coverage steps than one pass
/// can count (ADR-0481 §2).
fn follows(last: &RecordedRun, next: &RecordedRun) -> bool {
    last.clip == next.clip
        && last.kind.range().end == next.kind.range().start
        && usize::from(last.single_coverage_steps) + usize::from(next.single_coverage_steps)
            <= SingleCoverage::MAX_STEPS_PER_PASS
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Point, Rect};
    use flui_painting::{paint::BlendMode, styling::Color};

    use super::{MAX_BLOCKS, RunOrder};
    use crate::{
        device::samples::SingleCoverage,
        pixel_space::RootRect,
        record::{
            budget::RecordingBudget,
            clip_chain::{ClipChain, ClipOp},
            clip_geometry::{ValidatedAffine, ValidatedClip},
            command_ir::{DrawRun, DrawSegment, ScissorRect, TessellatedBatch},
            instancing::{CircleInstance, GlyphInstance, GlyphPage, GlyphPageKind},
            state_stack::ResolvedClip,
            vertex::Vertex,
        },
        shaders::keys::PipelineKey,
    };

    /// One draw of a test, by the box of whole pixels that holds it.
    #[derive(Clone, Copy, Debug)]
    enum Draw {
        Glyph([u16; 4]),
        /// The largest circle at the box's top left corner.
        Circle([u16; 4]),
    }

    impl Draw {
        fn meets(self, other: Self) -> bool {
            let ([x, y, w, h], [ox, oy, ow, oh]) = (self.area(), other.area());
            x < ox + ow && ox < x + w && y < oy + oh && oy < y + h
        }

        fn area(self) -> [u16; 4] {
            match self {
                Self::Glyph(area) => area,
                Self::Circle([x, y, width, height]) => {
                    let across = width.min(height);
                    [x, y, across, across]
                }
            }
        }
    }

    fn record(segment: &mut DrawSegment, draw: Draw, scissor: ScissorRect) {
        let [x, y, width, height] = draw.area().map(f32::from);
        let run = match draw {
            Draw::Glyph(_) => {
                let glyph = GlyphInstance::with_rgba(
                    [x, y, width, height],
                    [0, 0],
                    GlyphPage::new(GlyphPageKind::Mask),
                    [1.0; 4],
                );
                let _ = segment.glyph_batch.add_budgeted(&mut segment.budget, glyph);
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.glyph_scissors,
                    scissor,
                );
                DrawRun::Glyph(segment.glyph_batch.len() - 1..segment.glyph_batch.len())
            }
            Draw::Circle(_) => {
                let radius = width.min(height) / 2.0;
                let centre = Point::new(f64::from(x + radius), f64::from(y + radius));
                let circle = CircleInstance::new(centre, radius, Color::WHITE, [1.0; 2]);
                let _ = segment
                    .circle_batch
                    .add_budgeted(&mut segment.budget, circle);
                DrawSegment::push_scissor_region(
                    &mut segment.budget,
                    &mut segment.circle_scissors,
                    scissor,
                );
                DrawRun::Circle(segment.circle_batch.len() - 1..segment.circle_batch.len())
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
                DrawRun::Circle(range) => circles[range.clone()].to_vec(),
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
        // xorshift64: the same scenes on every run.
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        let mut below = |bound: u16| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % u64::from(bound)) as u16
        };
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
        segment.circle_batch.instances[0].transform_translate[0] = f32::NAN;
        RunOrder::default().join(&mut segment);
        assert_eq!(segment.runs.len(), 3);
    }

    /// A path at `x` in the row of `Draw`s, drawn with `mode` under `clip`.
    fn record_path(segment: &mut DrawSegment, x: f32, mode: BlendMode, clip: &ClipChain) {
        let vertex = segment.vertices.len() as u32;
        let index = segment.indices.len() as u32;
        for corner in [[x, 0.0], [x + 8.0, 0.0], [x, 8.0]] {
            let corner = Vertex::new(corner, [1.0; 4], [0.0; 2]);
            segment.vertices.push(&mut segment.budget, corner);
        }
        for corner in vertex..vertex + 3 {
            segment.indices.push(&mut segment.budget, corner);
        }
        segment.push_tess_batch(
            TessellatedBatch {
                pipeline_key: PipelineKey::with_blend(mode),
                scissor: None,
                index_start: index,
                index_count: 3,
                clip: ResolvedClip::NONE,
                single_coverage: SingleCoverage::NotNeeded,
            },
            clip,
        );
    }

    /// Two paths apart, with a glyph apart from both between them, join under
    /// one clip chain with one source-over blend, and stay as recorded under
    /// two chains or where one of them takes another blend.
    #[test]
    fn a_run_joins_one_of_its_own_clip_and_blend() {
        let open = ClipChain::default();
        let clipped = open
            .append(
                ValidatedClip::rect(Rect::from_xywh(0.0, 0.0, 200.0, 200.0)).expect("a rect"),
                ValidatedAffine::try_new(glam::DMat4::IDENTITY).expect("finite"),
                ClipOp::Intersect,
                false,
                &mut RecordingBudget::default_frame(),
            )
            .expect("the link records");
        for (blend, clip, runs) in [
            (BlendMode::SrcOver, &open, 2),
            (BlendMode::SrcOver, &clipped, 3),
            (BlendMode::Plus, &open, 3),
        ] {
            let mut segment = DrawSegment::new();
            record_path(&mut segment, 0.0, BlendMode::SrcOver, &open);
            record(&mut segment, Draw::Glyph([20, 0, 8, 8]), None);
            record_path(&mut segment, 40.0, blend, clip);
            RunOrder::default().join(&mut segment);
            assert_eq!(segment.runs.len(), runs, "{blend:?} under {clip:?}");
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
