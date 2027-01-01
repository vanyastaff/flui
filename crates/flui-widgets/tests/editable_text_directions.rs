//! The arrows along a line in a field whose text turns, or reads against the application around it.

use flui_foundation::TextDirection::{self, Ltr, Rtl};
use flui_platform::TargetPlatform::{self, Linux, MacOS};
use flui_protocol::wire::Role;
use flui_testing::scenario::{TypeMode, find};
use flui_view::ViewExt;
use flui_widgets::{Directionality, FieldLines};

use crate::editable_text_lines::Scene;

/// `abc `, three Hebrew letters, ` def`.
const MIXED: &str = "abc \u{5D0}\u{5D1}\u{5D2} def";

/// A focused field of `text` on `platform`, in an application that reads in `direction`.
fn field(platform: TargetPlatform, direction: TextDirection, text: &str) -> Scene {
    let scene = Scene::with(
        text,
        Some(platform),
        |field| field.lines(FieldLines::ONE),
        |field| Directionality::new(direction, field).boxed(),
    );
    scene.focused()
}

/// The x of the caret in the field.
fn caret_x(scene: &mut Scene) -> f64 {
    scene.read(|editable| editable.caret_offset().dx)
}

/// Each x the caret stands at as `key` is pressed until it goes no further.
fn walk(scene: &mut Scene, key: &str) -> Vec<f64> {
    let mut places = vec![caret_x(scene)];
    loop {
        scene.t.press_keys(&[key]);
        let x = caret_x(scene);
        if places.last() == Some(&x) {
            return places;
        }
        assert!(
            places.len() < 50,
            "{key} goes on without an end: {places:?}"
        );
        places.push(x);
    }
}

/// Left and Right move the caret to the side they name over text of either direction: from one
/// end of the line to the other a step for each character, and back by the same places. With the
/// word modifier each step goes that way too, and both reach the ends.
///
/// Red-check: step by offset.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -if !extend
/// +if false
/// ```
#[test]
pub(crate) fn an_arrow_moves_the_caret_to_its_side_of_the_screen() {
    for direction in [Ltr, Rtl] {
        let mut scene = field(Linux, direction, MIXED);
        let left = walk(&mut scene, "ArrowLeft");
        let start = *left.last().expect("one place at least");
        let right = walk(&mut scene, "ArrowRight");
        assert_eq!(right.len(), MIXED.chars().count() + 1, "{right:?}");
        assert!(right.is_sorted_by(|a, b| a < b), "{direction:?}: {right:?}");
        let mut back = walk(&mut scene, "ArrowLeft");
        back.reverse();
        assert_eq!(back, right, "{direction:?}");

        let words = walk(&mut scene, "Control+ArrowRight");
        assert!(words.is_sorted_by(|a, b| a < b), "{direction:?}: {words:?}");
        assert!(words.len() < right.len(), "a word is a longer step");
        assert_eq!(words.last(), right.last(), "{direction:?}");
        let words = walk(&mut scene, "Control+ArrowLeft");
        assert!(words.is_sorted_by(|a, b| a > b), "{direction:?}: {words:?}");
        assert_eq!(words.last(), Some(&start), "{direction:?}");
        assert_eq!(scene.changed.get(), 0, "a motion is no edit");
        scene.t.finish();
    }
}

/// An arrow without Shift leaves a selection at the end painted on its side, though the text of
/// the selection runs against the line.
///
/// Red-check: leave it at the end on that side of the paragraph.
/// ```diff
/// src/text/editable_text/line_keys.rs
/// -painted.unwrap_or(TextPosition::downstream(end))
/// +painted.filter(|_| false).unwrap_or(TextPosition::downstream(end))
/// ```
#[test]
pub(crate) fn an_arrow_leaves_a_selection_at_its_painted_side() {
    // The last two Hebrew letters: painted on the left of the first, with ` def` after it.
    let selected = 6..10;
    let mut scene = field(Linux, Ltr, MIXED);
    let x_at = |scene: &mut Scene, offset: usize| {
        scene.controller.set_caret_byte_offset(offset);
        scene.t.pump();
        caret_x(scene)
    };
    let (right_end, abc) = (x_at(&mut scene, 6), x_at(&mut scene, 3));
    scene.controller.set_selection(selected.start, selected.end);
    scene.t.pump();
    scene.t.press_keys(&["ArrowRight"]);
    assert!(scene.controller.selection().is_empty());
    assert_eq!(caret_x(&mut scene), right_end);

    scene.controller.set_selection(selected.start, selected.end);
    scene.t.pump();
    scene.t.press_keys(&["ArrowLeft"]);
    assert!(scene.controller.selection().is_empty());
    let left_end = caret_x(&mut scene);
    assert!(
        abc < left_end && left_end < right_end,
        "{left_end} is on the left of the letters, between {abc} and {right_end}"
    );
    scene.t.finish();
}

