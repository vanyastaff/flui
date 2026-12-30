//! What happens to a text an input method is composing in an `EditableText` when something else
//! acts on the field: a key, a pointer, the application, the focus leaving.

use std::ops::Range;
use std::time::Duration;

use flui_testing::scenario::HeldPointer;
use flui_widgets::FieldLines;

use crate::editable_text_lines::Scene;

const BEFORE: &str = "one two three";

/// The field with "ni" composed over the selected "two".
fn composing() -> Scene {
    let mut scene = Scene::new(BEFORE, FieldLines::ONE).focused();
    scene.controller.set_selection(4, 7);
    scene.settle();
    scene.t.compose("ni", Some(2));
    scene
}

/// What is left by an act on a field that composes "ni": the text, the selection, and the text
/// that is still composed.
type Left = (&'static str, Range<usize>, Option<Range<usize>>);

/// Composes and commits another word after `act`, and takes every step back.
fn check(name: &str, act: impl FnOnce(&mut Scene), left: &Left, then: &str, first: &str) {
    let mut scene = composing();
    act(&mut scene);
    let controller = scene.controller.clone();
    assert_eq!(
        (
            controller.text().as_str(),
            controller.selection(),
            controller.composing_range()
        ),
        *left,
        "{name}"
    );

    scene.t.compose("h", Some(1));
    scene.t.compose("ha", Some(2));
    scene.t.commit_composition("HA");
    assert_eq!(controller.text(), then, "{name}, then another word");
    assert!(!controller.is_composing(), "{name}");

    while controller.can_undo() {
        scene.t.press_keys(&["Control+z"]);
    }
    assert_eq!(controller.text(), first, "{name}, all undone");
    scene.t.finish();
}

/// A key that moves the caret or an end of the selection leaves the composition to the input
/// method, whose next text takes its place; Ctrl+A waits for it to end. Backspace edits, so it
/// makes text of what was composed.
pub(crate) fn a_key_leaves_a_composition_or_edits_its_text() {
    let ni = "one ni three";
    let rows: [(&str, Left); 5] = [
        ("ArrowLeft", (ni, 5..5, Some(4..6))),
        ("Shift+ArrowLeft", (ni, 5..6, Some(4..6))),
        ("Shift+Home", (ni, 0..6, Some(4..6))),
        ("Control+a", (ni, 6..6, Some(4..6))),
        ("Backspace", ("one n three", 5..5, None)),
    ];
    for (chord, left) in rows {
        let then = match left.2 {
            Some(_) => "one HA three",
            None => "one nHA three",
        };
        let press = |scene: &mut Scene| scene.t.press_keys(&[chord]);
        check(chord, press, &left, then, BEFORE);
    }
}

/// A selection made with the mouse commits what was composed first, and the next word goes in its
/// place.
///
/// Red-check: place the caret with the composition under way.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -commit.run(calls);
/// ```
pub(crate) fn a_selection_made_with_the_mouse_commits_a_composition() {
    let word = |scene: &mut Scene| {
        let mouse = HeldPointer::mouse();
        let at = scene.before(1);
        for _ in 0..2 {
            mouse.press(&mut scene.t, at);
            mouse.release(&mut scene.t);
            scene.t.pump_for(Duration::from_millis(60));
        }
    };
    let left = ("one ni three", 0..3, None);
    check("a double click", word, &left, "HA ni three", BEFORE);

    let drag = |scene: &mut Scene| {
        let mouse = HeldPointer::mouse();
        let (from, to) = (scene.before(1), scene.before(9));
        mouse.press(&mut scene.t, from);
        mouse.move_to(&mut scene.t, to);
        mouse.release(&mut scene.t);
    };
    let left = ("one ni three", 1..9, None);
    check("a drag", drag, &left, "oHAree", BEFORE);
}

/// A text the application puts in the field ends the composition, and the next word goes in after
/// it. The text and the value the field has already, and a selection, leave the composition.
pub(crate) fn a_text_the_application_sets_ends_a_composition() {
    let ni = "one ni three";
    let still = Some(4..6);
    type Act = fn(&mut Scene);
    let rows: [(&str, Act, Left, &str, &str); 6] = [
        (
            "another text",
            |scene| scene.controller.set_text("other"),
            ("other", 5..5, None),
            "otherHA",
            "other",
        ),
        (
            "no text",
            |scene| scene.controller.clear(),
            ("", 0..0, None),
            "HA",
            "",
        ),
        (
            "text at the caret",
            |scene| scene.controller.insert_str("X"),
            ("one niX three", 7..7, None),
            "one niXHA three",
            BEFORE,
        ),
        (
            "the same text",
            |scene| scene.controller.set_text(scene.controller.text()),
            (ni, 6..6, still.clone()),
            "one HA three",
            BEFORE,
        ),
        (
            "the same value",
            |scene| scene.controller.set_value(scene.controller.value()),
            (ni, 6..6, still.clone()),
            "one HA three",
            BEFORE,
        ),
        (
            "a selection",
            |scene| scene.controller.set_selection(0, 3),
            (ni, 0..3, still),
            "one HA three",
            BEFORE,
        ),
    ];
    for (name, act, left, then, first) in rows {
        let act = |scene: &mut Scene| {
            act(scene);
            scene.settle();
        };
        check(name, act, &left, then, first);
    }
}

/// The focus that leaves commits what was composed, once, and one undo brings back what was
/// selected before it.
pub(crate) fn the_focus_that_leaves_commits_a_composition_as_one_step() {
    let mut scene = composing();
    let heard = scene.changed.get();
    scene.focus.unfocus();
    scene.settle();
    assert_eq!(scene.controller.text(), "one ni three");
    assert!(!scene.controller.is_composing());
    assert_eq!(scene.changed.get(), heard + 1, "the owner hears of it once");
    let _ = scene.focus.request_focus();
    scene.settle();
    scene.t.press_keys(&["Control+z"]);
    assert_eq!(scene.controller.text(), BEFORE);
    assert_eq!(scene.controller.selection(), 4..7);
    scene.t.finish();

    let leave = |scene: &mut Scene| {
        scene.focus.unfocus();
        scene.settle();
        let _ = scene.focus.request_focus();
        scene.settle();
    };
    let left = ("one ni three", 6..6, None);
    check("the focus back", leave, &left, "one niHA three", BEFORE);
}
