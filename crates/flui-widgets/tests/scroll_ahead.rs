//! A run of a scroll view goes on while the application is late for its frames (ADR-0639): the
//! window draws the content, the header and the bar along the path the run stated, with no frame of
//! the tree, and the tree takes over from what the window shows.
//!
//! Time passes here without a frame, as it does for an application that is busy, so these tests
//! drive a [`HeadlessHost`]: a `Tester` produces the frames that are due.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::num::{NonZeroU32, NonZeroU64};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{MotionOverride, SharedCurve, curves};
use flui_foundation::geometry::{Offset, Point, Radius};
use flui_foundation::{ValueListenable, ValueNotifier};
use flui_layer::TrackTime;
use flui_painting::{
    DrawOp,
    styling::{BorderRadius, Color},
};
use flui_platform::input::pointer::{
    PointerButton, PointerButtons, PointerEvent, PointerId, PointerKind, PointerMove,
    PointerPosition, PointerPress, PointerRelease, PointerRole, PointerSample, PointerSource,
    ScrollDelta, ScrollEvent, ScrollPrecision, ScrollUnit,
};
use flui_platform::{EventTime, PlatformInput};
use flui_rendering::testing::frame::shown_commands;
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_view::BuildContext;
use flui_view::element::SliverPersistentHeaderDelegate;
use flui_widgets::prelude::*;
use flui_widgets::{
    BouncingScrollPhysics, Column, CustomScrollView, FloatingHeaderSnapMode, GestureDetector,
    ItemExtentDelegate, ItemExtentDimensions, ListView, ListWheelController, ListWheelScrollView,
    NestedScroll, NestedScrollConnection, PinnedHeaderSliver, ScrollController, Scrollbar,
    SingleChildScrollView, SliverClipRRect, SliverCrossAxisGroup, SliverCrossAxisItem,
    SliverFillRemainingWithScrollable, SliverFloatingHeader, SliverList, SliverMainAxisGroup,
    SliverPadding, SliverPersistentHeader, SliverVariedExtentList, StickyRows,
    ValueListenableBuilder,
};

#[path = "scroll_ahead/asleep.rs"]
mod asleep;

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
        (position.track_shown())
            .map_or_else(|| self.controller.pixels(), |track| track.offset_at(at))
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

    /// A finger that came down at `from` moves by `by` in each of `steps` frames.
    fn hold(&mut self, from: f64, steps: u32, by: f64) {
        let kind = PointerKind::Touch;
        self.down(kind, from);
        for step in 1..=steps {
            self.pump(1);
            self.send(PointerEvent::Move(PointerMove::new(
                Self::pointer(kind),
                PointerButtons::only(PointerButton::PRIMARY),
                self.sample(from + by * f64::from(step)),
            )));
        }
    }

    /// As [`hold`](Self::hold), and the finger is lifted in its motion.
    fn drag(&mut self, from: f64, steps: u32, by: f64) {
        self.hold(from, steps, by);
        self.up(PointerKind::Touch, from + by * f64::from(steps));
    }

    /// A finger leaves the list coasting down its rows.
    fn fling(&mut self) {
        self.drag(500.0, 4, -60.0);
    }

    fn animate(&mut self) {
        self.animate_to(900.0, 400);
    }

    fn jump_to(&self, offset: f64) {
        self.controller.jump_to(offset).expect("outside a build");
    }

    /// From rest at `from` to `to` in `millis`.
    fn run(&mut self, from: f64, to: f64, millis: u64) {
        self.jump_to(from);
        self.pump(2);
        self.animate_to(to, millis);
    }

    fn animate_to(&self, target: f64, millis: u64) {
        let curve = SharedCurve::new(curves::EASE_IN_OUT);
        self.controller
            .animate_to(target, Duration::from_millis(millis), curve)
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
        assert_eq!(picture.thumb.is_some(), expected.thumb.is_some(), "{name}");
        // The thumb moves by whole pixels between two frames, and the path is not exact.
        if let (Some(thumb), Some(expected)) = (picture.thumb, expected.thumb) {
            let apart = (thumb - expected).abs();
            assert!(
                apart <= 0.55,
                "{name}, tick {tick}: the thumb is {apart} off"
            );
        }
        seen.push(picture.content);
    }
    seen.dedup();
    assert!(seen.len() >= places, "{name}: {} places", seen.len());
}

