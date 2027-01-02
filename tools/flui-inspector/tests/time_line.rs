//! A person records the time line of the app's work and goes through its segments.

use std::path::Path;
use std::time::{Duration, Instant};

use flui::geometry::Rect;
use flui::services::system::dialog::{PickedFile, SaveLocation};
use flui::services::system::testing::{ScriptedFileDialogs, ScriptedLauncher, ScriptedSystem};
use flui::testing::LogicalPoint;
use flui::testing::gesture::tap_at;
use flui::testing::matcher::{checked, disabled, enabled, exists, focused, gone};
use flui::testing::{TestWindow, Tester, WindowSpec, find};
use flui_inspector::SavedTimeLine;
use tempfile::TempDir;

use crate::app::{DONE, LookedInto};
use crate::window::{eventually, filled, fills};

/// The app, and the inspector's window.
fn inspecting() -> (LookedInto, Tester) {
    let (app, inspector) = LookedInto::inspected();
    let mut t = Tester::mount_in(inspector, TestWindow::new(WindowSpec::new(1200, 700)));
    t.settle();
    (app, t)
}

/// The app, and the inspector's window with the time line recording.
fn recording() -> (LookedInto, Tester) {
    let (app, mut t) = inspecting();
    t.tap(&find::id("tab-Time line"));
    t.tap(&find::id("record"));
    // The app says how much it recorded once it does.
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
    (app, t)
}

/// Has the app count until the chart of its work is there.
fn work_until_charted(app: &mut LookedInto, t: &mut Tester) {
    let began = Instant::now();
    let mut count = 0;
    while t.try_expect(&find::id("work"), exists()).is_err() {
        assert!(began.elapsed() < Duration::from_secs(10), "no chart came");
        count += 1;
        app.count_to(count);
        t.pump_for(Duration::from_millis(50));
    }
}

/// What the chart says of the bar that is chosen: the line after its name.
fn chosen(t: &mut Tester) -> String {
    let said = t.read(&find::id("work")).name.unwrap_or_default();
    said.lines().nth(1).unwrap_or_default().to_owned()
}

/// What the app's owners do while it records is drawn as bars, and each segment's own bar says
/// what it is.
#[test]
fn a_recorded_segment_is_drawn_and_says_what_it_is() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);

    let chart = t.rect(&find::id("work"));
    let bars = filled(&mut t, chart);
    assert!(!bars.is_empty(), "the work is drawn");
    // An app that waits works for a thousandth of the time: what is followed is its last frame's
    // work and not the end of the time line by its length, where that would be a pixel.
    let widest = bars.iter().map(Rect::width).fold(0.0, f64::max);
    assert!(
        widest > chart.width / 2.0,
        "the last frame's own bar: {widest}"
    );
    assert_eq!(chosen(&mut t), "", "nothing is chosen yet");

    // A click on the axis chooses nothing, and has the chart take the keys.
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["PageDown"]);
    t.pump_for(Duration::from_millis(100));
    let told = chosen(&mut t);
    assert!(told.starts_with("frame "), "{told}");
    assert!(told.contains("segment "), "{told}");
    // The segment fills the chart now, so its build is wide enough to have its place found.
    let chart = t.rect(&find::id("work"));
    let widest = filled(&mut t, chart)
        .into_iter()
        .map(|bar| bar.width())
        .fold(0.0, f64::max);
    assert!(
        widest > chart.width / 2.0,
        "the segment's own bar: {widest}"
    );
}

/// The time line that was recorded stays once the app is asked to record no more, and grows no
/// longer.
#[test]
fn a_time_line_stays_when_recording_ends() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    t.tap(&find::id("record"));
    t.pump_for(Duration::from_millis(600));
    let told = |t: &mut Tester| {
        let said = t.read(&find::text_containing(" segments, "));
        said.name.unwrap_or_default()
    };
    let before = told(&mut t);

    app.count_to(100);
    app.count_to(101);
    t.pump_for(Duration::from_millis(600));
    t.expect(&find::id("work"), exists());
    assert_eq!(told(&mut t), before);

    // The app was told to record no more, and not only left unread: asked again, it begins a
    // time line anew, which a span that went on would refuse.
    t.tap(&find::id("record"));
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
}

