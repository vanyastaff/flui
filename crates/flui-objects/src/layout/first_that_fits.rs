//! `RenderFirstThatFits`: of its children, alternatives in order of preference, it shows the
//! first that fits and lays each out at most once per layout.
//!
//! # Layout
//!
//! Every alternative but the last is laid out, in order, under the *probe constraints*: the
//! incoming constraints loosened, with the maximum lifted to infinity on the axes [`FitAxes`]
//! names. The first whose size is within the incoming maximum on those axes is the choice, and
//! it is shown at the size its probe gave it: it is not laid out again. The last alternative is
//! never probed: when no earlier one fits it is laid out once, under the incoming constraints.
//! The alternatives after the choice are not laid out in that pass. The object is the shown
//! child's size constrained by the incoming constraints, the child at its top left.
//!
//! One layout per child per pass, under one set of constraints, is what lets a child that
//! builds during layout (a `LayoutBuilder`) settle: it is built for the constraints it is laid
//! out under, and two sets in one pass would build it twice and change its constraints on every
//! pass of the frame. A `LayoutBuilder` in an alternative that is not the last therefore sees
//! the lifted maximum on the chosen axes, not the incoming one.
//!
//! An alternative that fills the space it is given has no finite size once a maximum is
//! lifted. The pipeline refuses a non-finite size as a layout failure and hands the parent a
//! stand-in, so such an alternative belongs last. A degraded probe ends the probing and the
//! last alternative is then shown: one whose layout or a node in it failed, one poisoned that
//! served its last size, or one served from a cache that a degraded pass built. The context
//! answers only whether some layout of the pass was degraded, so such a probe's size is not told
//! apart from a stand-in. An alternative that recovers below a relayout boundary is probed again
//! in the frame it recovers in, since the pipeline lays out every degraded node above a
//! recovered relayout root, this object included. The dry
//! layout ends its probing at a dry size the walk would refuse: one that is not finite or lies
//! outside the probe constraints.
//!
//! # What is shown
//!
//! The shown child and its baselines are one record, written by the layout that chose it and
//! by nothing else: paint, hit testing, the semantics visit and the actual baseline read it.
//! The other alternatives stay mounted, so their state survives a change of choice, and are
//! neither painted, hit nor published. A layout that returns an error, or whose size the walk
//! refuses, shows nothing until a layout succeeds: it may already have moved the child the
//! record named. The object does not clip: the child it shows lies inside it, except a last
//! alternative the walk skips as poisoned, which keeps the size it last committed.
//!
//! A pass in which a probe fails returns a size and commits the last alternative. When the
//! direct probe child itself fails with an open retriable error, the walk keeps this object
//! unsettled (`RenderFlags::LAYOUT_UNSETTLED`), so paint, hit testing, `PipelineOwner::shows`
//! and the semantics walk all skip it until that probe poisons or recovers; when a deeper node
//! inside a wrapper probe fails, the wrapper stays unsettled while this object settles on and
//! paints the last alternative, so hit testing and semantics reach that painted alternative.
//!
//! Intrinsic sizes are the first alternative's. The dry layout and the dry baseline make the
//! layout's choice from the children's dry sizes while no alternative the layout lays out is
//! degraded: a dry layout sees no failure, poison or degraded cache, so then it may choose an
//! alternative the layout passed over, or size the last alternative where the layout took a
//! stand-in. An alternative that builds during layout answers a dry layout with zero
//! (`RenderLayoutBuilder`), so a parent that asks for one needs alternatives that can answer.
//!
//! A child the layout skips keeps its flag that it needs layout and its last size, and the
//! pipeline accepts that, as it does for a theater's offstage entries: paint, hit testing and
//! the semantics visit pass over a child its parent did not place in its current layout. A child
//! never laid out has no placement and reads as placed, so this object's paint, hit test and
//! semantics visit read the record of the shown child.

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Size};
use flui_rendering::{
    BoxProtocol, Protocol, RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

/// The axes on which a first-that-fits layout lifts the maximum when it probes an alternative,
/// and on which an alternative's size must be within the incoming maximum to fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the non-empty sets of the two axes of a box"
)]
pub enum FitAxes {
    /// The width alone: an alternative is probed under the incoming maximum height.
    Horizontal,
    /// The height alone: an alternative is probed under the incoming maximum width.
    Vertical,
    /// Both the width and the height.
    #[default]
    Both,
}

