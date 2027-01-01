//! The keys a text field answers on macOS and iOS as the Cocoa text system does, and that no
//! field elsewhere takes them.

use flui_platform::TargetPlatform;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    CallbackShortcuts, FieldLines, PlaceholderContent, PlaceholderHandle, SingleActivator, SizedBox,
};

use crate::editable_text_lines::Scene;

/// A key, the anchor and the caret before it, and what is selected after it.
type Row = (&'static str, (usize, usize), (usize, usize));

/// Presses the key of each row in a field of `text`.
fn assert_selects(lines: FieldLines, text: &str, rows: &[Row]) {
    for platform in [TargetPlatform::MacOS, TargetPlatform::iOS] {
        let mut scene = Scene::on(platform, text, lines).focused();
        for &(key, (anchor, caret), (start, end)) in rows {
            scene.controller.set_selection(anchor, caret);
            scene.t.pump();
            scene.t.press_keys(&[key]);
            assert_eq!(
                scene.controller.selection(),
                start..end,
                "{key} from {anchor}..{caret} on {platform:?}"
            );
        }
        assert_eq!(scene.controller.text(), text);
        assert_eq!(scene.changed.get(), 0, "a motion is no edit");
        scene.t.finish();
    }
}

/// In a field of one line the arrows with Command go to its ends, Up and Down too, with and
/// without it. Home and End scroll and leave the caret; with Shift they select.
#[test]
pub(crate) fn a_field_of_one_line_goes_to_its_ends() {
    assert_selects(
        FieldLines::ONE,
        "one two three",
        &[
            ("Meta+ArrowLeft", (5, 5), (0, 0)),
            ("Meta+ArrowRight", (5, 5), (13, 13)),
            ("Meta+ArrowUp", (5, 5), (0, 0)),
            ("Meta+ArrowDown", (5, 5), (13, 13)),
            ("ArrowUp", (5, 5), (0, 0)),
            ("ArrowDown", (5, 5), (13, 13)),
            ("Shift+ArrowUp", (5, 5), (0, 5)),
            ("Meta+Shift+ArrowRight", (5, 5), (5, 13)),
            ("Meta+Shift+ArrowLeft", (4, 7), (0, 7)),
            ("Home", (5, 5), (5, 5)),
            ("End", (5, 5), (5, 5)),
            ("Shift+Home", (5, 5), (0, 5)),
            ("Shift+End", (5, 5), (5, 13)),
            ("Alt+ArrowUp", (5, 5), (0, 0)),
            ("Alt+ArrowDown", (5, 5), (13, 13)),
        ],
    );
}

/// Option+Right stops at the end of a word and Option+Left at the start of one, past the space and
/// the punctuation between them, and from a selection each goes on from its near end. With Shift
/// a selection the key takes back stops where it began.
///
/// Red-check: go on past the anchor.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -    move_by_unit(controller, TextPosition::downstream(to), extend, true);
/// +    move_by_unit(controller, TextPosition::downstream(to), extend, false);
/// ```
#[test]
pub(crate) fn option_and_an_arrow_pass_over_punctuation() {
    assert_selects(
        FieldLines::ONE,
        "one, two (three)",
        &[
            ("Alt+ArrowRight", (0, 0), (3, 3)),
            ("Alt+ArrowRight", (3, 3), (8, 8)),
            ("Alt+ArrowRight", (8, 8), (15, 15)),
            ("Alt+ArrowRight", (15, 15), (16, 16)),
            ("Alt+Shift+ArrowRight", (6, 6), (6, 8)),
            ("Alt+ArrowRight", (0, 5), (8, 8)),
            ("Alt+ArrowLeft", (16, 16), (10, 10)),
            ("Alt+ArrowLeft", (10, 10), (5, 5)),
            ("Alt+ArrowLeft", (5, 5), (0, 0)),
            ("Alt+ArrowLeft", (5, 8), (0, 0)),
            ("Alt+Shift+ArrowLeft", (6, 8), (6, 6)),
            ("Alt+Shift+ArrowLeft", (6, 6), (5, 6)),
            ("Alt+Shift+ArrowRight", (6, 5), (6, 6)),
        ],
    );
}

/// Option with Up and Down goes by paragraph, over the break once it stands at an end.
/// With Shift a selection the key takes back stops where it began.
#[test]
pub(crate) fn option_up_and_down_go_by_paragraph() {
    assert_selects(
        FieldLines::many(..),
        "abc\ndef\n\nghi",
        &[
            ("Alt+ArrowDown", (5, 5), (7, 7)),
            ("Alt+ArrowDown", (7, 7), (8, 8)),
            ("Alt+ArrowDown", (8, 8), (12, 12)),
            ("Alt+ArrowDown", (12, 12), (12, 12)),
            ("Alt+ArrowUp", (5, 5), (4, 4)),
            ("Alt+ArrowUp", (4, 4), (0, 0)),
            ("Alt+ArrowUp", (9, 9), (8, 8)),
            ("Alt+Shift+ArrowDown", (5, 5), (5, 7)),
            ("Alt+ArrowUp", (4, 6), (4, 4)),
            ("Alt+Shift+ArrowUp", (5, 7), (5, 5)),
            ("Alt+Shift+ArrowUp", (5, 5), (4, 5)),
            ("Alt+Shift+ArrowDown", (5, 4), (5, 5)),
        ],
    );
}

/// Up past the first line and Down past the last go to the text's ends, and the next step starts
/// from the column there, not from the one the run began in.
#[test]
pub(crate) fn a_step_past_the_last_line_begins_a_column() {
    assert_selects(
        FieldLines::many(..),
        "abc\nabc",
        &[("ArrowUp", (2, 2), (0, 0))],
    );
    let mut scene = Scene::on(TargetPlatform::MacOS, "abc\nabc", FieldLines::many(..))
        .focused()
        .caret_at(2);
    scene
        .t
        .press_keys(&["ArrowDown", "ArrowUp", "ArrowUp", "ArrowDown"]);
    assert_eq!(scene.controller.caret_byte_offset(), 4);
    scene.controller.set_caret_byte_offset(5);
    scene
        .t
        .press_keys(&["ArrowUp", "ArrowDown", "ArrowDown", "ArrowUp"]);
    assert_eq!(scene.controller.caret_byte_offset(), 3);
    scene.t.finish();
}

/// Control with a letter moves the caret as in every text field of the system, and with Shift
/// selects. In a right-to-left text forward is still on in the text.
#[test]
pub(crate) fn control_and_a_letter_move_the_caret() {
    assert_selects(
        FieldLines::many(..),
        "abc\ndef\nghi",
        &[
            ("Control+a", (5, 5), (4, 4)),
            ("Control+e", (5, 5), (7, 7)),
            ("Control+e", (7, 7), (7, 7)),
            ("Control+f", (5, 5), (6, 6)),
            ("Control+b", (5, 5), (4, 4)),
            ("Control+p", (5, 5), (1, 1)),
            ("Control+n", (5, 5), (9, 9)),
            ("Control+Shift+a", (5, 5), (4, 5)),
            ("Control+Shift+n", (5, 5), (5, 9)),
        ],
    );
}

/// Presses `keys` in a field of `text` with `anchor..caret` selected: the text and the caret.
fn after(
    lines: FieldLines,
    text: &str,
    selected: (usize, usize),
    keys: &[&str],
) -> (String, usize) {
    let mut scene = Scene::on(TargetPlatform::MacOS, text, lines).focused();
    scene.controller.set_selection(selected.0, selected.1);
    scene.t.pump();
    scene.t.press_keys(keys);
    let result = (
        scene.controller.text(),
        scene.controller.caret_byte_offset(),
    );
    scene.t.finish();
    result
}

/// The keys that delete, take out and put back, swap and open a line.
///
/// Red-check: leave Cmd+Delete to what encloses the field.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -                self.line_keys.delete_to_line_end(controller);
/// ```
#[test]
pub(crate) fn an_apple_field_answers_the_editing_chords_of_its_platform() {
    let many = FieldLines::many(..);
    for (text, selected, keys, expected, caret) in [
        ("ab cd", (4, 4), &["Meta+Backspace"][..], "d", 0),
        ("ab\ncd", (4, 4), &["Meta+Backspace"], "ab\nd", 3),
        ("ab\ncd", (3, 3), &["Meta+Backspace"], "ab\ncd", 3),
        ("ab\ncd", (3, 4), &["Meta+Backspace"], "ab\nd", 3),
        ("ab cd", (1, 1), &["Meta+Delete"], "a", 1),
        ("ab\ncd", (1, 1), &["Meta+Delete"], "a\ncd", 1),
        ("ab\ncd", (2, 2), &["Meta+Delete"], "ab\ncd", 2),
        ("ab, cd", (0, 0), &["Alt+Delete"], ", cd", 0),
        ("a, b (c)", (1, 1), &["Alt+Delete"], "a (c)", 1),
        ("a, b (c)", (3, 3), &["Alt+Backspace"], "b (c)", 0),
        ("a, b (c)", (8, 8), &["Alt+Backspace"], "a, b (", 6),
        ("abc", (2, 2), &["Control+h"], "ac", 1),
        ("abc", (1, 1), &["Control+d"], "ac", 1),
        ("abc\nde", (1, 1), &["Control+k"], "a\nde", 1),
        ("abc\nde", (1, 1), &["Control+k", "Control+k"], "ade", 1),
        (
            "abc\nde",
            (1, 1),
            &["Control+k", "Control+k", "Control+e", "Control+y"],
            "adebc\n",
            6,
        ),
        (
            "abc\nde",
            (1, 1),
            &[
                "Control+k",
                "Control+e",
                "Control+b",
                "Control+k",
                "Control+y",
            ],
            "a\nde",
            1,
        ),
        (
            "abc",
            (0, 2),
            &["Control+k", "Control+f", "Control+y"],
            "cab",
            3,
        ),
        ("abc", (3, 3), &["Control+k", "Control+y"], "abc", 3),
        ("abc", (1, 1), &["Control+t"], "bac", 2),
        ("abc", (3, 3), &["Control+t"], "acb", 3),
        ("abc", (0, 0), &["Control+t"], "abc", 0),
        ("ab\nc", (2, 2), &["Control+t"], "ba\nc", 2),
        ("ab\nc", (3, 3), &["Control+t"], "abc\n", 4),
        ("abc", (1, 2), &["Control+o"], "a\nc", 1),
    ] {
        assert_eq!(
            after(many, text, selected, keys),
            (expected.to_owned(), caret),
            "{keys:?} in {text:?} from {selected:?}"
        );
    }
    let opened = after(FieldLines::ONE, "abc", (1, 1), &["Control+o"]);
    assert_eq!(opened, ("abc".to_owned(), 1), "one line takes no break");
    let undone = after(many, "abc", (1, 1), &["Control+t", "Meta+z"]);
    assert_eq!(undone, ("abc".to_owned(), 1), "a swap is one step");
}

/// A protected field deletes on Ctrl+K and keeps nothing of it.
#[test]
pub(crate) fn a_protected_field_keeps_nothing_it_takes_out() {
    let mut scene = Scene::with(
        "secret",
        Some(TargetPlatform::MacOS),
        |field| field.obscure_text(true),
        ViewExt::boxed,
    )
    .focused()
    .caret_at(3);
    scene.t.press_keys(&["Control+k", "Control+y"]);
    assert_eq!(scene.controller.text(), "sec");
    scene.t.finish();
}

/// Up and Down at the end they go to are left to what is around the field, and a shortcut nearer
/// than the application's root keeps its Control chord.
#[test]
pub(crate) fn what_encloses_the_field_gets_the_keys_it_has_no_use_for() {
    use std::cell::Cell;
    use std::rc::Rc;

    let heard = Rc::new(Cell::new((0, 0)));
    let (suggest, bind) = (Rc::clone(&heard), Rc::clone(&heard));
    let mut scene = Scene::with(
        "ab",
        Some(TargetPlatform::MacOS),
        |field| field,
        move |field| {
            CallbackShortcuts::new(field)
                .binding(
                    SingleActivator::named(flui_interaction::events::NamedKey::ArrowDown),
                    move |_ctx| suggest.set((suggest.get().0 + 1, suggest.get().1)),
                )
                .binding(SingleActivator::character("k").control(), move |_ctx| {
                    bind.set((bind.get().0, bind.get().1 + 1));
                })
                .boxed()
        },
    )
    .focused()
    .caret_at(0);
    scene.t.press_keys(&["ArrowDown"]);
    assert_eq!(
        (scene.controller.caret_byte_offset(), heard.get()),
        (2, (0, 0))
    );
    scene.t.press_keys(&["ArrowDown", "Control+b", "Control+k"]);
    assert_eq!(heard.get(), (1, 1));
    assert_eq!(scene.controller.text(), "ab");
    scene.t.finish();
}

/// Elsewhere Up and Down in a field of one line, and Control with these letters, do nothing.
/// Control with Home and End goes to the ends of a field of one line too.
#[test]
pub(crate) fn a_field_elsewhere_keeps_its_own_keys() {
    let mut scene = Scene::on(TargetPlatform::Linux, "one two", FieldLines::ONE)
        .focused()
        .caret_at(2);
    scene.t.press_keys(&[
        "ArrowDown",
        "ArrowUp",
        "Control+e",
        "Control+k",
        "Control+t",
        "Control+h",
        "Control+d",
        "Meta+Backspace",
        "Alt+ArrowDown",
    ]);
    assert_eq!(scene.controller.text(), "one two");
    assert_eq!(scene.controller.selection(), 2..2);
    scene.t.press_keys(&["Control+End"]);
    assert_eq!(scene.controller.selection(), 7..7);
    scene.t.press_keys(&["Control+Shift+Home"]);
    assert_eq!(scene.controller.selection(), 0..7);
    scene.t.finish();
}

/// A read-only field takes none of the editing chords: Ctrl+K, Ctrl+Y, Ctrl+T, Ctrl+O, Ctrl+H
/// and Ctrl+D leave its text as it was, while Ctrl+E still moves the caret.
#[test]
pub(crate) fn a_read_only_field_takes_no_editing_chord() {
    let mut scene = Scene::with(
        "ab\ncd",
        Some(TargetPlatform::MacOS),
        |field| field.lines(FieldLines::many(..)).read_only(true),
        ViewExt::boxed,
    )
    .focused()
    .caret_at(1);
    scene.t.press_keys(&[
        "Control+k",
        "Control+y",
        "Control+t",
        "Control+o",
        "Control+h",
        "Control+d",
    ]);
    assert_eq!(scene.controller.text(), "ab\ncd");
    scene.t.press_keys(&["Control+e"]);
    assert_eq!(
        scene.controller.caret_byte_offset(),
        2,
        "a motion still moves"
    );
    scene.t.finish();
}

/// Ctrl+T moves a placeholder past a character with its id, and leaves two placeholders side by
/// side as they are, the caret between them: they read the same, so a swap would show nothing.
#[test]
pub(crate) fn control_t_carries_a_placeholder_past_a_character_with_its_id() {
    struct Chip;
    impl PlaceholderContent for Chip {
        fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
            SizedBox::new(10.0, 10.0).boxed()
        }
    }

    let mut scene = Scene::on(TargetPlatform::MacOS, "ab", FieldLines::ONE).focused();
    scene.controller.set_caret_byte_offset(1);
    let first = scene.controller.insert_placeholder(Chip).expect("an id");
    let second = scene.controller.insert_placeholder(Chip).expect("an id");
    let held = |scene: &Scene| -> Vec<_> {
        let value = scene.controller.value();
        let held = value.placeholders().map(|held| (held.id(), held.offset()));
        held.collect()
    };
    let between = 1 + '\u{FFFC}'.len_utf8();
    let end = between + '\u{FFFC}'.len_utf8();
    for (caret, then) in [(between, between), (end, end + 1)] {
        scene.controller.set_caret_byte_offset(caret);
        scene.t.pump();
        scene.t.press_keys(&["Control+t"]);
        assert_eq!(scene.controller.caret_byte_offset(), then, "from {caret}");
        if caret == between {
            assert_eq!(held(&scene), [(first, 1), (second, between)]);
            assert_eq!(scene.changed.get(), 0, "no edit");
        }
    }
    assert_eq!(scene.controller.text(), "a\u{FFFC}b\u{FFFC}");
    assert_eq!(held(&scene), [(first, 1), (second, between + 1)]);
    scene.t.finish();
}
