//! A leaf's paint context has no child to paint.

fn main() {
    use flui_rendering::context::PaintContext;
    use flui_foundation::Leaf;

    fn paint(ctx: &mut PaintContext<'_, Leaf>) {
        ctx.paint_child();
    }
}