/// Whether `size`, a probe's, is within `incoming`'s maximum. On an axis the probe did not lift
/// the probe holds the size within it already: the walk refuses a laid-out size outside the
/// probe constraints, and the dry choice refuses a dry one.
fn fits(size: Size, incoming: BoxConstraints) -> bool {
    size.width <= incoming.max_width && size.height <= incoming.max_height
}

impl FitAxes {
    const fn lifts_width(self) -> bool {
        matches!(self, Self::Horizontal | Self::Both)
    }

    const fn lifts_height(self) -> bool {
        matches!(self, Self::Vertical | Self::Both)
    }

    /// `incoming` loosened, with the maximum infinite on these axes.
    fn probe_constraints(self, incoming: BoxConstraints) -> BoxConstraints {
        let lifted = |lifts: bool, max: f64| if lifts { f64::INFINITY } else { max };
        BoxConstraints::new(
            0.0,
            lifted(self.lifts_width(), incoming.max_width),
            0.0,
            lifted(self.lifts_height(), incoming.max_height),
        )
    }

    /// The choice among `child_count` alternatives under `incoming`, each alternative before the
    /// last measured by `probe` under the probe constraints. `probe` answers `None` for a size
    /// that cannot be judged, which ends the probing.
    fn choose(
        self,
        incoming: BoxConstraints,
        child_count: usize,
        mut probe: impl FnMut(usize, BoxConstraints) -> RenderResult<Option<Size>>,
    ) -> RenderResult<Option<Choice>> {
        let Some(last) = child_count.checked_sub(1) else {
            return Ok(None);
        };
        let probe_constraints = self.probe_constraints(incoming);
        for slot in 0..last {
            match probe(slot, probe_constraints)? {
                Some(size) if fits(size, incoming) => {
                    return Ok(Some(Choice::Probed { slot, size }));
                }
                Some(_) => {}
                None => break,
            }
        }
        Ok(Some(Choice::Last { slot: last }))
    }
}

/// Which alternative a pass shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Choice {
    /// An alternative before the last fit at `size` under the probe constraints.
    Probed { slot: usize, size: Size },
    /// No earlier alternative fit: the last, laid out under the incoming constraints.
    Last { slot: usize },
}

/// What the last committed layout shows: the child's slot and its baselines, where it lies.
#[derive(Debug, Clone, Copy, PartialEq)]
struct VisibleChild {
    slot: usize,
    /// Alphabetic and ideographic, in the order of [`BASELINES`]; a non-finite one is left out.
    baselines: [Option<f64>; 2],
}

/// The baselines a layout records, in the order [`baseline_slot`] reads them.
const BASELINES: [TextBaseline; 2] = [TextBaseline::Alphabetic, TextBaseline::Ideographic];

const fn baseline_slot(baseline: TextBaseline) -> usize {
    match baseline {
        TextBaseline::Alphabetic => 0,
        TextBaseline::Ideographic => 1,
    }
}

/// Shows the first of its children that fits (the module documentation gives the rule).
///
/// Every field but the shown record is configuration.
#[derive(Debug, Clone, Default)]
pub struct RenderFirstThatFits {
    axes: FitAxes,
    /// What the last committed layout shows: `None` before a layout, after one that failed or
    /// whose size the walk refused, and with no children.
    visible_child: Option<VisibleChild>,
}

impl RenderFirstThatFits {
    /// A layout that probes its alternatives on both axes.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder: the axes an alternative must fit on.
    #[must_use]
    pub fn with_axes(mut self, axes: FitAxes) -> Self {
        self.axes = axes;
        self
    }

    /// Sets the axes an alternative must fit on, reporting a layout when they change.
    pub fn set_axes(&mut self, axes: FitAxes) -> RenderUpdateImpact {
        if self.axes == axes {
            return RenderUpdateImpact::NONE;
        }
        self.axes = axes;
        RenderUpdateImpact::LAYOUT
    }

    /// The choice a dry layout makes. A dry size the walk would refuse (not finite, or outside
    /// the probe constraints) ends the probing, as the stand-in for a refused size ends a
    /// layout's. A dry layout sees no failure, poison or degraded cache, so where a probe is
    /// degraded the dry choice may name an alternative the layout passed over.
    fn choose_dry(
        &self,
        incoming: BoxConstraints,
        child_count: usize,
        mut dry_layout: impl FnMut(usize, BoxConstraints) -> RenderResult<Size>,
    ) -> RenderResult<Option<Choice>> {
        self.axes
            .choose(incoming, child_count, |slot, constraints| {
                let size = dry_layout(slot, constraints)?;
                let accepted = <BoxProtocol as Protocol>::validate_layout_output(
                    "RenderFirstThatFits",
                    &constraints,
                    &size,
                )
                .is_ok();
                Ok(accepted.then_some(size))
            })
    }

