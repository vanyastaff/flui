//! A build context hands out no reactive graph.

fn main() {
    use flui_view::BuildContext;

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.reactive();
    }
}
