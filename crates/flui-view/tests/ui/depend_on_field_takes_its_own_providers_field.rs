//! A field of another model than the provider's data does not compile (ADR-0549 §3).

fn main() {
    use flui_view::{BoxedView, BuildContext, BuildContextExt, InheritedView, Observable};

    #[derive(Clone, PartialEq, Observable)]
    struct SizeData { size: u32 }
    #[derive(Clone, PartialEq, Observable)]
    struct ThemeData { color: u32 }

    #[derive(Clone)]
    struct SizeProvider { data: SizeData, child: BoxedView }
    impl InheritedView for SizeProvider {
        type Data = SizeData;
        fn data(&self) -> &SizeData { &self.data }
        fn child(&self) -> &BoxedView { &self.child }
        fn update_should_notify(&self, old: &Self) -> bool { self.data != old.data }
    }

    fn read(ctx: &dyn BuildContext) -> Option<u32> {
        ctx.depend_on_field::<SizeProvider, _, _>(ThemeData::FIELD_COLOR, |color| *color)
    }
}
