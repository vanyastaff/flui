//! ADR-0550: the macro refuses this catalog, naming file, key and locale.

flui_widgets::catalog!(pub Messages, "key_neither_category_nor_integer", source = "en");

fn main() {}
