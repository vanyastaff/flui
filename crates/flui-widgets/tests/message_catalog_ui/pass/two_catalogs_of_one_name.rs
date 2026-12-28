//! ADR-0550 §2: two catalogs of one name in two modules, each with a pack.

mod first {
    flui_widgets::catalog!(pub Messages, "two_catalogs_of_one_name/first", source = "en");
    pub const GERMAN: flui_widgets::Pack<Messages> =
        flui_widgets::pack!(Messages, "de", "two_catalogs_of_one_name/first.de.toml");
}

mod second {
    flui_widgets::catalog!(pub Messages, "two_catalogs_of_one_name/second", source = "en");
    pub const GERMAN: flui_widgets::Pack<Messages> =
        flui_widgets::pack!(Messages, "de", "two_catalogs_of_one_name/second.de.toml");
}

fn main() {
    assert_ne!(first::GERMAN.bound(), second::GERMAN.bound());
}
