//! One scissor for draws that are cut by none (ADR-0510 §5).
//!
//! A clip gives each draw under it a scissor, and a scissor is state of the pass: 192 pictures in
//! a circle each were 192 calls. Most of those scissors leave their draw as it is, for the clip
//! was made to its bounds. Such a scissor may be any larger one, so neighbours take one around
//! both.

use super::{DrawRun, DrawSegment, GradientRun, ScissorRect, ScissorRegion};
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
        let scissor = if self.scissor == next.scissor {
            self.scissor
        } else if !next.cuts && holds(self.scissor, next.ink) {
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

/// Joins each of `spans` with the one before where one call can draw both. `inks` are what they
/// change.
fn join_spans<T: Scissored>(
    budget: &mut RecordingBudget,
    spans: &mut BudgetVec<T>,
    inks: &[PixelBox],
) {
    let mut kept = 0;
    let mut last: Option<SharedScissor> = None;
    for at in 0..spans.len() {
        let own = SharedScissor::of(*spans[at].scissor(), inks[at]);
        let shared = last
            .filter(|_| spans[kept - 1].draws_with(&spans[at]))
            .and_then(|last| last.with(own));
        if let Some(shared) = shared {
            let count = *spans[at].count();
            let first = &mut spans[kept - 1];
            *first.count() += count;
            *first.scissor() = shared.scissor;
            last = Some(shared);
        } else {
            spans.swap(kept, at);
            kept += 1;
            last = Some(own);
        }
    }
    spans.truncate(budget, kept);
}

impl DrawSegment {
    /// Gives draws in a row one scissor where that leaves each the pixels its own did, so that
    /// one call draws them.
    ///
    /// Paths, fills of a shader and textures of the application keep theirs.
    pub(crate) fn share_scissors(&mut self, inks: &mut Vec<PixelBox>) {
        macro_rules! share {
            ($($spans:ident: $kind:ident),+) => {$(
                if self.$spans.len() > 1 {
                    inks.clear();
                    for span in &self.$spans {
                        let drawn = super::InstanceSpan::instances(span);
                        inks.push(self.ink_under_no_scissor(&DrawRun::$kind(drawn)));
                    }
                    join_spans(&mut self.budget, &mut self.$spans, inks);
                }
            )+};
        }
        share!(
            rect_scissors: Rect,
            elliptical_rect_scissors: EllipticalRect,
            circle_scissors: Circle,
            arc_scissors: Arc,
            shadow_scissors: Shadow,
            glyph_scissors: Glyph,
            linear_gradient_runs: LinearGradient,
            radial_gradient_runs: RadialGradient,
            sweep_gradient_runs: SweepGradient
        );

        let Some(first) = self.cached_images.first().map(|draw| draw.scissor) else {
            return;
        };
        if self.cached_images.iter().all(|draw| draw.scissor == first) {
            return;
        }
        let mut start = 0;
        let mut last: Option<SharedScissor> = None;
        for at in 0..self.cached_images.len() {
            let ink = self.ink_under_no_scissor(&DrawRun::CachedImage(at..at + 1));
            let own = SharedScissor::of(self.cached_images[at].scissor, ink);
            let shared = last.and_then(|last| last.with(own));
            if shared.is_none() {
                self.set_image_scissors(start..at, last);
                start = at;
            }
            last = shared.or(Some(own));
        }
        self.set_image_scissors(start..self.cached_images.len(), last);
    }

    fn set_image_scissors(&mut self, draws: std::ops::Range<usize>, to: Option<SharedScissor>) {
        let Some(shared) = to else { return };
        for draw in &mut self.cached_images[draws] {
            draw.scissor = shared.scissor;
        }
    }
}
