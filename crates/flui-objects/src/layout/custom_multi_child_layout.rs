//! `RenderCustomMultiChildLayoutBox` — delegates multi-child layout to a
//! [`MultiChildLayoutDelegate`].
//!
//! The contract: parent size is `constraints.constrain(delegate.size)`;
//! intrinsics use the same finite-tight probe as layout; dry layout never
//! touches children; every child must carry a `LayoutId`/parent-data id; and
//! the delegate must lay out each child exactly once.

use std::{collections::HashMap, rc::Rc};

use flui_foundation::Variable;
use flui_foundation::geometry::{Offset, Size};

use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext},
    delegates::{MultiChildLayoutContext, MultiChildLayoutDelegate},
    parent_data::MultiChildLayoutParentData,
    traits::RenderBox,
};

/// A multi-child render box whose layout is controlled by a delegate.
#[derive(Debug, Clone)]
pub struct RenderCustomMultiChildLayoutBox {
    delegate: Rc<dyn MultiChildLayoutDelegate>,
    child_count: usize,
}

impl RenderCustomMultiChildLayoutBox {
    /// Creates a custom multi-child layout box.
    pub fn new(delegate: Rc<dyn MultiChildLayoutDelegate>) -> Self {
        Self {
            delegate,
            child_count: 0,
        }
    }

    /// Returns the current layout delegate.
    pub fn delegate(&self) -> &dyn MultiChildLayoutDelegate {
        &*self.delegate
    }

    /// Replaces the delegate and returns whether layout must be recomputed.
    ///
    /// The identical delegate instance is a no-op;
    /// changing the concrete delegate type forces relayout; otherwise the new
    /// delegate's `should_relayout(old_delegate)` decides.
    pub fn set_delegate(
        &mut self,
        delegate: Rc<dyn MultiChildLayoutDelegate>,
    ) -> flui_rendering::RenderUpdateImpact {
        if Rc::ptr_eq(&self.delegate, &delegate) {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let type_changed = !crate::dynamic_type::same_concrete_type(&*self.delegate, &*delegate);
        let relayout = type_changed || delegate.should_relayout(&*self.delegate);
        self.delegate = delegate;
        if relayout {
            flui_rendering::RenderUpdateImpact::LAYOUT
        } else {
            flui_rendering::RenderUpdateImpact::NONE
        }
    }

    /// Delegate size, then incoming constraints.
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.constrain(self.delegate.size(constraints))
    }

    fn intrinsic_width(&self, height: f64) -> f64 {
        let width = self
            .size(BoxConstraints::tight_for_finite(f64::INFINITY, height))
            .width;
        if width.is_finite() { width } else { 0.0 }
    }

    fn intrinsic_height(&self, width: f64) -> f64 {
        let height = self
            .size(BoxConstraints::tight_for_finite(width, f64::INFINITY))
            .height;
        if height.is_finite() { height } else { 0.0 }
    }

    fn child_slots(
        ctx: &mut BoxLayoutContext<'_, Variable, MultiChildLayoutParentData>,
    ) -> LayoutChildSlots {
        let child_count = ctx.child_count();
        #[expect(
            clippy::disallowed_types,
            reason = "keys are layout ids the application authors"
        )]
        let mut id_to_index = HashMap::with_capacity(child_count);
        let mut index_to_id = Vec::with_capacity(child_count);

        for index in 0..child_count {
            let id = ctx
                .child_parent_data_mut(index)
                .and_then(|data| data.id.clone())
                .unwrap_or_else(|| {
                    panic!(
                        "Every child of RenderCustomMultiChildLayoutBox must have an id in its parent data"
                    )
                });
            assert!(
                id_to_index.insert(id.clone(), index).is_none(),
                "Duplicate LayoutId {id:?} in RenderCustomMultiChildLayoutBox"
            );
            index_to_id.push(id);
        }

        LayoutChildSlots {
            id_to_index,
            index_to_id,
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderCustomMultiChildLayoutBox {
    fn kind(&self) -> &'static str {
        "RenderCustomMultiChildLayoutBox"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        #[expect(
            deprecated,
            reason = "a user layout delegate has only its `Debug` text"
        )]
        out.value(
            "delegate",
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::Untyped::new(
                &self.delegate,
            )),
        );
    }
}

