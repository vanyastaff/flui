//! A build context has no windows method; opening a window is a lifecycle hook's capability (ADR-0446).

fn main() {
    use flui_view::{BuildContext, LifecycleContext};

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.windows();
    }
}
