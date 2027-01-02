//! A person goes through the trace of a driver session: what each step was, what the window showed
//! before and after it, and what it changed.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use flui::geometry::Rect;
use flui::painting::DrawOp;
use flui::painting::paint::PaintStyle;
use flui::testing::gesture::{Gesture, Pointer, Wheel, tap_at};
use flui::testing::matcher::{disabled, exists, gone, value_contains};
use flui::testing::{Find, TestWindow, Tester, WindowSpec, find};
use flui::testing::{LogicalPoint, LogicalRect, Role};
use flui_driver::protocol::wait::{Condition, WaitEnd};
use flui_driver::trace::TraceOptions;
use flui_driver::{GestureOptions, Locator, StateFilter, TapParams, TextMatch, Window, method};
use flui_inspector::{Player, Recording};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::app::{DONE, LookedInto};
use crate::window::{eventually, filled, fills, line, tap_and_press};

/// A trace of the app of a test, in a directory that goes with it.
struct TraceFixture {
    root: TempDir,
}

impl TraceFixture {
    /// What `session` did to an app that shows `count`, with what `options` has a trace keep.
    fn of(
        count: u32,
        options: impl FnOnce(TraceOptions) -> TraceOptions,
        session: impl FnOnce(&mut Window<'_>),
    ) -> Self {
        let root = TempDir::new().expect("a temporary directory");
        let trace_fixture = Self { root };
        let (mut app, _) = LookedInto::inspected();
        app.count_to(count);
        let dir = trace_fixture.dir();
        app.driven(&dir, options(TraceOptions::new(&dir)), |driver| {
            session(&mut driver.main_window().expect("a window"));
        });
        app.quit();
        trace_fixture
    }

    /// Three steps with all that a trace keeps of the window: a tap that counted, a wait for what
    /// came of it, and a tap on what is not there.
    fn whole() -> Self {
        Self::of(
            1,
            |options| options.keep_text(true).keep_captures(true),
            count_on,
        )
    }

    /// A trace whose `answers` to `window.list` were written by hand, the first one to step 1.
    fn written(answers: impl IntoIterator<Item = Value>) -> Self {
        let trace_fixture = Self::of(1, |options| options, |_window| {});
        trace_fixture.rewrite(|rows| {
            let header = rows.lines().next().expect("a header");
            let mut text = format!("{header}\n");
            for (seq, mut answer) in (1..).zip(answers) {
                let command =
                    json!({ "seq": seq, "t_ms": seq, "method": "window.list", "params": {} });
                answer["seq"] = json!(seq);
                answer["t_ms"] = json!(seq);
                let (command, answer) =
                    (json!({ "command": command }), json!({ "result": answer }));
                let _ = write!(text, "{command}\n{answer}\n");
            }
            text
        });
        trace_fixture
    }

    /// Has the rows be what `edit` makes of them.
    fn rewrite(&self, edit: impl FnOnce(&str) -> String) {
        let rows = self.dir().join("trace.jsonl");
        let text = std::fs::read_to_string(&rows).expect("the rows");
        std::fs::write(&rows, edit(&text)).expect("the rows");
    }

    fn dir(&self) -> PathBuf {
        self.root.path().join("counter.flui-trace")
    }

    /// The player's window, once it shows where it is.
    fn played(&self) -> Tester {
        let recording = Recording::open(self.dir()).expect("the trace reads");
        let window = TestWindow::new(WindowSpec::new(1200, 700));
        let mut t = Tester::mount_in(Player::new(recording), window);
        t.settle();
        t
    }
}

/// Counts to two, and then looks for what is not there.
fn count_on(window: &mut Window<'_>) {
    let caption = Locator::named("Counting");
    window
        .act::<method::ElementTap>(TapParams::new(caption))
        .expect("the caption is there");
    appears(window, "Count 2");
    look_for_reset(window);
}

/// Waits for what is named `name`, one step of the trace.
fn appears(window: &mut Window<'_>, name: &str) {
    let named = Condition::Appears(Locator::named(name));
    let waited = window.wait_until(named, Duration::from_secs(5));
    assert_eq!(waited.expect("it waits").end, WaitEnd::Satisfied, "{name}");
}

/// Taps on what is not there.
fn look_for_reset(window: &mut Window<'_>) {
    let soon = GestureOptions::default().timeout_ms(20);
    let missing = TapParams::new(Locator::named("Reset")).options(soon);
    let refused = window.act::<method::ElementTap>(missing);
    assert!(refused.is_err(), "{refused:?}");
}

/// The strip, which tells a reader of the screen where in the trace it is.
fn film() -> Find {
    find::id("film")
}

/// Waits until the strip says that the place is `told`.
fn at(t: &mut Tester, told: &str) {
    t.expect(&film(), value_contains(told));
}

/// The row of the elements that says `name`.
fn element(name: &str) -> Find {
    find::role(Role::TreeItem).has(find::button(name))
}

/// The row of the steps that says `words`.
fn step(words: &str) -> Find {
    Find::from_locator(Locator::role(Role::ListItem).name_matching(TextMatch::contains(words)))
}

/// The row of the step a person is at, if it says `words`.
fn selected(words: &str) -> Find {
    let name = TextMatch::contains(words);
    let row = Locator::role(Role::ListItem).name_matching(name);
    let mut state = StateFilter::default();
    state.selected = Some(true);
    Find::from_locator(row.state(state))
}

/// What the pane at the right says of the chosen element's name.
fn chosen(name: &str) -> Find {
    line(&format!("name: \"{name}\""))
}

/// How many elements are outlined on the picture that is drawn in `room`.
fn outlined(t: &mut Tester, room: LogicalRect) -> usize {
    let commands = t.frame().draw_list().into_iter();
    let outlines = commands.filter(|command| match &command.op {
        DrawOp::Rect { rect, paint } if paint.style == PaintStyle::Stroke => {
            let at = command.transform.transform_rect(rect);
            at.left() > room.x - 2.0 && at.right() < room.x + room.width + 2.0
        }
        _ => false,
    });
    outlines.count()
}

/// The answer of an app without a window.
fn nothing() -> Value {
    json!({ "ok": { "windows": [] } })
}

/// Lists the elements of the window at the place.
fn list_elements(t: &mut Tester) {
    t.tap(&find::id("elements"));
    t.settle();
}

#[test]
fn a_trace_opens_where_it_failed_first() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    at(&mut t, "before Step 4: element.tap element \"Reset\"");
    t.expect(&line("4 steps, 1 failed"), exists());
    t.expect(
        &line("why: not found: the locator matches no element now"),
        exists(),
    );
    t.finish();
}

