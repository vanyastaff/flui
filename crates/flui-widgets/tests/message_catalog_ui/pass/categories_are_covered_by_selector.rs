//! ADR-0550 §3: each selector covers its categories, in any rows.

flui_widgets::catalog!(pub Messages, "categories_are_covered_by_selector", source = "en");

fn main() {
    let _ = Messages::pair(1, 2);
}
