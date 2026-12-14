//! A field selector of another data type does not compile.

fn main() {
    use flui_view::{BoxedView, BuildContext, BuildContextExt, FieldMask, InheritedView};

    #[derive(Clone, PartialEq)]
    struct SizeData { size: u32 }
    impl SizeData { const FIELD_SIZE: FieldMask<SizeData> = FieldMask::bit(0); }
    #[derive(Clone, PartialEq)]
    struct ThemeData { color: u32 }
    impl ThemeData { const FIELD_COLOR: FieldMask<ThemeData> = FieldMask::bit(0); }

    #[derive(Clone)]
    struct SizeProvider { data: SizeData, child: BoxedView }
    impl InheritedView for SizeProvider {
        type Data = SizeData;
        fn data(&self) -> &SizeData { &self.data }
        fn child(&self) -> &BoxedView { &self.child }
        fn update_should_notify(&self, old: &Self) -> bool { self.data != old.data }
    }

    fn read(ctx: &dyn BuildContext) -> Option<u32> {
        ctx.depend_on_field::<SizeProvider, _>(ThemeData::FIELD_COLOR, |p| p.data.size)
    }
}