/// The arrow keys go from before a step to after it and on to the next one, and the window goes with
/// them.
#[test]
fn a_person_goes_through_the_steps_and_sees_the_window_change() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    eventually(&mut t, &element("Label  \"Count 2\""), exists);
    t.tap(&film());
    t.press_keys(&["Home"]);
    t.settle();
    at(&mut t, "before Step 2: element.tap element \"Counting\"");
    eventually(&mut t, &element("Label  \"Count 1\""), exists);
    t.expect(&element("Label  \"Count 2\""), gone());
    for (key, told, count) in [
        ("ArrowRight", "after Step 2", "Label  \"Count 2\""),
        (
            "ArrowRight",
            "before Step 3: wait.until",
            "Label  \"Count 2\"",
        ),
        ("ArrowLeft", "after Step 2", "Label  \"Count 2\""),
        ("ArrowLeft", "before Step 2", "Label  \"Count 1\""),
        ("ArrowLeft", "before Step 2", "Label  \"Count 1\""),
        ("End", "before Step 4", "Label  \"Count 2\""),
    ] {
        t.press_keys(&[key]);
        t.settle();
        at(&mut t, told);
        eventually(&mut t, &element(count), exists);
    }
    t.finish();
}

/// What the step was about is chosen from the start, and each line of what it changed leads to the
/// element on the side of the step that has it.
#[test]
fn what_a_step_did_leads_to_the_elements_it_changed() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    t.tap(&film());
    t.press_keys(&["Home"]);
    eventually(&mut t, &chosen("Counting"), exists);
    let picture = t.rect(&find::id("picture"));
    assert_eq!(outlined(&mut t, picture), 1, "the element it acted on");

    t.tap(&line("+ label \"Count 2\""));
    at(&mut t, "after Step 2");
    eventually(&mut t, &chosen("Count 2"), exists);
    // Its heading shows it among the elements.
    t.tap(&find::id("steps"));
    t.settle();
    t.expect(&element("Label  \"Count 2\""), gone());
    t.tap(&find::id("facts-Semantics"));
    t.settle();
    t.expect(&element("Label  \"Count 2\""), exists());
    t.tap(&line("- label \"Count 1\""));
    at(&mut t, "before Step 2");
    eventually(&mut t, &chosen("Count 1"), exists);
    // It is the same element on the other side of the step.
    t.tap(&find::id("after"));
    at(&mut t, "after Step 2");
    eventually(&mut t, &chosen("Count 2"), exists);
    t.finish();
}

