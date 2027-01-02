//! The last step of a splice: the runs of the recording, and the batches of
//! triangles they name. The first of them may merge into what the segment
//! ends with, as it did, or did not, where it was recorded.

use std::ops::Range;

use super::{KeptGlyphCounts, Placing};
use crate::record::budget::{BudgetVec, RecordingBudget};
use crate::record::cache::capture::{ArenaBases, ChunkRecording};
use crate::record::clip_chain::ClipChain;
use crate::record::command_ir::{
    DrawRun, DrawSegment, RecordedRun, ResidentMeshBatch, TessellatedBatch,
};
use crate::record::ink::PixelBox;

/// A run of the recording, and the pixels it may change here.
type PlacedRun = (DrawRun, Option<PixelBox>);

/// How the next run joins the segment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Joins {
    /// By the recording rule, as it would recorded here: the first run, and what
    /// is left of a run whose first batch was pushed for [`Self::AfterCull`].
    ByRule,
    /// By the recording rule, its first batch too: the run before it had
    /// glyphs alone, and the entry scissor left none of them.
    AfterCull,
    /// As a run of its own: it was recorded apart from the one before it.
    Apart,
}

/// A batch of triangles. A recording's batches are appended as the runs that
/// name them come up, so that the first batch of a run after one the cull
/// emptied meets the merge rule as it would recorded here.
trait SplicedBatch: Sized {
    /// The recording's batches of this kind, and the pixels the first one may
    /// change where it grew the batch before its chunk.
    fn captured(recording: &ChunkRecording) -> (&[Self], Option<PixelBox>);

    /// The segment's batches of this kind.
    fn arena(segment: &mut DrawSegment) -> (&mut RecordingBudget, &mut BudgetVec<Self>);

    /// The batches of this kind `run` names.
    fn named_by(run: &mut DrawRun) -> Option<&mut Range<usize>>;

    /// The batch as it stands in the segment.
    fn placed(&self, at: &Placing<'_>) -> Self;

    /// Pushes the batch by the recording rule.
    fn push(self, segment: &mut DrawSegment, chain: &ClipChain, ink: Option<PixelBox>);
}

impl SplicedBatch for TessellatedBatch {
    fn captured(recording: &ChunkRecording) -> (&[Self], Option<PixelBox>) {
        recording
            .cold
            .as_deref()
            .map_or((&[], None), |cold| (&cold.tess_batches, cold.grown_batch))
    }

    fn arena(segment: &mut DrawSegment) -> (&mut RecordingBudget, &mut BudgetVec<Self>) {
        (&mut segment.budget, &mut segment.tess_batches)
    }

    fn named_by(run: &mut DrawRun) -> Option<&mut Range<usize>> {
        match run {
            DrawRun::Tess(range) => Some(range),
            _ => None,
        }
    }

    fn placed(&self, at: &Placing<'_>) -> Self {
        Self {
            scissor: at.ambient.scissor,
            clip: at.ambient.clip,
            index_start: self.index_start + at.offsets.indices,
            ..self.clone()
        }
    }

    fn push(self, segment: &mut DrawSegment, chain: &ClipChain, ink: Option<PixelBox>) {
        segment.push_tess_batch(self, chain, ink);
    }
}

impl SplicedBatch for ResidentMeshBatch {
    fn captured(recording: &ChunkRecording) -> (&[Self], Option<PixelBox>) {
        recording.cold.as_deref().map_or((&[], None), |cold| {
            (&cold.resident_mesh_batches, cold.grown_resident_batch)
        })
    }

    fn arena(segment: &mut DrawSegment) -> (&mut RecordingBudget, &mut BudgetVec<Self>) {
        (&mut segment.budget, &mut segment.resident_mesh_batches)
    }

    fn named_by(run: &mut DrawRun) -> Option<&mut Range<usize>> {
        match run {
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => Some(range),
            _ => None,
        }
    }

    fn placed(&self, at: &Placing<'_>) -> Self {
        Self {
            scissor: at.ambient.scissor,
            clip: at.ambient.clip,
            instance_start: self.instance_start + at.offsets.resident_mesh_instances,
            ..self.clone()
        }
    }

    fn push(self, segment: &mut DrawSegment, chain: &ClipChain, ink: Option<PixelBox>) {
        segment.push_resident_mesh_batch(self, chain, ink);
    }
}

/// How far a splice has come in the recording's batches of one kind.
struct Batches<'a, B> {
    captured: &'a [B],
    /// How many of them were appended.
    appended: usize,
    /// How many of those a batch before them absorbed, each moving every later
    /// batch down one.
    absorbed: usize,
}

impl<'a, B: SplicedBatch> Batches<'a, B> {
    fn of(recording: &'a ChunkRecording) -> Self {
        Self {
            captured: B::captured(recording).0,
            appended: 0,
            absorbed: 0,
        }
    }

    /// Appends the batch the chunk began with, where it began with one of this
    /// kind: one that grew the batch before the chunk, which no run of the
    /// recording names, or the first of its `first` run, which keeps the rest.
    /// Answers whether it did.
    fn lead(
        &mut self,
        segment: &mut DrawSegment,
        at: &Placing<'_>,
        first: &mut Option<PlacedRun>,
    ) -> bool {
        if self.captured.is_empty() {
            return false;
        }
        let ink = if let (_, Some(grown)) = B::captured(at.recording) {
            at.ink(grown)
        } else {
            let Some((run, ink)) = first else {
                return false;
            };
            let ink = *ink;
            match B::named_by(run) {
                Some(named) if named.start == 0 && named.end > 1 => named.start = 1,
                Some(named) if named.start == 0 => *first = None,
                _ => return false,
            }
            ink
        };
        self.push_next(segment, at, ink);
        true
    }

