//! A leaf's layout context has no child to lay out.

fn main() {
    use flui_foundation::Leaf;
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::context::BoxLayoutContext;
    use flui_rendering::parent_data::BoxParentData;

    fn lay_out(ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>, c: BoxConstraints) {
        let _ = ctx.layout_child(0, c);
    }
}

