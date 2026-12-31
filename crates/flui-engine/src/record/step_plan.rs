//! The device passes of one step of a filter chain, and what each reads and writes.
//!
//! A step alone writes textures of its own. The steps of several chains are drawn together too: each reads
//! and writes its part of textures the others share ([`filter_sheet`](super::filter_sheet), ADR-0429 §4).

use flui_foundation::geometry::Rect;
use flui_painting::paint::ColorLut;
use smallvec::{SmallVec, smallvec};

use super::{
    blur_plan::{BlurPlan, MAX_PASSES, Texels},
    command_ir::{ChainStep, FilterFrame, ImageFilterPass, LayerFilter, LayerFilterChain, MorphOp},
    morph_plan::MorphPlan,
    resample::ResamplePlan,
};

/// The passes of one step.
#[derive(Clone, Debug)]
pub(crate) struct StepPlan {
    pub(crate) passes: StepPasses,
    /// What the last of them leaves in its texture.
    pub(crate) makes: Texels,
}

/// What the passes of a step do. A fragment program has no plan: it fails closed, and is encoded by itself.
#[expect(
    clippy::large_enum_variant,
    reason = "the plans of a frame lie in lists that keep their room, where a box would be an allocation a frame"
)]
#[derive(Clone, Debug)]
pub(crate) enum StepPasses {
    Blur(BlurPlan),
    Morph(MorphStep),
    /// One pass.
    Resample(ResamplePlan),
    /// One pass, over a frame of `size`: up to
    /// [`MAX_FUSED_COLOR_FILTERS`](super::stage_geometry::MAX_FUSED_COLOR_FILTERS) of them.
    Color {
        filters: LayerFilterChain,
        size: (u32, u32),
    },
    /// One pass, over a frame of `size`.
    Lut {
        lut: ColorLut,
        size: (u32, u32),
    },
}

/// A dilation or an erosion over one frame.
#[derive(Clone, Debug)]
pub(crate) struct MorphStep {
    pub(crate) plan: MorphPlan,
    pub(crate) op: MorphOp,
    /// The first and the last texel of the frame that hold content, across and down: past them the first pass
    /// reads transparency.
    pub(crate) content: [[i32; 2]; 2],
    pub(crate) size: (u32, u32),
}

impl MorphStep {
    fn new(radius: [f32; 2], op: MorphOp, content: Rect<f64>, frame: FilterFrame) -> Self {
        let (left, top) = (frame.origin.x as f64, frame.origin.y as f64);
        // Those whose centres the content holds.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "content far past the frame ends at the last place an i32 holds, past the frame too"
        )]
        let [first, last] = [
            [content.left() - left, content.top() - top].map(|edge| (edge - 0.5).ceil() as i32),
            [content.right() - left, content.bottom() - top]
                .map(|edge| (edge - 0.5).floor() as i32),
        ];
        Self {
            plan: MorphPlan::new(radius),
            op,
            content: [first, last],
            size: frame.dim,
        }
    }
}

impl StepPlan {
    /// The passes of `pass` over `step`, in textures of at most `limit` texels a side; `None` for a fragment
    /// program. The match has no `_` arm: a new pass kind says here how it is drawn.
    pub(crate) fn of(pass: &ImageFilterPass, step: &ChainStep, limit: u32) -> Option<Self> {
        let whole = Texels::of(step.output);
        let size = step.output.dim;
        debug_assert!(
            pass.moves_its_input()
                || matches!(pass, ImageFilterPass::Blur { .. })
                || step.input == step.output,
            "BUG: {pass:?} writes another frame than it reads"
        );
        let (passes, makes) = match pass {
            ImageFilterPass::Blur { .. } => {
                let plan = BlurPlan::of(pass, step, limit)?;
                let makes = plan.result();
                (StepPasses::Blur(plan), makes)
            }
            ImageFilterPass::Morph { radius, op } => {
                let morph = MorphStep::new(*radius, *op, step.support, step.input);
                (StepPasses::Morph(morph), whole)
            }
            ImageFilterPass::Resample { .. } | ImageFilterPass::Projective(_) => {
                let plan = ResamplePlan::of(pass, step)?;
                (StepPasses::Resample(plan), whole)
            }
            ImageFilterPass::ColorMatrix(matrix) => {
                let filters = smallvec![LayerFilter::ColorMatrix(*matrix)];
                return Some(Self::color(filters, step.output));
            }
            ImageFilterPass::Lut(lut) => {
                let lut = lut.clone();
                (StepPasses::Lut { lut, size }, whole)
            }
            ImageFilterPass::Program(_) => return None,
        };
        Some(Self { passes, makes })
    }

    /// The pass that runs `filters` over `frame`.
    pub(crate) fn color(filters: LayerFilterChain, frame: FilterFrame) -> Self {
        Self {
            passes: StepPasses::Color {
                filters,
                size: frame.dim,
            },
            makes: Texels::of(frame),
        }
    }

    /// The size of what each of its passes writes, in order.
    pub(crate) fn sizes(&self) -> SmallVec<[(u32, u32); MAX_PASSES]> {
        match &self.passes {
            StepPasses::Blur(plan) => (plan.passes().iter())
                .map(|pass| pass.target.size())
                .collect(),
            StepPasses::Morph(morph) => smallvec![morph.size; morph.plan.passes().len()],
            StepPasses::Resample(plan) => smallvec![plan.size],
            StepPasses::Color { size, .. } | StepPasses::Lut { size, .. } => smallvec![*size],
        }
    }

    /// How many passes it has.
    pub(crate) fn len(&self) -> usize {
        match &self.passes {
            StepPasses::Blur(plan) => plan.passes().len(),
            StepPasses::Morph(morph) => morph.plan.passes().len(),
            StepPasses::Resample(_) | StepPasses::Color { .. } | StepPasses::Lut { .. } => 1,
        }
    }

    /// How many texels past its frame it may read: a resample alone does, the others hold their reads to it.
    pub(crate) fn guard(&self) -> f64 {
        match &self.passes {
            StepPasses::Resample(plan) => plan.guard(),
            StepPasses::Blur(_)
            | StepPasses::Morph(_)
            | StepPasses::Color { .. }
            | StepPasses::Lut { .. } => 0.0,
        }
    }
}