/// Text that reads one way is moved through and selected its own way in an application of the
/// other direction: the keys that extend a selection and go to the end of the line follow the
/// paragraph's words. In a paragraph that turns they go by the application.
///
/// Red-check: go by the application in every paragraph.
/// ```diff
/// src/text/editable_text/key_handler.rs
/// -.then(|| self.line_keys.reading_direction(controller, extend))
/// +.then(|| None)
/// ```
#[test]
pub(crate) fn a_paragraph_reads_its_own_way_in_an_application_of_the_other() {
    for (platform, direction, text, key, (anchor, caret), selected) in [
        (Linux, Rtl, "one two", "Shift+ArrowLeft", (7, 7), 6..7),
        (
            Linux,
            Rtl,
            "one two",
            "Control+Shift+ArrowLeft",
            (7, 7),
            4..7,
        ),
        (Linux, Rtl, "one two", "Shift+ArrowRight", (7, 6), 7..7),
        (MacOS, Rtl, "one two", "Meta+ArrowLeft", (5, 5), 0..0),
        (MacOS, Rtl, "one two", "Meta+Shift+ArrowRight", (5, 5), 5..7),
        (
            Linux,
            Ltr,
            "\u{5D0}\u{5D1}\u{5D2}",
            "Shift+ArrowLeft",
            (0, 0),
            0..2,
        ),
        (Linux, Ltr, MIXED, "Shift+ArrowRight", (4, 4), 4..6),
        (Linux, Rtl, MIXED, "Shift+ArrowLeft", (4, 4), 4..6),
    ] {
        let mut scene = field(platform, direction, text);
        scene.controller.set_selection(anchor, caret);
        scene.t.pump();
        scene.t.press_keys(&[key]);
        assert_eq!(
            scene.controller.selection(),
            selected,
            "{key} from {anchor}..{caret} of {text:?} in a {direction:?} application"
        );
        scene.t.finish();
    }
}

/// The keys follow the paragraph of the anchor while a selection crosses one of the other
/// direction. An arrow leaves a selection over several lines at its end in the text, and a word
/// key goes on from the caret, or on macOS from the end of the selection painted on that side.
///
/// Red-check: follow the paragraph of the caret.
/// ```diff
/// src/text/editable_text/line_keys.rs
/// -let at = if !extend || selection.is_empty() {
/// +let at = if true {
/// ```
/// Red-check: go on from the caret on macOS too.
/// ```diff
/// src/text/editable_text/line_keys.rs
/// -let leaves = !selection.is_empty() && (apple || !by_word);
/// +let leaves = !selection.is_empty() && !by_word;
/// ```
#[test]
pub(crate) fn an_arrow_and_a_selection_over_turning_text() {
    let lines = "one\n\u{5D0}\u{5D1}\u{5D2}";
    for (platform, text, key, (anchor, caret), selected) in [
        (Linux, lines, "Shift+ArrowRight", (2, 6), 2..8),
        (Linux, lines, "Shift+ArrowLeft", (6, 2), 3..6),
        (Linux, "one two\nthree", "ArrowRight", (2, 10), 10..10),
        (Linux, "one two\nthree", "ArrowLeft", (2, 10), 2..2),
        (Linux, MIXED, "Control+ArrowRight", (6, 10), 11..11),
        (MacOS, MIXED, "Alt+ArrowRight", (6, 10), 4..4),
    ] {
        let mut scene = Scene::on(platform, text, FieldLines::many(..)).focused();
        scene.controller.set_selection(anchor, caret);
        scene.t.pump();
        scene.t.press_keys(&[key]);
        assert_eq!(
            scene.controller.selection(),
            selected,
            "{key} from {anchor}..{caret} of {text:?} on {platform:?}"
        );
        scene.t.finish();
    }
}