/// The two sides of a step are one place in the lists: what it changed stands while the other side is
/// read, and the elements stay open and closed as they were left.
#[test]
fn turning_a_step_to_its_other_side_leaves_the_lists_where_they_are() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    t.tap(&film());
    t.press_keys(&["Home"]);
    let count = element("Label  \"Count 1\"");
    eventually(&mut t, &count, exists);
    eventually(&mut t, &line("+ label \"Count 2\""), exists);
    let root = t.rect(&find::role(Role::TreeItem).all().first());
    t.perform(&tap_at(LogicalPoint::new(root.x + 9.0, root.y + 12.0)));
    t.settle();
    t.expect(&count, gone());

    let strip = t.rect(&film());
    let after = LogicalPoint::new(strip.x + 21.0, strip.y + strip.height / 2.0);
    t.perform(&tap_at(after));
    let changed = t.find_all(&find::text_containing("+ label \"Count 2\"").all());
    assert!(!changed.is_empty(), "told before the other side is read");
    at(&mut t, "after Step 2");
    eventually(&mut t, &chosen("Counting"), exists);
    t.expect(&element("Label  \"Count 2\""), gone());
    t.finish();
}

/// An element that a step did away with is outlined before it, and said to be gone after it.
#[test]
fn an_element_that_a_step_removed_is_told_to_be_gone() {
    let trace_fixture = TraceFixture::of(
        DONE - 1,
        |options| options.keep_text(true),
        |window| {
            let caption = Locator::named("Counting");
            window
                .act::<method::ElementTap>(TapParams::new(caption))
                .expect("the caption is there");
        },
    );
    let mut t = trace_fixture.played();
    eventually(&mut t, &chosen("Counting"), exists);
    let picture = t.rect(&find::id("picture"));
    let boxes = outlined(&mut t, picture);
    t.tap(&find::id("after"));
    at(&mut t, "after Step 2");
    eventually(&mut t, &line("is not in the window here"), exists);
    assert!(outlined(&mut t, picture) < boxes);
    t.finish();
}

/// A click on the picture picks the element that was there.
#[test]
fn an_element_is_picked_on_the_picture_of_a_step() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    eventually(&mut t, &element("Label  \"Count 2\""), exists);
    let count = t.rect(&find::id("picture"));
    let on_it = LogicalPoint::new(count.x + 135.0 * count.width / 800.0, count.y + 6.0);
    t.perform(&tap_at(on_it));
    eventually(&mut t, &chosen("Count 2"), exists);
    t.finish();
}

#[test]
fn the_steps_that_only_read_are_gone_through_when_asked_for() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    t.expect(&step("window.list"), gone());
    t.tap(&find::id("reads"));
    t.settle();
    t.tap(&step("window.list"));
    at(&mut t, "before Step 1: window.list");
    t.expect(
        &line("The trace does not hold what the window showed here."),
        exists(),
    );
    t.expect(&selected("window.list"), exists());
    // It stays where it is as its step is listed no more, and goes on from there.
    t.tap(&find::id("reads"));
    t.settle();
    at(&mut t, "before Step 1");
    t.set_value(&film(), "3");
    at(&mut t, "before Step 3");
    t.finish();
}

#[test]
fn a_pointer_on_the_strip_goes_to_the_side_of_the_step_it_is_on() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    let strip = t.rect(&film());
    let on = |x: f64| LogicalPoint::new(strip.x + x, strip.y + strip.height / 2.0);
    for (x, told) in [
        (7.0, "before Step 2"),
        (21.0, "after Step 2"),
        (35.0, "before Step 3"),
        // Past the last step.
        (700.0, "after Step 4"),
    ] {
        t.perform(&tap_at(on(x)));
        t.settle();
        at(&mut t, told);
    }
    let along = Pointer::touch(on(80.0)).down();
    let along = along.move_to(on(7.0), Duration::from_millis(200)).up();
    t.perform(&Gesture::new().pointer(along).build());
    t.settle();
    at(&mut t, "before Step 2");
    t.finish();
}

