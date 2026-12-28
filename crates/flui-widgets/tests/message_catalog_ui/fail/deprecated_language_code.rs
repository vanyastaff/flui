//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "deprecated_language_code", source = "en");

fn main() {}
