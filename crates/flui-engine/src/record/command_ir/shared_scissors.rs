//! One scissor for draws that are cut by none (ADR-0510 §5).
//!
//! A clip gives each draw under it a scissor, and a scissor is state of the pass: 192 pictures in
//! a circle each were 192 calls. Most of those scissors leave their draw as it is, for the clip
//! was made to its bounds. Such a scissor may be any larger one, so neighbours take one around
//! both.

use std::ops::Range;

use super::{DrawRun, DrawSegment, GradientRun, InstanceSpan, ScissorRect, ScissorRegion};
use crate::{
    device::samples::SingleCoverage,
    pixel_space::RootRect,
    record::{
        budget::{BudgetVec, RecordingBudget},
        ink::PixelBox,
    },
};

/// The scissor some draws in a row can share, each keeping the pixels its own left it.
#[derive(Clone, Copy, Debug)]
struct SharedScissor {
    scissor: ScissorRect,
    /// The pixels the draws change.
    ink: PixelBox,
    /// Whether the scissor cuts one of the draws, so that no other may take its place.
    cuts: bool,
}

impl SharedScissor {
    fn of(scissor: ScissorRect, ink: PixelBox) -> Self {
        Self {
            scissor,
            ink,
            cuts: !holds(scissor, ink),
        }
    }

    /// The scissor both share, or `None` where they need one each.
    fn with(self, next: Self) -> Option<Self> {
        let holds_next = !next.cuts && holds(self.scissor, next.ink);
        let scissor = if self.scissor == next.scissor || holds_next {
            self.scissor
        } else if !self.cuts && holds(next.scissor, self.ink) {
            next.scissor
        } else if !self.cuts && !next.cuts {
            around(self.scissor, next.scissor)
        } else {
            return None;
        };
        Some(Self {
            scissor,
            ink: self.ink.union(next.ink),
            cuts: self.cuts || next.cuts,
        })
    }
}

/// Whether `scissor` leaves every pixel of `ink`.
fn holds(scissor: ScissorRect, ink: PixelBox) -> bool {
    scissor.is_none() || ink.within(scissor) == ink
}

/// The smallest scissor that leaves what either does.
fn around(one: ScissorRect, other: ScissorRect) -> ScissorRect {
    let (one, other) = one.zip(other)?;
    let (left, top) = (one.x.min(other.x), one.y.min(other.y));
    let side = |end: i64, start: i64| u32::try_from(end - start).ok();
    let width = side(one.right().max(other.right()), left)?;
    let height = side(one.bottom().max(other.bottom()), top)?;
    Some(RootRect::new(left, top, width, height))
}

/// A span of instances that draw under one scissor.
trait Scissored {
    fn scissor(&mut self) -> &mut ScissorRect;
    fn count(&mut self) -> &mut u32;
    /// Whether one call can draw this span and `next`, were their scissors the same.
    fn draws_with(&self, next: &Self) -> bool;
}

impl Scissored for ScissorRegion {
    fn scissor(&mut self) -> &mut ScissorRect {
        &mut self.scissor
    }
    fn count(&mut self) -> &mut u32 {
        &mut self.count
    }
    fn draws_with(&self, _: &Self) -> bool {
        true
    }
}

impl Scissored for GradientRun {
    fn scissor(&mut self) -> &mut ScissorRect {
        &mut self.scissor
    }
    fn count(&mut self) -> &mut u32 {
        &mut self.count
    }
    fn draws_with(&self, next: &Self) -> bool {
        let is_quads =
            |span: &Self| span.mesh.is_none() && span.single_coverage == SingleCoverage::NotNeeded;
        self.blend == next.blend && is_quads(self) && is_quads(next)
    }
}

/// What [`join_spans`] knows of a span.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SpanShare {
    /// The run that holds the span whole, by its place; `None` where the span keeps its scissor.
    run: Option<usize>,
    /// The pixels its draws change under no scissor.
    ink: PixelBox,
}

