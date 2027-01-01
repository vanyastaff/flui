//! What a run of clicks and a Shift+click select in an `EditableText`, and how a drag goes on
//! from there, on each platform.

use std::cell::OnceCell;
use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use flui_platform::TargetPlatform;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::scenario::HeldPointer;
use flui_testing::scenario::gesture::{Gesture, Keys, Pointer};
use flui_view::ViewExt;
use flui_widgets::{
    Column, FieldLines, ScrollController, ScrollView, SingleChildScrollView, SizedBox,
    TextEditingController,
};

use crate::editable_text_lines::Scene;

/// Between two clicks of one run.
const BETWEEN: Duration = Duration::from_millis(60);

/// Clicks before the character at `offset`, and leaves the button down.
fn press(scene: &mut Scene, mouse: &HeldPointer, offset: usize) {
    let at = scene.before(offset);
    mouse.press(&mut scene.t, at);
}

/// Goes on with the run: lets the button go and clicks there again.
fn press_again(scene: &mut Scene, mouse: &HeldPointer, offset: usize) {
    mouse.release(&mut scene.t);
    scene.t.pump_for(BETWEEN);
    press(scene, mouse, offset);
}

/// The third click selects a paragraph with its break, or on Linux the line as it is wrapped,
/// and the ones after it go on as the platform's own fields do.
///
/// Red-check: count no click past the second.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -.map_or(1, |run| run.count + 1);
/// +.map_or(1, |_| 1);
/// ```
#[test]
pub(crate) fn a_third_click_selects_a_paragraph_or_a_line() {
    let text = "one two three four five six seven\neight nine";
    let paragraph = 0..34;
    let word = 4..7;
    let caret = 5..5;
    for (platform, after) in [
        (
            TargetPlatform::MacOS,
            [&paragraph, &paragraph, &paragraph, &paragraph],
        ),
        (
            TargetPlatform::iOS,
            [&paragraph, &paragraph, &paragraph, &paragraph],
        ),
        (
            TargetPlatform::Windows,
            [&paragraph, &word, &paragraph, &word],
        ),
        (
            TargetPlatform::Android,
            [&paragraph, &caret, &word, &paragraph],
        ),
    ] {
        let mut scene = Scene::on(platform, text, FieldLines::many(..));
        let mouse = HeldPointer::mouse();
        press(&mut scene, &mouse, 5);
        assert_eq!(scene.controller.selection(), caret, "{platform:?}");
        press_again(&mut scene, &mouse, 5);
        assert_eq!(scene.controller.selection(), word, "{platform:?}");
        for (selected, nth) in after.into_iter().zip(3..) {
            press_again(&mut scene, &mouse, 5);
            assert_eq!(
                &scene.controller.selection(),
                selected,
                "click {nth} on {platform:?}"
            );
        }
        mouse.release(&mut scene.t);
        scene.t.finish();
    }

    let mut scene = Scene::on(TargetPlatform::Linux, text, FieldLines::many(..));
    let first = scene.before(0).y;
    let wraps = (0..text.len())
        .find(|&at| scene.before(at).y > first + 1.0)
        .expect("the text wraps");
    assert!(wraps < 34, "the first paragraph takes two lines");
    let mouse = HeldPointer::mouse();
    press(&mut scene, &mouse, 5);
    press_again(&mut scene, &mouse, 5);
    press_again(&mut scene, &mouse, 5);
    assert_eq!(scene.controller.selection(), 0..wraps);
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// In a field of one line the third click selects all of it, in one that hides its text too.
#[test]
pub(crate) fn a_third_click_in_a_field_of_one_line_selects_all_of_it() {
    for platform in [TargetPlatform::Linux, TargetPlatform::MacOS] {
        for hidden in [false, true] {
            let mut scene = Scene::with(
                "one two",
                Some(platform),
                |field| field.obscure_text(hidden),
                ViewExt::boxed,
            );
            let mouse = HeldPointer::mouse();
            press(&mut scene, &mouse, 5);
            press_again(&mut scene, &mouse, 5);
            press_again(&mut scene, &mouse, 5);
            assert_eq!(scene.controller.selection(), 0..7, "{platform:?} {hidden}");
            mouse.release(&mut scene.t);
            scene.t.finish();
        }
    }
}

/// A click later than the double-click interval, or away from the last, begins a run again.
#[test]
pub(crate) fn a_late_or_a_distant_click_begins_a_run_again() {
    let text = "one two three four six";
    for (pause, at) in [(Duration::from_secs(2), 1), (BETWEEN, 21)] {
        let mut scene = Scene::on(TargetPlatform::Windows, text, FieldLines::ONE);
        let mouse = HeldPointer::mouse();
        press(&mut scene, &mouse, 1);
        press_again(&mut scene, &mouse, 1);
        mouse.release(&mut scene.t);
        scene.t.pump_for(pause);
        press(&mut scene, &mouse, at);
        assert_eq!(scene.controller.selection(), at..at, "after {pause:?}");
        mouse.release(&mut scene.t);
        scene.t.finish();
    }
}

/// Drags on from a run of `clicks` at `from` through `to`: what is selected at each, and the
/// caret.
fn dragged(clicks: usize, from: usize, to: &[usize]) -> Vec<(Range<usize>, usize)> {
    let mut scene = Scene::on(
        TargetPlatform::Windows,
        "one two three\nfour\nfive six",
        FieldLines::many(..),
    );
    let mouse = HeldPointer::mouse();
    press(&mut scene, &mouse, from);
    for _ in 1..clicks {
        press_again(&mut scene, &mouse, from);
    }
    let selected = to
        .iter()
        .map(|&to| {
            let at = scene.before(to);
            mouse.move_to(&mut scene.t, at);
            (
                scene.controller.selection(),
                scene.controller.caret_byte_offset(),
            )
        })
        .collect();
    mouse.release(&mut scene.t);
    scene.t.finish();
    selected
}

/// A drag after two clicks selects word by word and after three paragraph by paragraph, and
/// what the clicks selected stays selected whichever way the drag goes.
///
/// Red-check: let the drag go on by character.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -let Some((range, end)) = self.select_unit(drag.unit, position) else {
/// +let Some((range, end)) = self.select_unit(PressUnit::Character, position) else {
/// ```
#[test]
pub(crate) fn a_drag_goes_on_by_what_the_clicks_selected() {
    assert_eq!(
        dragged(2, 5, &[6, 10, 2, 5]),
        [(4..7, 7), (4..13, 13), (0..7, 0), (4..7, 7)]
    );
    assert_eq!(
        dragged(3, 15, &[16, 21, 2]),
        [(14..19, 19), (14..27, 27), (0..19, 0)]
    );
}

/// Clicks before the character at `offset` with Shift held.
fn shift_click(scene: &mut Scene, offset: usize) {
    let at = scene.before(offset);
    let hold = Duration::from_millis(50);
    let click = Gesture::new()
        .keys(Keys::new().down("Shift").hold(hold * 3).up("Shift"))
        .pointer(Pointer::mouse(at).hold(hold).down().hold(hold).up())
        .build();
    scene.t.perform(&click);
    scene.t.pump();
}

/// A click with Shift selects from where the selection began. On Apple platforms it goes on
/// from the end farther from the click, so the selection keeps what it had on that side, and
/// from the start of the text in a field that had no focus.
///
/// Red-check: leave the click to place the caret.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -let extends = press.modifiers.contains(Modifiers::SHIFT);
/// +let extends = false;
/// ```
#[test]
pub(crate) fn a_click_with_shift_extends_the_selection() {
    let text = "one two three four";
    for platform in [
        TargetPlatform::Linux,
        TargetPlatform::Windows,
        TargetPlatform::MacOS,
    ] {
        let apple = platform == TargetPlatform::MacOS;
        for ((anchor, caret), at, selected) in [
            ((5, 5), 9, 5..9),
            ((5, 5), 2, 2..5),
            ((4, 8), 12, 4..12),
            ((4, 8), 1, if apple { 1..8 } else { 1..4 }),
            ((8, 4), 12, if apple { 4..12 } else { 8..12 }),
        ] {
            let mut scene = Scene::on(platform, text, FieldLines::ONE).focused();
            scene.controller.set_selection(anchor, caret);
            scene.t.pump();
            shift_click(&mut scene, at);
            assert_eq!(
                (
                    scene.controller.selection(),
                    scene.controller.caret_byte_offset()
                ),
                (selected, at),
                "from {anchor}..{caret} on {platform:?}"
            );
            scene.t.finish();
        }
    }

    let mut scene = Scene::on(TargetPlatform::MacOS, text, FieldLines::ONE).caret_at(6);
    shift_click(&mut scene, 9);
    assert_eq!(scene.controller.selection(), 0..9, "no focus before it");
    scene.t.finish();
}

/// In a field of one line the third click selects past a break its text holds, as one that
/// hides its text shows where none is.
///
/// Red-check: end it at the break.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -PressUnit::Paragraph if !self.scrolls => {
/// +PressUnit::Paragraph if false => {
/// ```
#[test]
pub(crate) fn a_break_does_not_end_what_a_third_click_selects_in_one_line() {
    for hidden in [false, true] {
        let mut scene = Scene::with(
            "one\ntwo",
            Some(TargetPlatform::MacOS),
            |field| field.obscure_text(hidden),
            ViewExt::boxed,
        );
        let mouse = HeldPointer::mouse();
        press(&mut scene, &mouse, 1);
        press_again(&mut scene, &mouse, 1);
        press_again(&mut scene, &mouse, 1);
        assert_eq!(scene.controller.selection(), 0..7, "hidden: {hidden}");
        mouse.release(&mut scene.t);
        scene.t.finish();
    }
}

/// A click with Shift soon after a click extends the selection; it is no double click.
///
/// Red-check: let the double tap take the click with Shift.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if run.is_some_and(|run| run.count > 1 || run.extends) {
/// +if run.is_some_and(|run| run.count > 1) {
/// ```
#[test]
pub(crate) fn a_click_with_shift_after_a_click_is_no_double_click() {
    let mut scene = Scene::on(
        TargetPlatform::Windows,
        "one two three four",
        FieldLines::ONE,
    );
    let mouse = HeldPointer::mouse();
    press(&mut scene, &mouse, 5);
    mouse.release(&mut scene.t);
    scene.t.pump_for(BETWEEN);
    shift_click(&mut scene, 9);
    assert_eq!(scene.controller.selection(), 5..9);
    scene.t.finish();
}

/// The third click on the last line a field shows selects its paragraph and leaves the text
/// where it is, so the mouse stays over what was clicked and moving it a little selects no more.
///
/// Red-check: scroll to the caret, which stands on the next line.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if stays && ctrl.caret_byte_offset() == to.offset {
/// +if false {
/// ```
#[test]
pub(crate) fn a_third_click_on_the_last_line_shown_scrolls_nothing() {
    let mut scene = Scene::on(
        TargetPlatform::Windows,
        "a\nb\nc\nd\ne\nf",
        FieldLines::many(3..=3),
    );
    let mouse = HeldPointer::mouse();
    let top = scene.before(0);
    press(&mut scene, &mouse, 4);
    press_again(&mut scene, &mouse, 4);
    press_again(&mut scene, &mouse, 4);
    let at = scene.before(4);
    for nudge in 1..4 {
        mouse.move_to(
            &mut scene.t,
            LogicalPoint::new(at.x + f64::from(nudge), at.y),
        );
        scene.settle();
        assert_eq!(scene.controller.selection(), 4..6, "moved by {nudge}");
        assert_eq!(scene.before(0), top, "moved by {nudge}");
    }
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// The third click ends a composition, and an application that then puts a shorter text in place
/// of what was typed has it selected: the point was found in the longer one.
///
/// Red-check: take the point's place in the old text for one in the new.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -let offset = text.floor_char_boundary(at.offset);
/// +let offset = at.offset;
/// ```
#[test]
pub(crate) fn a_third_click_selects_in_a_text_its_commit_cut_short() {
    let controller = Rc::new(OnceCell::<TextEditingController>::new());
    let shortened = Rc::clone(&controller);
    let mut scene = Scene::with(
        "one two\nthree",
        Some(TargetPlatform::Windows),
        |field| {
            field
                .lines(FieldLines::many(..))
                .on_changed(move |_ctx, text| {
                    // The composition replaces a selected word, which is a change already.
                    if text.ends_with('!') {
                        let controller = shortened.get().expect("the field is mounted");
                        controller.set_text("é");
                    }
                })
        },
        ViewExt::boxed,
    );
    assert!(controller.set(scene.controller.clone()).is_ok());
    let mouse = HeldPointer::mouse();
    press(&mut scene, &mouse, 12);
    press_again(&mut scene, &mouse, 12);
    let at = scene.before(12);
    mouse.release(&mut scene.t);
    scene.t.compose("three!", Some(6));
    assert_eq!(scene.controller.text(), "one two\nthree!");
    assert!(scene.controller.is_composing());
    mouse.press(&mut scene.t, at);
    assert_eq!(scene.controller.text(), "é");
    assert_eq!(scene.controller.selection(), 0..2);
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// A finger that slides away after a double tap ends the run: the next tap places the caret.
///
/// Red-check: count on whatever the finger did.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -&& contact == Some(run.pointer.id)
/// +&& contact.is_none()
/// ```
#[test]
pub(crate) fn a_finger_that_slides_ends_the_run() {
    let mut scene = Scene::on(
        TargetPlatform::Android,
        "one two three four",
        FieldLines::ONE,
    );
    let finger = HeldPointer::touch();
    press(&mut scene, &finger, 5);
    press_again(&mut scene, &finger, 5);
    assert_eq!(scene.controller.selection(), 4..7);
    let away = scene.before(16);
    finger.move_to(&mut scene.t, away);
    press_again(&mut scene, &finger, 5);
    assert_eq!(scene.controller.selection(), 5..5);
    finger.release(&mut scene.t);
    scene.t.finish();
}

/// A drag by paragraph past the bottom of the field scrolls it, from a paragraph on the last
/// line it shows too.
#[test]
pub(crate) fn a_drag_by_paragraph_past_the_edge_scrolls() {
    let mut scene = Scene::on(
        TargetPlatform::Windows,
        "a\nb\nc\nd\ne\nf",
        FieldLines::many(3..=3),
    );
    let mouse = HeldPointer::mouse();
    let (top, line) = (scene.before(0).y, scene.before(2).y - scene.before(0).y);
    press(&mut scene, &mouse, 4);
    press_again(&mut scene, &mouse, 4);
    press_again(&mut scene, &mouse, 4);
    let at = scene.before(4);
    for below in 1..4 {
        let to = LogicalPoint::new(at.x + f64::from(below), at.y + line);
        mouse.move_to(&mut scene.t, to);
        scene.settle();
    }
    assert_eq!(scene.controller.selection(), 4..11);
    assert!(scene.before(0).y < top - line, "the text went up");
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// A press the platform takes away ends the run: the next click places the caret.
///
/// Red-check: count on after it.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -.is_some_and(|run| contact == Some(run.pointer.id))
/// +.is_some_and(|_| contact.is_none())
/// ```
#[test]
pub(crate) fn a_press_taken_away_ends_the_run() {
    let mut scene = Scene::on(
        TargetPlatform::Windows,
        "one two three four",
        FieldLines::ONE,
    );
    let mouse = HeldPointer::mouse();
    press(&mut scene, &mouse, 5);
    press_again(&mut scene, &mouse, 5);
    mouse.cancel(&mut scene.t);
    scene.t.pump_for(BETWEEN);
    press(&mut scene, &mouse, 5);
    assert_eq!(scene.controller.selection(), 5..5);
    mouse.release(&mut scene.t);
    scene.t.finish();
}

/// A finger that drags on from a double tap selects by word both ways and keeps the word it
/// began in, in a field that scrolls its text too. One that only shifts within a tap's reach
/// selects nothing more.
///
/// Red-check: end the contact's drag at the double tap.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -drag_anchor.set(drag.map(|drag| SelectionDrag {
/// +drag_anchor.set(drag.filter(|drag| !drag.touch).map(|drag| SelectionDrag {
/// ```
/// Red-check: let any move select.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if kind.is_some_and(|kind| self.left_tap(kind, from, position)) {
/// +if kind.is_some_and(|kind| self.left_tap(kind, from, position) || from != position) {
/// ```
#[test]
pub(crate) fn a_finger_drags_by_word_after_a_double_tap() {
    for lines in [FieldLines::ONE, FieldLines::many(..)] {
        let mut scene = Scene::on(TargetPlatform::Android, "one two three four", lines);
        let finger = HeldPointer::touch();

        press(&mut scene, &finger, 6);
        press_again(&mut scene, &finger, 6);
        assert_eq!(scene.controller.selection(), 4..7);
        let down = scene.before(6);
        finger.move_to(&mut scene.t, LogicalPoint::new(down.x + 12.0, down.y));
        assert_eq!(scene.controller.selection(), 4..7, "within a tap's reach");
        for (to, selected, caret) in [(15, 4..18, 18), (10, 4..13, 13), (1, 0..7, 0)] {
            let at = scene.before(to);
            finger.move_to(&mut scene.t, at);
            assert_eq!(scene.controller.selection(), selected, "at {to}");
            assert_eq!(scene.controller.caret_byte_offset(), caret, "at {to}");
        }
        finger.release(&mut scene.t);
        assert_eq!(scene.controller.selection(), 0..7, "the release keeps it");
        scene.t.finish();
    }
}

/// The drag of a double tap is the field's in a page that scrolls, while a finger that only
/// drags over the field scrolls the page.
#[test]
pub(crate) fn a_double_taps_drag_takes_nothing_else_from_the_page_that_scrolls() {
    let page = ScrollController::new();
    let mut scene = Scene::with(
        "one two\nthree four\nfive six\nseven\neight\nnine",
        Some(TargetPlatform::Android),
        |field| field.lines(FieldLines::many(..)),
        |field| {
            let rows = Column::new((field, SizedBox::height(600.0)));
            SizedBox::height(200.0)
                .child(
                    SingleChildScrollView::new()
                        .controller(page.clone())
                        .child(rows),
                )
                .boxed()
        },
    );
    let finger = HeldPointer::touch();
    press(&mut scene, &finger, 5);
    press_again(&mut scene, &finger, 5);
    for to in [9, 20, 36] {
        let at = scene.before(to);
        finger.move_to(&mut scene.t, at);
    }
    assert_eq!(scene.controller.selection(), 4..39);
    for to in [20, 9] {
        let at = scene.before(to);
        finger.move_to(&mut scene.t, at);
    }
    assert_eq!(scene.controller.selection(), 4..13);
    finger.release(&mut scene.t);
    scene.settle();
    assert_eq!(page.pixels(), 0.0, "the page stays");

    scene.t.pump_for(Duration::from_secs(1));
    press(&mut scene, &finger, 36);
    for to in [20, 5] {
        let at = scene.before(to);
        finger.move_to(&mut scene.t, at);
    }
    finger.release(&mut scene.t);
    assert!(page.pixels() > 20.0, "the page scrolls: {}", page.pixels());
    assert_eq!(scene.controller.selection(), 4..13);
    scene.t.finish();
}

/// A second finger that taps twice while the first one drags by word takes nothing from it.
///
/// Red-check: take any double tap for the field's contact.
/// ```diff
/// src/text/editable_text/pointer.rs
/// -if !own {
/// +if !own && run.is_some() {
/// ```
#[test]
pub(crate) fn a_second_fingers_double_tap_leaves_the_first_ones_drag() {
    let mut scene = Scene::on(
        TargetPlatform::Android,
        "one two three four",
        FieldLines::ONE,
    );
    let first = HeldPointer::touch();
    press(&mut scene, &first, 1);
    press_again(&mut scene, &first, 1);
    let at = scene.before(5);
    first.move_to(&mut scene.t, at);
    assert_eq!(scene.controller.selection(), 0..7);
    let second = HeldPointer::named("second", PointerDevice::Touch);
    press(&mut scene, &second, 16);
    press_again(&mut scene, &second, 16);
    second.release(&mut scene.t);
    let at = scene.before(10);
    first.move_to(&mut scene.t, at);
    assert_eq!(scene.controller.selection(), 0..13);
    first.release(&mut scene.t);
    scene.t.finish();
}