/// Holds that 200 ms in which the application that shows `list` makes no frame, `warm` frames into
/// what `go` starts, show in each tick what a layout at the offset shown would, and that the run has
/// come to `stops_at` by then, short of where it would be.
fn stops_short(name: &str, list: List<'_>, go: &dyn Fn(&mut App), warm: usize, stops_at: f64) {
    let app = App::showing(list, go, warm);
    for tick in 0..BUSY {
        app.busy(1);
        let shown = app.offset_shown();
        let still = App::showing(list, &|app| app.jump_to(shown), 2);
        assert_eq!(
            app.picture(app.shown_at()).content,
            still.picture(still.shown_at()).content,
            "{name}, tick {tick}, at {shown}"
        );
    }
    assert_eq!(app.offset_shown(), stops_at, "{name}");
}

/// Holds that the list stands while the application that shows it makes no frame, `warm` frames into
/// what `go` starts, and goes on with the next one.
fn waits(name: &str, list: List<'_>, go: &dyn Fn(&mut App), warm: usize) {
    let mut app = App::showing(list, go, warm);
    let stood = app.picture(app.shown_at()).content;
    app.busy(BUSY);
    assert_eq!(app.picture(app.shown_at()).content, stood, "{name}");
    app.pump(1);
    assert_ne!(app.picture(app.shown_at()).content, stood, "{name}");
}

/// A finger pulls the content past its start and lets it go there, with no speed of its own.
fn pull(app: &mut App) {
    app.hold(100.0, 6, 60.0);
    app.pump(20);
    app.up(PointerKind::Touch, 460.0);
}

/// A coast, an animation and a wheel's easing of a list under a header go on.
///
/// Red-check: state no path, and every tick shows the last frame.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        (failure.contain(|| path_of(&self.fling, self.sleeps_through(run)))).flatten()
/// +        (failure.contain(|| path_of(&self.fling, self.sleeps_through(run)))).flatten().filter(|_| false)
/// ```
#[test]
pub(crate) fn a_run_goes_on_while_the_application_is_busy() {
    let wheel = |app: &mut App| app.wheel(ScrollPrecision::Notched, 400.0);
    let list: List<'_> = &|controller, taps| orders(controller, taps).boxed();
    let back = |app: &mut App| {
        app.controller.jump_to(2000.0).expect("outside a build");
        app.pump(2);
        app.animate_to(1100.0, 400);
    };
    let short = |app: &mut App| app.animate_to(150.0, 200);
    goes_on_alone("a coast", list, &App::fling, 8, 11);
    goes_on_alone("an animation", list, &App::animate, 10, 11);
    // The easing of a wheel lasts 150 ms.
    goes_on_alone("a wheel", list, &wheel, 2, 6);
    goes_on_alone("a run back", list, &back, 10, 11);
    // No frame has shown a step of it, and the rows it is to show are there.
    goes_on_alone("a first frame", list, &short, 1, 8);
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
    goes_on_alone("an animation", list, &App::animate, 10, 11);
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
    goes_on_alone("an animation", list, &App::animate, 10, 11);
}

