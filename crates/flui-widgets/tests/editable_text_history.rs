//! Undo and redo in a text field: what a step is, what an application's own changes do to the
//! history, and the chords that travel it on each platform.

use std::cell::RefCell;
use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_platform::TargetPlatform;
use flui_view::ViewExt;
use flui_widgets::{FieldLines, TextEditingController};

use crate::editable_text_lines::Scene;

fn typed(controller: &TextEditingController, text: &str) {
    for character in text.chars() {
        controller.insert_str(character.encode_utf8(&mut [0; 4]));
    }
}

/// Undoes to the end of the history: the text after each step.
fn undone(controller: &TextEditingController) -> Vec<String> {
    std::iter::from_fn(|| controller.undo().then(|| controller.text())).collect()
}

/// A word typed is one step with the spaces after it; a caret moved in between, a paste and a
/// line break begin another, and so do a replacement and a deletion, whose characters go together
/// either way.
#[test]
pub(crate) fn a_step_is_a_word_a_paste_or_a_run_of_deletions() {
    let controller = TextEditingController::new();
    typed(&controller, "two words");
    controller.insert_str(" pasted text");
    typed(&controller, "\nx");
    assert_eq!(
        undone(&controller),
        [
            "two words pasted text\n",
            "two words pasted text",
            "two words",
            "two ",
            ""
        ]
    );
    assert!(!controller.can_undo() && !controller.undo());

    let controller = TextEditingController::new();
    typed(&controller, "abcd");
    controller.set_caret_byte_offset(2);
    typed(&controller, "xy");
    controller.backspace();
    controller.backspace();
    controller.delete_forward();
    controller.delete_forward();
    assert_eq!(controller.text(), "ab");
    assert_eq!(undone(&controller), ["abcd", "abxycd", "abcd", ""][1..]);

    // However little of the text a replacement changes, it is a step of its own.
    let controller = TextEditingController::with_text("ab");
    controller.set_selection(0, 2);
    controller.insert_str("a");
    controller.backspace();
    assert_eq!(undone(&controller), ["a", "ab"]);
    let controller = TextEditingController::with_text("a");
    controller.set_selection(0, 1);
    controller.insert_str("ab");
    typed(&controller, "c");
    assert_eq!(undone(&controller), ["ab", "a"]);
    // A character that was selected and deleted begins a run, as one deleted from a caret does.
    let controller = TextEditingController::with_text("abc");
    controller.set_selection(1, 2);
    controller.backspace();
    controller.backspace();
    assert_eq!(undone(&controller), ["abc"]);
}

/// A letter typed over a selection begins the word that is typed on: one undo brings back what was
/// selected, also where the letter is like a part of it. It joins no word typed before.
///
/// Red-check: leave the letter a step of its own.
/// ```diff
/// src/text/edit_history.rs
/// -            grows: true,
/// +            grows: false,
/// ```
#[test]
pub(crate) fn a_word_typed_over_a_selection_is_one_step() {
    for (selected, word) in [
        ((0, 3), "two"),
        ((3, 0), "ox"),
        ((0, 3), "nap"),
        ((0, 3), "even"),
    ] {
        let controller = TextEditingController::with_text("one more");
        controller.set_selection(selected.0, selected.1);
        typed(&controller, word);
        assert_eq!(controller.text(), format!("{word} more"));
        assert_eq!(undone(&controller), ["one more"], "{word}");
        assert_eq!(controller.selection(), 0..3);
        assert!(controller.redo());
        assert_eq!(controller.text(), format!("{word} more"));
    }

    let controller = TextEditingController::new();
    typed(&controller, "one");
    controller.set_selection(2, 3);
    typed(&controller, "ly two");
    assert_eq!(undone(&controller), ["only ", "one", ""]);
}