    /// The constraints `choice` laid its child out under.
    fn constraints_of(&self, choice: Choice, incoming: BoxConstraints) -> BoxConstraints {
        match choice {
            Choice::Probed { .. } => self.axes.probe_constraints(incoming),
            Choice::Last { .. } => incoming,
        }
    }

    /// Lays out what the pass shows and returns the object's size with the record to commit.
    fn lay_out(
        &self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<(Size, Option<VisibleChild>)> {
        let incoming = *ctx.constraints();
        let choice = self
            .axes
            .choose(incoming, ctx.child_count(), |slot, constraints| {
                let size = ctx.layout_child(slot, constraints)?;
                Ok((!ctx.descendant_layout_degraded()).then_some(size))
            })?;
        let (slot, child_size) = match choice {
            None => return Ok((incoming.smallest(), None)),
            Some(Choice::Probed { slot, size }) => (slot, size),
            Some(Choice::Last { slot }) => (slot, ctx.layout_child(slot, incoming)?),
        };
        ctx.position_child(slot, Offset::ZERO);
        // The walk answers a child's actual baseline only where it is finite.
        let mut baselines = [None; 2];
        for (recorded, baseline) in baselines.iter_mut().zip(BASELINES) {
            *recorded = ctx.child_distance_to_actual_baseline(slot, baseline)?;
        }
        Ok((
            incoming.constrain(child_size),
            Some(VisibleChild { slot, baselines }),
        ))
    }
}

impl flui_foundation::inspect::Inspect for RenderFirstThatFits {
    fn kind(&self) -> &'static str {
        "RenderFirstThatFits"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("axes", &self.axes).default(&FitAxes::Both);
    }
}

impl RenderBox for RenderFirstThatFits {
    type Arity = Variable;
    type ParentData = BoxParentData;

    /// The slot of the child the last committed layout shows.
    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field(
            "shown",
            &self.visible_child.map(|visible_child| visible_child.slot),
        );
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        self.visible_child = None;
        let (size, visible_child) = self.lay_out(ctx)?;
        // The walk checks the size once this returns and keeps the old geometry if it refuses
        // it; the record is committed only with a size it accepts.
        if <BoxProtocol as Protocol>::validate_layout_output(
            "RenderFirstThatFits",
            ctx.constraints(),
            &size,
        )
        .is_ok()
        {
            self.visible_child = visible_child;
        }
        Ok(size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        let choice = self.choose_dry(constraints, ctx.child_count(), |slot, child| {
            ctx.child_dry_layout(slot, child)
        })?;
        let child_size = match choice {
            None => return Ok(constraints.smallest()),
            Some(Choice::Probed { size, .. }) => size,
            Some(Choice::Last { slot }) => ctx.child_dry_layout(slot, constraints)?,
        };
        Ok(constraints.constrain(child_size))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let choice = self.choose_dry(constraints, ctx.child_count(), |slot, child| {
            ctx.child_dry_layout(slot, child)
        })?;
        let Some(choice) = choice else {
            return Ok(None);
        };
        let slot = match choice {
            Choice::Probed { slot, .. } | Choice::Last { slot } => slot,
        };
        let child_constraints = self.constraints_of(choice, constraints);
        Ok(ctx
            .child_dry_baseline(slot, child_constraints, baseline)?
            .filter(|value| value.is_finite()))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        Ok(self
            .visible_child
            .and_then(|visible_child| visible_child.baselines[baseline_slot(baseline)]))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_min_intrinsic_width(0, height)
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_max_intrinsic_width(0, height)
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_min_intrinsic_height(0, width)
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        if ctx.child_count() == 0 {
            return Ok(0.0);
        }
        ctx.child_max_intrinsic_height(0, width)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        if let Some(visible_child) = self.visible_child {
            ctx.paint_child(visible_child.slot);
        }
    }

    /// Only the shown child is published; the other alternatives are mounted and not presented.
    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.visible_child
            .is_some_and(|visible_child| visible_child.slot == child_slot)
    }

    /// Only the shown child is hit, where it lies: the object paints nothing of its own.
    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        self.visible_child
            .is_some_and(|visible_child| ctx.hit_test_child_at_layout_offset(visible_child.slot))
    }
}