/// The caret after an edit stands beside the text it wrote, and before the break that ends its line,
/// which is painted at the other end of that text: after English at the start of a right-to-left
/// field it stands at the right of the English.
///
/// Red-check: leave the caret at the text after what was written.
/// ```diff
/// src/text/controller.rs
/// -let is_after = wrote || text[offset..].starts_with(is_line_break);
/// +let is_after = text[offset..].starts_with(is_line_break);
/// ```
/// Red-check: leave the caret of a deletion at the break after it.
/// ```diff
/// src/text/controller.rs
/// -let is_after = wrote || text[offset..].starts_with(is_line_break);
/// +let is_after = wrote;
/// ```
/// Red-check: leave the caret before an opened line at the break.
/// ```diff
/// src/text/controller.rs
/// -guard.selection = Selection::after_edit(guard.text.as_str(), caret, false);
/// +guard.selection = Selection::collapsed(caret);
/// ```
#[test]
pub(crate) fn an_edit_leaves_the_caret_beside_the_text_before_it() {
    let (line, lines) = ("\u{5D0}\u{5D1}", "\n\u{5D0}\u{5D1}");
    type Edit = fn(&mut Scene);
    let edits: [(&str, &str, Edit); 5] = [
        ("inserted", line, |scene| scene.controller.insert_str("abc")),
        ("committed", line, |scene| {
            let field = find::role(Role::TextInput);
            scene.t.type_text_with(&field, "abc", TypeMode::Insert);
        }),
        ("deleted back", lines, |scene| {
            scene.controller.insert_str("abcd");
            scene.controller.backspace();
        }),
        ("deleted on", lines, |scene| {
            scene.controller.insert_str("abcd");
            scene.controller.set_caret_byte_offset(3);
            scene.controller.delete_forward();
        }),
        ("opened", line, |scene| {
            scene.controller.insert_str("abc");
            scene.t.press_keys(&["Control+o"]);
        }),
    ];
    for (what, after, edit) in edits {
        let mut scene = Scene::with(
            after,
            Some(MacOS),
            |field| field.lines(FieldLines::many(..)),
            |field| Directionality::new(Rtl, field).boxed(),
        )
        .focused()
        .caret_at(0);
        edit(&mut scene);
        scene.t.pump();
        let text = scene.controller.text();
        assert!(text.starts_with("abc") && text.ends_with(line), "{what}");
        assert_eq!(
            text.contains('\n'),
            what != "inserted" && what != "committed"
        );
        assert_eq!(scene.controller.selection(), 3..3, "{what}");
        let left_there = caret_x(&mut scene);
        // Between `b` and `c`.
        scene.controller.set_caret_byte_offset(2);
        scene.t.pump();
        let inside = caret_x(&mut scene);
        assert!(left_there > inside, "{what}: {left_there}, {inside}");
        scene.t.finish();
    }
}

/// A deletion that leaves the caret at the start of a line that wraps leaves it on that line, so a
/// second Cmd+Backspace takes nothing of the line before.
///
/// Red-check: put the caret of a deletion beside the text before it.
/// ```diff
/// src/text/controller.rs
/// -let is_after = wrote || text[offset..].starts_with(is_line_break);
/// +let is_after = true;
/// ```
#[test]
pub(crate) fn a_deletion_at_the_start_of_a_line_keeps_the_caret_on_it() {
    let text = "wonderful ".repeat(15);
    type Deletion = fn(&mut Scene, usize);
    let deletions: [(&str, Deletion); 4] = [
        ("Delete", |scene, wrap| {
            scene.controller.set_caret_byte_offset(wrap);
            scene.controller.delete_forward();
        }),
        ("Backspace", |scene, wrap| {
            scene.controller.set_caret_byte_offset(wrap + 1);
            scene.controller.backspace();
        }),
        ("a selection", |scene, wrap| {
            scene.controller.set_selection(wrap, wrap + 1);
            scene.controller.backspace();
        }),
        ("Cmd+Backspace", |scene, wrap| {
            scene.controller.set_caret_byte_offset(wrap + 1);
            scene.t.pump();
            scene.t.press_keys(&["Meta+Backspace"]);
            scene.t.press_keys(&["Meta+Backspace"]);
        }),
    ];
    for (what, delete) in deletions {
        let mut scene = Scene::on(MacOS, &text, FieldLines::many(..)).focused();
        let top = |scene: &mut Scene, offset| {
            scene.controller.set_caret_byte_offset(offset);
            scene.t.pump();
            scene.read(|editable| editable.caret_offset().dy)
        };
        let first = top(&mut scene, 0);
        let wrap = (0..text.len()).find(|&offset| top(&mut scene, offset) > first);
        let wrap = wrap.expect("the text wraps");
        let second = top(&mut scene, wrap);
        delete(&mut scene, wrap);
        scene.t.pump();
        assert_eq!(scene.controller.text().len(), text.len() - 1, "{what}");
        let after = scene.read(|editable| editable.caret_offset().dy);
        let caret = scene.controller.selection();
        assert_eq!((caret, after), (wrap..wrap, second), "{what}");
        scene.t.finish();
    }
}