/// Joins each of `spans` with the one before where one call can draw both.
fn join_spans<T: Scissored>(
    budget: &mut RecordingBudget,
    spans: &mut BudgetVec<T>,
    shares: &[SpanShare],
) {
    let mut kept = 0;
    let mut last: Option<(usize, SharedScissor)> = None;
    for (at, share) in shares.iter().enumerate() {
        let own = (share.run).map(|run| (run, SharedScissor::of(*spans[at].scissor(), share.ink)));
        let shared = last.zip(own).and_then(|((run, last), (next_run, own))| {
            let one_call = run == next_run && spans[kept - 1].draws_with(&spans[at]);
            one_call.then(|| last.with(own)).flatten()
        });
        if let (Some(shared), Some((run, _))) = (shared, own) {
            let count = *spans[at].count();
            let first = &mut spans[kept - 1];
            *first.count() += count;
            *first.scissor() = shared.scissor;
            last = Some((run, shared));
        } else {
            spans.swap(kept, at);
            kept += 1;
            last = own;
        }
    }
    spans.truncate(budget, kept);
}

impl DrawSegment {
    /// Gives neighbours of a run one scissor where that leaves each the pixels its own did, so
    /// that one call draws them.
    ///
    /// Draws of two runs keep theirs: no call draws both, and a mask is made to the scissors of
    /// its run (`MaskFootprint::from_run`), which is under one chain and so has one. Paths,
    /// fills of a shader and textures of the application keep theirs as well.
    pub(crate) fn share_scissors(&mut self, shares: &mut Vec<SpanShare>) {
        macro_rules! share {
            ($($spans:ident: $($kind:ident)|+),+) => {$(
                if self.$spans.len() > 1 {
                    shares.clear();
                    shares.resize(self.$spans.len(), SpanShare { run: None, ink: PixelBox::EMPTY });
                    for (place, run) in self.runs.iter().enumerate() {
                        if let $(DrawRun::$kind(range))|+ = &run.kind {
                            self.measure_spans(&self.$spans, (place, range), shares);
                        }
                    }
                    join_spans(&mut self.budget, &mut self.$spans, shares);
                }
            )+};
        }
        share!(
            rect_scissors: Rect,
            elliptical_rect_scissors: EllipticalRect,
            arc_scissors: Arc,
            shadow_scissors: Shadow,
            glyph_scissors: Glyph,
            placed_glyph_scissors: PlacedGlyph | GradientGlyph,
            linear_gradient_runs: LinearGradient,
            radial_gradient_runs: RadialGradient,
            sweep_gradient_runs: SweepGradient
        );
        for place in 0..self.runs.len() {
            if let DrawRun::CachedImage(range) = &self.runs[place].kind {
                let range = range.clone();
                let mut scissors =
                    (self.cached_images[range.clone()].iter()).map(|draw| draw.scissor);
                let first = scissors.next();
                if scissors.any(|scissor| Some(scissor) != first) {
                    self.share_image_scissors(range);
                }
            }
        }
    }

    /// Measures the `spans` that the run at `place`, of the draws `range`, holds whole, where it
    /// holds more than one.
    fn measure_spans<T: InstanceSpan>(
        &self,
        spans: &[T],
        (place, range): (usize, &Range<usize>),
        shares: &mut [SpanShare],
    ) {
        let first = spans.partition_point(|span| span.instances().start < range.start);
        let end = spans.partition_point(|span| span.instances().end <= range.end);
        if end <= first + 1 {
            return;
        }
        for at in first..end {
            let drawn = self.runs[place].kind.with_range(spans[at].instances());
            shares[at] = SpanShare {
                run: Some(place),
                ink: self.ink_under_no_scissor(&drawn),
            };
        }
    }

    fn share_image_scissors(&mut self, range: Range<usize>) {
        let mut start = range.start;
        let mut last: Option<SharedScissor> = None;
        for at in range.clone() {
            let ink = self.ink_under_no_scissor(&DrawRun::CachedImage(at..at + 1));
            let own = SharedScissor::of(self.cached_images[at].scissor, ink);
            let shared = last.and_then(|last| last.with(own));
            if shared.is_none() {
                self.set_image_scissors(start..at, last);
                start = at;
            }
            last = shared.or(Some(own));
        }
        self.set_image_scissors(start..range.end, last);
    }

    fn set_image_scissors(&mut self, draws: Range<usize>, to: Option<SharedScissor>) {
        let Some(shared) = to else { return };
        for draw in &mut self.cached_images[draws] {
            draw.scissor = shared.scissor;
        }
    }
}