/// Undo puts back the selection that was replaced and redo the caret after it; an edit after an
/// undo leaves nothing to redo, and typing on after one is a step of its own.
#[test]
pub(crate) fn undo_restores_the_selection_and_an_edit_ends_redo() {
    let controller = TextEditingController::with_text("one two");
    controller.set_selection(7, 4);
    controller.insert_str("2");
    assert_eq!(controller.text(), "one 2");
    controller.set_caret_byte_offset(0);
    assert!(controller.undo());
    assert_eq!(
        (controller.text().as_str(), controller.selection()),
        ("one two", 4..7)
    );
    controller.extend_selection_left();
    assert_eq!(
        controller.selection(),
        3..7,
        "the caret is the end it was at"
    );

    assert!(controller.can_redo() && controller.redo());
    assert_eq!(
        (controller.text().as_str(), controller.selection()),
        ("one 2", 5..5)
    );
    typed(&controller, "3");
    assert!(!controller.can_redo(), "an edit ends what could be redone");
    assert!(controller.undo());
    assert_eq!(
        controller.text(),
        "one 2",
        "the letter did not join the step made again"
    );
}

/// Of two equal letters the one typed is taken back, and a letter of several code points whole:
/// the step is found around the caret, not at the first difference.
#[test]
pub(crate) fn a_step_takes_back_the_letter_that_was_typed() {
    let family = "\u{1F468}\u{200D}\u{1F469}";
    for (text, caret, letter) in [("aaaa", 2, "a"), ("é", 0, "è"), (family, 0, "\u{1F468}")] {
        let controller = TextEditingController::with_text(text);
        controller.set_caret_byte_offset(caret);
        controller.insert_str(letter);
        assert!(controller.undo());
        assert_eq!(
            (controller.text().as_str(), controller.selection()),
            (text, caret..caret)
        );
        assert!(controller.redo());
        assert_eq!(controller.text().len(), text.len() + letter.len());
        assert_eq!(controller.selection().end, caret + letter.len());
    }

    let controller = TextEditingController::with_text("aaaa");
    controller.set_caret_byte_offset(2);
    typed(&controller, "ab");
    assert_eq!(
        undone(&controller),
        ["aaaa"],
        "letters beside equal ones are one run"
    );
}

/// An application that puts another text in the field begins another history, and one that writes
/// the same text again changes nothing.
#[test]
pub(crate) fn a_replaced_text_begins_another_history() {
    let controller = TextEditingController::new();
    typed(&controller, "draft");
    controller.set_text("draft");
    assert!(controller.can_undo());
    controller.set_text("loaded");
    assert!(!controller.can_undo() && !controller.undo());
    assert_eq!(controller.text(), "loaded");
    typed(&controller, "!");
    controller.undo();
    controller.clear();
    assert!(!controller.can_undo() && !controller.can_redo());
}

/// The history keeps the newest thousand steps, and of long texts about a mebibyte: the newest
/// step always.
#[test]
pub(crate) fn the_undo_history_is_bounded() {
    let controller = TextEditingController::new();
    for _ in 0..1100 {
        controller.insert_str("ab");
    }
    assert_eq!(undone(&controller).len(), 1000);

    let long = "x".repeat(700 << 10);
    let controller = TextEditingController::with_text(long.clone());
    controller.set_selection(0, long.len());
    controller.insert_str("short");
    controller.insert_str(&long);
    controller.insert_str(&long);
    assert_eq!(undone(&controller).len(), 1);

    let huge = "x".repeat(3 << 20);
    let controller = TextEditingController::with_text(huge.clone());
    controller.set_selection(0, huge.len());
    controller.backspace();
    assert!(
        controller.undo(),
        "the newest step is kept whatever its size"
    );
    assert_eq!(controller.text_len(), huge.len());
}