/// How many segments the pane says it holds.
fn segments(t: &mut Tester) -> u64 {
    let said = t.read(&find::text_containing(" segments, "));
    let said = said.name.unwrap_or_default();
    let count = said.split(' ').next().unwrap_or_default();
    count.parse().expect("a count of segments")
}

/// The app numbers the segments and the times of each recording anew, so the bar that was chosen
/// and the place that was shown of one are not carried into the next.
#[test]
fn a_new_recording_begins_with_nothing_chosen_and_followed() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    let chart = t.rect(&find::id("work"));
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["PageDown"]);
    t.pump_for(Duration::from_millis(100));
    assert_ne!(
        chosen(&mut t),
        "",
        "a segment of the first recording is chosen"
    );
    let before = segments(&mut t);

    t.tap(&find::id("record"));
    t.pump_for(Duration::from_millis(600));
    t.tap(&find::id("record"));
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
    // Until the second recording has a segment of every number the first one had.
    let began = Instant::now();
    let mut count = 200;
    while t.try_expect(&find::id("work"), exists()).is_err() || segments(&mut t) < before {
        assert!(began.elapsed() < Duration::from_secs(20), "no chart came");
        count += 1;
        app.count_to(count);
        t.pump_for(Duration::from_millis(50));
    }

    assert_eq!(chosen(&mut t), "", "nothing of the second is chosen");
    let chart = t.rect(&find::id("work"));
    let widest = filled(&mut t, chart)
        .into_iter()
        .map(|bar| bar.width())
        .fold(0.0, f64::max);
    assert!(
        widest > chart.width / 2.0,
        "the last frame of the second recording is followed: {widest}"
    );
}

/// Chooses the frame of the strip over the chart that `later` ones follow.
fn choose_in_the_strip(t: &mut Tester, later: usize) {
    let strip = t.rect(&find::id("frames"));
    let last = LogicalPoint::new(strip.x + strip.width - 2.0, strip.y + strip.height / 2.0);
    t.perform(&tap_at(last));
    t.press_keys(&vec!["ArrowLeft"; later]);
    t.pump_for(Duration::from_millis(100));
}

/// The number after "frame" at the beginning of what is `told` of one.
fn number(told: &str) -> u64 {
    let number = told.split([' ', ',', ':']).nth(1);
    let number = number.and_then(|number| number.parse().ok());
    number.unwrap_or_else(|| panic!("a frame's number in {told:?}"))
}

/// The number of the frame that is chosen in the strip, or of the last one.
fn in_the_strip(t: &mut Tester) -> u64 {
    number(&t.read(&find::id("frames")).value.unwrap_or_default())
}

/// The widest bar of the chart, which is the own one of the frame that is fit to it.
fn widest(t: &mut Tester) -> Rect {
    let chart = t.rect(&find::id("work"));
    let bars = filled(t, chart).into_iter();
    let widest = bars.max_by(|one, other| one.width().total_cmp(&other.width()));
    let widest = widest.expect("bars on the chart");
    assert!(widest.width() > chart.width / 2.0, "{widest:?}");
    widest
}

/// Has the app work until the recording holds some frames whose numbers it knows.
fn some_frames(app: &mut LookedInto, t: &mut Tester) {
    work_until_charted(app, t);
    for count in 100..108 {
        app.count_to(count);
        t.pump_for(Duration::from_millis(50));
    }
    // The numbers come with the next reading.
    t.pump_for(Duration::from_millis(600));
}

