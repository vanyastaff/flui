//! A run of a scroll view goes on while the application is late for its frames (ADR-0637): the
//! window draws the content, the header and the bar along the path the run stated, with no frame of
//! the tree, and the tree takes over from what the window shows.
//!
//! Time passes here without a frame, as it does for an application that is busy, so these tests
//! drive a [`HeadlessHost`]: a `Tester` produces the frames that are due.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::num::NonZeroU64;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{MotionOverride, SharedCurve, curves};
use flui_foundation::geometry::{Offset, Point};
use flui_layer::TrackTime;
use flui_painting::{DrawOp, styling::Color};
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
    PointerPosition, PointerPress, PointerRelease, PointerRole, PointerSample, PointerSource,
    ScrollDelta, ScrollEvent, ScrollPrecision, ScrollUnit,
};
use flui_platform::{EventTime, PlatformInput};
use flui_rendering::testing::frame::shown_commands;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_widgets::prelude::*;
use flui_widgets::{
    CustomScrollView, GestureDetector, ListView, NestedScroll, NestedScrollConnection,
    PinnedHeaderSliver, ScrollController, Scrollbar, SliverList, StickyRows,
};

const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 600.0;
const ROW: f64 = 40.0;
/// The refresh of a window whose display is not known.
const REFRESH: Duration = Duration::from_micros(16_667);
/// The refreshes of 200 ms.
const BUSY: usize = 12;

/// A row that says which it is.
fn row(index: usize) -> impl View + Clone {
    SizedBox::new(WIDTH, ROW).child(Text::new(format!("Order {index}")))
}

/// A list under a pinned header, with a bar that always shows; each row counts its taps.
fn orders(controller: &ScrollController, taps: &Rc<Cell<u32>>) -> impl View + Clone + use<> {
    const ROWS: usize = 500;
    let taps = Rc::clone(taps);
    let list = SliverList::new(
        ROWS,
        ROW,
        Rc::new(move |index| {
            let taps = Rc::clone(&taps);
            (index < ROWS).then(|| {
                GestureDetector::new()
                    .on_tap(move |_| taps.set(taps.get() + 1))
                    .child(row(index))
                    .boxed()
            })
        }),
    );
    let header = PinnedHeaderSliver::new(
        SizedBox::new(WIDTH, 50.0).child(ColoredBox::new(Color::RED).child(Text::new("Orders"))),
    );
    Scrollbar::new(
        CustomScrollView::new((header, list))
            .autofocus(true)
            .controller(controller.clone()),
    )
    .thumb_visibility(true)
}

/// Builds a list that scrolls by the controller and counts the taps on its rows.
type List<'a> = &'a dyn Fn(&ScrollController, &Rc<Cell<u32>>) -> BoxedView;

/// What the window draws.
struct Picture {
    /// The rows and the header, each with its place.
    content: Vec<String>,
    /// The leading end of the thumb of the bar, where there is one.
    thumb: Option<f64>,
}

struct App {
    host: HeadlessHost,
    controller: ScrollController,
    taps: Rc<Cell<u32>>,
}

impl App {
    /// The list under its header, `warm` frames into what `go` starts.
    fn running(go: &dyn Fn(&mut Self), warm: usize) -> Self {
        Self::showing(
            &|controller, taps| orders(controller, taps).boxed(),
            go,
            warm,
        )
    }

    /// What `list` builds, `warm` frames into what `go` starts.
    fn showing(list: List<'_>, go: &dyn Fn(&mut Self), warm: usize) -> Self {
        let controller = ScrollController::new();
        let taps = Rc::default();
        let host = HeadlessHost::new(HeadlessWindow::new(400, 600));
        host.attach(&list(&controller, &taps)).expect("a root");
        let mut app = Self {
            host,
            controller,
            taps,
        };
        app.pump(3);
        go(&mut app);
        app.pump(warm);
        app
    }

    fn pump(&mut self, frames: usize) {
        for _ in 0..frames {
            let _ = self.host.pump(REFRESH);
        }
    }

    /// The application is busy for that many refreshes of the window.
    fn busy(&self, refreshes: usize) {
        for _ in 0..refreshes {
            self.host.advance(REFRESH);
        }
    }

