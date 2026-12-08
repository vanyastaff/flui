//! An expand or collapse handler is not attached without an expanded state.

fn main() {
    let _ = flui_widgets::Semantics::new().on_expand(|_ctx| {});
}