/// Has the app work until the recording holds a frame whose build took 40 ms, and some before and
/// after it that took next to nothing: the heaviest whatever the machine is busy with.
fn a_slow_frame_among_others(app: &mut LookedInto, t: &mut Tester) {
    some_frames(app, t);
    app.toil_to(500, Duration::from_millis(40));
    t.pump_for(Duration::from_millis(600));
    for count in 501..504 {
        app.count_to(count);
        t.pump_for(Duration::from_millis(50));
    }
    t.pump_for(Duration::from_millis(600));
}

/// A frame chosen in the strip over the chart is the one the chart shows and the details are of,
/// each time it is chosen, until the app is followed again.
#[test]
fn a_frame_chosen_in_the_strip_is_shown_on_the_chart() {
    let (mut app, mut t) = recording();
    some_frames(&mut app, &mut t);
    let last = in_the_strip(&mut t);

    choose_in_the_strip(&mut t, 3);
    let frame = in_the_strip(&mut t);
    assert_eq!(frame, last - 3);
    assert_eq!(number(&chosen(&mut t)), frame);
    t.expect(&find::text(format!("Heaviest in frame {frame}")), exists());
    // A click on what fills the chart says whose it is.
    let bar = widest(&mut t);
    t.perform(&tap_at(LogicalPoint::new(
        bar.left() + 2.0,
        bar.top() + bar.height() / 2.0,
    )));
    t.pump_for(Duration::from_millis(100));
    assert_eq!(
        number(&chosen(&mut t)),
        frame,
        "the bar that fills the chart"
    );

    // The keys go on from there, and the strip still marks the frame: choosing it goes back.
    t.press_keys(&["PageDown"]);
    t.pump_for(Duration::from_millis(100));
    assert_ne!(number(&chosen(&mut t)), frame);
    choose_in_the_strip(&mut t, 3);
    assert_eq!(number(&chosen(&mut t)), frame, "chosen again");

    t.tap(&find::id("follow-work"));
    t.pump_for(Duration::from_millis(100));
    assert_eq!(chosen(&mut t), "", "the last frame is followed again");
    assert_eq!(in_the_strip(&mut t), last);
}

/// A frame from before the recording is on no chart, and is let go like any other: it may as well
/// be one whose number the recording is about to learn.
#[test]
fn following_lets_go_of_a_frame_the_recording_does_not_hold() {
    let (mut app, mut t) = inspecting();
    app.count_to(1);
    eventually(&mut t, &find::id("frames"), exists);
    t.tap(&find::id("tab-Time line"));
    choose_in_the_strip(&mut t, 0);
    let before = in_the_strip(&mut t);
    t.tap(&find::id("record"));
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
    some_frames(&mut app, &mut t);
    assert_eq!(in_the_strip(&mut t), before, "the strip marks it still");
    assert_eq!(chosen(&mut t), "", "the chart follows the app");

    assert!(t.try_expect(&find::id("follow-work"), checked()).is_err());
    t.tap(&find::id("follow-work"));
    t.expect(&find::id("follow-work"), checked());
    let last = in_the_strip(&mut t);
    assert!(last > before, "the button let go of it");

    choose_in_the_strip(&mut t, 0);
    t.press_keys(&["Home"]);
    t.pump_for(Duration::from_millis(100));
    assert!(in_the_strip(&mut t) <= before, "an old one again");
    let chart = t.rect(&find::id("work"));
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["End"]);
    t.pump_for(Duration::from_millis(100));
    assert_eq!(in_the_strip(&mut t), last, "the key let go of it");
}

/// Under the chart stands the bar that a click chose.
#[test]
fn a_chosen_bar_is_told_under_the_chart() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    t.expect(&find::text("Point at a bar to see what it is"), exists());

    let bar = widest(&mut t);
    t.perform(&tap_at(LogicalPoint::new(
        bar.left() + 2.0,
        bar.top() + bar.height() / 2.0,
    )));
    t.pump_for(Duration::from_millis(100));
    let told = chosen(&mut t);
    let (name, _) = told.split_once(',').expect("a name and a time");
    assert!(name.starts_with("frame "), "{told}");
    t.expect(&find::text(name), exists());
}

