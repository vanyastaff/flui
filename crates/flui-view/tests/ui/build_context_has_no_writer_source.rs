//! A build context has no writer source: a signal write in build has no writer.

fn main() {
    use flui_view::{BuildContext, LifecycleContext};

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.writer_source();
    }
}