    fn now(&self) -> TrackTime {
        TrackTime::since_epoch(self.host.clock().elapsed())
    }

    /// The time the window shows its tracks at now.
    fn shown_at(&self) -> TrackTime {
        let cadence = self.host.sink().cadence().expect("a frame was shown");
        cadence.tick_drawn_at(self.now())
    }

    /// What the window draws at `at`, with no frame of the tree.
    fn picture(&self, at: TrackTime) -> Picture {
        let version = self.host.sink().version().expect("a scene");
        let window = (version.node(version.root()))
            .and_then(|node| node.content().slots().next())
            .expect("the window's layer");
        let mut thumb = None;
        let mut content: Vec<String> = shown_commands(version, window, at, |_| true)
            .into_iter()
            .filter_map(|shown| {
                let command = shown.command.command();
                let (along, down, _) = command.transform.translation_component();
                match command.op {
                    // A row past an edge is there or not as the tree laid it out.
                    DrawOp::Paragraph { paragraph, .. } => {
                        let text = paragraph.text();
                        let size = paragraph.size();
                        let is_seen = (-size.height < down && down < HEIGHT)
                            && (-size.width < along && along < WIDTH);
                        is_seen.then(|| format!("{text} at {along}, {down}"))
                    }
                    DrawOp::Rect { rect, paint } => {
                        let rect = rect.translate_offset(Offset::new(along, down));
                        let is_bar = rect.width() < 10.0;
                        if is_bar {
                            thumb = Some(rect.top());
                            return None;
                        }
                        Some(format!("{rect:?} {paint:?}"))
                    }
                    DrawOp::Save | DrawOp::Restore => None,
                    op => Some(format!("{op:?} at {along}, {down}")),
                }
            })
            .collect();
        // Of the headers of sections, drawn over the rows, the stuck one is the last in a frame alone.
        if let Some(first) = content.iter().position(|line| line.starts_with("Section")) {
            content[first..].sort();
        }
        Picture { content, thumb }
    }

    /// The offset the window shows the list at.
    fn offset_shown(&self) -> f64 {
        let (position, at) = (self.controller.position(), self.shown_at());
        (position.track()).map_or_else(|| self.controller.pixels(), |track| track.offset_at(at))
    }

    fn sample(&self, y: f64) -> PointerSample {
        let position = PointerPosition::try_new(Point::new(WIDTH / 2.0, y)).expect("finite");
        PointerSample::new(EventTime::from_nanos(self.now().as_nanos()), position)
    }

    fn pointer(kind: PointerKind) -> PointerSource {
        let id = PointerId::new(NonZeroU64::new(7).expect("not zero"));
        PointerSource::new(id, kind).with_role(PointerRole::Primary)
    }

    fn send(&self, event: PointerEvent) {
        self.host.dispatch(PlatformInput::Pointer(event));
    }

    fn down(&self, kind: PointerKind, y: f64) {
        self.send(PointerEvent::Down(PointerPress::new(
            Self::pointer(kind),
            PointerButton::PRIMARY,
            PointerButtons::NONE,
            self.sample(y),
        )));
    }

    fn up(&self, kind: PointerKind, y: f64) {
        self.send(PointerEvent::Up(PointerRelease::new(
            Self::pointer(kind),
            PointerButton::PRIMARY,
            PointerButtons::only(PointerButton::PRIMARY),
            self.sample(y),
        )));
    }

    fn wheel(&self, precision: ScrollPrecision, by: f64) {
        let delta = ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, by).expect("finite");
        let sample = self.sample(300.0);
        let event = ScrollEvent::new(
            Self::pointer(PointerKind::Mouse),
            sample.time,
            sample.position,
            delta,
        );
        self.send(PointerEvent::Scroll(event.with_precision(precision)));
    }

    /// A finger leaves the list coasting down its rows.
    fn fling(&mut self) {
        let kind = PointerKind::Touch;
        self.down(kind, 500.0);
        for step in 1..=4 {
            self.pump(1);
            self.send(PointerEvent::Move(PointerMove::new(
                Self::pointer(kind),
                PointerButtons::only(PointerButton::PRIMARY),
                self.sample(500.0 - 60.0 * f64::from(step)),
            )));
        }
        self.up(kind, 260.0);
    }

    fn page_down(&mut self) {
        let down = KeyState::Down(KeyPress::First);
        let time = EventTime::from_nanos(self.now().as_nanos());
        let event = KeyEvent::new(down, Key::Named(NamedKey::PageDown), Code::PageDown, time);
        self.host.dispatch_key(event);
    }

    fn animate(&mut self) {
        self.controller
            .animate_to(
                900.0,
                Duration::from_millis(400),
                SharedCurve::new(curves::EASE_IN_OUT),
            )
            .expect("outside a build");
    }
}

