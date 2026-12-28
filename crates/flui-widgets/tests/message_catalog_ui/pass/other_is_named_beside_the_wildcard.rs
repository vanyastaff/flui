//! ADR-0550 §3: `other` may be named beside the `*` variant.

flui_widgets::catalog!(pub Messages, "other_is_named_beside_the_wildcard", source = "en");

fn main() {
    let _ = Messages::rows(5);
}
