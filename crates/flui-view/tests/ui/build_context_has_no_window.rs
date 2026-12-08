//! A build context has no window method; window commands are a lifecycle hook's.

fn main() {
    use flui_view::{BuildContext, LifecycleContext};

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.window();
    }
}
