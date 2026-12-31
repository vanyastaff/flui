//! ADR-0550 §7: the macro refuses this pack, naming its file, key and locale.

flui_widgets::catalog!(pub Messages, "pack_file_with_pending/l10n", source = "en");

const PACK: flui_widgets::Pack<Messages> = flui_widgets::pack!(Messages, "de", "pack_file_with_pending/pack.toml");

fn main() {
    let _ = PACK;
}
