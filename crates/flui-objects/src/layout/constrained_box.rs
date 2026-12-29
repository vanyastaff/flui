//! `RenderConstrainedBox` — imposes additional constraints on its child.
//!
//! # Design
//!
//! Every mutation of the additional constraints goes through
//! `set_additional_constraints`, which always re-normalizes them, so a
//! "constraints not normalized" state is unrepresentable at the API boundary
//! rather than caught by a debug-only assertion.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use flui_rendering::{
    constraints::BoxConstraints, context::BoxLayoutContext, parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that applies *additional* constraints to its child.
///
/// The child is laid out with the intersection of the parent's incoming
/// constraints and the [`additional_constraints`](Self::additional_constraints)
/// stored here (via [`BoxConstraints::enforce`]).
///
/// If there is no child, the box itself sizes to satisfy the additional
/// constraints, falling back to a zero-sized layout when both incoming
/// constraints and additional constraints permit it.
///
/// # Common use cases
///
/// * Implementing the `constraints:` parameter of the higher-level `Container`
///   widget.
/// * Adding a minimum or maximum dimension to a child without changing its
///   intrinsic sizing semantics.
/// * Composing a `ConstrainedBox` ↔ `UnconstrainedBox` pair to selectively
///   reset constraints down the tree.
///
/// # Example
///
/// ```
/// use flui_objects::RenderConstrainedBox;
/// use flui_rendering::constraints::BoxConstraints;
///
/// // Force the child to be at least 200x100 logical pixels.
/// let extra = BoxConstraints::new(200.0, f64::INFINITY, 100.0, f64::INFINITY);
/// let node = RenderConstrainedBox::new(extra);
/// assert_eq!(node.additional_constraints().min_width, 200.0);
/// assert_eq!(node.additional_constraints().min_height, 100.0);
/// ```
#[derive(Debug, Clone)]
pub struct RenderConstrainedBox {
    /// Constraints to combine with the incoming constraints from the parent.
    additional_constraints: BoxConstraints,
    /// Whether we have a child (tracked for hit testing).
    has_child: bool,
}

impl RenderConstrainedBox {
    /// Creates a render object with the given additional constraints.
    ///
    /// The constraints are normalized via [`BoxConstraints::normalize`] and
    /// rounded via [`BoxConstraints::round_for_cache`] to prevent layout drift
    /// and unnormalized bounds.
    pub fn new(additional_constraints: BoxConstraints) -> Self {
        Self {
            additional_constraints: additional_constraints.normalize().round_for_cache(),
            has_child: false,
        }
    }

    /// Returns the additional constraints applied to the child.
    #[inline]
    pub fn additional_constraints(&self) -> BoxConstraints {
        self.additional_constraints
    }

    /// Replaces the additional constraints applied to the child.
    ///
    /// Normalizes via [`BoxConstraints::normalize`] and rounds via
    /// [`BoxConstraints::round_for_cache`] before storing. Returns layout
    /// impact when the stored value changes.
    pub fn set_additional_constraints(
        &mut self,
        additional_constraints: BoxConstraints,
    ) -> flui_rendering::RenderUpdateImpact {
        let rounded = additional_constraints.normalize().round_for_cache();
        if self.additional_constraints == rounded {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.additional_constraints = rounded;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }
}

impl flui_foundation::inspect::Inspect for RenderConstrainedBox {
    fn kind(&self) -> &'static str {
        "RenderConstrainedBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let unit = flui_foundation::inspect::Unit::LogicalPx;
        // An unbounded bound is infinity (`expand()` makes the minimum itself infinite).
        let bounds = self.additional_constraints;
        out.field("additional_min_width", &bounds.min_width)
            .unit(unit);
        out.field("additional_min_height", &bounds.min_height)
            .unit(unit);
        out.field("additional_max_width", &bounds.max_width)
            .unit(unit);
        out.field("additional_max_height", &bounds.max_height)
            .unit(unit);
    }
}

