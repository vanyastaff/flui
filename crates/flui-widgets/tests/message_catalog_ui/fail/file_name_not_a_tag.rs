//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "file_name_not_a_tag", source = "en");

fn main() {}