/// A trace of thousands of steps is one strip too: the place is marked over the bars, which leave no
/// room between them, and the list of the steps goes along.
#[test]
fn a_long_trace_is_gone_through_whole() {
    const STEPS: usize = 3000;
    const FAILED: [usize; 5] = [7, 500, 1003, 1777, 2901];
    let trace_fixture = TraceFixture::written((1..=STEPS).map(|seq| {
        if FAILED.contains(&seq) {
            json!({ "error": { "code": "busy", "message": "not now" } })
        } else {
            nothing()
        }
    }));
    let mut t = trace_fixture.played();
    at(&mut t, "before Step 7: window.list, took 0 ms, failed");
    let strip = t.rect(&film());
    t.tap(&find::id("reads"));
    t.settle();
    // A step that failed is seen among those that share its pixel.
    let mut bars: FxHashMap<[u8; 4], usize> = FxHashMap::default();
    for (_, ink) in fills(&mut t, strip) {
        *bars.entry(ink.to_rgba8()).or_default() += 1;
    }
    assert!(
        bars.values().any(|&count| count == FAILED.len()),
        "{bars:?}"
    );
    let middle = LogicalPoint::new(strip.x + strip.width / 2.0, strip.y + strip.height / 2.0);
    t.perform(&tap_at(middle));
    t.settle();
    at(&mut t, "Step 1501:");
    t.expect(&selected("1501  at"), exists());
    let marked = filled(&mut t, strip);
    let is_over = |mark: &Rect| {
        mark.height() > strip.height - 1.0 && mark.left() < middle.x && mark.right() > middle.x
    };
    assert!(marked.last().is_some_and(is_over), "{:?}", marked.last());
    t.press_keys(&["End"]);
    at(&mut t, "Step 3000:");
    t.expect(&selected("3000  at"), exists());
    t.finish();
}

/// The width of a step times their number may be more than the strip by the last bit of it.
#[test]
fn a_drag_past_the_end_of_the_strip_goes_to_the_last_step() {
    let trace_fixture = TraceFixture::written((0..132).map(|_| nothing()));
    let mut t = trace_fixture.played();
    let strip = t.rect(&film());
    let on = |x: f64| LogicalPoint::new(strip.x + x, strip.y + strip.height / 2.0);
    let along = Pointer::touch(on(strip.width / 2.0)).down();
    let along = along.move_to(on(strip.width + 11.0), Duration::from_millis(200));
    t.perform(&Gesture::new().pointer(along.up()).build());
    t.settle();
    at(&mut t, "before Step 132");
    t.finish();
}

/// What comes before a frame is drawn goes on from where the event before it led.
#[test]
fn events_of_one_frame_each_go_on_from_the_one_before() {
    let trace_fixture = TraceFixture::whole();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    eventually(&mut t, &element("Label  \"Count 2\""), exists);
    let (strip, window) = (t.rect(&film()), t.rect(&find::id("picture")));
    let first = LogicalPoint::new(strip.x + 7.0, strip.y + strip.height / 2.0);
    let last = LogicalPoint::new(first.x + 56.0, first.y);
    let tap = |at: LogicalPoint| Pointer::touch(at).down().up();
    t.tap(&film());
    t.press_keys(&["End"]);
    t.perform(&tap_and_press(first, "ArrowRight"));
    t.settle();
    at(&mut t, "after Step 2");

    // A click falls on the window of the step that was left: it picks nothing of the other one.
    t.press_keys(&["End"]);
    eventually(&mut t, &element("Label  \"Count 2\""), exists);
    let label = LogicalPoint::new(window.x + 135.0 * window.width / 800.0, window.y + 6.0);
    let there = Gesture::new().pointer(tap(first)).pointer(tap(label));
    t.perform(&there.build());
    let marks = outlined(&mut t, window);
    assert_eq!(
        marks, 0,
        "what the step was about is not marked on it either"
    );
    at(&mut t, "before Step 2");
    eventually(&mut t, &chosen("Counting"), exists);
    assert_eq!(outlined(&mut t, window), 1);

    // A window that was left and come back to is the one a person is at.
    t.perform(&tap_and_press(last, "Home"));
    t.settle();
    at(&mut t, "before Step 2");
    assert_eq!(outlined(&mut t, window), 1);
    t.finish();
}

