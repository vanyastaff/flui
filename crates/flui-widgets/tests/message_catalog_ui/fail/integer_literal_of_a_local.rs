//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "integer_literal_of_a_local", source = "en");

fn main() {}
