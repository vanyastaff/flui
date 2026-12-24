//! `RenderStack` — variable-arity render object that overlays children,
//! with both auto-aligned ("non-positioned") and `Positioned`-decorated
//! ("positioned") layout flows.
//!
//! # Typed positioning
//!
//! A child's layout could be decided by reading raw optional
//! `top` / `right` / `bottom` / `left` / `width` / `height`
//! fields off its `StackParentData` at every site that needs
//! the position decision; "did the caller actually opt into
//! positioning?" would then be a property that re-reads the same optional
//! fields.
//!
//! Instead the bimodal decision is lifted to a **typed view** —
//! [`PositionedSpec`] — that is constructed once via
//! [`PositionedSpec::from_parent_data`] and *cannot exist for a
//! non-positioned child*. The compiler then forces every call site
//! that needs the positioning math to go through the typed methods on
//! `PositionedSpec`. The optional-field tangle exists only in
//! `StackParentData` (preserved for back-compat); the layout code
//! never sees it.
//!
//! Other Rust niceties:
//!
//! * `const fn` builders (`with_fit`, `with_alignment`,
//!   `with_clip_behavior`) compose at compile time.
//! * Setters report typed update impacts, so the pipeline admits only the
//!   layout, paint and semantics work a configuration change requires.
//! * `has_visual_overflow()` is a post-layout query method, which makes the
//!   overflow signal observable for tests and diagnostics without touching
//!   painting.

pub use super::stack_fit::StackFit;
use crate::shown::OverflowClip;
use flui_foundation::TextDirection;
use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use smallvec::SmallVec;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext,
    },
    parent_data::StackParentData,
    traits::{RenderBox, TextBaseline},
};

// =============================================================================
// PositionedSpec — typed view over a positioned child's StackParentData
// =============================================================================

/// Typed snapshot of the six optional positioning fields that make a
/// child "positioned" inside a [`RenderStack`].
///
/// Constructed only by [`PositionedSpec::from_parent_data`], which
/// returns `None` for non-positioned children — that's the discipline
/// that lets the layout code branch on `Option<PositionedSpec>`
/// instead of re-checking individual `Option<f64>` fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PositionedSpec {
    /// Distance from parent's top edge.
    pub top: Option<f64>,
    /// Distance from parent's right edge.
    pub right: Option<f64>,
    /// Distance from parent's bottom edge.
    pub bottom: Option<f64>,
    /// Distance from parent's left edge.
    pub left: Option<f64>,
    /// Explicit width.
    pub width: Option<f64>,
    /// Explicit height.
    pub height: Option<f64>,
}

impl PositionedSpec {
    /// Lifts a `StackParentData` into a typed positioning view, resolving its
    /// [`HorizontalInsets`](flui_rendering::parent_data::HorizontalInsets)
    /// against `text_direction`: a directional `start` is the left inset in
    /// left-to-right text and the right one in right-to-left text, and `end`
    /// the opposite.
    ///
    /// Returns `None` when none of the positioning fields is set —
    /// i.e. when the child is "non-positioned" and should be sized by
    /// the [`StackFit`] / aligned by the stack's [`Alignment`].
    pub fn from_parent_data(pd: &StackParentData, text_direction: TextDirection) -> Option<Self> {
        if !pd.is_positioned() {
            return None;
        }
        let (left, right) = pd.horizontal.resolve(text_direction);
        Some(Self {
            top: pd.top,
            right,
            bottom: pd.bottom,
            left,
            width: pd.width,
            height: pd.height,
        })
    }

    /// Computes the constraints that should be passed to the positioned
    /// child, given the stack's resolved `size`.
    ///
    /// A paired-edge (left+right or top+bottom) tightens
    /// the corresponding dimension to the remaining gap; otherwise an
    /// explicit `width`/`height` tightens; otherwise the child is loose.
    pub fn child_constraints(&self, stack_size: Size) -> BoxConstraints {
        let mut cc = BoxConstraints::UNCONSTRAINED;

        let tighten_w = if let (Some(l), Some(r)) = (self.left, self.right) {
            Some((stack_size.width - l - r).max(0.0))
        } else {
            self.width.map(|w| w.max(0.0))
        };
        let tighten_h = if let (Some(t), Some(b)) = (self.top, self.bottom) {
            Some((stack_size.height - t - b).max(0.0))
        } else {
            self.height.map(|h| h.max(0.0))
        };

        if let Some(w) = tighten_w {
            cc = cc.tighten(Some(w), None);
        }
        if let Some(h) = tighten_h {
            cc = cc.tighten(None, Some(h));
        }
        cc
    }

