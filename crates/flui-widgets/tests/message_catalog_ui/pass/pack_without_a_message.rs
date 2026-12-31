//! ADR-0550 §7: a pack written before a message existed still compiles,
//! and its file is found beside this case, not beside the macro's crate.

flui_widgets::catalog!(pub Messages, "pack_without_a_message/l10n", source = "en");

const GERMAN: flui_widgets::Pack<Messages> =
    flui_widgets::pack!(Messages, "de", "pack_without_a_message/de.toml");

fn main() {
    assert_eq!(GERMAN.locale(), "de");
}
