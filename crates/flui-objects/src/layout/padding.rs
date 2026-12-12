//! RenderPadding - adds padding around a single child.

use flui_foundation::Single;
use flui_foundation::geometry::{EdgeInsets, Offset, Size};

use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::RenderBox,
};

/// A render object that adds padding around its child.
///
/// # Example
///
/// ```
/// use flui_foundation::geometry::EdgeInsets;
/// use flui_objects::RenderPadding;
///
/// let padding = RenderPadding::new(EdgeInsets::all(16.0));
/// assert_eq!(padding.padding(), EdgeInsets::all(16.0));
/// ```
#[derive(Debug, Clone)]
pub struct RenderPadding {
    /// The padding to apply.
    padding: EdgeInsets,
    /// Whether we have a child (tracked for hit testing).
    has_child: bool,
    /// Child offset for hit testing.
    child_offset: Offset,
}

impl RenderPadding {
    /// Creates a new padding render object.
    ///
    /// # Panics
    ///
    /// Debug builds panic if any inset is negative. Layout deflates the
    /// incoming constraints by these insets and then re-inflates the child's
    /// size by them, so a negative inset would hand the child constraints
    /// larger than its parent's and report a size that does not contain it —
    /// the guard rejects that at the point the value enters, not later where
    /// the geometry is already wrong. Mirrors the Dart
    /// `assert(padding.isNonNegative)`, and like it is stripped from a release
    /// build, where the negative inset is applied as given.
    pub fn new(padding: EdgeInsets) -> Self {
        debug_assert!(
            padding.is_non_negative(),
            "RenderPadding insets must be non-negative, got {padding:?}"
        );
        Self {
            padding,
            has_child: false,
            child_offset: Offset::ZERO,
        }
    }

    /// Creates padding with all sides equal.
    pub fn all(value: f64) -> Self {
        Self::new(EdgeInsets::all(value))
    }

    /// Creates symmetric padding.
    pub fn symmetric(horizontal: f64, vertical: f64) -> Self {
        Self::new(EdgeInsets::symmetric(vertical, horizontal))
    }

    /// Returns the padding.
    pub fn padding(&self) -> EdgeInsets {
        self.padding
    }

    /// Sets the padding.
    ///
    /// # Panics
    ///
    /// Debug builds panic if any inset is negative, for the reason given on
    /// [`RenderPadding::new`].
    pub fn set_padding(&mut self, padding: EdgeInsets) -> flui_rendering::RenderUpdateImpact {
        debug_assert!(
            padding.is_non_negative(),
            "RenderPadding insets must be non-negative, got {padding:?}"
        );
        if self.padding == padding {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.padding = padding;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    /// Deflates constraints by padding amount.
    fn deflate_constraints(&self, constraints: &BoxConstraints) -> BoxConstraints {
        let horizontal = self.padding.horizontal_total();
        let vertical = self.padding.vertical_total();

        BoxConstraints::new(
            (constraints.min_width - horizontal).max(0.0),
            (constraints.max_width - horizontal).max(0.0),
            (constraints.min_height - vertical).max(0.0),
            (constraints.max_height - vertical).max(0.0),
        )
    }
}

impl flui_foundation::inspect::Inspect for RenderPadding {
    fn kind(&self) -> &'static str {
        "RenderPadding"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("padding", &self.padding);
    }
}
impl RenderBox for RenderPadding {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();

        let size = if ctx.child_count() > 0 {
            self.has_child = true;

            // Deflate constraints for child
            let child_constraints = self.deflate_constraints(&constraints);
            let child_size = ctx.layout_child(0, child_constraints)?;

            // Position child with top-left padding offset
            self.child_offset = Offset::new(self.padding.left, self.padding.top);
            ctx.position_child(0, self.child_offset);

            // Our size is child size + padding
            Size::new(
                child_size.width + self.padding.horizontal_total(),
                child_size.height + self.padding.vertical_total(),
            )
        } else {
            self.has_child = false;
            // No child - just the padding itself
            Size::new(
                self.padding.horizontal_total(),
                self.padding.vertical_total(),
            )
        };

        // Constrain to parent's constraints
        Ok(constraints.constrain(size))
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let deflated_height = (height - self.padding.vertical_total()).max(0.0);
        if ctx.child_count() == 0 {
            return Ok(self.padding.horizontal_total());
        }
        Ok(ctx.child_min_intrinsic_width(0, deflated_height)? + self.padding.horizontal_total())
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let deflated_height = (height - self.padding.vertical_total()).max(0.0);
        if ctx.child_count() == 0 {
            return Ok(self.padding.horizontal_total());
        }
        Ok(ctx.child_max_intrinsic_width(0, deflated_height)? + self.padding.horizontal_total())
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let deflated_width = (width - self.padding.horizontal_total()).max(0.0);
        if ctx.child_count() == 0 {
            return Ok(self.padding.vertical_total());
        }
        Ok(ctx.child_min_intrinsic_height(0, deflated_width)? + self.padding.vertical_total())
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut flui_rendering::context::BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        let deflated_width = (width - self.padding.horizontal_total()).max(0.0);
        if ctx.child_count() == 0 {
            return Ok(self.padding.vertical_total());
        }
        Ok(ctx.child_max_intrinsic_height(0, deflated_width)? + self.padding.vertical_total())
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut flui_rendering::context::BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        if ctx.child_count() == 0 {
            return Ok(constraints.constrain(Size::new(
                self.padding.horizontal_total(),
                self.padding.vertical_total(),
            )));
        }
        let child_constraints = self.deflate_constraints(&constraints);
        let child_size = ctx.child_dry_layout(0, child_constraints)?;
        Ok(constraints.constrain(Size::new(
            child_size.width + self.padding.horizontal_total(),
            child_size.height + self.padding.vertical_total(),
        )))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: flui_rendering::traits::TextBaseline,
        ctx: &mut flui_rendering::context::BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        if ctx.child_count() == 0 {
            return Ok(None);
        }
        let child_constraints = self.deflate_constraints(&constraints);
        Ok(ctx
            .child_dry_baseline(0, child_constraints, baseline)?
            .map(|child_baseline| child_baseline + self.padding.top))
    }

    // paint() uses default no-op - Padding just positions children

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }

        if self.has_child {
            ctx.hit_test_child_at_layout_offset(0)
        } else {
            false
        }
    }
}
