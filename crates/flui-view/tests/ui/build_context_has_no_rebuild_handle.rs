//! A build context has no rebuild handle: it is acquired in a lifecycle hook.

fn main() {
    use flui_view::{BuildContext, LifecycleContext};

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.rebuild_handle();
    }
}