    /// Computes the child's top-left offset within `stack_size`, given
    /// the laid-out `child_size` and the stack's fallback `alignment`.
    ///
    /// * x = left, OR stack.width − right − child.width, OR
    ///   `alignment.along_offset(stack − child).dx`.
    /// * y = top, OR stack.height − bottom − child.height, OR
    ///   `alignment.along_offset(stack − child).dy`.
    pub fn child_offset(&self, stack_size: Size, child_size: Size, alignment: Alignment) -> Offset {
        let free_w = stack_size.width - child_size.width;
        let free_h = stack_size.height - child_size.height;

        let x = if let Some(left) = self.left {
            left
        } else if let Some(right) = self.right {
            stack_size.width - right - child_size.width
        } else {
            alignment_along_axis(alignment.x, free_w)
        };

        let y = if let Some(top) = self.top {
            top
        } else if let Some(bottom) = self.bottom {
            stack_size.height - bottom - child_size.height
        } else {
            alignment_along_axis(alignment.y, free_h)
        };

        Offset::new(x, y)
    }
}

/// Maps an alignment scalar in [-1, 1] to a position in [0, free].
#[inline]
fn alignment_along_axis(component: f64, free: f64) -> f64 {
    free * (component + 1.0) * 0.5
}

/// Maps a [`TextBaseline`] kind into compact per-kind storage.
#[inline]
const fn baseline_kind_index(baseline: TextBaseline) -> usize {
    match baseline {
        TextBaseline::Alphabetic => 0,
        TextBaseline::Ideographic => 1,
    }
}

// =============================================================================
// StackSizes — shared sizing result used by perform_layout and compute_dry_layout
// =============================================================================

/// Intermediate result from the stack sizing pass.
///
/// Shared between [`RenderStack::perform_layout`] (which continues to
/// positioning) and [`RenderBox::compute_dry_layout`] (which only needs the
/// container size). Mirrors the `FlexSizes` pattern in `flex.rs`.
struct StackSizes {
    /// Constrained container size.
    size: Size,
    /// Per-child sizes: the actual laid-out size for non-positioned children,
    /// [`Size::ZERO`] as a placeholder for positioned children (which are not
    /// measured in the sizing pass).
    child_sizes: SmallVec<[Size; 16]>,
}

// =============================================================================
// RenderStack
// =============================================================================

/// Render object that overlays its children, with two layout flows
/// keyed on whether each child has positioning information in its
/// [`StackParentData`].
///
/// **Non-positioned children** are laid out under constraints derived
/// from [`StackFit`] and aligned per [`alignment`](Self::alignment)
/// inside the stack's box. They are the primary contributors to the
/// stack's *size*.
///
/// **Positioned children** are laid out under constraints derived from
/// their [`PositionedSpec`] (synthesised from the `top`/`right`/
/// `bottom`/`left`/`width`/`height` fields on `StackParentData`) and
/// positioned anywhere — possibly outside the box. They do **not**
/// contribute to the stack's size.
///
/// After layout, [`has_visual_overflow`](Self::has_visual_overflow)
/// reports whether a child fell outside the stack box: a positioned child
/// placed past an edge, or an aligned one under an alignment beyond -1..=1.
/// While it does and [`clip_behavior`](Self::clip_behavior) is not
/// `Clip::None`, paint clips the children to the box and the box reports the
/// same clip to the semantics and input-region walks.
#[derive(Debug, Clone)]
pub struct RenderStack {
    fit: StackFit,
    alignment: Alignment,
    /// Reading direction used to resolve a positioned child's `start`/`end`
    /// into physical `left`/`right`.
    text_direction: TextDirection,
    clip_behavior: Clip,
    /// Whether a child lies outside the box, written by
    /// `perform_layout` alone (`crate::shown`).
    overflow: OverflowClip,
    /// Child count snapshot for hit-testing.
    child_count: usize,
    /// Highest positioned natural line from the last successful layout.
    reported_baselines: [Option<f64>; 2],
}

