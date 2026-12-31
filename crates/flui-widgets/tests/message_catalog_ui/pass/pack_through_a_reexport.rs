//! ADR-0550 §7: a pack names its catalog through any path to its type.

mod inner {
    flui_widgets::catalog!(pub Messages, "pack_through_a_reexport/l10n", source = "en");
}

pub use inner::Messages as Strings;

const GERMAN: flui_widgets::Pack<Strings> =
    flui_widgets::pack!(Strings, "de", "pack_through_a_reexport/de.toml");

fn main() {
    let _ = GERMAN.bound();
}
