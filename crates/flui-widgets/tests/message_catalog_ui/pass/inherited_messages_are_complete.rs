//! ADR-0550 §3: a file is complete over what it inherits.

flui_widgets::catalog!(pub Messages, "inherited_messages_are_complete", source = "en");

fn main() {
    let _ = Messages::BACK;
    let _ = Messages::rows(2);
}