impl RenderStack {
    /// Creates a stack with `StackFit::Loose`, `Alignment::TOP_LEFT`,
    /// and `Clip::HardEdge`.
    pub const fn new() -> Self {
        Self {
            fit: StackFit::Loose,
            alignment: Alignment::TOP_LEFT,
            text_direction: TextDirection::Ltr,
            clip_behavior: Clip::HardEdge,
            overflow: OverflowClip::new(),
            child_count: 0,
            reported_baselines: [None; 2],
        }
    }

    /// Builder: set the fit applied to non-positioned children.
    #[must_use]
    pub const fn with_fit(mut self, fit: StackFit) -> Self {
        self.fit = fit;
        self
    }

    /// Builder: set the alignment used for non-positioned children and
    /// as the fallback for positioned children with neither
    /// left/right nor top/bottom.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Builder: set the reading direction used to resolve `start`/`end`.
    #[must_use]
    pub const fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Builder: set the clip behavior used when overflow occurs.
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Returns the current fit.
    #[inline]
    pub fn fit(&self) -> StackFit {
        self.fit
    }

    /// Returns the current alignment.
    #[inline]
    pub fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// Returns the current clip behavior.
    #[inline]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Returns whether a child of the last layout fell outside the stack
    /// box. `true` before the first layout and
    /// after a layout that failed, that a descendant degraded or whose size
    /// the walk refused: the box then clips to the size it keeps.
    #[inline]
    pub fn has_visual_overflow(&self) -> bool {
        self.overflow.clips()
    }

