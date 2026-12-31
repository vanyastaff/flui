//! ADR-0550 §7: only a `pub` catalog exports its shape at the crate's root, so a catalog inside
//! a body compiles without the lint on a non-local macro, and a `pub(crate)` one is still found
//! by `pack!` through its module path.
#![deny(warnings)]

mod inner {
    flui_widgets::catalog!(pub(crate) Messages, "pack_without_a_message/l10n", source = "en");
}

const GERMAN: flui_widgets::Pack<inner::Messages> =
    flui_widgets::pack!(inner::Messages, "de", "pack_without_a_message/de.toml");

fn main() {
    flui_widgets::catalog!(Local, "pack_without_a_message/l10n", source = "en");
    let _back = Local::BACK;
    let _also = inner::Messages::BACK;
    assert_eq!(GERMAN.locale(), "de");
}