/// A list whose application is busy for a second early in a coast stops where its rows end, short of
/// where the coast leads, and shows no empty window.
///
/// Red-check: go on past them.
/// ```diff
/// /crates/flui-layer/src/track/scroll.rs
/// -        (self.offset + self.path.gone_at(at)).max(least).min(most)
/// +        (self.offset + self.path.gone_at(at)).max(least).min(most.max(f64::MAX))
/// ```
#[test]
pub(crate) fn a_long_freeze_leaves_the_window_full_of_rows() {
    let app = App::running(&App::fling, 2);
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
    let track = app.controller.position().track_shown().expect("a path");
    let leads_to = app.controller.pixels() + track.path().extent().1;
    assert!(offset < leads_to - ROW, "{offset} of {leads_to}");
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
/// -    track.is_ahead_at(shown).then(|| {
/// +    (track.is_ahead_at(shown) && false).then(|| {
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

/// A header of one extent.
#[derive(Debug)]
struct Plain(&'static str);

impl SliverPersistentHeaderDelegate for Plain {
    fn build(&self, _: &dyn BuildContext, _: f64, _: bool) -> BoxedView {
        SizedBox::new(WIDTH, 50.0).child(Text::new(self.0)).boxed()
    }

    fn min_extent(&self) -> f64 {
        50.0
    }

    fn max_extent(&self) -> f64 {
        50.0
    }
}

/// A header that shrinks from 150 to 50 under the edge.
#[derive(Debug)]
struct Shrinking;

impl SliverPersistentHeaderDelegate for Shrinking {
    fn build(&self, _: &dyn BuildContext, _: f64, _: bool) -> BoxedView {
        ColoredBox::new(Color::RED).boxed()
    }

    fn min_extent(&self) -> f64 {
        50.0
    }

    fn max_extent(&self) -> f64 {
        150.0
    }
}

fn rows(named: &'static str, count: usize) -> SliverList {
    let build = move |index| {
        let text = Text::new(format!("{named} {index}"));
        (index < count).then(|| SizedBox::new(WIDTH, ROW).child(text).boxed())
    };
    SliverList::new(count, ROW, Rc::new(build))
}

/// Headers of each kind come in from past the edge of the window, and keep their place or leave it.
///
/// Red-check: paint none of those past the edge.
/// ```diff
/// /crates/flui-objects/src/sliver/sliver_persistent_header.rs
/// -        constraints.calculate_cache_offset(0.0, max_extent)
/// +        0.0
/// ```
#[test]
pub(crate) fn headers_of_each_kind_come_in_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        let header = |named| SliverPersistentHeader::new(Plain(named));
        CustomScrollView::new((
            header("first").pinned(true),
            rows("a", 16),
            header("floating").floating(true),
            rows("b", 3),
            header("both").floating(true).pinned(true),
            rows("c", 3),
            header("pinned").pinned(true),
            rows("d", 3),
            header("passing"),
            rows("e", 60),
        ))
        .controller(controller.clone())
        .boxed()
    };
    goes_on_alone(
        "an animation",
        list,
        &|app| app.animate_to(300.0, 300),
        2,
        8,
    );
    let back = |app: &mut App| {
        app.controller.jump_to(700.0).expect("outside a build");
        app.pump(2);
        app.animate_to(450.0, 300);
    };
    goes_on_alone("a run back", list, &back, 2, 8);
    // Each comes up to the one pinned before it.
    let under_the_first = |app: &mut App| {
        app.controller.jump_to(660.0).expect("outside a build");
        app.pump(2);
        app.animate_to(900.0, 300);
    };
    goes_on_alone("a run on", list, &under_the_first, 2, 8);
}

/// The slivers before the center grow the other way, their headers with them.
#[test]
pub(crate) fn a_list_that_grows_both_ways_goes_on_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        let header = |named| SliverPersistentHeader::new(Plain(named)).pinned(true);
        CustomScrollView::new((
            rows("up", 60),
            header("above"),
            header("below"),
            rows("down", 60),
        ))
        .center(Some(2))
        .controller(controller.clone())
        .boxed()
    };
    let up = |app: &mut App| app.animate_to(-700.0, 400);
    goes_on_alone("a run up", list, &up, 10, 11);
    goes_on_alone("a run down", list, &App::animate, 10, 11);
}

