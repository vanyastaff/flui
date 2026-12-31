//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "inherits_another_language", source = "en");

fn main() {}