/// What the owners' work took past the time the display gives a frame is tinted, and nothing where
/// the display does not say how long that is.
#[test]
fn work_past_the_displays_period_is_tinted() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    let tints = |t: &mut Tester| {
        let chart = t.rect(&find::id("work"));
        let fills = fills(t, chart).into_iter();
        fills
            .filter(|(_, color)| (0.1..0.2).contains(&color.opacity()))
            .map(|(tint, _)| tint)
            .collect::<Vec<_>>()
    };
    assert_eq!(tints(&mut t), []);

    app.put_on_display(Duration::from_millis(10));
    app.toil_to(50, Duration::from_millis(30));
    some_frames(&mut app, &mut t);
    t.tap(&find::id("Previous late"));
    t.pump_for(Duration::from_millis(100));
    let bar = widest(&mut t);
    let tints = tints(&mut t);
    let [tint] = &tints[..] else {
        panic!("one late frame is on the chart: {tints:?}");
    };
    assert!(tint.left() > bar.left() + 5.0, "{tint:?} of {bar:?}");
    assert!(
        (tint.right() - bar.right()).abs() <= 1.0,
        "{tint:?} of {bar:?}"
    );
}

/// A control says that it is on or off, and is turned by a key as by a click.
#[test]
fn a_control_says_whether_it_is_on_and_is_turned_by_a_key() {
    let (_app, mut t) = inspecting();
    let live = find::id("live");
    t.expect(&live, checked());
    t.tap(&live);
    assert!(t.try_expect(&live, checked()).is_err(), "it is turned off");

    let mut tabs = 0;
    while t.try_expect(&live, focused()).is_err() {
        assert!(tabs < 30, "the keys do not reach it");
        t.press_keys(&["Tab"]);
        tabs += 1;
    }
    t.press_keys(&[" "]);
    t.expect(&live, checked());
}

/// How many frames the table under the chart says it is of.
fn told_frames(t: &mut Tester) -> String {
    let said = t.read(&find::text_containing(" of work")).name;
    said.unwrap_or_default()
}

/// The names of the rows of the table under the chart whose text holds `part`.
fn has_row(t: &mut Tester, part: &str) -> bool {
    t.try_expect(&find::text_containing(part).all().first(), exists())
        .is_ok()
}

/// The tables under the chart are of the frames on it: of the last one while the app is followed,
/// and of all that is kept once the whole recording is shown.
#[test]
fn a_table_tells_the_frames_that_are_on_the_chart() {
    let (mut app, mut t) = recording();
    a_slow_frame_among_others(&mut app, &mut t);
    t.tap(&find::id("table-Heaviest"));
    t.expect(&find::id("table-Heaviest"), checked());
    let last = told_frames(&mut t);
    assert!(last.starts_with("Frame "), "{last}");

    let chart = t.rect(&find::id("work"));
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["Home"]);
    t.pump_for(Duration::from_millis(100));
    let all = told_frames(&mut t);
    let count: u32 = all
        .split(' ')
        .next()
        .unwrap_or_default()
        .parse()
        .unwrap_or(0);
    assert!(count >= 8 && all.contains(" segments, frames "), "{all}");
    assert!(has_row(&mut t, "Tally"), "the view that counts was built");
}

/// A row of a table leads to the longest piece of work it stands for, and from there to its frame.
#[test]
fn a_row_of_a_table_chooses_its_longest_bar() {
    let (mut app, mut t) = recording();
    a_slow_frame_among_others(&mut app, &mut t);
    let chart = t.rect(&find::id("work"));
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["Home"]);
    t.tap(&find::id("table-Heaviest"));
    t.pump_for(Duration::from_millis(100));

    t.tap(&find::text_containing("Tally 1").all().first());
    t.pump_for(Duration::from_millis(100));
    let told = chosen(&mut t);
    assert!(told.starts_with("build Tally"), "{told}");
    let spent = told.split(", ").nth(1).unwrap_or_default();
    let ms: f64 = spent.trim_end_matches(" ms").parse().expect("milliseconds");
    assert!(ms >= 40.0, "the slow one of a dozen: {told}");

    t.tap(&find::id("Go to its frame"));
    t.pump_for(Duration::from_millis(100));
    let frame = told_frames(&mut t);
    let (_, of) = told.rsplit_once(" frame ").expect("the frame it is of");
    assert!(
        frame.starts_with(&format!("Frame {of}: ")),
        "{told}; {frame}"
    );
}