    /// Appends the batches up to the last that `named`, a run that `joins` the
    /// segment, names. A run after one the cull emptied has its first batch
    /// pushed by the recording rule, and is left with the rest, which merges
    /// into the run that batch recorded.
    fn follow(
        &mut self,
        segment: &mut DrawSegment,
        at: &Placing<'_>,
        named: &mut Range<usize>,
        ink: Option<PixelBox>,
        joins: &mut Joins,
    ) {
        let end = named.end.min(self.captured.len());
        if *joins == Joins::AfterCull && named.start == self.appended && self.appended < end {
            self.push_next(segment, at, ink);
            named.start += 1;
            *joins = if named.start < named.end {
                Joins::ByRule
            } else {
                Joins::Apart
            };
        }
        self.append_to(segment, at, end);
    }

    /// Pushes the next batch by the recording rule, which may merge it into the
    /// segment's last.
    fn push_next(&mut self, segment: &mut DrawSegment, at: &Placing<'_>, ink: Option<PixelBox>) {
        let before = B::arena(segment).1.len();
        self.captured[self.appended]
            .placed(at)
            .push(segment, at.ambient.chain, ink);
        self.appended += 1;
        if B::arena(segment).1.len() == before {
            self.absorbed += 1;
        }
    }

    /// Appends the batches before `end` that are not appended yet, each as one
    /// of its own.
    fn append_to(&mut self, segment: &mut DrawSegment, at: &Placing<'_>, end: usize) {
        if self.appended < end {
            let (budget, arena) = B::arena(segment);
            let batches = &self.captured[self.appended..end];
            arena.extend(budget, batches.iter().map(|batch| batch.placed(at)));
            self.appended = end;
        }
    }
}

impl DrawSegment {
    /// Appends the runs, and the batches of triangles they name, by `bases`,
    /// where each arena stood before the splice.
    pub(super) fn splice_runs(&mut self, at: &Placing<'_>, bases: ArenaBases) {
        let recording = at.recording;
        let mut tess = Batches::<TessellatedBatch>::of(recording);
        let mut resident = Batches::<ResidentMeshBatch>::of(recording);
        let mut runs = (recording.runs.iter()).map(|run| (run.kind.clone(), at.ink(run.ink)));
        let mut first = runs.next();
        // A batch that grew the one before the chunk was drawn before every run
        // of the recording, the first of the other kind's among them.
        let mesh_grew = recording
            .cold
            .as_deref()
            .is_some_and(|cold| cold.grown_resident_batch.is_some());
        if mesh_grew || !tess.lead(self, at, &mut first) {
            resident.lead(self, at, &mut first);
        }

        let mut joins = Joins::ByRule;
        for (mut run, ink) in first.into_iter().chain(runs) {
            if let Some(named) = TessellatedBatch::named_by(&mut run) {
                tess.follow(self, at, named, ink, &mut joins);
            } else if let Some(named) = ResidentMeshBatch::named_by(&mut run) {
                resident.follow(self, at, named, ink, &mut joins);
            }
            match rebased_run(
                &run,
                bases,
                tess.absorbed,
                resident.absorbed,
                at.kept_glyph_counts,
            ) {
                None if run.is_of_glyphs() => {
                    joins = Joins::AfterCull;
                }
                None => {}
                Some(DrawRun::ShaderFill(range)) => {
                    self.record_fills(range, at.ambient.chain, ink);
                    joins = Joins::Apart;
                }
                Some(kind) if joins == Joins::Apart => {
                    self.push_run_apart(kind, at.ambient.chain, ink);
                }
                Some(kind) => {
                    self.record_measured_run(kind, at.ambient.chain, ink);
                    joins = Joins::Apart;
                }
            }
        }
        tess.append_to(self, at, tess.captured.len());
        resident.append_to(self, at, resident.captured.len());
    }

    /// Appends a run that merges into none.
    fn push_run_apart(&mut self, kind: DrawRun, chain: &ClipChain, ink: Option<PixelBox>) {
        let single_coverage_steps =
            self.run_single_coverage_steps(&kind)
                .min(crate::device::samples::SingleCoverage::MAX_STEPS_PER_PASS) as u16;
        self.runs.push(
            &mut self.budget,
            RecordedRun {
                kind,
                clip: chain.clone(),
                single_coverage_steps,
                ink,
                form: chain.form(),
                shares_copy: false,
            },
        );
    }
}

/// `run` rebased by `bases`, a tessellated range moved down by the
/// `absorbed` batches before it; a glyph range takes the glyphs `kept_glyph_counts` keeps
/// of it, and one that keeps none leaves no run (`None`), as does an empty
/// range.
fn rebased_run(
    run: &DrawRun,
    bases: ArenaBases,
    absorbed: usize,
    resident_absorbed: usize,
    kept_glyph_counts: Option<KeptGlyphCounts<'_>>,
) -> Option<DrawRun> {
    let range = kept_glyph_counts
        .and_then(|kept_glyph_counts| kept_glyph_counts.of(run))
        .unwrap_or_else(|| run.range());
    if range.is_empty() {
        return None;
    }
    // An absorbed batch merged into one at a lower index, so the batches
    // after it sit no lower than the base less the absorbed: no underflow.
    let absorbed = match run {
        DrawRun::Tess(_) => absorbed,
        DrawRun::ResidentMesh(_) | DrawRun::PathTiles(_) => resident_absorbed,
        _ => 0,
    };
    let base = bases.of(run);
    Some(run.with_range(range.start + base - absorbed..range.end + base - absorbed))
}
