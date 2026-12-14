//! A field mask of another data type is a type error.

fn main() {
    use flui_view::FieldMask;

    struct Size;
    struct Theme;

    fn wants_size(_mask: FieldMask<Size>) {}
    wants_size(FieldMask::<Theme>::bit(0));
}