/// The slowest frames stand first, each with what kept it and how late that made it for the display.
#[test]
fn the_slowest_frame_stands_first_with_what_kept_it() {
    let (mut app, mut t) = recording();
    app.put_on_display(Duration::from_millis(25));
    a_slow_frame_among_others(&mut app, &mut t);
    let chart = t.rect(&find::id("work"));
    t.perform(&tap_at(LogicalPoint::new(chart.x + 5.0, chart.y + 5.0)));
    t.press_keys(&["Home"]);
    t.tap(&find::id("table-Slowest"));
    t.pump_for(Duration::from_millis(100));
    let told = find::text_containing(" frames took longer than the 25.00 ms of the display");
    let told = t.read(&told).name.unwrap_or_default();
    assert!(told.starts_with("1 of "), "one was slow: {told}");

    let first = row(&mut t, 0);
    assert!(first.starts_with("build"), "{first}");
    assert!(first.contains("Tally, 4"), "{first}");
    assert!(first.contains(" ms late"), "{first}");
    // Nothing draws the window of this app, so nobody knows how long that takes.
    assert!(
        first.ends_with(" - -") || first.ends_with("-\n-"),
        "{first}"
    );
    assert!(
        !row(&mut t, 1).contains(" late"),
        "the next one was in time"
    );

    t.tap(&find::id("row-0"));
    t.pump_for(Duration::from_millis(100));
    let told = chosen(&mut t);
    assert!(told.starts_with("build Tally, 4"), "{told}");
}

/// What row `at` of the table says: its kind, its name and its numbers.
fn row(t: &mut Tester, at: usize) -> String {
    t.read(&find::id(format!("row-{at}")))
        .name
        .unwrap_or_default()
}

/// The time in the column `Own` of the row of an event, which says it before its total.
fn own_us(row: &str) -> f64 {
    let mut words = row.split_whitespace().rev().skip(2);
    let times = match words.next() {
        Some("µs") => 1.0,
        Some("ms") => 1000.0,
        unit => panic!("{unit:?} of {row}"),
    };
    let own = words.next().and_then(|own| own.parse::<f64>().ok());
    own.unwrap_or_else(|| panic!("no time in {row}")) * times
}

/// The events are every piece of work in the order they began, or the longest first.
#[test]
fn the_events_are_sorted_by_the_column_a_person_chose() {
    let (mut app, mut t) = recording();
    some_frames(&mut app, &mut t);
    t.tap(&find::id("table-Events"));
    t.pump_for(Duration::from_millis(100));
    t.expect(&find::id("by-Began"), checked());
    let first = row(&mut t, 0);
    assert!(first.starts_with("phase"), "the whole is over all: {first}");

    t.tap(&find::id("by-Own"));
    t.pump_for(Duration::from_millis(100));
    t.expect(&find::id("by-Own"), checked());
    assert!(t.try_expect(&find::id("by-Began"), checked()).is_err());
    let own: Vec<f64> = (0..6).map(|at| own_us(&row(&mut t, at))).collect();
    assert!(own.is_sorted_by(|one, next| one >= next), "{own:?}");
    assert!(own[0] > 0.0, "{own:?}"); // six rows with no time are sorted anyway

    // The column is this table's own, and is as it was left.
    t.tap(&find::id("table-Heaviest"));
    t.expect(&find::id("by-Own"), checked());
    t.tap(&find::id("by-Total"));
    t.tap(&find::id("table-Events"));
    t.expect(&find::id("by-Own"), checked());
}