/// A run from after the center to before it shows the slivers before the center where they stand.
#[test]
pub(crate) fn what_grows_before_the_center_comes_in_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        CustomScrollView::new((rows("up", 60), rows("down", 60)))
            .center(Some(1))
            .controller(controller.clone())
            .boxed()
    };
    let back = |app: &mut App| app.run(200.0, -300.0, 400);
    goes_on_alone("a run back", list, &back, 8, 11);
}

/// What holds other slivers brings them in from where they stand in the content.
///
/// Red-check: leave those of a group at the edge of the window.
/// ```diff
/// /crates/flui-objects/src/sliver/sliver_main_axis_group.rs
/// -                scroll_offset - constraints.scroll_offset
/// +                child_paint_offset
/// ```
#[test]
pub(crate) fn what_holds_other_slivers_brings_them_in_while_the_application_is_busy() {
    let group: List<'_> = &|controller, _| {
        CustomScrollView::new((
            rows("before", 16),
            SliverMainAxisGroup::new((rows("title", 1), rows("a", 2), rows("b", 60))),
        ))
        .controller(controller.clone())
        .boxed()
    };
    let on = |app: &mut App| app.run(0.0, 400.0, 400);
    goes_on_alone("a group", group, &on, 6, 11);
    let padding: List<'_> = &|controller, _| {
        CustomScrollView::new((
            rows("before", 16),
            SliverPadding::all(24.0).child(rows("a", 60)),
        ))
        .controller(controller.clone())
        .boxed()
    };
    goes_on_alone("a padding", padding, &on, 6, 11);
    let upwards: List<'_> = &|controller, _| {
        CustomScrollView::new((
            rows("before", 16),
            SliverPadding::all(24.0).child(rows("a", 60)),
        ))
        .reverse(true)
        .controller(controller.clone())
        .boxed()
    };
    goes_on_alone("a padding upwards", upwards, &on, 6, 11);
}

/// Each row takes [`ROW`].
#[derive(Debug)]
struct Even;

impl ItemExtentDelegate for Even {
    fn extent(&self, _: usize, _: &ItemExtentDimensions) -> f64 {
        ROW
    }

    fn should_relayout(&self, _: &dyn ItemExtentDelegate) -> bool {
        false
    }
}

/// A header that comes in after a list of sections is held below no header of a section: those leave
/// with their list.
#[test]
pub(crate) fn a_header_after_a_list_of_sections_comes_to_the_edge_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        let build = |index| {
            let text = Text::new(format!("Order {index}"));
            (index < 20).then(|| SizedBox::new(WIDTH, ROW).child(text).boxed())
        };
        let sections = StickyRows::try_new((0..20).step_by(4)).expect("rising");
        CustomScrollView::new((
            SliverVariedExtentList::builder(20, Even, build).sticky_rows(sections),
            SliverPersistentHeader::new(Plain("after")).pinned(true),
            rows("a", 60),
        ))
        .controller(controller.clone())
        .boxed()
    };
    let on = |app: &mut App| app.run(650.0, 900.0, 400);
    goes_on_alone("a run on", list, &on, 4, 11);
}

/// A pinned header after the center stands where it is laid out as the window is scrolled back to the
/// one before the center, and that one comes down with its slivers.
#[test]
pub(crate) fn headers_on_both_sides_of_the_center_part_while_the_application_is_busy() {
    let list: List<'_> = &|controller, _| {
        let header = |named| SliverPersistentHeader::new(Plain(named)).pinned(true);
        CustomScrollView::new((
            rows("up", 60),
            header("above"),
            header("below"),
            rows("down", 60),
        ))
        .center(Some(2))
        .controller(controller.clone())
        .boxed()
    };
    let back = |app: &mut App| app.run(150.0, -300.0, 400);
    goes_on_alone("a run back", list, &back, 6, 11);
    let on = |app: &mut App| app.run(-300.0, 150.0, 400);
    goes_on_alone("a run on", list, &on, 6, 11);
}