impl RenderBox for RenderConstrainedBox {
    type Arity = Single;
    type ParentData = BoxParentData;

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn constraints_hold(
        &self,
        cached_constraints: &BoxConstraints,
        cached_size: Size,
        incoming_constraints: &BoxConstraints,
    ) -> bool {
        self.additional_constraints.enforce(cached_constraints)
            == self.additional_constraints.enforce(incoming_constraints)
            && incoming_constraints.constrain(cached_size) == cached_size
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let incoming = *ctx.constraints();
        let combined = self.additional_constraints.enforce(&incoming);

        if ctx.child_count() > 0 {
            self.has_child = true;
            let child_size = ctx.layout_child(0, combined)?;
            ctx.position_child(0, Offset::ZERO);
            // Our size = child size, but it MUST satisfy the incoming
            // constraints (the parent ultimately decides the box bounds).
            Ok(incoming.constrain(child_size))
        } else {
            self.has_child = false;
            // Choose the smallest size that satisfies both constraint sets.
            Ok(incoming.constrain(combined.smallest()))
        }
    }

    flui_rendering::forward_single_child_box_hit_test!();

    // ----- Intrinsic dimensions -------------------------------------------

    // A tight additional constraint answers directly; otherwise the child's
    // intrinsic is constrained by the additional bounds (unless those
    // bounds are infinite, which would poison the fold).

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let ac = &self.additional_constraints;
        if ac.has_bounded_width() && ac.has_tight_width() {
            return Ok(ac.min_width);
        }
        let width = if ctx.child_count() > 0 {
            ctx.child_min_intrinsic_width(0, height)?
        } else {
            0.0
        };
        debug_assert!(
            width.is_finite(),
            "child min intrinsic width must be finite"
        );
        if ac.has_infinite_width() {
            Ok(width)
        } else {
            Ok(ac.constrain_width(width))
        }
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let ac = &self.additional_constraints;
        if ac.has_bounded_width() && ac.has_tight_width() {
            return Ok(ac.min_width);
        }
        let width = if ctx.child_count() > 0 {
            ctx.child_max_intrinsic_width(0, height)?
        } else {
            0.0
        };
        debug_assert!(
            width.is_finite(),
            "child max intrinsic width must be finite"
        );
        if ac.has_infinite_width() {
            Ok(width)
        } else {
            Ok(ac.constrain_width(width))
        }
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let ac = &self.additional_constraints;
        if ac.has_bounded_height() && ac.has_tight_height() {
            return Ok(ac.min_height);
        }
        let height = if ctx.child_count() > 0 {
            ctx.child_min_intrinsic_height(0, width)?
        } else {
            0.0
        };
        debug_assert!(
            height.is_finite(),
            "child min intrinsic height must be finite"
        );
        if ac.has_infinite_height() {
            Ok(height)
        } else {
            Ok(ac.constrain_height(height))
        }
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let ac = &self.additional_constraints;
        if ac.has_bounded_height() && ac.has_tight_height() {
            return Ok(ac.min_height);
        }
        let height = if ctx.child_count() > 0 {
            ctx.child_max_intrinsic_height(0, width)?
        } else {
            0.0
        };
        debug_assert!(
            height.is_finite(),
            "child max intrinsic height must be finite"
        );
        if ac.has_infinite_height() {
            Ok(height)
        } else {
            Ok(ac.constrain_height(height))
        }
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        let combined = self.additional_constraints.enforce(&constraints);
        if ctx.child_count() > 0 {
            ctx.child_dry_layout(0, combined)
        } else {
            Ok(combined.constrain(Size::ZERO))
        }
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: flui_rendering::traits::TextBaseline,
        ctx: &mut flui_rendering::context::BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        let combined = self.additional_constraints.enforce(&constraints);
        if ctx.child_count() > 0 {
            ctx.child_dry_baseline(0, combined, baseline)
        } else {
            Ok(None)
        }
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod normalize_tests {
    use super::*;

    #[test]
    fn new_and_setter_normalize_inverted_negative_and_nan_bounds() {
        let mut bx = RenderConstrainedBox::new(BoxConstraints::new(120.0, 40.0, f64::NAN, -5.0));
        assert_eq!(
            bx.additional_constraints(),
            BoxConstraints::new(120.0, 120.0, 0.0, 0.0)
        );

        let impact = bx.set_additional_constraints(BoxConstraints::new(-3.0, f64::NAN, 80.0, 20.0));
        assert_eq!(impact, flui_rendering::RenderUpdateImpact::LAYOUT);
        assert_eq!(
            bx.additional_constraints(),
            BoxConstraints::new(0.0, 0.0, 80.0, 80.0)
        );
    }

    #[test]
    fn constraints_hold_skips_subtree_relayout_when_enforced_bounds_unchanged() {
        use flui_foundation::{Leaf, Single};
        use flui_rendering::context::{BoxLayoutContext, PaintContext};
        use flui_rendering::testing::{RenderReads, RenderTester, box_node};
        use std::cell::Cell;
        use std::rc::Rc;

        #[derive(Debug)]
        struct LooseParent(Rc<Cell<Size>>);

        impl flui_foundation::inspect::Inspect for LooseParent {
            fn kind(&self) -> &'static str {
                "LooseParent"
            }
            fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
        }

        impl RenderBox for LooseParent {
            type Arity = Single;
            type ParentData = BoxParentData;

            fn perform_layout(
                &mut self,
                ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
            ) -> flui_rendering::RenderResult<Size> {
                let target = self.0.get();
                let child_size = ctx.layout_child(0, BoxConstraints::loose(target))?;
                ctx.position_child(0, Offset::ZERO);
                Ok(ctx.constrain(child_size))
            }

            fn paint(&self, _: &mut PaintContext<'_, Single>) {}
        }

        #[derive(Debug)]
        struct CountingLeaf(Rc<Cell<u32>>);

        impl flui_foundation::inspect::Inspect for CountingLeaf {
            fn kind(&self) -> &'static str {
                "CountingLeaf"
            }
            fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
        }

        impl RenderBox for CountingLeaf {
            type Arity = Leaf;
            type ParentData = BoxParentData;

            fn perform_layout(
                &mut self,
                ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
            ) -> flui_rendering::RenderResult<Size> {
                self.0.set(self.0.get() + 1);
                Ok(ctx.constraints().biggest())
            }

            fn paint(&self, _: &mut PaintContext<'_, Leaf>) {}
        }

        let parent_size = Rc::new(Cell::new(Size::new(800.0, 600.0)));
        let layouts = Rc::new(Cell::new(0));
        let tree = box_node(LooseParent(Rc::clone(&parent_size))).child(
            box_node(RenderConstrainedBox::new(BoxConstraints::tight(Size::new(
                200.0, 100.0,
            ))))
            .child(box_node(CountingLeaf(Rc::clone(&layouts)))),
        );

        let mut run = RenderTester::mount(tree)
            .with_size(Size::new(1200.0, 900.0))
            .run_frame();
        let root = run.only::<LooseParent>().expect("root").render;
        let boxed = run.only::<RenderConstrainedBox>().expect("boxed").render;
        assert_eq!(layouts.get(), 1);
        assert_eq!(
            run.geometry::<RenderConstrainedBox>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        // Resizing loose parent constraints while keeping enforced tight(200, 100)
        // must skip relayout of the constrained subtree completely.
        parent_size.set(Size::new(1024.0, 768.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 1);
        // The node still records the constraints it stands under now.
        assert_eq!(
            run.owner().render_tree().get(boxed).and_then(|node| node
                .as_box()?
                .state()
                .constraints()
                .copied()),
            Some(BoxConstraints::loose(Size::new(1024.0, 768.0)))
        );
        assert_eq!(
            run.geometry::<RenderConstrainedBox>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        parent_size.set(Size::new(400.0, 300.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 1);
        assert_eq!(
            run.geometry::<RenderConstrainedBox>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(200.0, 100.0))
        );

        // Shrinking below the constrained width changes enforced bounds and must relayout.
        parent_size.set(Size::new(150.0, 100.0));
        run.owner_mut().mark_needs_layout(root);
        run = run.run_frame_again();
        assert_eq!(layouts.get(), 2);
        assert_eq!(
            run.geometry::<RenderConstrainedBox>(boxed)
                .expect("geom")
                .size,
            Some(Size::new(150.0, 100.0))
        );
    }
}
