//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "function_outside_the_profile", source = "en");

fn main() {}