/// Content pulled past its start springs back under its first header, of whichever kind.
///
/// Red-check: let a header that leaves with the content go with it here too.
/// ```diff
/// /crates/flui-objects/src/sliver/kept_place.rs
/// -    stays_when_pulled(constraints).then(|| {
/// +    (stays_when_pulled(constraints) && false).then(|| {
/// ```
#[test]
pub(crate) fn content_springs_back_under_its_header_while_the_application_is_busy() {
    for (name, floats, pins) in [
        ("passing", false, false),
        ("pinned", false, true),
        ("floating", true, false),
        ("both", true, true),
    ] {
        let list: List<'_> = &|controller, _| {
            let header = SliverPersistentHeader::new(Plain(name));
            CustomScrollView::new((header.floating(floats).pinned(pins), rows("a", 60)))
                .physics(Rc::new(BouncingScrollPhysics::new()))
                .controller(controller.clone())
                .boxed()
        };
        goes_on_alone(name, list, &pull, 2, 6);
        // One more stands below a pinned one.
        let list: List<'_> = &|controller, _| {
            let header = SliverPersistentHeader::new(Plain(name));
            CustomScrollView::new((
                SliverPersistentHeader::new(Plain("first")).pinned(true),
                header.floating(floats).pinned(pins),
                rows("a", 60),
            ))
            .physics(Rc::new(BouncingScrollPhysics::new()))
            .controller(controller.clone())
            .boxed()
        };
        goes_on_alone(&format!("{name} below another"), list, &pull, 2, 6);
    }
}

/// The content stops where a header begins to change under the edge, which only a layout draws.
///
/// Red-check: let the content go on.
/// ```diff
/// /crates/flui-objects/src/sliver/viewport/way.rs
/// -            reach_of(rows.1, range.max(), ends.max()).min(pixels.max(shown + self.moves.on())),
/// +            reach_of(rows.1, range.max(), ends.max()),
/// ```
#[test]
pub(crate) fn content_stops_where_a_header_changes_while_the_application_is_busy() {
    let shrinking: List<'_> = &|controller, _| {
        CustomScrollView::new((
            rows("before", 5),
            SliverPersistentHeader::new(Shrinking).pinned(true),
            rows("a", 60),
        ))
        .controller(controller.clone())
        .boxed()
    };
    let on = |app: &mut App| app.run(0.0, 400.0, 400);
    stops_short("a header that shrinks", shrinking, &on, 6, 200.0);
    let back = |app: &mut App| app.run(700.0, 200.0, 400);
    stops_short("the same on the way back", shrinking, &back, 6, 350.0);
    // The end of the first group is 290 from the start, and its header is pushed 50 before that.
    let pushed: List<'_> = &|controller, _| {
        let group = |named| {
            let header = SliverPersistentHeader::new(Plain(named)).pinned(true);
            SliverMainAxisGroup::new((header, rows(named, 6)))
        };
        CustomScrollView::new((group("a"), group("b"), rows("c", 60)))
            .controller(controller.clone())
            .boxed()
    };
    stops_short("a header pushed off", pushed, &on, 6, 240.0);
}

