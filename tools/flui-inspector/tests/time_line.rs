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

/// A frame chosen in the strip over the chart is the one the chart shows, until the last one is
/// followed again.
#[test]
fn a_frame_chosen_in_the_strip_is_shown_on_the_chart() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    let strip = t.rect(&find::id("frames"));
    let last = LogicalPoint::new(strip.x + strip.width - 2.0, strip.y + strip.height / 2.0);
    t.perform(&tap_at(last));
    // The recording learns the number of a frame a little after its work.
    let began = Instant::now();
    while !chosen(&mut t).starts_with("frame ") {
        assert!(began.elapsed() < Duration::from_secs(10), "no frame came");
        t.pump_for(Duration::from_millis(50));
    }
    let told = t.read(&find::id("frames")).value.unwrap_or_default();
    let number = |told: &str| told.split([' ', ',', ':']).nth(1).map(str::to_owned);
    assert_eq!(number(&chosen(&mut t)), number(&told), "{told}");

    t.tap(&find::id("follow-work"));
    t.pump_for(Duration::from_millis(100));
    assert_eq!(chosen(&mut t), "", "the last frame is followed again");
}

/// Under the chart stand the bar that a click chose and what took the most of its frame.
#[test]
fn a_chosen_bar_is_told_with_what_its_frame_went_to() {
    let (mut app, mut t) = recording();
    work_until_charted(&mut app, &mut t);
    t.expect(&find::text("Point at a bar to see what it is"), exists());

    let chart = t.rect(&find::id("work"));
    let bars = filled(&mut t, chart).into_iter();
    let whole = bars.max_by(|one, other| one.width().total_cmp(&other.width()));
    let whole = whole.expect("the frame's own bar");
    let at = LogicalPoint::new(whole.left() + 2.0, whole.top() + whole.height() / 2.0);
    t.perform(&tap_at(at));
    t.pump_for(Duration::from_millis(100));
    let told = chosen(&mut t);
    assert!(told.starts_with("frame "), "{told}");
    let (name, _) = told.split_once(',').expect("a name and a time");
    t.expect(&find::text(name), exists());
    t.expect(&find::text("Heaviest in the frame"), exists());
}