/// The rows of the tree of calls, from the top.
fn calls(t: &mut Tester) -> Vec<String> {
    let rows = t.find_all(&find::text_containing("s").all());
    let names = rows.into_iter().filter(|row| {
        row.node
            .identifier
            .as_deref()
            .is_some_and(|id| id.starts_with("row-"))
    });
    names.filter_map(|row| row.node.name).collect()
}

/// The tree of calls stands a pass over what it held, and a pass that a person opened is open when
/// they come back to it from another table.
#[test]
fn an_opened_call_is_open_when_a_person_comes_back() {
    let (mut app, mut t) = recording();
    some_frames(&mut app, &mut t);
    // A number that changed is all its frame paints: a pass over several is of what comes and goes.
    for count in [DONE, 200] {
        app.count_to(count);
        t.pump_for(Duration::from_millis(50));
    }
    t.pump_for(Duration::from_millis(600));
    // What is still recorded moves a pass to another row, before the tap on it lands.
    t.tap(&find::id("record"));
    t.pump_for(Duration::from_millis(600));
    t.tap(&find::id("table-Call tree"));
    t.pump_for(Duration::from_millis(100));
    let painted = |calls: &[String]| {
        let is_node = |call: &&String| call.starts_with("paint Render");
        calls.iter().filter(is_node).count()
    };
    let tap_the_pass = |t: &mut Tester| {
        let pass = t.rect(&find::text_containing("paint paint pass 1"));
        let marker = LogicalPoint::new(pass.x - 9.0, pass.y + pass.height / 2.0);
        t.perform(&tap_at(marker));
        t.pump_for(Duration::from_millis(100));
    };
    // The way that took the longest stands open from the start, and it may be this one.
    if painted(&calls(&mut t)) > 0 {
        tap_the_pass(&mut t);
    }
    assert_eq!(painted(&calls(&mut t)), 0);

    tap_the_pass(&mut t);
    let opened = calls(&mut t);
    assert!(painted(&opened) > 0, "{opened:?}");

    t.tap(&find::id("table-Events"));
    t.pump_for(Duration::from_millis(100));
    t.tap(&find::id("table-Call tree"));
    t.pump_for(Duration::from_millis(100));
    assert_eq!(painted(&calls(&mut t)), painted(&opened));
}

/// What a person does to the app while it records comes to the time line with the work.
#[test]
fn the_inputs_of_a_recording_are_on_its_time_line() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    let counted = find::text_containing(" inputs").all().first();
    assert!(t.try_expect(&counted, exists()).is_err(), "none was given");

    // The time line was made by the machine's clock, and an input before it is not on it.
    app.press_a_key(Duration::from_mins(1));
    eventually(&mut t, &counted, exists);
    let told = t.read(&counted).name.unwrap_or_default();
    assert!(told.ends_with(" events, 2 inputs"), "{told}");
}

/// The app's and the inspector's windows, where the inspector's file dialogs are answered by a
/// script, with the time line recording.
fn recording_with_dialogs() -> (LookedInto, Tester, ScriptedFileDialogs) {
    let dialogs = ScriptedFileDialogs::new();
    let system = ScriptedSystem::new(ScriptedLauncher::new(), dialogs.clone());
    let (app, inspector) = LookedInto::inspected();
    let window = TestWindow::new(WindowSpec::new(1200, 700)).plugin(system);
    let mut t = Tester::mount_in(inspector, window);
    t.settle();
    t.tap(&find::id("tab-Time line"));
    t.tap(&find::id("record"));
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
    (app, t, dialogs)
}

/// The person who names `path` in the dialog.
fn chooses(path: &Path) -> SaveLocation {
    let file = PickedFile::try_new(path).expect("an absolute path");
    SaveLocation::new(file, None)
}