/// A pinned header that a floating one carries waits for a frame, as do rows that give way to one that
/// comes back.
///
/// Red-check: let what is pinned stay where it is laid out.
/// ```diff
/// /crates/flui-objects/src/sliver/kept_place.rs
/// -            MovesAlong::NOT
/// +            MovesAlong::FREELY
/// ```
#[test]
pub(crate) fn what_a_floating_header_carries_waits_for_the_application() {
    // A finger sends the list back to its start, and the bar is shown in part.
    let back = |app: &mut App| {
        app.jump_to(1500.0);
        app.pump(2);
        app.drag(100.0, 4, 20.0);
    };
    let bar = || {
        let bar = SizedBox::new(WIDTH, 150.0).child(Text::new("floating"));
        SliverFloatingHeader::new(bar)
    };
    let pinned: List<'_> = &|controller, _| {
        let header = SliverPersistentHeader::new(Plain("pinned")).pinned(true);
        CustomScrollView::new((bar(), header, rows("a", 60)))
            .controller(controller.clone())
            .boxed()
    };
    waits("a pinned header", pinned, &back, 1);
    let gives_way: List<'_> = &|controller, _| {
        let bar = bar().snap_mode(FloatingHeaderSnapMode::Scroll);
        CustomScrollView::new((bar, rows("a", 60)))
            .controller(controller.clone())
            .boxed()
    };
    waits("rows that give way", gives_way, &back, 1);
}

/// What lies behind the edge holds up nothing, and a sliver that takes what is left of the window is
/// laid out again as it does.
#[test]
pub(crate) fn only_what_changes_in_the_window_waits_for_the_application() {
    let clipped: List<'_> = &|controller, _| {
        let card = SliverClipRRect::new(BorderRadius::all(Radius::circular(12.0)), rows("card", 5));
        CustomScrollView::new((card, rows("a", 100)))
            .controller(controller.clone())
            .boxed()
    };
    let past_it = |app: &mut App| app.run(400.0, 1200.0, 400);
    goes_on_alone("past a clip", clipped, &past_it, 8, 11);
    let fills: List<'_> = &|controller, _| {
        let rest = ColoredBox::new(Color::RED);
        CustomScrollView::new((
            rows("a", 5),
            SliverFillRemainingWithScrollable::new().child(rest),
        ))
        .controller(controller.clone())
        .boxed()
    };
    let on = |app: &mut App| app.run(0.0, 150.0, 400);
    waits("a sliver that fills the window", fills, &on, 6);
}

/// The end of side by side tracks pushes a header that one of them pins.
#[test]
pub(crate) fn a_header_beside_a_list_stops_where_their_end_pushes_it() {
    let list: List<'_> = &|controller, _| {
        let header = SliverPersistentHeader::new(Plain("beside")).pinned(true);
        let tracks = SliverCrossAxisGroup::new((
            SliverCrossAxisItem::flex(NonZeroU32::MIN, header),
            SliverCrossAxisItem::flex(NonZeroU32::MIN, rows("a", 7)),
        ));
        CustomScrollView::new((tracks, rows("b", 60)))
            .controller(controller.clone())
            .boxed()
    };
    let on = |app: &mut App| app.run(0.0, 400.0, 400);
    // The end is 280 from the start, and the header is 50 long.
    stops_short("a header beside a list", list, &on, 6, 230.0);
}

/// Content laid out whole, and a list that takes the extent of its rows, go on too.
#[test]
pub(crate) fn every_viewport_goes_on_while_the_application_is_busy() {
    let whole: List<'_> = &|controller, _| {
        let rows: Vec<BoxedView> = (0..60).map(|index| row(index).boxed()).collect();
        SingleChildScrollView::new()
            .controller(controller.clone())
            .child(Column::new(rows))
            .boxed()
    };
    goes_on_alone("a single child", whole, &App::animate, 1, 11);
    let wrapped: List<'_> = &|controller, _| {
        ListView::builder(100, ROW, |index| Some(row(index).boxed()))
            .shrink_wrap(true)
            .controller(controller.clone())
            .boxed()
    };
    goes_on_alone("a list that wraps", wrapped, &App::animate, 10, 11);
}