impl RenderBox for RenderCustomMultiChildLayoutBox {
    type Arity = Variable;
    type ParentData = MultiChildLayoutParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, MultiChildLayoutParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        let size = self.size(constraints);
        self.child_count = ctx.child_count();
        let slots = Self::child_slots(ctx);
        let mut delegate_context = DelegateLayoutContext::new(ctx, slots);
        self.delegate.perform_layout(&mut delegate_context, size)?;
        delegate_context.finish();
        Ok(size)
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_width(height))
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_width(height))
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_height(width))
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        _ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> flui_rendering::RenderResult<f64> {
        Ok(self.intrinsic_height(width))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.size(constraints))
    }

    fn hit_test(
        &self,
        ctx: &mut BoxHitTestContext<'_, Variable, MultiChildLayoutParentData>,
    ) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        for index in (0..self.child_count).rev() {
            if ctx.hit_test_child_at_layout_offset(index) {
                return true;
            }
        }
        false
    }
}

struct LayoutChildSlots {
    #[expect(
        clippy::disallowed_types,
        reason = "keys are layout ids the application authors"
    )]
    id_to_index: HashMap<String, usize>,
    index_to_id: Vec<String>,
}

struct DelegateLayoutContext<'ctx, 'layout> {
    ctx: &'ctx mut BoxLayoutContext<'layout, Variable, MultiChildLayoutParentData>,
    slots: LayoutChildSlots,
    laid_out: Vec<bool>,
}

impl<'ctx, 'layout> DelegateLayoutContext<'ctx, 'layout> {
    fn new(
        ctx: &'ctx mut BoxLayoutContext<'layout, Variable, MultiChildLayoutParentData>,
        slots: LayoutChildSlots,
    ) -> Self {
        let laid_out = vec![false; slots.index_to_id.len()];
        Self {
            ctx,
            slots,
            laid_out,
        }
    }

    fn index_for(&self, child_id: &str) -> usize {
        *self.slots.id_to_index.get(child_id).unwrap_or_else(|| {
            panic!(
                "The custom multi-child layout delegate tried to access a non-existent child id {child_id:?}"
            )
        })
    }

    /// Reject a delegate that left any child unlaid, naming EVERY forgotten
    /// id in one diagnostic.
    ///
    /// Enumerating all of them rather than stopping at the first is
    /// deliberate: a message that named only the first forgotten child would
    /// send an author back for another layout run per missing id.
    fn finish(self) {
        let missing: Vec<String> = self
            .laid_out
            .iter()
            .enumerate()
            .filter(|(_, laid_out)| !**laid_out)
            .map(|(index, _)| format!("missing id {:?}", self.slots.index_to_id[index]))
            .collect();
        assert!(
            missing.is_empty(),
            "Each child of RenderCustomMultiChildLayoutBox must be laid out exactly once; {}",
            missing.join(", ")
        );
    }
}

impl MultiChildLayoutContext for DelegateLayoutContext<'_, '_> {
    fn has_child(&self, child_id: &str) -> bool {
        self.slots.id_to_index.contains_key(child_id)
    }

    fn layout_child(
        &mut self,
        child_id: &str,
        constraints: BoxConstraints,
    ) -> flui_rendering::RenderResult<Size> {
        let index = self.index_for(child_id);
        assert!(
            !self.laid_out[index],
            "The custom multi-child layout delegate tried to lay out child id {child_id:?} more than once"
        );
        let size = self.ctx.layout_child(index, constraints)?;
        self.laid_out[index] = true;
        Ok(size)
    }

    fn position_child(&mut self, child_id: &str, offset: Offset) {
        let index = self.index_for(child_id);
        self.ctx.position_child(index, offset);
    }
}