    /// Updates the fit and reports layout when changed.
    pub fn set_fit(&mut self, fit: StackFit) -> flui_rendering::RenderUpdateImpact {
        if self.fit == fit {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.fit = fit;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the alignment and reports layout when changed.
    pub fn set_alignment(&mut self, alignment: Alignment) -> flui_rendering::RenderUpdateImpact {
        if self.alignment == alignment {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.alignment = alignment;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the reading direction and reports layout when changed.
    pub fn set_text_direction(
        &mut self,
        text_direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.text_direction == text_direction {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.text_direction = text_direction;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Updates the clip behavior and reports paint plus semantics when changed.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> flui_rendering::RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.clip_behavior = clip_behavior;
        flui_rendering::RenderUpdateImpact::PAINT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Returns the constraints to pass to non-positioned children for
    /// the given incoming stack constraints + fit.
    fn non_positioned_constraints(&self, incoming: BoxConstraints) -> BoxConstraints {
        match self.fit {
            StackFit::Loose => incoming.loosen(),
            StackFit::Expand => BoxConstraints::tight(incoming.biggest()),
            StackFit::Passthrough => incoming,
        }
    }

    fn child_offset(&self, spec: Option<PositionedSpec>, size: Size, child_size: Size) -> Offset {
        spec.map_or_else(
            || {
                Offset::new(
                    alignment_along_axis(self.alignment.x, size.width - child_size.width),
                    alignment_along_axis(self.alignment.y, size.height - child_size.height),
                )
            },
            |spec| spec.child_offset(size, child_size, self.alignment),
        )
    }

    /// Core of the stack sizing pass, shared between `perform_layout` and
    /// `compute_dry_layout`.
    ///
    /// Measures ONLY
    /// non-positioned children (those with `specs[i].is_none()`), accumulates
    /// the maximum child extents, and resolves the container size from
    /// [`StackFit`] and the incoming constraints.
    ///
    /// `measure(i, constraints)` is either `ctx.layout_child` (real layout)
    /// or `ctx.child_dry_layout` (dry layout). Positioned children are NOT
    /// measured in this pass — they are measured in Pass 2 of `perform_layout`.
    fn compute_size(
        &self,
        incoming: BoxConstraints,
        specs: &[Option<PositionedSpec>],
        record_sizes: bool,
        mut measure: impl FnMut(usize, BoxConstraints) -> flui_rendering::RenderResult<Size>,
    ) -> flui_rendering::RenderResult<StackSizes> {
        let child_count = specs.len();

        if child_count == 0 {
            return Ok(StackSizes {
                size: if incoming.biggest().is_finite() {
                    incoming.biggest()
                } else {
                    incoming.smallest()
                },
                child_sizes: SmallVec::new(),
            });
        }

        let nonpos_constraints = self.non_positioned_constraints(incoming);
        let mut has_non_positioned = false;
        let mut content_w = incoming.min_width;
        let mut content_h = incoming.min_height;
        let mut child_sizes: SmallVec<[Size; 16]> = if record_sizes {
            let mut buf = SmallVec::with_capacity(child_count);
            buf.resize(child_count, Size::ZERO);
            buf
        } else {
            SmallVec::new()
        };

        for (i, spec) in specs.iter().enumerate() {
            if spec.is_none() {
                has_non_positioned = true;
                let s = measure(i, nonpos_constraints)?;
                if record_sizes {
                    child_sizes[i] = s;
                }
                if s.width > content_w {
                    content_w = s.width;
                }
                if s.height > content_h {
                    content_h = s.height;
                }
            }
        }

        let size = if has_non_positioned {
            incoming.constrain(Size::new(content_w, content_h))
        } else if incoming.biggest().is_finite() {
            incoming.biggest()
        } else {
            incoming.smallest()
        };

        Ok(StackSizes { size, child_sizes })
    }

    /// Intrinsics use the same sizing contributors as ordinary layout.
    /// IndexedStack installs BoxParentData, so all its children participate.
    fn max_child_intrinsic(
        ctx: &mut BoxIntrinsicsContext<'_>,
        extent: f64,
        mut query: impl FnMut(
            &mut BoxIntrinsicsContext<'_>,
            usize,
            f64,
        ) -> flui_rendering::RenderResult<f64>,
    ) -> flui_rendering::RenderResult<f64> {
        let child_count = ctx.child_count();
        if child_count == 0 {
            return Ok(0.0);
        }
        let mut max = 0.0_f64;
        for i in 0..child_count {
            if ctx
                .child_parent_data_as::<StackParentData>(i)
                .is_some_and(StackParentData::is_positioned)
            {
                continue;
            }
            max = max.max(query(ctx, i, extent)?);
        }
        Ok(max)
    }

    /// Lays the children out and returns the stack's size with whether a
    /// child lies outside it.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, StackParentData>,
    ) -> flui_rendering::RenderResult<(Size, bool)> {
        let incoming = *ctx.constraints();
        let child_count = ctx.child_count();
        self.child_count = child_count;

        // Build the per-child PositionedSpec snapshot so both the sizing
        // pass and Pass 2 can branch on positioned vs non-positioned without
        // re-reading parent_data. PositionedSpec is Copy so no reference to
        // ctx is retained after this loop.
        let mut specs: SmallVec<[Option<PositionedSpec>; 16]> =
            SmallVec::with_capacity(child_count);
        for i in 0..child_count {
            specs.push(
                ctx.child_parent_data(i)
                    .and_then(|pd| PositionedSpec::from_parent_data(pd, self.text_direction)),
            );
        }

        // -----------------------------------------------------------------
        // Sizing pass: measure NON-positioned
        // children, resolve the stack's own size. Delegates to compute_size
        // so dry layout can reuse identical logic.
        // -----------------------------------------------------------------
        let sized = self.compute_size(incoming, &specs, true, |i, c| ctx.layout_child(i, c))?;
        let size = sized.size;
        let mut child_sizes = sized.child_sizes;

        // -----------------------------------------------------------------
        // Pass 2 — position non-positioned children (align inside size)
        // and lay out + position the positioned ones.
        // -----------------------------------------------------------------
        let mut overflows = false;
        let mut baselines: [Option<f64>; 2] = [None; 2];
        for i in 0..child_count {
            if let Some(spec) = specs[i] {
                child_sizes[i] = ctx.layout_child(i, spec.child_constraints(size))?;
            }
            let offset = self.child_offset(specs[i], size, child_sizes[i]);
            if OverflowClip::leaves(size, offset, child_sizes[i]) {
                overflows = true;
            }
            ctx.position_child(i, offset);
            for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
                if let Some(value) = ctx
                    .child_distance_to_actual_baseline(i, kind)?
                    .map(|value| value + offset.dy)
                    .filter(|value| value.is_finite())
                {
                    let slot = baseline_kind_index(kind);
                    baselines[slot] = Some(baselines[slot].map_or(value, |old| old.min(value)));
                }
            }
        }
        self.reported_baselines = baselines;
        Ok((size, overflows))
    }
}

impl Default for RenderStack {
    fn default() -> Self {
        Self::new()
    }
}

impl flui_foundation::inspect::Inspect for RenderStack {
    fn kind(&self) -> &'static str {
        "RenderStack"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("alignment", &self.alignment)
            .unit(flui_foundation::inspect::Unit::Fraction);
        out.field("fit", &self.fit);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl RenderBox for RenderStack {
    type Arity = Variable;
    type ParentData = StackParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, StackParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.overflow.begin();
        let laid_out = self.lay_out(ctx);
        self.overflow.commit(ctx, laid_out)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Build specs via the erased parent-data accessor: same gate as
        // perform_layout so positioned vs non-positioned classification
        // is identical in both paths.
        let child_count = ctx.child_count();
        let mut specs: SmallVec<[Option<PositionedSpec>; 16]> =
            SmallVec::with_capacity(child_count);
        for i in 0..child_count {
            specs.push(
                ctx.child_parent_data_as::<StackParentData>(i)
                    .and_then(|pd| PositionedSpec::from_parent_data(pd, self.text_direction)),
            );
        }
        // PositionedSpec is Copy — no reference to ctx survives into the closure.
        self.compute_size(constraints, &specs, false, |i, c| {
            ctx.child_dry_layout(i, c)
        })
        .map(|sized| sized.size)
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Self::max_child_intrinsic(ctx, height, |ctx, i, extent| {
            ctx.child_min_intrinsic_width(i, extent)
        })
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.reported_baselines[baseline_kind_index(baseline)])
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let specs: SmallVec<[Option<PositionedSpec>; 16]> = (0..ctx.child_count())
            .map(|i| {
                ctx.child_parent_data_as::<StackParentData>(i)
                    .and_then(|pd| PositionedSpec::from_parent_data(pd, self.text_direction))
            })
            .collect();
        let sized =
            self.compute_size(constraints, &specs, true, |i, c| ctx.child_dry_layout(i, c))?;
        let mut highest: Option<f64> = None;
        for (i, spec) in specs.into_iter().enumerate() {
            let child_constraints = spec.map_or_else(
                || self.non_positioned_constraints(constraints),
                |spec| spec.child_constraints(sized.size),
            );
            let Some(line) = ctx.child_dry_baseline(i, child_constraints, baseline)? else {
                continue;
            };
            let child_size = if spec.is_some() {
                ctx.child_dry_layout(i, child_constraints)?
            } else {
                sized.child_sizes[i]
            };
            let value = line + self.child_offset(spec, sized.size, child_size).dy;
            if value.is_finite() {
                highest = Some(highest.map_or(value, |old| old.min(value)));
            }
        }
        Ok(highest)
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Self::max_child_intrinsic(ctx, height, |ctx, i, extent| {
            ctx.child_max_intrinsic_width(i, extent)
        })
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Self::max_child_intrinsic(ctx, width, |ctx, i, extent| {
            ctx.child_min_intrinsic_height(i, extent)
        })
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Self::max_child_intrinsic(ctx, width, |ctx, i, extent| {
            ctx.child_max_intrinsic_height(i, extent)
        })
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Variable>) {
        // The clip must cover the CHILDREN, so it goes through a clip
        // layer scope (canvas clips are run-local and never extend
        // across child markers).
        if let Some(bounds) = self.overflow.clip(self.clip_behavior, ctx.size()) {
            ctx.with_clip_rect(bounds, self.clip_behavior, |ctx| {
                // Paint all children in order (bottom-up = first to last).
                ctx.paint_children();
            });
        } else {
            ctx.paint_children();
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.overflow.clip(self.clip_behavior, size)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, StackParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // Test children in reverse order — top-most first.
        for i in (0..self.child_count).rev() {
            if ctx.hit_test_child_at_layout_offset(i) {
                return true;
            }
        }
        false
    }
}

// =============================================================================
// RenderIndexedStack
// =============================================================================

/// A stack that lays out all children but paints and hit-tests only one child.
///
/// `RenderIndexedStack` uses the same layout algorithm as
/// [`RenderStack`] and keeps the layout cost O(N), but only the child at
/// [`index`](Self::index) participates in paint, hit testing, semantics, and
/// baseline reporting. `None` means no child is displayed.
#[derive(Debug, Clone)]
pub struct RenderIndexedStack {
    stack: RenderStack,
    index: Option<usize>,
    /// Baselines recorded during layout for the displayed child only.
    reported_baselines: [Option<f64>; 2],
}

impl RenderIndexedStack {
    /// Creates an indexed stack that displays child `0`.
    pub const fn new() -> Self {
        Self {
            stack: RenderStack::new(),
            index: Some(0),
            reported_baselines: [None; 2],
        }
    }

    /// Builder: set the displayed child index. `None` displays nothing.
    #[must_use]
    pub const fn with_index(mut self, index: Option<usize>) -> Self {
        self.index = index;
        self
    }

    /// Builder: set the fit applied to non-positioned children.
    #[must_use]
    pub const fn with_fit(mut self, fit: StackFit) -> Self {
        self.stack.fit = fit;
        self
    }

    /// Builder: set the alignment used by stack positioning.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.stack.alignment = alignment;
        self
    }

    /// Builder: set the reading direction used to resolve `start`/`end`.
    #[must_use]
    pub const fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.stack.text_direction = text_direction;
        self
    }

    /// Builder: set the clip behavior used when the displayed child overflows.
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.stack.clip_behavior = clip_behavior;
        self
    }

    /// The displayed child index, or `None` if no child is displayed.
    #[inline]
    pub const fn index(&self) -> Option<usize> {
        self.index
    }

    /// Updates the displayed child index and reports layout and semantics when changed.
    pub fn set_index(&mut self, index: Option<usize>) -> flui_rendering::RenderUpdateImpact {
        if self.index == index {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.index = index;
        flui_rendering::RenderUpdateImpact::LAYOUT | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Returns the current fit.
    #[inline]
    pub fn fit(&self) -> StackFit {
        self.stack.fit()
    }

    /// Returns the current alignment.
    #[inline]
    pub fn alignment(&self) -> Alignment {
        self.stack.alignment()
    }

    /// Returns the current clip behavior.
    #[inline]
    pub fn clip_behavior(&self) -> Clip {
        self.stack.clip_behavior()
    }

    /// Whether the displayed child lies outside the box after the last
    /// layout. `true` before the first layout and after a layout that failed,
    /// in which the displayed child read a stand-in or whose size the walk
    /// refused: the box then clips to the size it keeps. A hidden child's
    /// failure does not count.
    #[inline]
    pub fn has_visual_overflow(&self) -> bool {
        self.stack.has_visual_overflow()
    }

    /// Updates the fit and reports its exact impact.
    pub fn set_fit(&mut self, fit: StackFit) -> flui_rendering::RenderUpdateImpact {
        self.stack.set_fit(fit)
    }

    /// Updates the alignment and reports its exact impact.
    pub fn set_alignment(&mut self, alignment: Alignment) -> flui_rendering::RenderUpdateImpact {
        self.stack.set_alignment(alignment)
    }

    /// Updates the reading direction and reports its exact impact.
    pub fn set_text_direction(
        &mut self,
        text_direction: TextDirection,
    ) -> flui_rendering::RenderUpdateImpact {
        self.stack.set_text_direction(text_direction)
    }

    /// Updates the clip behavior and reports its exact impact.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> flui_rendering::RenderUpdateImpact {
        self.stack.set_clip_behavior(clip_behavior)
    }

    fn displayed_index(&self, child_count: usize) -> Option<usize> {
        if let Some(index) = self.index {
            debug_assert!(
                index < child_count || child_count == 0,
                "RenderIndexedStack index ({index}) must reference an existing child"
            );
            (index < child_count).then_some(index)
        } else {
            None
        }
    }

    fn build_specs_from_layout_ctx(
        &self,
        ctx: &BoxLayoutContext<'_, Variable, StackParentData>,
    ) -> SmallVec<[Option<PositionedSpec>; 16]> {
        let mut specs = SmallVec::with_capacity(ctx.child_count());
        for i in 0..ctx.child_count() {
            specs
                .push(ctx.child_parent_data(i).and_then(|pd| {
                    PositionedSpec::from_parent_data(pd, self.stack.text_direction)
                }));
        }
        specs
    }

    fn build_specs_from_dry_layout_ctx(
        &self,
        ctx: &BoxDryLayoutContext<'_>,
    ) -> SmallVec<[Option<PositionedSpec>; 16]> {
        let mut specs = SmallVec::with_capacity(ctx.child_count());
        for i in 0..ctx.child_count() {
            specs.push(
                ctx.child_parent_data_as::<StackParentData>(i)
                    .and_then(|pd| PositionedSpec::from_parent_data(pd, self.stack.text_direction)),
            );
        }
        specs
    }

    fn build_specs_from_dry_baseline_ctx(
        &self,
        ctx: &BoxDryBaselineContext<'_>,
    ) -> SmallVec<[Option<PositionedSpec>; 16]> {
        let mut specs = SmallVec::with_capacity(ctx.child_count());
        for i in 0..ctx.child_count() {
            specs.push(
                ctx.child_parent_data_as::<StackParentData>(i)
                    .and_then(|pd| PositionedSpec::from_parent_data(pd, self.stack.text_direction)),
            );
        }
        specs
    }

    /// Lays every child out, as a stack does, and returns the size with
    /// whether the displayed child lies outside it, or `None` when the
    /// displayed child read a stand-in. A hidden child is neither painted,
    /// hit nor published, so neither where it lies nor a failure of its own
    /// layout decides the clip; with no child displayed nothing does.
    ///
    /// The walk reports a stand-in for the pass so far, so the displayed
    /// child is laid out before the others it does not wait on and the report
    /// is read right after it: a non-positioned child first of all, a
    /// positioned one once the non-positioned children have sized the stack.
    /// A stand-in among those moves a positioned child's offset, so it counts
    /// for that child too. Laying the child out again under the same
    /// constraints in the sizing pass is served from its cache.
    fn lay_out(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, StackParentData>,
    ) -> flui_rendering::RenderResult<(Size, Option<bool>)> {
        let incoming = *ctx.constraints();
        let child_count = ctx.child_count();
        self.stack.child_count = child_count;
        self.reported_baselines = [None; 2];
        let displayed_index = self.displayed_index(child_count);

        let specs = self.build_specs_from_layout_ctx(ctx);
        let mut read_stand_in = false;
        if let Some(index) = displayed_index.filter(|&index| specs[index].is_none()) {
            ctx.layout_child(index, self.stack.non_positioned_constraints(incoming))?;
            read_stand_in = ctx.descendant_layout_degraded();
        }
        let sized = self
            .stack
            .compute_size(incoming, &specs, true, |i, c| ctx.layout_child(i, c))?;
        let size = sized.size;
        let mut child_sizes = sized.child_sizes;
        if let Some((index, spec)) =
            displayed_index.and_then(|index| specs[index].map(|spec| (index, spec)))
        {
            child_sizes[index] = ctx.layout_child(index, spec.child_constraints(size))?;
            read_stand_in = ctx.descendant_layout_degraded();
        }

        let mut overflows = false;
        for i in 0..child_count {
            if let Some(spec) = specs[i]
                && displayed_index != Some(i)
            {
                child_sizes[i] = ctx.layout_child(i, spec.child_constraints(size))?;
            }
            let offset = self.stack.child_offset(specs[i], size, child_sizes[i]);
            ctx.position_child(i, offset);

            if displayed_index == Some(i) {
                overflows = OverflowClip::leaves(size, offset, child_sizes[i]);
                for kind in [TextBaseline::Alphabetic, TextBaseline::Ideographic] {
                    let slot = baseline_kind_index(kind);
                    self.reported_baselines[slot] = ctx
                        .child_distance_to_actual_baseline(i, kind)?
                        .map(|baseline| baseline + offset.dy)
                        .filter(|value| value.is_finite());
                }
            }
        }

        Ok((size, (!read_stand_in).then_some(overflows)))
    }
}

impl Default for RenderIndexedStack {
    fn default() -> Self {
        Self::new()
    }
}

impl flui_foundation::inspect::Inspect for RenderIndexedStack {
    fn kind(&self) -> &'static str {
        "RenderIndexedStack"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        flui_foundation::inspect::Inspect::inspect(&self.stack, out);
        out.field("index", &self.index);
    }
}

impl RenderBox for RenderIndexedStack {
    type Arity = Variable;
    type ParentData = StackParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, StackParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        self.stack.overflow.begin();
        let laid_out = self.lay_out(ctx);
        self.stack.overflow.commit_shown(ctx, laid_out)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let specs = self.build_specs_from_dry_layout_ctx(ctx);
        self.stack
            .compute_size(constraints, &specs, false, |i, c| {
                ctx.child_dry_layout(i, c)
            })
            .map(|sized| sized.size)
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        RenderStack::max_child_intrinsic(ctx, height, |ctx, i, extent| {
            ctx.child_min_intrinsic_width(i, extent)
        })
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        RenderStack::max_child_intrinsic(ctx, height, |ctx, i, extent| {
            ctx.child_max_intrinsic_width(i, extent)
        })
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        RenderStack::max_child_intrinsic(ctx, width, |ctx, i, extent| {
            ctx.child_min_intrinsic_height(i, extent)
        })
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        RenderStack::max_child_intrinsic(ctx, width, |ctx, i, extent| {
            ctx.child_max_intrinsic_height(i, extent)
        })
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let child_count = ctx.child_count();
        let Some(displayed_index) = self.displayed_index(child_count) else {
            return Ok(None);
        };
        let specs = self.build_specs_from_dry_baseline_ctx(ctx);
        let size = self
            .stack
            .compute_size(constraints, &specs, false, |i, c| {
                ctx.child_dry_layout(i, c)
            })?
            .size;
        let child_constraints = match specs[displayed_index] {
            Some(spec) => spec.child_constraints(size),
            None => self.stack.non_positioned_constraints(constraints),
        };
        let Some(child_baseline) =
            ctx.child_dry_baseline(displayed_index, child_constraints, baseline)?
        else {
            return Ok(None);
        };
        let child_size = ctx.child_dry_layout(displayed_index, child_constraints)?;
        let offset = match specs[displayed_index] {
            Some(spec) => spec.child_offset(size, child_size, self.stack.alignment),
            None => Offset::new(
                alignment_along_axis(self.stack.alignment.x, size.width - child_size.width),
                alignment_along_axis(self.stack.alignment.y, size.height - child_size.height),
            ),
        };
        let positioned = child_baseline + offset.dy;
        Ok(positioned.is_finite().then_some(positioned))
    }

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        Ok(self.reported_baselines[baseline_kind_index(baseline)])
    }

    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Variable>) {
        let Some(index) = self.displayed_index(self.stack.child_count) else {
            return;
        };

        let paint_displayed_child =
            |ctx: &mut flui_rendering::context::PaintContext<'_, Variable>| {
                ctx.paint_child(index);
            };

        if let Some(bounds) = self
            .stack
            .overflow
            .clip(self.stack.clip_behavior, ctx.size())
        {
            ctx.with_clip_rect(bounds, self.stack.clip_behavior, paint_displayed_child);
        } else {
            paint_displayed_child(ctx);
        }
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect> {
        self.stack.overflow.clip(self.stack.clip_behavior, size)
    }

    /// Only the displayed child is in the semantics tree; the others are laid out but
    /// neither seen nor heard.
    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.displayed_index(self.stack.child_count) == Some(child_slot)
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, StackParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        let Some(index) = self.displayed_index(self.stack.child_count) else {
            return false;
        };
        ctx.hit_test_child_at_layout_offset(index)
    }
}

// =============================================================================
// Tests
// =============================================================================