/// What was recorded is written where the person says, and opened from there it is the same time
/// line, all of it on the chart, with no app to record.
#[test]
fn a_recording_is_saved_to_a_file_and_shown_from_it() {
    let (mut app, mut t, dialogs) = recording_with_dialogs();
    some_frames(&mut app, &mut t);
    t.tap(&find::id("record"));
    t.pump_for(Duration::from_millis(600));
    let told = |t: &mut Tester| {
        let said = t.read(&find::text_containing(" segments, "));
        said.name.unwrap_or_default()
    };
    let recorded = told(&mut t);

    let dir = TempDir::new().expect("a directory");
    let path = dir.path().join("slow.json");
    dialogs.answer_next_save(Ok(Some(chooses(&path))));
    t.tap(&find::id("Save"));
    eventually(&mut t, &find::text_containing("slow.json"), exists);

    let saved = SavedTimeLine::open(&path).expect("it was written");
    let mut t = Tester::mount_in(saved, TestWindow::new(WindowSpec::new(1200, 700)));
    t.settle();
    assert_eq!(told(&mut t), recorded);
    for control in ["record", "follow-work", "Save"] {
        t.expect(&find::id(control), gone());
    }
    let chart = t.rect(&find::id("work"));
    // Several frames are on it and none fills it, as the last one does while an app is followed.
    let widest = filled(&mut t, chart)
        .iter()
        .map(Rect::width)
        .fold(0.0, f64::max);
    assert!(
        widest > 0.0 && widest < chart.width / 2.0,
        "all the frames are shown: {widest}"
    );
}

/// Presses "Save" and waits for the dialog, which stays open.
fn ask_where(t: &mut Tester, dialogs: &ScriptedFileDialogs, nth: usize) {
    t.tap(&find::id("Save"));
    flui_testing::eventually("the dialog came", Duration::from_secs(10), || {
        t.pump_for(Duration::from_millis(20));
        (dialogs.requests().len() >= nth).then_some(())
    });
}

/// A dialog that was called off leaves nothing said, and one that failed says why. One is asked at
/// a time.
#[test]
fn a_file_that_was_not_written_is_told() {
    let (mut app, mut t, dialogs) = recording_with_dialogs();
    work_until_charted(&mut app, &mut t);
    let _held = dialogs.hold();
    ask_where(&mut t, &dialogs, 1);
    t.expect(&find::id("Save"), disabled());
    assert!(dialogs.release_save(Ok(None)));
    eventually(&mut t, &find::id("Save"), enabled);
    t.expect(&find::text_containing("aved"), gone());

    let dir = TempDir::new().expect("a directory");
    let nowhere = dir.path().join("none").join("slow.json");
    ask_where(&mut t, &dialogs, 2);
    assert!(dialogs.release_save(Ok(Some(chooses(&nowhere)))));
    eventually(&mut t, &find::text_containing("Not saved: "), exists);
    t.expect(&find::id("Save"), enabled());
}

/// The saving is the window's: a person who goes to another tab once they said where, or records
/// anew, is told what became of the file all the same.
#[test]
fn a_saving_outlives_the_tab_and_the_recording_it_began_in() {
    let (mut app, mut t, dialogs) = recording_with_dialogs();
    work_until_charted(&mut app, &mut t);
    let _held = dialogs.hold();
    ask_where(&mut t, &dialogs, 1);
    let dir = TempDir::new().expect("a directory");
    let nowhere = dir.path().join("none").join("slow.json");
    assert!(dialogs.release_save(Ok(Some(chooses(&nowhere)))));

    // The dialog holds the window's input until its answer is taken.
    t.pump_for(Duration::from_millis(1));
    t.tap(&find::id("tab-Inspect"));
    t.pump_for(Duration::from_millis(100));
    t.tap(&find::id("tab-Time line"));
    t.tap(&find::id("record"));
    t.pump_for(Duration::from_millis(600));
    t.tap(&find::id("record"));
    eventually(&mut t, &find::text("0 segments, 0 events"), exists);
    let told = find::text_containing("The recording before: Not saved: ");
    eventually(&mut t, &told, exists);
}
