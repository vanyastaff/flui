//! What a key adds to the counts an app keeps and a driver expects.

use flui_protocol::input::counting::{CountedKey, KeyCount};

/// Each key by the name the protocol gives it: what its press adds, then its release; as text, then
/// as a shortcut.
#[test]
fn a_key_counts_what_every_platform_delivers_of_it() {
    use KeyCount::{Key, Nothing, Text};
    let rows: [(&str, [KeyCount; 2], [KeyCount; 2]); 18] = [
        ("a", [Text(1), Nothing], [Key, Nothing]),
        ("A", [Text(1), Nothing], [Key, Nothing]),
        ("+", [Text(1), Nothing], [Key, Nothing]),
        ("é", [Text(1), Nothing], [Key, Nothing]),
        // One key, two characters; and one character of two UTF-16 code units.
        ("لا", [Text(2), Nothing], [Key, Nothing]),
        ("^x", [Text(2), Nothing], [Key, Nothing]),
        ("😀", [Text(2), Nothing], [Key, Nothing]),
        // Its release presses a button.
        (" ", [Text(1), Key], [Key, Nothing]),
        ("Enter", [Text(1), Key], [Key, Nothing]),
        ("Tab", [Text(1), Key], [Key, Nothing]),
        ("Escape", [Key, Key], [Key, Nothing]),
        ("F5", [Key, Key], [Key, Nothing]),
        ("Dead", [Key, Key], [Key, Nothing]),
        ("Shift", [Nothing; 2], [Nothing; 2]),
        ("AltGraph", [Nothing; 2], [Nothing; 2]),
        ("Meta", [Nothing; 2], [Nothing; 2]),
        ("CapsLock", [Nothing; 2], [Nothing; 2]),
        ("NumLock", [Nothing; 2], [Nothing; 2]),
    ];
    for (key, as_text, as_shortcut) in rows {
        for (is_shortcut, counts) in [(false, as_text), (true, as_shortcut)] {
            let counted = [KeyCount::of_press, KeyCount::of_release]
                .map(|of| of(CountedKey::of_protocol(key), is_shortcut));
            assert_eq!(counted, counts, "{key:?}, shortcut: {is_shortcut}");
        }
    }
}

/// A key that types a text spelled as a key's name types it: its length counts, and no key.
#[test]
fn a_text_that_reads_as_a_key_name_is_a_text() {
    for text in ["Hello", "Shift", "Enter"] {
        let key = CountedKey::Types(text);
        let counted = [KeyCount::of_press, KeyCount::of_release].map(|of| of(key, false));
        assert_eq!(counted, [KeyCount::Text(5), KeyCount::Nothing], "{text}");
    }
}