/// Holds that 200 ms in which the application that shows `list` makes no frame, `warm` frames into
/// what `go` starts, are drawn tick by tick as one that is never late draws them, at no less than
/// `places` places.
fn goes_on_alone(name: &str, list: List<'_>, go: &dyn Fn(&mut App), warm: usize, places: usize) {
    let mut on_time = App::showing(list, go, warm);
    let expected: BTreeMap<u64, Picture> = (0..=BUSY)
        .map(|_| {
            let at = on_time.now();
            let picture = on_time.picture(at);
            on_time.pump(1);
            (at.as_nanos(), picture)
        })
        .collect();
    let app = App::showing(list, go, warm);
    let mut seen = Vec::new();
    for tick in 0..BUSY {
        app.busy(1);
        let at = app.shown_at();
        let picture = app.picture(at);
        let expected = &expected[&at.as_nanos()];
        assert_eq!(picture.content, expected.content, "{name}, tick {tick}");
        // The thumb moves by whole pixels between two frames.
        if let (Some(thumb), Some(expected)) = (picture.thumb, expected.thumb) {
            let apart = (thumb - expected).abs();
            assert!(
                apart <= 0.5,
                "{name}, tick {tick}: the thumb is {apart} off"
            );
        }
        seen.push(picture.content);
    }
    seen.dedup();
    assert!(seen.len() >= places, "{name}: {} places", seen.len());
}

/// A coast, an animation and a wheel's easing of a list under a header go on.
///
/// Red-check: state no path, and every tick shows the last frame.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        path_of(&self.fling)
/// +        path_of(&self.fling).filter(|_| false)
/// ```
#[test]
pub(crate) fn a_run_goes_on_while_the_application_is_busy() {
    let wheel = |app: &mut App| app.wheel(ScrollPrecision::Notched, 400.0);
    let list: List<'_> = &|controller, taps| orders(controller, taps).boxed();
    goes_on_alone("a coast", list, &App::fling, 8, 11);
    goes_on_alone("an animation", list, &App::animate, 8, 11);
    // The easing of a wheel lasts 150 ms.
    goes_on_alone("a wheel", list, &wheel, 2, 6);
    goes_on_alone("a key", list, &App::page_down, 1, 4);
}

/// The headers of sections take each other's place as the sections pass.
#[test]
pub(crate) fn sections_change_their_header_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        let sections = StickyRows::try_new((0..100).step_by(4)).expect("rising");
        let build = |index| {
            let text = if index % 4 == 0 { "Section" } else { "Order" };
            let text = Text::new(format!("{text} {index}"));
            Some(SizedBox::new(WIDTH, ROW).child(text).boxed())
        };
        ListView::builder(100, ROW, build)
            .sticky_rows(sections)
            .controller(controller.clone())
            .boxed()
    };
    goes_on_alone("a coast", list, &App::fling, 8, 11);
    goes_on_alone("an animation", list, &App::animate, 8, 11);
}

/// A list that runs to the left goes on as one that runs down does.
#[test]
pub(crate) fn a_sideways_list_goes_on_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        ListView::builder(100, ROW, |index| Some(row(index).boxed()))
            .scroll_direction(Axis::Horizontal)
            .reverse(true)
            .controller(controller.clone())
            .boxed()
    };
    goes_on_alone("an animation", list, &App::animate, 8, 11);
}

