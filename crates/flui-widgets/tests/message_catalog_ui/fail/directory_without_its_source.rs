//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "directory_without_its_source", source = "en");

fn main() {}