/// A list whose items are shown by where they stand in it waits for a frame: no move of the picture
/// is one of it at another offset.
///
/// Red-check: say nothing of it.
/// ```diff
/// /crates/flui-objects/src/sliver/wheel/render.rs
/// -            .with_moves_along(MovesAlong::NOT)
/// +            .with_moves_along(MovesAlong::FREELY)
/// ```
#[test]
pub(crate) fn a_drum_waits_for_the_application() {
    let drum = ListWheelController::new();
    let of_drum = drum.clone();
    let list: List<'_> = &move |_, _| {
        ListWheelScrollView::builder(100, ROW, |index| Text::new(format!("Order {index}")))
            .controller(of_drum.clone())
            .boxed()
    };
    let turn = |_: &mut App| {
        let curve = SharedCurve::new(curves::EASE_IN_OUT);
        drum.animate_to_item(20, Duration::from_millis(400), curve)
            .expect("outside a build");
    };
    let mut app = App::showing(list, &turn, 8);
    let stood = app.picture(app.shown_at()).content;
    app.busy(BUSY);
    assert_eq!(app.picture(app.shown_at()).content, stood);
    app.pump(1);
    assert_ne!(app.picture(app.shown_at()).content, stood, "it turns");
}

type Stall = Rc<RefCell<Option<Box<dyn FnOnce()>>>>;

/// How many rows a list has, which changes under it.
struct Count {
    rows: Rc<Cell<usize>>,
    changed: Rc<ValueNotifier<()>>,
    /// What the next build of the list is busy with.
    stall: Stall,
}

impl Count {
    fn new(rows: usize) -> Self {
        Self {
            rows: Rc::new(Cell::new(rows)),
            changed: Rc::new(ValueNotifier::new(())),
            stall: Stall::default(),
        }
    }

    fn set(&self, rows: usize) {
        self.rows.set(rows);
        self.changed.notify();
    }

    fn list(&self, controller: &ScrollController) -> BoxedView {
        let changed = Rc::clone(&self.changed) as Rc<dyn ValueListenable<()>>;
        let (rows, controller) = (Rc::clone(&self.rows), controller.clone());
        let stall = Rc::clone(&self.stall);
        ValueListenableBuilder::new(changed, move |_, (), _| {
            if let Some(stall) = stall.take() {
                stall();
            }
            let count = rows.get();
            let build = move |index| (index < count).then(|| row(index).boxed());
            ListView::builder(count, ROW, build)
                .controller(controller.clone())
                .boxed()
        })
        .boxed()
    }
}

/// A list cut short in the frame the application froze in does not go on past its new end.
#[test]
pub(crate) fn a_list_cut_short_stops_at_its_end_while_the_application_is_busy() {
    let count = Count::new(500);
    let mut app = App::showing(&|controller, _| count.list(controller), &App::fling, 8);
    // Its last row is a little below the window.
    let rows = (0..500_u32)
        .find(|&rows| f64::from(rows) * ROW > app.controller.pixels() + HEIGHT + ROW)
        .expect("one of them");
    count.set(rows as usize);
    app.pump(1);
    let end = app.controller.position().max_scroll_extent();
    assert_eq!(end, f64::from(rows) * ROW - HEIGHT);
    for _ in 0..BUSY {
        app.busy(1);
        assert!(app.offset_shown() <= end, "{}", app.offset_shown());
    }
    app.pump(30);
    assert_eq!(app.controller.pixels(), end);
}

/// A list that grows in the frame that is late, by which time the path stated in it came to the old end,
/// coasts on into the new rows.
///
/// Red-check: go on at the speed of the path, which is none there.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            let late = late.filter(|_| min < pixels && pixels < max);
/// +            let _ = (min, max, pixels);
/// ```
#[test]
pub(crate) fn a_list_that_grows_in_a_late_frame_coasts_on() {
    let count = Count::new(40);
    let mut app = App::showing(&|controller, _| count.list(controller), &App::fling, 1);
    let end = app.controller.position().max_scroll_extent();
    while app.controller.pixels() < end - 200.0 {
        app.pump(1);
    }
    let clock = app.host.clock().clone();
    *count.stall.borrow_mut() = Some(Box::new(move || clock.advance(REFRESH * 12)));
    count.set(500);
    app.pump(4);
    assert!(
        app.controller.pixels() > end + ROW,
        "{} past {end}",
        app.controller.pixels()
    );
}

