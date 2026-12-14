//! A layout-phase run has no snapshot: only paint-phase handles do.

fn main() {
    use flui_rendering::testing::{box_node, RenderTester};
    use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
    use flui_foundation::Leaf;
    use flui_foundation::geometry::Size;
    #[derive(Debug, Default)]
    struct FixedBox;
    impl flui_foundation::inspect::Inspect for FixedBox {
        fn kind(&self) -> &'static str { "FixedBox" }
        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }
    impl RenderBox for FixedBox {
        type Arity = Leaf;
        type ParentData = BoxParentData;
        fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> { Ok(Size::ZERO) }
        fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
    }
    let run = RenderTester::mount(box_node(FixedBox)).run_layout();
    let _ = run.snapshot();
}
