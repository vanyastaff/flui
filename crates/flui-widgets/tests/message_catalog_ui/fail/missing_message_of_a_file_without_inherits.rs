//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "missing_message_of_a_file_without_inherits", source = "en");

fn main() {}