/// A list whose application is busy for a second stops where its rows end and shows no empty window.
#[test]
pub(crate) fn a_long_freeze_leaves_the_window_full_of_rows() {
    let app = App::running(&App::fling, 20);
    let whole = app.picture(app.shown_at()).content.len();
    let mut offset = app.offset_shown();
    for tick in 0..60 {
        app.busy(1);
        let content = app.picture(app.shown_at()).content;
        assert!(content.len() >= whole - 1, "tick {tick}: {content:#?}");
        let went = app.offset_shown();
        assert!(went >= offset, "tick {tick}: back from {offset} to {went}");
        offset = went;
    }
}

/// A list under a connection of the application's, which may take a part of each step, goes nowhere
/// without it.
///
/// Red-check: ask nobody.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            || self.node.is_under_user_connection()
/// +            || false
/// ```
#[test]
pub(crate) fn a_list_under_a_connection_waits_for_the_application() {
    struct Listens;
    impl NestedScrollConnection for Listens {}
    let list: List<'_> =
        &|controller, taps| NestedScroll::new(Rc::new(Listens), orders(controller, taps)).boxed();
    let app = App::showing(list, &App::fling, 8);
    let stands = app.controller.pixels();
    assert!(stands > 0.0, "the list coasts");
    app.busy(BUSY);
    assert_eq!(app.offset_shown(), stands);
}

/// A finger that comes down while the application is busy stops the list where the window shows it
/// when the application wakes, not where its last frame left it, and the list stays there.
///
/// Red-check: take no run for late, and the press brings the list back.
/// ```diff
/// src/scroll/run_path.rs
/// -    (shown >= late_from).then(|| {
/// +    (shown >= late_from && false).then(|| {
/// ```
#[test]
pub(crate) fn a_press_in_a_freeze_stops_the_list_where_it_is_shown() {
    let mut app = App::running(&App::fling, 8);
    let before = app.controller.pixels();
    app.busy(BUSY);
    let shown = app.offset_shown();
    assert!(shown > before + 100.0, "{before} went on to {shown}");
    app.down(PointerKind::Touch, 300.0);
    let stands = app.controller.pixels();
    let refresh = shown - before;
    assert!(
        stands >= shown && stands - shown < refresh / 6.0,
        "shown at {shown}, stopped at {stands}"
    );
    app.pump(1);
    app.busy(BUSY);
    assert_eq!(app.offset_shown(), stands, "nothing moves under the finger");
    app.up(PointerKind::Touch, 300.0);
    assert_eq!(app.taps.get(), 0, "the press caught the list");
}

/// What the wheel adds while the application is busy is added to what the window shows.
#[test]
pub(crate) fn a_wheel_in_a_freeze_goes_on_from_what_is_shown() {
    let mut app = App::running(&App::fling, 8);
    app.busy(BUSY);
    let shown = app.offset_shown();
    app.wheel(ScrollPrecision::Precise, 10.0);
    let stands = app.controller.pixels();
    assert!(
        stands >= shown + 10.0 && stands < shown + 60.0,
        "shown at {shown}, then {stands}"
    );
    app.pump(1);
    assert_eq!(
        app.controller.pixels(),
        stands,
        "the wheel stopped the coast"
    );
}

/// A click on rows that went on by themselves, in the easing of a wheel, which a press does not
/// stop, reaches none of those laid out there; once the application has made a frame it does.
#[test]
pub(crate) fn a_click_in_a_freeze_reaches_no_row_that_is_not_shown_there() {
    let wheel = |app: &mut App| app.wheel(ScrollPrecision::Notched, 400.0);
    let mut app = App::running(&wheel, 2);
    let click = |app: &App| {
        app.down(PointerKind::Mouse, 300.0);
        app.up(PointerKind::Mouse, 300.0);
        app.taps.get()
    };
    app.busy(BUSY);
    assert_eq!(click(&app), 0, "the row under the click is another one");
    app.pump(20);
    assert_eq!(click(&app), 1);
}

/// A run that does not take the time it states, with motion reduced, goes nowhere by itself.
#[test]
pub(crate) fn a_run_with_motion_reduced_does_not_go_on() {
    let mut app = App::running(&App::fling, 8);
    app.host.set_motion_override(MotionOverride::Reduce);
    app.pump(1);
    let stands = app.controller.pixels();
    app.busy(BUSY);
    assert_eq!(app.offset_shown(), stands);
}