/// The estimate of a row is wrong, so the extents change after each frame and the coast is begun anew;
/// a press stops the list where the window shows it all the same.
#[test]
pub(crate) fn a_press_finds_a_list_whose_extents_change_where_it_is_shown() {
    let list: List<'_> = &|controller, _| {
        ListView::builder(500, ROW, |index| {
            Some(SizedBox::new(WIDTH, ROW + 15.0).child(row(index)).boxed())
        })
        .controller(controller.clone())
        .boxed()
    };
    let app = App::showing(list, &App::fling, 8);
    let before = app.controller.pixels();
    app.busy(BUSY);
    let content = app.picture(app.shown_at()).content;
    let shown = app.offset_shown();
    assert!(shown > before + 50.0, "{before} went on to {shown}");
    app.down(PointerKind::Touch, 300.0);
    let stands = app.controller.pixels();
    assert!(
        stands >= shown && stands < shown + 60.0,
        "shown at {shown}, stopped at {stands}: {content:#?}"
    );
}

/// The thumb is taken where the window shows it, and goes from there by what the pointer went since the
/// drag was told from a click.
///
/// Red-check: take it where the last frame drew it.
/// ```diff
/// src/scroll/scrollbar.rs
/// -        self.geometry_at(self.shown()?.controller.pixels_on_screen())
/// +        self.geometry_at(self.shown()?.controller.pixels())
/// ```
#[test]
pub(crate) fn the_thumb_is_taken_where_it_is_shown_in_a_freeze() {
    let mut app = App::running(&App::fling, 20);
    app.busy(BUSY);
    let (before, shown) = (app.controller.pixels(), app.offset_shown());
    let thumb = app.picture(app.shown_at()).thumb.expect("a bar");
    // Near its end, where the one of the last frame does not reach.
    let grabbed = thumb + 15.0;
    let along = WIDTH - Scrollbar::DEFAULT_THICKNESS / 2.0;
    let at = |app: &App, y: f64| {
        let position = PointerPosition::try_new(Point::new(along, y)).expect("finite");
        PointerSample::new(EventTime::from_nanos(app.now().as_nanos()), position)
    };
    let source = App::pointer(PointerKind::Mouse);
    app.send(PointerEvent::Down(PointerPress::new(
        source,
        PointerButton::PRIMARY,
        PointerButtons::NONE,
        at(&app, grabbed),
    )));
    let mut last = grabbed;
    for _ in 0..3 {
        last += 10.0;
        app.send(PointerEvent::Move(PointerMove::new(
            source,
            PointerButtons::only(PointerButton::PRIMARY),
            at(&app, last),
        )));
    }
    app.pump(1);
    let after = app.picture(app.shown_at()).thumb.expect("a bar");
    assert!(
        (18.0..=32.0).contains(&(after - thumb)),
        "from {thumb} to {after}; {before} shown at {shown}, now {}",
        app.controller.pixels()
    );
}

/// What a wheel adds is not lost to a listener that panics at where the list was found.
#[test]
pub(crate) fn a_wheel_in_a_freeze_outlives_a_panic_of_a_listener() {
    let app = App::running(&App::fling, 8);
    app.busy(BUSY);
    let shown = app.offset_shown();
    let armed = Cell::new(true);
    let fails = app
        .controller
        .position()
        .listenable()
        .listen(Rc::new(move || {
            assert!(!armed.replace(false), "a listener's own");
        }));
    let wheel = std::panic::AssertUnwindSafe(|| app.wheel(ScrollPrecision::Precise, 10.0));
    let _ = flui_foundation::panic::catch(wheel);
    drop(fails);
    let stands = app.controller.pixels();
    assert!(stands >= shown + 10.0, "shown at {shown}, then {stands}");
}
