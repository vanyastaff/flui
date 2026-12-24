//! A person goes through the trace of a driver session: what each step was, what the window showed
//! before and after it, and what it changed.

use std::path::PathBuf;
use std::time::Duration;

use flui::geometry::Rect;
use flui::painting::DrawOp;
use flui::painting::paint::PaintStyle;
use flui::testing::scenario::gesture::{Gesture, Pointer, tap_at};
use flui::testing::scenario::matcher::{disabled, exists, gone, value_contains};
use flui::testing::scenario::{Find, TestWindow, Tester, WindowSpec, find};
use flui::testing::{LogicalPoint, LogicalRect, Role};
use flui_driver::trace::TraceOptions;
use flui_driver::{Locator, StateFilter, TextMatch, Window, expect};
use flui_inspector::{Player, Recording};
use rustc_hash::FxHashMap;
use serde_json::json;
use tempfile::TempDir;

use crate::app::{DONE, LookedInto};
use crate::window::{eventually, filled, fills, line};

/// A trace of the app of a test, in a directory that goes with it.
struct Kept {
    root: TempDir,
}

impl Kept {
    /// What `session` did to an app that shows `count`, with what `options` has a trace keep.
    fn of(
        count: u32,
        options: impl FnOnce(TraceOptions) -> TraceOptions,
        session: impl FnOnce(&mut Window<'_>),
    ) -> Self {
        let root = TempDir::new().expect("a temporary directory");
        let kept = Self { root };
        let (mut app, _) = LookedInto::inspected();
        app.count_to(count);
        let dir = kept.dir();
        app.driven(&dir, options(TraceOptions::new(&dir)), |driver| {
            session(&mut driver.main_window().expect("a window"));
        });
        app.quit();
        kept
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
    window.locate(caption).tap().expect("the caption is there");
    expect(window.locate(Locator::named("Count 2")))
        .to_appear()
        .expect("it counts");
    look_for_reset(window);
}

/// Taps on what is not there.
fn look_for_reset(window: &mut Window<'_>) {
    let missing = window.locate(Locator::named("Reset"));
    let refused = missing.timeout(Duration::from_millis(20)).tap();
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

/// Lists the elements of the window at the place.
fn list_elements(t: &mut Tester) {
    t.tap(&find::id("elements"));
    t.settle();
}

#[test]
fn a_trace_opens_where_it_failed_first() {
    let kept = Kept::whole();
    let mut t = kept.played();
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
    let kept = Kept::whole();
    let mut t = kept.played();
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
    let kept = Kept::whole();
    let mut t = kept.played();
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

/// An element that a step did away with is outlined before it, and said to be gone after it.
#[test]
fn an_element_that_a_step_removed_is_told_to_be_gone() {
    let kept = Kept::of(
        DONE - 1,
        |options| options.keep_text(true),
        |window| {
            let caption = Locator::named("Counting");
            window.locate(caption).tap().expect("the caption is there");
        },
    );
    let mut t = kept.played();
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
    let kept = Kept::whole();
    let mut t = kept.played();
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
    let kept = Kept::whole();
    let mut t = kept.played();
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
    let kept = Kept::whole();
    let mut t = kept.played();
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
    let kept = Kept::of(1, |options| options, |_window| {});
    let rows = kept.dir().join("trace.jsonl");
    let text = std::fs::read_to_string(&rows).expect("the rows");
    let header = text.lines().next().expect("a header");
    const FAILED: [usize; 5] = [7, 500, 1003, 1777, 2901];
    let commands = (1..=STEPS).fold(format!("{header}\n"), |text, seq| {
        let command = json!({ "seq": seq, "t_ms": seq, "method": "window.list", "params": {} });
        let result = if FAILED.contains(&seq) {
            json!({ "seq": seq, "t_ms": seq, "error": { "code": "busy", "message": "not now" } })
        } else {
            json!({ "seq": seq, "t_ms": seq, "ok": { "windows": [] } })
        };
        let (command, result) = (json!({ "command": command }), json!({ "result": result }));
        format!("{text}{command}\n{result}\n")
    });
    std::fs::write(&rows, commands).expect("the rows");
    let mut t = kept.played();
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

#[test]
fn a_failure_is_gone_to_from_the_one_before_it_and_back() {
    let kept = Kept::of(
        1,
        |options| options.keep_text(true),
        |window| {
            look_for_reset(window);
            count_on(window);
        },
    );
    let mut t = kept.played();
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
    let kept = Kept::of(1, |options| options, count_on);
    let mut t = kept.played();
    eventually(&mut t, &line("No picture: the trace holds none"), exists);
    let picture = t.rect(&find::id("picture"));
    let boxes = outlined(&mut t, picture);
    assert!(boxes >= 2, "the boxes of the elements: {boxes}");
    t.finish();
}

/// A trace that a copy lacks files of says so, and shows what it has.
#[test]
fn what_does_not_read_of_a_trace_is_told_beside_the_rest() {
    let kept = Kept::whole();
    for file in std::fs::read_dir(kept.dir().join("evidence")).expect("the evidence") {
        std::fs::remove_file(file.expect("a file").path()).expect("a file");
    }
    let mut t = kept.played();
    at(&mut t, "before Step 4");
    eventually(&mut t, &line("not read: "), exists);
    list_elements(&mut t);
    t.expect(&element("Label  \"Count 2\""), gone());
    t.finish();
}

/// An app that ended with a command unanswered leaves a trace whose last step never came to anything.
#[test]
fn a_trace_that_was_cut_off_plays_up_to_where_it_ends() {
    let kept = Kept::whole();
    let rows = kept.dir().join("trace.jsonl");
    let text = std::fs::read_to_string(&rows).expect("the rows");
    let lines: Vec<&str> = text.lines().collect();
    // Without the end and the answer before it.
    let cut = lines[..lines.len() - 2].join("\n");
    std::fs::write(&rows, cut + "\n").expect("the rows");
    let mut t = kept.played();
    at(&mut t, "Step 4");
    t.expect(&line("the trace ends before its session did"), exists());
    t.expect(&line("never answered"), exists());
    t.finish();
}

#[test]
fn a_trace_of_a_session_that_did_nothing_says_so() {
    let kept = Kept::of(1, |options| options, |_window| {});
    let mut t = kept.played();
    // It looked for the app's windows, and that is all there is to go through.
    at(&mut t, "before Step 1: window.list");
    t.expect(&step("window.list"), exists());
    t.finish();
}

/// A step in another window shows that one, and its elements are not taken for the first one's.
#[test]
fn a_step_in_another_window_shows_that_window() {
    let root = TempDir::new().expect("a temporary directory");
    let kept = Kept { root };
    let (mut app, _) = LookedInto::inspected();
    app.open_aside();
    let dir = kept.dir();
    let options = TraceOptions::new(&dir).keep_text(true);
    app.driven(&dir, options, |driver| {
        let windows = driver.windows().expect("the windows");
        assert_eq!(windows.len(), 2, "{windows:?}");
        for (window, says) in windows.into_iter().zip(["Count 0", "Aside"]) {
            let mut window = driver.window(window);
            let label = window.locate(Locator::named(says));
            expect(label).to_appear().expect("the window's page");
        }
    });
    app.quit();
    let mut t = kept.played();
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