/// Another program may have written the trace: a scale that no display has leaves the window and its
/// elements their size, a name as long as it likes the count of the failures its room.
#[test]
fn a_header_that_makes_no_sense_leaves_the_window_to_be_seen() {
    let trace_fixture = TraceFixture::of(1, |options| options, count_on);
    for scale in [0.0, 1e-306] {
        trace_fixture.rewrite(|rows| {
            let (header, rest) = rows.split_once('\n').expect("a header");
            let mut header: Value = serde_json::from_str(header).expect("a header");
            header["window"]["scale"] = json!(scale);
            header["target"]["app"] = json!("Counter ".repeat(200));
            format!("{header}\n{rest}")
        });
        let mut t = trace_fixture.played();
        eventually(&mut t, &find::id("picture").all().first(), exists);
        let picture = t.rect(&find::id("picture"));
        assert!(picture.width > 100.0, "{picture:?}");
        let boxes = outlined(&mut t, picture);
        assert!(boxes >= 2, "the boxes of the elements: {boxes}");
        t.finish();
    }
    let mut t = trace_fixture.played();
    let told = t.rect(&line("4 steps, 1 failed"));
    let chips = t.rect(&find::id("steps"));
    assert!(
        told.width > 60.0 && told.x + told.width <= chips.x,
        "{told:?}"
    );
    t.finish();
}

/// An answer or a failure may be as long as a file: what is not in view is not built, and a text is
/// told up to where a person stops reading.
#[test]
fn a_step_that_says_more_than_fits_is_told_as_it_is_scrolled_to() {
    let fields = (0..3000).map(|at| (format!("field{at}"), json!(at)));
    let fields = json!({ "ok": Value::Object(fields.collect()) });
    let mut wordy = fields.clone();
    wordy["ok"]["a".repeat(10_000)] = json!("wordy");
    let long = json!({ "error": { "code": "busy", "message": "not now ".repeat(10_000) } });
    let trace_fixture = TraceFixture::written([fields, long, wordy]);
    let mut t = trace_fixture.played();
    at(&mut t, "before Step 2");
    t.expect(&line("bytes in all"), exists());
    t.tap(&find::id("reads"));
    t.settle();
    t.tap(&film());
    t.press_keys(&["Home"]);
    t.settle();
    t.expect(&line("field0: 0"), exists());
    let built = t.find_all(&find::text_containing("field").all()).len();
    assert!((10..200).contains(&built), "{built} rows are built");
    // Another step is told from its start, however far down this one was read.
    let row = t.rect(&line("field0: 0"));
    let down = Wheel::at(LogicalPoint::new(row.x + 5.0, row.y + 5.0)).scroll(0.0, 3000.0);
    t.perform(&Gesture::new().wheel(down).build());
    t.settle();
    t.expect(&line("field0: 0"), gone());
    t.press_keys(&["End"]);
    t.settle();
    t.expect(&line("sent at: 3 ms"), exists());
    t.expect(&line("… 10000 bytes in all: wordy"), exists());
    t.expect(&line("field0: 0"), exists());
    t.finish();
}

/// A picture may be missing for one moment of a trace that keeps them, as when the app had none.
#[test]
fn a_moment_without_a_picture_is_told_apart_from_a_trace_without_them() {
    let trace_fixture = TraceFixture::whole();
    trace_fixture.rewrite(|rows| {
        let rows = rows.lines().map(|row| {
            let mut row: Value = serde_json::from_str(row).expect("a row");
            if let Some(shown) = row.pointer_mut("/command/shown") {
                shown["picture"].take();
            }
            row.to_string() + "\n"
        });
        rows.collect()
    });
    let mut t = trace_fixture.played();
    t.expect(&line("No picture"), gone());
    // What was taken before the first act; the later steps begin with what the one before left.
    t.tap(&film());
    t.press_keys(&["Home"]);
    let none = line("No picture: the trace holds none of it here");
    eventually(&mut t, &none, exists);
    t.finish();
}

