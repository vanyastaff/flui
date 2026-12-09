//! A glyph icon refuses a path effect at compile time.

fn main() {
    use flui_widgets::{Icon, IconData, PathEffect};
    let _ = Icon::new(IconData::new(0xe87d)).path_effect(PathEffect::draw_on());
}
