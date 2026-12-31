//! A field constant names its model in its type: a field of one model is not a field of another.
use flui_view::{FieldOf, Observable};

#[derive(Clone, PartialEq, Observable)]
struct Size {
    width: u32,
}

#[derive(Clone, PartialEq, Observable)]
struct Theme {
    accent: u32,
}

fn wants_size(_field: &'static FieldOf<Size, u32>) {}

fn main() {
    wants_size(Theme::FIELD_ACCENT);
}
