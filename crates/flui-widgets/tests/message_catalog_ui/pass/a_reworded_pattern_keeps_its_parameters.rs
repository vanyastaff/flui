//! ADR-0550 §2: the parameters are the declarations in their order, so
//! `moved_item("Inbox", 3)` compiles where the pattern names `$position` first.

flui_widgets::catalog!(pub Messages, "a_reworded_pattern_keeps_its_parameters", source = "en");

fn main() {
    let _ = Messages::moved_item("Inbox", 3);
}