/// What an input method composes is one step once it is committed; until then the controller has
/// nothing to undo, and a composition given up leaves no step.
#[test]
pub(crate) fn undo_takes_a_composition_back_in_one_step() {
    let mut scene = Scene::new("ab", FieldLines::ONE).focused().caret_at(1);
    scene.t.compose("n", None);
    scene.t.compose("ni", None);
    assert!(!scene.controller.can_undo() && !scene.controller.undo());
    scene.t.commit_composition("\u{4F60}");
    assert_eq!(scene.controller.text(), "a\u{4F60}b");
    scene.t.press_keys(&["Control+z"]);
    assert_eq!(
        (
            scene.controller.text().as_str(),
            scene.controller.selection()
        ),
        ("ab", 1..1)
    );

    scene.t.compose("h", None);
    scene.t.cancel_composition();
    assert_eq!(scene.controller.text(), "ab");
    assert!(!scene.controller.can_undo(), "no step");
    assert!(scene.controller.can_redo(), "and nothing lost");
    scene.t.finish();
}

/// The chord pressed while an input method composes commits the composition and takes it back
/// whole, and the owner hears of both; what was typed before it is the next step.
#[test]
pub(crate) fn an_undo_ends_a_composition_and_takes_it_back() {
    let mut scene = Scene::new("", FieldLines::ONE).focused();
    scene.t.press_keys(&["a"]);
    scene.t.compose("ni", None);
    scene.t.press_keys(&["Control+z"]);
    assert!(!scene.controller.is_composing());
    assert_eq!(scene.controller.text(), "a");
    assert_eq!(scene.changed.get(), 3, "typed, committed, undone");
    scene.t.press_keys(&["Control+Shift+z"]);
    assert_eq!(scene.controller.text(), "ani", "nothing typed was lost");
    scene.t.press_keys(&["Control+z", "Control+z"]);
    assert_eq!(scene.controller.text(), "");
    scene.t.finish();
}

/// Ctrl+Z undoes, Ctrl+Shift+Z and Ctrl+Y redo, with Command on Apple platforms, where Ctrl+Y is
/// not a redo. The owner hears of each as of an edit, and a chord with nothing left to do is
/// heard as none.
#[test]
pub(crate) fn the_chords_undo_and_redo_by_platform() {
    for (platform, undo, redo) in [
        (
            TargetPlatform::Linux,
            "Control+z",
            &["Control+Shift+z", "Control+y"][..],
        ),
        (
            TargetPlatform::Windows,
            "Control+z",
            &["Control+Shift+z", "Control+y"],
        ),
        (TargetPlatform::MacOS, "Meta+z", &["Meta+Shift+z"]),
        (TargetPlatform::iOS, "Meta+z", &["Meta+Shift+z"]),
    ] {
        let mut scene = Scene::on(platform, "", FieldLines::ONE).focused();
        scene.t.press_keys(&["a", "b"]);
        for redo in redo {
            scene.t.press_keys(&[undo, undo]);
            assert_eq!(scene.controller.text(), "", "{undo}, {platform:?}");
            scene.t.press_keys(&[redo]);
            assert_eq!(scene.controller.text(), "ab", "{redo}, {platform:?}");
        }
        assert_eq!(scene.changed.get(), 2 + 2 * redo.len(), "{platform:?}");
        scene.t.finish();
    }
}

/// An undo commits the composition before it takes it back, and an owner that disables the field
/// as it hears of the commit has the last word: the text stays, and the key goes no further.
#[test]
pub(crate) fn a_field_disabled_by_the_commit_keeps_it() {
    let field_node: Rc<RefCell<Option<Rc<FocusNode>>>> = Rc::default();
    let node = Rc::clone(&field_node);
    let mut scene = Scene::with(
        "",
        None,
        move |field| {
            field.on_changed(move |_ctx, _text| {
                let node = node.borrow().clone();
                node.expect("set below").set_can_request_focus(false);
            })
        },
        ViewExt::boxed,
    )
    .focused();
    *field_node.borrow_mut() = Some(Rc::clone(&scene.focus));
    scene.t.compose("ni", None);
    scene.t.press_keys(&["Control+z"]);
    assert_eq!(scene.controller.text(), "ni");
    assert!(!scene.controller.is_composing());
    assert!(scene.controller.can_undo(), "the undo itself was refused");
    scene.t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "the owner takes the focus from the field for good",
    );
    scene.t.finish();
}
