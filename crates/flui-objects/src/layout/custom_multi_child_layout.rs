//! `RenderCustomMultiChildLayoutBox` — delegates multi-child layout to a
//! [`MultiChildLayoutDelegate`].
//!
//! The contract: parent size is `constraints.constrain(delegate.size)`;
//! intrinsics use the same finite-tight probe as layout; dry layout never
//! touches children; every child must carry a `LayoutId`/parent-data id; and
//! the delegate must lay out each child exactly once.

use std::{borrow::Cow, rc::Rc};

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
    children: ChildrenById,
}

impl RenderCustomMultiChildLayoutBox {
    /// Creates a custom multi-child layout box.
    pub fn new(delegate: Rc<dyn MultiChildLayoutDelegate>) -> Self {
        Self {
            delegate,
            children: ChildrenById::default(),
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
            flui_foundation::inspect::Value::Debug(flui_foundation::inspect::DebugField::new(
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
        self.children.read(ctx);
        let mut delegate_context = DelegateLayoutContext {
            ctx,
            children: &mut self.children,
        };
        self.delegate.perform_layout(&mut delegate_context, size)?;
        self.children.assert_all_laid_out();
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
        for index in (0..self.children.children.len()).rev() {
            if ctx.hit_test_child_at_layout_offset(index) {
                return true;
            }
        }
        false
    }
}

/// The children of a layout by the ids their delegate asks for.
///
/// Kept from one layout to the next, so that a layout whose children are the ones of the last asks
/// the heap for nothing.
#[derive(Debug, Clone, Default)]
struct ChildrenById {
    children: Vec<IdentifiedChild>,
    /// Indexes of `children` in the order of their ids.
    by_id: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
struct IdentifiedChild {
    id: Cow<'static, str>,
    laid_out: bool,
}

impl ChildrenById {
    /// Reads the id of every child, none of them laid out yet.
    ///
    /// # Panics
    ///
    /// Where a child has no id, or two children have the same.
    fn read(&mut self, ctx: &BoxLayoutContext<'_, Variable, MultiChildLayoutParentData>) {
        let count = ctx.child_count();
        if self.children.len() != count {
            self.children.resize_with(count, IdentifiedChild::default);
            self.by_id.clear();
            self.by_id.extend(0..count);
        }
        for (index, child) in self.children.iter_mut().enumerate() {
            let id = ctx
                .child_parent_data(index)
                .and_then(|data| data.id.as_ref())
                .unwrap_or_else(|| {
                    panic!(
                        "Every child of RenderCustomMultiChildLayoutBox must have an id in its parent data"
                    )
                });
            if child.id != *id {
                child.id.clone_from(id);
            }
            child.laid_out = false;
        }
        let children = &self.children;
        // Linear over the order the last layout left.
        self.by_id
            .sort_unstable_by(|&a, &b| children[a].id.cmp(&children[b].id));
        for pair in self.by_id.windows(2) {
            let id = &children[pair[0]].id;
            assert!(
                *id != children[pair[1]].id,
                "Duplicate LayoutId {id:?} in RenderCustomMultiChildLayoutBox"
            );
        }
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.by_id
            .binary_search_by(|&index| (*self.children[index].id).cmp(id))
            .ok()
            .map(|place| self.by_id[place])
    }

    /// Reject a delegate that left any child unlaid, naming EVERY forgotten
    /// id in one diagnostic.
    ///
    /// Enumerating all of them rather than stopping at the first is
    /// deliberate: a message that named only the first forgotten child would
    /// send an author back for another layout run per missing id.
    fn assert_all_laid_out(&self) {
        let missing: Vec<String> = self
            .children
            .iter()
            .filter(|child| !child.laid_out)
            .map(|child| format!("missing id {:?}", child.id))
            .collect();
        assert!(
            missing.is_empty(),
            "Each child of RenderCustomMultiChildLayoutBox must be laid out exactly once; {}",
            missing.join(", ")
        );
    }
}

struct DelegateLayoutContext<'ctx, 'layout> {
    ctx: &'ctx mut BoxLayoutContext<'layout, Variable, MultiChildLayoutParentData>,
    children: &'ctx mut ChildrenById,
}

impl DelegateLayoutContext<'_, '_> {
    fn index_for(&self, child_id: &str) -> usize {
        self.children.index_of(child_id).unwrap_or_else(|| {
            panic!(
                "The custom multi-child layout delegate tried to access a non-existent child id {child_id:?}"
            )
        })
    }
}

impl MultiChildLayoutContext for DelegateLayoutContext<'_, '_> {
    fn has_child(&self, child_id: &str) -> bool {
        self.children.index_of(child_id).is_some()
    }

    fn layout_child(
        &mut self,
        child_id: &str,
        constraints: BoxConstraints,
    ) -> flui_rendering::RenderResult<Size> {
        let index = self.index_for(child_id);
        assert!(
            !self.children.children[index].laid_out,
            "The custom multi-child layout delegate tried to lay out child id {child_id:?} more than once"
        );
        let size = self.ctx.layout_child(index, constraints)?;
        self.children.children[index].laid_out = true;
        Ok(size)
    }

    fn position_child(&mut self, child_id: &str, offset: Offset) {
        let index = self.index_for(child_id);
        self.ctx.position_child(index, offset);
    }
}