#[test]
fn a_failure_is_gone_to_from_the_one_before_it_and_back() {
    let trace_fixture = TraceFixture::of(
        1,
        |options| options.keep_text(true),
        |window| {
            look_for_reset(window);
            count_on(window);
        },
    );
    let mut t = trace_fixture.played();
    at(&mut t, "before Step 2");
    t.tap(&find::id("Next failure"));
    at(&mut t, "before Step 5");
    t.expect(&find::button("Next failure"), disabled());
    t.tap(&find::id("Previous failure"));
    at(&mut t, "before Step 2");
    t.finish();
}

/// A trace with no pictures shows where the elements were.
#[test]
fn a_trace_without_pictures_sketches_the_window() {
    let trace_fixture = TraceFixture::of(1, |options| options, count_on);
    let mut t = trace_fixture.played();
    eventually(&mut t, &line("No picture: the trace holds none"), exists);
    let picture = t.rect(&find::id("picture"));
    let boxes = outlined(&mut t, picture);
    assert!(boxes >= 2, "the boxes of the elements: {boxes}");
    t.finish();
}

/// A trace that a copy lacks files of says so, and shows what it has.
#[test]
fn what_does_not_read_of_a_trace_is_told_beside_the_rest() {
    let trace_fixture = TraceFixture::whole();
    for file in std::fs::read_dir(trace_fixture.dir().join("evidence")).expect("the evidence") {
        std::fs::remove_file(file.expect("a file").path()).expect("a file");
    }
    let mut t = trace_fixture.played();
    at(&mut t, "before Step 4");
    eventually(&mut t, &line("not read: "), exists);
    t.expect(&line("No picture: it does not read"), exists());
    // The element the step was about may well have been there.
    t.tap(&film());
    t.press_keys(&["Home"]);
    let unknown = line("The trace does not hold the window's elements here");
    eventually(&mut t, &unknown, exists);
    t.expect(&line("is not in the window here"), gone());
    list_elements(&mut t);
    t.expect(&element("Label  \"Count 2\""), gone());
    t.finish();
}

/// An app that ended with a command unanswered leaves a trace whose last step never came to anything.
#[test]
fn a_trace_that_was_cut_off_plays_up_to_where_it_ends() {
    let trace_fixture = TraceFixture::whole();
    trace_fixture.rewrite(|rows| {
        let lines: Vec<&str> = rows.lines().collect();
        // Without the end and the answer before it.
        lines[..lines.len() - 2].join("\n") + "\n"
    });
    let mut t = trace_fixture.played();
    at(&mut t, "Step 4");
    t.expect(&line("the trace ends before its session did"), exists());
    t.expect(&line("never answered"), exists());
    t.finish();
}

#[test]
fn a_trace_of_a_session_that_did_nothing_says_so() {
    let trace_fixture = TraceFixture::of(1, |options| options, |_window| {});
    let mut t = trace_fixture.played();
    // It looked for the app's windows, and that is all there is to go through.
    at(&mut t, "before Step 1: window.list");
    t.expect(&step("window.list"), exists());
    t.expect(&line("1 step"), exists());
    t.tap(&find::id("reads"));
    t.settle();
    t.expect(
        &line("Every step of the trace only reads the app"),
        exists(),
    );
    t.finish();
}

/// A step in another window shows that one, and its elements are not taken for the first one's.
#[test]
fn a_step_in_another_window_shows_that_window() {
    let root = TempDir::new().expect("a temporary directory");
    let trace_fixture = TraceFixture { root };
    let (mut app, _) = LookedInto::inspected();
    app.open_aside();
    let dir = trace_fixture.dir();
    let options = TraceOptions::new(&dir).keep_text(true);
    app.driven(&dir, options, |driver| {
        let windows = driver.windows().expect("the windows");
        assert_eq!(windows.len(), 2, "{windows:?}");
        for (window, says) in windows.into_iter().zip(["Count 0", "Aside"]) {
            let mut window = driver.window(window);
            appears(&mut window, says);
        }
    });
    app.quit();
    let mut t = trace_fixture.played();
    list_elements(&mut t);
    eventually(&mut t, &element("Label  \"Count 0\""), exists);
    t.tap(&find::button("Label  \"Count 0\""));
    eventually(&mut t, &chosen("Count 0"), exists);
    // The window was not looked at before the wait, so its step is gone to where it was.
    t.set_value(&film(), "3");
    at(&mut t, "after Step 3");
    eventually(&mut t, &element("Label  \"Aside\""), exists);
    t.expect(&element("Label  \"Count 0\""), gone());
    t.finish();
}
