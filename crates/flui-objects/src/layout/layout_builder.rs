//! [`RenderLayoutBuilder`] — the render half of the build-during-layout seam.
//!
//! # What it does
//!
//! A single-child box that, on every layout pass:
//!
//! 1. **publishes** the real incoming [`BoxConstraints`] into its shared
//!    [`LayoutConstraintsCell`],
//! 2. lays its child out under **those same constraints** and reads the child's
//!    size back,
//! 3. sizes itself to `constraints.constrain(child_size)` — or, with no child,
//!    to `constraints.smallest()`, which is finite under any constraints.
//!
//! It performs **no build**. Publishing is the whole point: the cell's
//! edge-triggered `needs_build` flag is read *between* layout passes by
//! `BuildOwner::service_layout_builders`, which rebuilds the element and
//! re-dirties this node. The element cannot be built mid-walk (unlike a
//! layout-callback model) — the constraints must be published first, then the
//! element rebuilt before this node's layout completes.
//!
//! # Not the public widget
//!
//! This is the render half. The public widget lives in `flui-view` and is
//! re-exported by `flui-widgets`; it registers its element
//! against this object's cell. App code should construct `LayoutBuilder`, not
//! this render object directly.
//!
//! # Unsupported queries
//!
//! - **Intrinsics** — the child depends on the incoming constraints, so an
//!   intrinsic extent cannot be answered without building speculatively. The
//!   query returns `0.0` and logs via `tracing::error!` rather than
//!   panicking: an intrinsic query returns
//!   `f64` with no error channel, and `docs/PANIC-POLICY.md` reserves panics
//!   for internal invariants, not caller misuse.
//! - **Dry layout** — answering would require running the layout callback
//!   speculatively, which might mutate the live render object tree. It
//!   returns `Size::ZERO` with a `tracing::debug!`, and dry baselines
//!   return `None`. It must NOT answer from the currently-built child: that
//!   child was built for *different* constraints, so the answer would be
//!   confidently wrong.

use std::rc::Rc;

use flui_foundation::Single;
use flui_foundation::geometry::Size;

use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};

use super::layout_constraints_cell::LayoutConstraintsCell;

/// Single-child box that publishes its incoming constraints for the element
/// layer to build against.
///
/// Holds the `Rc<LayoutConstraintsCell>` its element registered under the same
/// `RenderId` (`BuildOwner::layout_builder_registry`). The cell is the only
/// channel between them; this object never touches the element tree.
#[derive(Debug, Clone)]
pub struct RenderLayoutBuilder {
    /// Shared with the element registered under this node's `RenderId`.
    cell: Rc<LayoutConstraintsCell>,
    /// Tracked in `perform_layout` because `BoxHitTestContext` exposes no
    /// child count, the same reason `RenderVisibility` carries this flag.
    has_child: bool,
}

impl RenderLayoutBuilder {
    /// Creates a render object publishing into `cell`.
    ///
    /// The caller (the element owning this render object) must hold the same `Rc` and register
    /// it against this node's `RenderId`, or nothing will ever read what this
    /// object publishes.
    #[must_use]
    pub fn new(cell: Rc<LayoutConstraintsCell>) -> Self {
        Self {
            cell,
            has_child: false,
        }
    }

    /// The cell this object publishes into.
    ///
    /// Exposed so the element can assert it registered the same `Rc`, and so
    /// harness tests can observe what a layout pass published.
    #[must_use]
    pub fn cell(&self) -> &Rc<LayoutConstraintsCell> {
        &self.cell
    }
}

/// There is no error channel on an `f64`-returning intrinsic, so this logs
/// instead of failing.
#[cold]
fn report_unsupported_intrinsics() {
    tracing::error!(
        "RenderLayoutBuilder does not support intrinsic dimensions: computing them would \
         require running the layout callback speculatively for a hypothetical constraint. \
         Returning 0.0."
    );
}

impl flui_foundation::inspect::Inspect for RenderLayoutBuilder {
    fn kind(&self) -> &'static str {
        "RenderLayoutBuilder"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RenderLayoutBuilder {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let constraints = self.cell.constraints();
        let unit = flui_foundation::inspect::Unit::LogicalPx;
        // Absent before the first layout; an unbounded bound is infinity.
        out.field(
            "published_min_width",
            &constraints.as_ref().map(|c| c.min_width),
        )
        .unit(unit);
        out.field(
            "published_min_height",
            &constraints.as_ref().map(|c| c.min_height),
        )
        .unit(unit);
        out.field(
            "published_max_width",
            &constraints.as_ref().map(|c| c.max_width),
        )
        .unit(unit);
        out.field(
            "published_max_height",
            &constraints.as_ref().map(|c| c.max_height),
        )
        .unit(unit);
        out.field("needs_build", &self.cell.needs_build());
    }

    fn forwards_baseline_to_only_child(&self, _: TextBaseline) -> bool {
        true
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();

        // Publish BEFORE laying the child out. `publish` raises `needs_build`
        // only when these constraints differ from the last committed ones, so a
        // pass that changes nothing leaves the cell clean and the binding's
        // layout<->build fixpoint terminates.
        self.cell.publish(constraints);

        self.has_child = ctx.child_count() > 0;

        if self.has_child {
            // The child gets our constraints verbatim (NOT loosened), and we
            // read its size back, which is what makes us a non-boundary that
            // resizes with its child.
            let child_size = ctx.layout_single_child()?;
            ctx.position_single_child_at_origin();
            Ok(constraints.constrain(child_size))
        } else {
            // No child yet — the first pass of a freshly mounted builder, before
            // `service_layout_builders` has run the builder even once. The size
            // stands in for that pass alone, and must be finite: in a list or a
            // column the main axis is unbounded, where the biggest size is not.
            if self.cell.needs_build() {
                ctx.note_provisional_layout();
            }
            Ok(constraints.smallest())
        }
    }

    /// Dry layout is **not supported**.
    ///
    /// Answering would require running the builder speculatively (the child that
    /// exists right now was built for *different* constraints). This logs and
    /// returns `Size::ZERO`.
    ///
    /// Deliberately does NOT publish: a dry probe is a hypothetical, and
    /// dirtying the cell from one would rebuild the element against constraints
    /// the node was never laid out with.
    fn compute_dry_layout(
        &self,
        _constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        // Asked across an axis whose own answer the parent has, this is no fault of the application.
        tracing::debug!(
            "RenderLayoutBuilder does not support dry layout: computing it would require \
             running the layout callback speculatively, which would mutate the live element \
             and render trees. Returning Size::ZERO."
        );
        Ok(Size::ZERO)
    }

    // ── Intrinsics: unsupported ──
    //
    // The child depends on the incoming constraints, so an intrinsic extent
    // cannot be answered without building speculatively. This logs and
    // returns 0.0 (see the module docs).

    fn compute_min_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        report_unsupported_intrinsics();
        Ok(0.0)
    }

    fn compute_max_intrinsic_width(
        &self,
        _height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        report_unsupported_intrinsics();
        Ok(0.0)
    }

    fn compute_min_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        report_unsupported_intrinsics();
        Ok(0.0)
    }

    fn compute_max_intrinsic_height(
        &self,
        _width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        report_unsupported_intrinsics();
        Ok(0.0)
    }

    // paint() uses the default: a layout builder draws nothing of its own.

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        self.has_child && ctx.hit_test_child_at_layout_offset(0)
    }
}
