//! A person records the time line of the app's work and goes through its segments.

use std::time::{Duration, Instant};

use flui::geometry::Rect;
use flui::testing::LogicalPoint;
use flui::testing::scenario::gesture::tap_at;
use flui::testing::scenario::matcher::exists;
use flui::testing::scenario::{TestWindow, Tester, WindowSpec, find};

use crate::app::LookedInto;
use crate::window::{eventually, filled};

/// The app, and the inspector's window with the time line recording.
fn recording() -> (LookedInto, Tester) {
    let (app, inspector) = LookedInto::inspected();
    let mut t = Tester::mount_in(inspector, TestWindow::new(WindowSpec::new(1200, 700)));
    t.settle();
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
    assert!(told.starts_with("phase frame, "), "{told}");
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
