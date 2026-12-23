//! [`TextChange::between`]: what a host is told of an edit the application made.

use flui_platform::text::store::TextChange;

/// Offsets count UTF-16 units from the start of the text, so a character of four
/// bytes before the edit counts two and one of two bytes counts one.
#[test]
fn a_change_is_the_edit_in_utf16_units() {
    for (old, new, expected) in [
        ("abc", "abXc", (2, 2, 3)),
        ("\u{e9}\u{1f469}abc", "\u{e9}\u{1f469}ac", (4, 5, 4)),
        ("a\u{1f469}b", "a\u{e9}\u{e8}b", (1, 3, 3)),
        ("", "new", (0, 0, 3)),
        ("old", "", (0, 3, 0)),
        // Nothing changed: an empty change at the start.
        ("same", "same", (0, 0, 0)),
    ] {
        let change = TextChange::between(old, new);
        assert_eq!(
            (
                change.start.get(),
                change.old_end.get(),
                change.new_end.get()
            ),
            expected,
            "{old:?} to {new:?}"
        );
    }
}
