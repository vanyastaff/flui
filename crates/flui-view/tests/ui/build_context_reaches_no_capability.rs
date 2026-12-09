//! A build context has no capability method; only a lifecycle hook reaches one.

fn main() {
    use flui_view::{BuildContext, LifecycleContextExt};

    enum Probe {}
    impl flui_platform::capability::Capability for Probe {
        type Handle = ();
        const NAME: &'static str = "probe";
    }

    fn build_body(ctx: &dyn BuildContext) {
        let _ = ctx.capability::<Probe>();
    }
}
