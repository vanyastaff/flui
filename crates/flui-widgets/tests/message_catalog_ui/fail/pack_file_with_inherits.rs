//! ADR-0550 §7: the macro refuses this pack, naming its file, key and locale.

flui_widgets::catalog!(pub Messages, "pack_file_with_inherits/l10n", source = "en");

const PACK: flui_widgets::Pack<Messages> = flui_widgets::pack!(Messages, "de-AT", "pack_file_with_inherits/pack.toml");

fn main() {
    let _ = PACK;
}
