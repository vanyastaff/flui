//! `SliverFloatingHeader`: it leaves with the content and returns on a scroll
//! back, snaps when a user scroll ends with it partly shown, on a controller
//! its state binds to the window's frames when it is created, and hears a
//! scroll a nested scrollable hands to its scroll view.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, Simulation, Vsync, curves};
use flui_foundation::geometry::Size;
use flui_foundation::{ValueListenable, ValueNotifier};
use flui_objects::{RenderParagraph, RenderSliverFloatingHeader};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ScrollPhase;
use flui_rendering::view::{ScrollDirection, ScrollPosition};
use flui_scheduler::PostFrameHandle;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_view::element::SliverPersistentHeaderDelegate;
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, GlobalKey, RebuildReason, ViewExt};
use flui_widgets::{
    AnchorSnap, BouncingScrollPhysics, ClampingScrollPhysics, Column, CustomScrollView,
    FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode, HeaderFrame, HeaderLayout, ListView,
    OverscrollBehavior, ScrollController, ScrollMetrics, ScrollPhysics, ScrollView,
    SharedSnapPolicy, SizedBox, SliverFloatingHeader, SliverPersistentHeader, SliverToBoxAdapter,
    SnapPolicy, Text, ValueListenableBuilder, Viewport,
};

/// The window the scroll views fill.
const WINDOW: Size = Size::new(300.0, 400.0);

/// The extent of the header's child.
const HEADER: f64 = 50.0;

/// The extent of each item after the header.
const ITEM: f64 = 50.0;

/// A sliver of a box [`ITEM`] long showing `label`.
fn item(label: &str) -> BoxedView {
    SliverToBoxAdapter::new()
        .child(SizedBox::new(WINDOW.width, ITEM).child(Text::new(label.to_owned())))
        .into_view()
        .boxed()
}

/// The header's child: a box [`HEADER`] long showing "Header".
fn header_child() -> SizedBox {
    SizedBox::new(WINDOW.width, HEADER).child(Text::new("Header"))
}

/// `header`, then 20 items, in a scroll view driven by `controller`.
fn scroll_view(controller: &ScrollController, header: SliverFloatingHeader) -> impl IntoView {
    scroll_view_with(controller, header, None)
}

/// [`scroll_view`] that `snap` snaps when given.
fn scroll_view_with(
    controller: &ScrollController,
    header: SliverFloatingHeader,
    snap: Option<SharedSnapPolicy>,
) -> impl IntoView {
    scroll_view_of(controller, header, snap, 20)
}

/// [`scroll_view_with`] of `items` items.
fn scroll_view_of(
    controller: &ScrollController,
    header: SliverFloatingHeader,
    snap: Option<SharedSnapPolicy>,
    items: usize,
) -> impl IntoView {
    let mut slivers = vec![header.into_view().boxed()];
    slivers.extend((0..items).map(|index| item(&format!("Item {index}"))));
    let view = CustomScrollView::new(slivers).controller(controller.clone());
    Constrain::tight(WINDOW).child(match snap {
        Some(snap) => view.snap_policy(snap),
        None => view,
    })
}

/// A point in the middle of the window's width, `y` from its top.
fn at(y: f64) -> LogicalPoint {
    LogicalPoint::new(150.0, y)
}

/// The header's paint extent and the top of its child in the window: the
/// child slides in from above the window's top edge as the header returns,
/// and rests a whole extent above it while the header is hidden.
fn header_state(t: &mut Tester) -> (f64, f64) {
    let paint = t
        .frame()
        .only::<RenderSliverFloatingHeader>()
        .expect("one floating header")
        .sliver
        .expect("the header was laid out")
        .paint_extent;
    (paint, top_of(t, "Header"))
}

/// The top in the window of the paragraph showing `text`, painted or not.
fn top_of(t: &mut Tester, text: &str) -> f64 {
    t.frame()
        .geometry::<RenderParagraph>(&find::text(text))
        .expect("one paragraph shows the text")
        .rect()
        .expect("the paragraph was laid out")
        .top()
}

/// Hides the header under a jump to 300 and presses `finger` at `y`.
fn hide_and_press(t: &mut Tester, controller: &ScrollController, finger: &HeldPointer, y: f64) {
    controller.jump_to(300.0).expect("no build is running");
    t.pump();
    assert_eq!(
        header_state(t),
        (0.0, -HEADER),
        "premise: the jump hides the header"
    );
    finger.press(t, at(y));
}

/// Moves `finger` to `y`, and runs the frame that lays the scroll out.
fn drag_to(t: &mut Tester, finger: &HeldPointer, y: f64) {
    finger.move_to(t, at(y));
    t.pump();
}

/// Lifts `finger` after it has rested, so that the release does not fling.
fn release_at_rest(t: &mut Tester, finger: &HeldPointer) {
    t.pump_for(Duration::from_millis(100));
    finger.release(t);
}

/// Deep in the content, a drag back toward the start returns the header by
/// the distance dragged, its child sliding in from the window's top edge
/// over the content, which keeps its place; a drag on toward the end hides
/// it again at the rate the content moves. A drag that lifts with a fifth of
/// it shown snaps it hidden. With `FloatingHeaderSnapMode::Scroll` the
/// returning header pushes the content.
#[test]
fn a_floating_header_shows_and_hides_on_scroll_direction() {
    for snap_mode in [
        FloatingHeaderSnapMode::Overlay,
        FloatingHeaderSnapMode::Scroll,
    ] {
        let controller = ScrollController::new();
        let mut t = Tester::mount(scroll_view(
            &controller,
            SliverFloatingHeader::new(header_child()).snap_mode(snap_mode),
        ));
        assert_eq!(
            header_state(&mut t),
            (HEADER, 0.0),
            "{snap_mode:?}: at rest"
        );

        let finger = HeldPointer::touch();
        hide_and_press(&mut t, &controller, &finger, 200.0);
        drag_to(&mut t, &finger, 220.0);
        assert_eq!(
            controller.pixels(),
            280.0,
            "premise: the drag moves the content"
        );
        assert_eq!(
            header_state(&mut t),
            (20.0, -30.0),
            "{snap_mode:?}: the header returns by 20, its last 20 showing"
        );
        // Item 5 begins at 50 + 5 * 50 = 300 of the content: at 20 in the
        // window, under the header or below it.
        let item = top_of(&mut t, "Item 5");
        let pushed = if snap_mode == FloatingHeaderSnapMode::Scroll {
            20.0
        } else {
            0.0
        };
        assert_eq!(item, 20.0 + pushed, "{snap_mode:?}: the content after it");

        drag_to(&mut t, &finger, 210.0);
        assert_eq!(controller.pixels(), 290.0);
        assert_eq!(
            header_state(&mut t),
            (10.0, -40.0),
            "{snap_mode:?}: the header leaves as the content moves"
        );
        release_at_rest(&mut t, &finger);
        // Mid-snap, Item 5 (at 10 in the window) stays under the overlaid
        // header and follows the header's paint extent when it pushes.
        t.pump_for(Duration::from_millis(100));
        let (snapping, _) = header_state(&mut t);
        assert!(
            snapping > 0.0 && snapping < 10.0,
            "{snap_mode:?}: premise: the snap runs: {snapping}"
        );
        let pushed = if snap_mode == FloatingHeaderSnapMode::Scroll {
            snapping
        } else {
            0.0
        };
        assert_eq!(
            top_of(&mut t, "Item 5"),
            10.0 + pushed,
            "{snap_mode:?}: the content after the snapping header"
        );
        t.settle();
        assert_eq!(
            header_state(&mut t).0,
            0.0,
            "{snap_mode:?}: a fifth shown snaps hidden"
        );
        assert_eq!(
            controller.pixels(),
            290.0,
            "{snap_mode:?}: a snap moves no content"
        );
        t.finish();
    }
}

/// `header` mounted at the top of the content, hidden by a jump, then
/// returned by a drag of `shown` toward the start that is still held.
fn returned(header: SliverFloatingHeader, shown: f64) -> (Tester, ScrollController, HeldPointer) {
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view(&controller, header));
    let finger = HeldPointer::touch();
    hide_and_press(&mut t, &controller, &finger, 200.0);
    drag_to(&mut t, &finger, 200.0 + shown);
    assert_eq!(
        header_state(&mut t).0,
        shown,
        "premise: {shown} of 50 shows"
    );
    (t, controller, finger)
}

/// A user scroll that ends with more than half of the header shown snaps it
/// open over the snap's 300 ms on an ease curve, on the window's frames,
/// while the content stays where the scroll left it; exactly half snaps it
/// hidden. A new drag stops a snap in flight where it is. A snap
/// configuration replaces the curve and the duration. The header's child
/// reads a minimum of zero and its extent through `HeaderFrame`.
#[test]
fn a_floating_header_snaps_open_when_a_scroll_ends_past_half() {
    let seen: std::rc::Rc<std::cell::RefCell<Vec<Option<HeaderLayout>>>> = std::rc::Rc::default();
    let reader = FrameReader {
        seen: std::rc::Rc::clone(&seen),
    };
    let (mut t, controller, finger) = returned(SliverFloatingHeader::new(reader), 30.0);
    let read = seen
        .borrow()
        .last()
        .copied()
        .flatten()
        .expect("the child read its frame");
    assert_eq!((read.min_extent(), read.max_extent()), (0.0, HEADER));
    let item = top_of(&mut t, "Item 5");
    release_at_rest(&mut t, &finger);
    // 20 to go on the default snap, 300 ms on an ease curve: half way
    // through, the ease has covered about four fifths where a linear snap
    // covers half, so more than 43 of the 50 shows.
    t.pump_for(Duration::from_millis(150));
    let (paint, _) = header_state(&mut t);
    assert!(
        paint > 43.0 && paint < HEADER,
        "the default snap eases on the window's frames: {paint}"
    );
    t.pump_for(Duration::from_millis(130));
    assert!(
        header_state(&mut t).0 < HEADER,
        "the default snap still runs at 280 ms"
    );
    t.pump_for(Duration::from_millis(40));
    assert_eq!(
        header_state(&mut t),
        (HEADER, 0.0),
        "the default snap opened the header by 320 ms"
    );
    assert_eq!(controller.pixels(), 270.0, "a snap moves no content");
    assert_eq!(
        top_of(&mut t, "Item 5"),
        item,
        "the content keeps its place under the snap"
    );
    t.finish();

    // A new drag stops a snap in flight where it is.
    let (mut t, controller, finger) = returned(SliverFloatingHeader::new(header_child()), 30.0);
    release_at_rest(&mut t, &finger);
    t.pump_for(Duration::from_millis(150));
    let (in_flight, _) = header_state(&mut t);
    assert!(
        in_flight > 30.0 && in_flight < HEADER,
        "premise: {in_flight}"
    );
    finger.press(&mut t, at(200.0));
    drag_to(&mut t, &finger, 170.0);
    assert_eq!(
        controller.pixels(),
        300.0,
        "premise: the drag moves the content"
    );
    let stopped = header_state(&mut t);
    assert!(
        stopped.0 > 0.0 && stopped.0 < HEADER / 2.0,
        "premise: the drag leaves less than half shown: {stopped:?}"
    );
    t.pump_for(Duration::from_millis(300));
    assert_eq!(header_state(&mut t), stopped, "a new drag stops the snap");
    release_at_rest(&mut t, &finger);
    t.settle();
    assert_eq!(header_state(&mut t).0, 0.0, "the next lift snaps it hidden");
    assert_eq!(controller.pixels(), 300.0, "a snap moves no content");
    t.finish();

    // Exactly half shown is not past half: it snaps hidden.
    let (mut t, controller, finger) = returned(SliverFloatingHeader::new(header_child()), 25.0);
    release_at_rest(&mut t, &finger);
    t.settle();
    assert_eq!(header_state(&mut t).0, 0.0, "half shown snaps hidden");
    assert_eq!(controller.pixels(), 275.0, "a snap moves no content");
    t.finish();

    // A snap configuration replaces the default, on the header's first build
    // and on a rebuild: linear over 100 ms shows under 39 of the 50 at 50 ms,
    // where an ease over the same time shows about 42, and has ended by 120 ms,
    // where the default snap still runs.
    let configured = || {
        SliverFloatingHeader::new(header_child()).snap_configuration(
            FloatingHeaderSnapConfiguration::new(
                SharedCurve::new(curves::LINEAR),
                Duration::from_millis(100),
            ),
        )
    };
    for rebuilt in [false, true] {
        let controller = ScrollController::new();
        let first = if rebuilt {
            SliverFloatingHeader::new(header_child())
        } else {
            configured()
        };
        let mut t = Tester::mount(scroll_view(&controller, first));
        if rebuilt {
            t.replace_root(scroll_view(&controller, configured()));
        }
        let finger = HeldPointer::touch();
        hide_and_press(&mut t, &controller, &finger, 200.0);
        drag_to(&mut t, &finger, 230.0);
        assert_eq!(header_state(&mut t).0, 30.0, "premise: 30 of 50 shows");
        release_at_rest(&mut t, &finger);
        t.pump_for(Duration::from_millis(50));
        let (half, _) = header_state(&mut t);
        assert!(
            half > 34.0 && half < 39.0,
            "rebuilt {rebuilt}: the configured snap is linear, about half way at 50 ms: {half}"
        );
        t.pump_for(Duration::from_millis(70));
        assert_eq!(
            header_state(&mut t),
            (HEADER, 0.0),
            "rebuilt {rebuilt}: a 100 ms snap has ended by 120 ms"
        );
        t.finish();
    }
}

/// A header child that records what it read from `HeaderFrame` at each build.
#[derive(Clone, StatelessView)]
struct FrameReader {
    seen: std::rc::Rc<std::cell::RefCell<Vec<Option<HeaderLayout>>>>,
}

impl std::fmt::Debug for FrameReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FrameReader").finish_non_exhaustive()
    }
}

impl StatelessView for FrameReader {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        self.seen.borrow_mut().push(HeaderFrame::of(ctx));
        header_child()
    }
}

/// A header whose scroll view takes another controller, under another frame
/// registry, follows both: a drag on the new position that lifts with most of
/// the header shown starts its snap on the new registry.
#[test]
fn a_floating_header_follows_a_replaced_controller_and_frame_registry() {
    let (first, second) = (Vsync::new(), Vsync::new());
    let mounted = ScrollController::new();
    let mut t = Tester::mount(VsyncScope::new(
        first.clone(),
        scroll_view(&mounted, SliverFloatingHeader::new(header_child())),
    ));
    let controller = ScrollController::new();
    t.replace_root(VsyncScope::new(
        second.clone(),
        scroll_view(&controller, SliverFloatingHeader::new(header_child())),
    ));
    let finger = HeldPointer::touch();
    hide_and_press(&mut t, &controller, &finger, 200.0);
    drag_to(&mut t, &finger, 230.0);
    assert_eq!(header_state(&mut t).0, 30.0, "premise: 30 of 50 shows");
    release_at_rest(&mut t, &finger);
    t.pump();
    assert!(
        second.has_running(),
        "the snap runs on the registry the header is under now"
    );
    assert!(first.is_empty(), "the first registry holds nothing of it");
}

/// A bouncing scroll view pulled past its start moves a header at its own
/// place down with the content, as the items after it move.
#[test]
fn a_floating_header_moves_with_the_content_pulled_past_the_start() {
    let controller = ScrollController::new();
    let mut slivers = vec![
        SliverFloatingHeader::new(header_child())
            .into_view()
            .boxed(),
    ];
    slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
    let mut t = Tester::mount(
        Constrain::tight(WINDOW).child(
            CustomScrollView::new(slivers)
                .controller(controller.clone())
                .physics(Rc::new(BouncingScrollPhysics::new())),
        ),
    );
    controller.place_for_test(-30.0);
    t.pump();
    assert_eq!(controller.pixels(), -30.0, "premise: past the start");
    assert_eq!(
        top_of(&mut t, "Header"),
        30.0,
        "the header moves down by 30"
    );
    assert_eq!(top_of(&mut t, "Item 0"), 30.0 + HEADER);
}

/// A header over a box that holds a scrollable list: deep in the content,
/// a drag toward the start on the list at its own start reaches the outer
/// scroll view as the list's remainder, with the user's direction, and the
/// header returns by the distance dragged. The lift that ends the drag
/// snaps it open. A list away from its start takes the drag itself, and the
/// header stays hidden.
#[test]
fn a_floating_header_returns_on_a_scroll_of_its_nested_body() {
    let controller = ScrollController::new();
    let inner = ScrollController::new();
    let mut t = Tester::mount(nested_body(&controller, &inner, None));

    // The outer view's range is 50 + 400 + 50 - 400 = 100: its end hides
    // the header and leaves the list from -50 to 350.
    let finger = HeldPointer::touch();
    inner.jump_to(200.0).expect("no build is running");
    controller.jump_to(100.0).expect("no build is running");
    t.pump();
    assert_eq!(header_state(&mut t), (0.0, -HEADER), "premise: hidden");

    // The list away from its start takes the drag. The first move wins the
    // contact for the list, and the second moves it by its distance.
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    let list_at = inner.pixels();
    drag_to(&mut t, &finger, 210.0);
    assert_eq!(
        inner.pixels(),
        list_at - 20.0,
        "premise: the list takes the drag"
    );
    assert_eq!(
        controller.pixels(),
        100.0,
        "premise: the outer view does not move"
    );
    assert_eq!(header_state(&mut t).0, 0.0, "the header stays hidden");
    assert!(
        !controller.position().is_scrolling(),
        "the outer view hears no scroll that left it nothing"
    );
    release_at_rest(&mut t, &finger);
    t.settle();

    // The list at its start hands the drag on, and the header returns by
    // what the outer view takes.
    inner.jump_to(0.0).expect("no build is running");
    t.pump();
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    assert_eq!(
        (controller.pixels(), header_state(&mut t)),
        (100.0, (0.0, -HEADER)),
        "premise: the first move claims the contact and moves nothing"
    );
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(inner.pixels(), 0.0, "premise: the list stays at its start");
    assert_eq!(
        controller.pixels(),
        70.0,
        "premise: the outer view takes the drag"
    );
    assert_eq!(
        header_state(&mut t),
        (30.0, -20.0),
        "the header returns by the distance dragged"
    );
    release_at_rest(&mut t, &finger);
    t.settle();
    assert_eq!(header_state(&mut t).0, HEADER, "the lift snaps it open");
    assert_eq!(controller.pixels(), 70.0, "a snap moves no content");

    // With both at their start the outer view takes none of the remainder,
    // and hears no scroll.
    controller.jump_to(0.0).expect("no build is running");
    t.pump();
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(
        (inner.pixels(), controller.pixels()),
        (0.0, 0.0),
        "premise: neither moves"
    );
    assert!(
        !controller.position().is_scrolling(),
        "a remainder the outer view cannot take is no scroll of it"
    );
    release_at_rest(&mut t, &finger);
    t.finish();
}

/// The header, a box holding a list of 40 rows that `inner` drives, and an
/// item after it, in a scroll view that `controller` drives and `snap` snaps
/// when given. The outer view's range is 50 + 400 + 50 - 400 = 100: its end
/// hides the header and leaves the list from -50 to 350.
fn nested_body(
    controller: &ScrollController,
    inner: &ScrollController,
    snap: Option<SharedSnapPolicy>,
) -> impl IntoView {
    let body = SliverToBoxAdapter::new().child(
        SizedBox::new(WINDOW.width, WINDOW.height).child(
            ListView::builder(40, ITEM, |index| {
                (index < 40).then(|| {
                    SizedBox::new(WINDOW.width, ITEM)
                        .child(Text::new(format!("Row {index}")))
                        .into_view()
                        .boxed()
                })
            })
            .controller(inner.clone()),
        ),
    );
    let slivers: Vec<BoxedView> = vec![
        SliverFloatingHeader::new(header_child())
            .into_view()
            .boxed(),
        body.into_view().boxed(),
        item("After"),
    ];
    let view = CustomScrollView::new(slivers).controller(controller.clone());
    Constrain::tight(WINDOW).child(match snap {
        Some(snap) => view.snap_policy(snap),
        None => view,
    })
}

/// [`nested_body`] mounted with the header hidden at the outer view's end,
/// and the list at its start under a finger pressed at 150 that has claimed
/// the contact.
fn hidden_over_a_list_at_its_start(
    snap: Option<SharedSnapPolicy>,
) -> (Tester, ScrollController, HeldPointer) {
    let (controller, inner) = (ScrollController::new(), ScrollController::new());
    let mut t = Tester::mount(nested_body(&controller, &inner, snap));
    controller.jump_to(100.0).expect("no build is running");
    t.pump();
    assert_eq!(header_state(&mut t), (0.0, -HEADER), "premise: hidden");
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    assert_eq!(
        controller.pixels(),
        100.0,
        "premise: the first move claims the contact and moves nothing"
    );
    (t, controller, finger)
}

/// A snap policy whose target a test writes: one that panics, or one that
/// takes the scroll view over.
struct SnapBy(Box<dyn Fn(&ScrollMetrics) -> f64>);

impl std::fmt::Debug for SnapBy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapBy").finish_non_exhaustive()
    }
}

impl SnapPolicy for SnapBy {
    fn target(&self, metrics: &ScrollMetrics, _velocity: f64) -> f64 {
        (self.0)(metrics)
    }
}

/// A snap policy that panics the first time a release asks it for a
/// target, and rests every later release where it is.
fn panicking_once() -> SharedSnapPolicy {
    let armed = Cell::new(true);
    Rc::new(SnapBy(Box::new(move |metrics| {
        assert!(!armed.replace(false), "snap policy failure");
        metrics.pixels
    })))
}

/// Which of a physics' callouts panics, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PhysicsFailure {
    /// `create_ballistic_simulation`.
    Ballistic,
    /// `boundary_velocity`, which a release asks before the simulation.
    Boundary,
    /// The simulation's first sample, which the controller takes as the
    /// run starts.
    FirstSample,
}

impl PhysicsFailure {
    /// The text of the panic.
    fn message(self) -> &'static str {
        match self {
            Self::Ballistic => "physics failure",
            Self::Boundary => "boundary failure",
            Self::FirstSample => "simulation failure",
        }
    }
}

/// A physics that clamps at the extents, and whose `failure` panics the
/// first time a release reaches it.
#[derive(Debug)]
struct PanicsOnce {
    failure: Cell<Option<PhysicsFailure>>,
    clamping: ClampingScrollPhysics,
}

impl PanicsOnce {
    /// Whether `failure` is armed, disarming it.
    fn fires(&self, failure: PhysicsFailure) -> bool {
        let fires = self.failure.get() == Some(failure);
        if fires {
            self.failure.set(None);
        }
        fires
    }
}

impl ScrollPhysics for PanicsOnce {
    fn apply_boundary_conditions(&self, metrics: &ScrollMetrics, proposed_pixels: f64) -> f64 {
        self.clamping
            .apply_boundary_conditions(metrics, proposed_pixels)
    }

    fn create_ballistic_simulation(
        &self,
        metrics: &ScrollMetrics,
        velocity_px_per_sec: f64,
    ) -> Option<Box<dyn Simulation>> {
        assert!(
            !self.fires(PhysicsFailure::Ballistic),
            "{}",
            PhysicsFailure::Ballistic.message()
        );
        if self.fires(PhysicsFailure::FirstSample) {
            return Some(Box::new(SamplingPanics));
        }
        self.clamping
            .create_ballistic_simulation(metrics, velocity_px_per_sec)
    }

    fn boundary_velocity(&self, metrics: &ScrollMetrics, velocity_px_per_sec: f64) -> Option<f64> {
        assert!(
            !self.fires(PhysicsFailure::Boundary),
            "{}",
            PhysicsFailure::Boundary.message()
        );
        self.clamping
            .boundary_velocity(metrics, velocity_px_per_sec)
    }
}

/// A simulation that panics whenever it is sampled.
struct SamplingPanics;

impl Simulation for SamplingPanics {
    fn x(&self, _time: f64) -> f64 {
        panic!("{}", PhysicsFailure::FirstSample.message())
    }

    fn dx(&self, _time: f64) -> f64 {
        0.0
    }

    fn is_done(&self, _time: f64) -> bool {
        true
    }
}

/// The text of the panic `run` resumed, if it resumed one.
fn raised(run: impl FnOnce()) -> Option<String> {
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).err()?;
    let text = flui_foundation::panic::payload_text(&*payload)
        .unwrap_or("an opaque payload")
        .to_owned();
    flui_foundation::panic::discard_payload(payload);
    Some(text)
}

/// A snap policy that panics when a release asks it where to go, a physics
/// that panics in its ballistic simulation or its boundary velocity, and a
/// simulation that panics as the controller first samples it start no run:
/// its panic reaches the lift, once, the scroll view stops
/// scrolling, and its next scroll ends as usual. The lift of the view's own
/// drag ends so, and so does the settle a nested list's drag owes it, whose
/// falling edge snaps the header it returned open.
#[test]
fn a_release_policy_that_panics_ends_the_scroll_it_was_to_settle() {
    // The view's own drag, under a snap policy and under a physics.
    let snap = || {
        let controller = ScrollController::new();
        let view = scroll_view_with(
            &controller,
            SliverFloatingHeader::new(header_child()),
            Some(panicking_once()),
        );
        (Tester::mount(view), controller, "snap policy failure")
    };
    let physics = |failure: PhysicsFailure| {
        let controller = ScrollController::new();
        let mut slivers = vec![
            SliverFloatingHeader::new(header_child())
                .into_view()
                .boxed(),
        ];
        slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
        let view = Constrain::tight(WINDOW).child(
            CustomScrollView::new(slivers)
                .controller(controller.clone())
                .physics(Rc::new(PanicsOnce {
                    failure: Cell::new(Some(failure)),
                    clamping: ClampingScrollPhysics::new(),
                })),
        );
        (Tester::mount(view), controller, failure.message())
    };
    let views = [
        snap(),
        physics(PhysicsFailure::Ballistic),
        physics(PhysicsFailure::Boundary),
        physics(PhysicsFailure::FirstSample),
    ];
    for (mut t, controller, message) in views {
        let finger = HeldPointer::touch();
        for (attempt, failure) in [Some(message), None].into_iter().enumerate() {
            finger.press(&mut t, at(200.0));
            drag_to(&mut t, &finger, 170.0);
            drag_to(&mut t, &finger, 140.0);
            assert!(
                controller.position().is_scrolling(),
                "{message}, drag {attempt}: premise: the drag scrolls"
            );
            t.pump_for(Duration::from_millis(100));
            assert_eq!(
                raised(|| finger.release(&mut t)).as_deref(),
                failure,
                "{message}, drag {attempt}: the panic reaches the lift"
            );
            t.settle();
            assert!(
                !controller.position().is_scrolling(),
                "{message}, drag {attempt}: the lift ends the scroll"
            );
        }
        t.finish_unchecked("an input step unwound with the panic the test raises");
    }

    // A nested list's remainder.
    let (mut t, controller, finger) = hidden_over_a_list_at_its_start(Some(panicking_once()));
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(
        header_state(&mut t),
        (30.0, -20.0),
        "premise: the remainder returns the header"
    );
    t.pump_for(Duration::from_millis(100));
    assert_eq!(
        raised(|| finger.release(&mut t)).as_deref(),
        Some("snap policy failure"),
        "nested: the policy's panic reaches the lift"
    );
    t.settle();
    assert!(
        !controller.position().is_scrolling(),
        "nested: the settle ends the outer view's scroll"
    );
    assert_eq!(
        header_state(&mut t).0,
        HEADER,
        "nested: the end of the scroll snaps the header open"
    );
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(controller.pixels(), 40.0, "nested: the next drag scrolls");
    release_at_rest(&mut t, &finger);
    t.settle();
    assert!(
        !controller.position().is_scrolling(),
        "nested: and ends as usual"
    );
    t.finish_unchecked("an input step unwound with the panic the test raises");
}

/// An activity listener of the outer scroll view that panics on each edge of
/// a nested list's remainder: the step is still taken in the user's
/// direction, so the header returns by it; the lift still ends the scroll
/// and snaps the header open; each panic reaches the input that raised it,
/// once; and the next drag scrolls as usual. A key or a reveal that starts
/// a scroll under a listener that panics still moves the view, in the
/// user's direction, and ends the scroll; so does a key whose stop of a
/// fling the listener panics on.
#[test]
fn an_activity_listener_that_panics_leaves_the_step_taken() {
    let (mut t, controller, finger) = hidden_over_a_list_at_its_start(None);
    let armed = Rc::new(Cell::new(true));
    let (watched, arm, was_scrolling) = (controller.clone(), Rc::clone(&armed), Cell::new(false));
    let listener = controller
        .position()
        .add_activity_listener(Rc::new(move || {
            let scrolling = watched.position().is_scrolling();
            assert!(
                was_scrolling.replace(scrolling) == scrolling || !arm.get(),
                "activity listener failure"
            );
        }));

    assert_eq!(
        raised(|| finger.move_to(&mut t, at(220.0))).as_deref(),
        Some("activity listener failure"),
        "the rising edge's panic reaches the move"
    );
    t.pump();
    let position = controller.position();
    assert_eq!(controller.pixels(), 70.0, "the step is taken");
    assert_eq!(
        (position.is_scrolling(), position.user_scroll_direction()),
        (true, ScrollDirection::Forward),
        "the step scrolls in the user's direction"
    );
    assert_eq!(
        header_state(&mut t),
        (30.0, -20.0),
        "the header returns by the step"
    );

    t.pump_for(Duration::from_millis(100));
    assert_eq!(
        raised(|| finger.release(&mut t)).as_deref(),
        Some("activity listener failure"),
        "the falling edge's panic reaches the lift"
    );
    t.settle();
    assert!(!position.is_scrolling(), "the lift ends the scroll");
    assert_eq!(header_state(&mut t).0, HEADER, "and snaps the header open");

    armed.set(false);
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(controller.pixels(), 40.0, "the next drag scrolls");
    release_at_rest(&mut t, &finger);
    t.settle();
    assert!(!position.is_scrolling(), "and ends as usual");
    listener.detach();
    t.finish_unchecked("an input step unwound with the panic the test raises");

    // Keys and reveals. The listener panics once on the edge `armed` names.
    let controller = ScrollController::new();
    let mut slivers = vec![
        SliverFloatingHeader::new(header_child())
            .into_view()
            .boxed(),
    ];
    slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
    let mut t = Tester::mount(
        Constrain::tight(WINDOW).child(
            CustomScrollView::new(slivers)
                .controller(controller.clone())
                .autofocus(true),
        ),
    );
    let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
    let armed = Rc::new(Cell::new(None::<bool>));
    let (watched, log, edge) = (controller.clone(), Rc::clone(&heard), Rc::clone(&armed));
    let listener = controller
        .position()
        .add_activity_listener(Rc::new(move || {
            let position = watched.position();
            let scrolling = position.is_scrolling();
            log.borrow_mut()
                .push((scrolling, position.user_scroll_direction()));
            if edge.get() == Some(scrolling) {
                edge.set(None);
                panic!("activity listener failure");
            }
        }));
    let position = controller.position();

    // A key's step: the listener panics as the key starts the scroll, and
    // the key still moves the view, scrolling in the user's direction, and
    // ends the scroll after the frame that lays it out.
    armed.set(Some(true));
    assert_eq!(
        raised(|| t.press_keys(&["ArrowDown"])).as_deref(),
        Some("activity listener failure"),
        "key: the rising edge's panic reaches the key"
    );
    t.settle();
    assert!(controller.pixels() > 0.0, "key: the key moves the view");
    assert!(
        heard.borrow().contains(&(true, ScrollDirection::Reverse)),
        "key: scrolling in the user's direction: {:?}",
        heard.borrow()
    );
    assert!(!position.is_scrolling(), "key: the scroll ends");

    // A key that stops a fling: the listener panics as the stop ends the
    // fling's scroll, and the key still takes its step, which scrolls again.
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(300.0));
    finger.flick(&mut t, &[at(260.0), at(220.0), at(180.0), at(140.0)]);
    assert!(position.is_scrolling(), "fling: premise: the fling runs");
    heard.borrow_mut().clear();
    armed.set(Some(false));
    assert_eq!(
        raised(|| t.press_keys(&["ArrowDown"])).as_deref(),
        Some("activity listener failure"),
        "fling: the falling edge's panic reaches the key"
    );
    assert_eq!(
        heard.borrow().as_slice(),
        [
            (false, ScrollDirection::Idle),
            (true, ScrollDirection::Idle),
            (true, ScrollDirection::Reverse),
        ],
        "fling: the stop ends the fling's scroll, and the key's step scrolls"
    );
    t.settle();
    assert!(!position.is_scrolling(), "fling: the scroll ends");

    // A reveal: the listener panics as the reveal starts the scroll, and
    // the reveal still moves the view and ends the scroll.
    controller.jump_to(0.0).expect("no build is running");
    t.settle();
    armed.set(Some(true));
    assert_eq!(
        raised(|| t.scroll_into_view(&find::text("Item 12"))).as_deref(),
        Some("activity listener failure"),
        "reveal: the rising edge's panic reaches the request"
    );
    t.settle();
    assert!(
        controller.pixels() > 0.0,
        "reveal: the reveal moves the view"
    );
    assert!(!position.is_scrolling(), "reveal: the scroll ends");
    listener.detach();
    t.finish_unchecked("an input step unwound with the panic the test raises");
}

/// Lends a test the post-frame capability of the window `child` is in.
#[derive(Clone, StatefulView)]
struct FrameCapability {
    handle: Rc<std::cell::RefCell<Option<PostFrameHandle>>>,
    child: BoxedView,
}

struct FrameCapabilityState;

impl StatefulView for FrameCapability {
    type State = FrameCapabilityState;
    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.handle.borrow_mut() = ctx.post_frame_handle();
        FrameCapabilityState
    }
}

impl ViewState<FrameCapability> for FrameCapabilityState {
    fn build(&self, view: &FrameCapability, _ctx: &dyn BuildContext) -> impl IntoView {
        view.child.clone()
    }
}

/// A key's or a wheel pulse's step that starts no run ends its scroll after
/// the frame that lays it out, unless a run starts before that end: the
/// run's settle ends the scroll then, and the scroll is up the whole time.
/// The run here starts in a post-frame callback the step's rising edge
/// queued ahead of the step's end. That end asks the owner serving the
/// position by then: a rebuild in the step's frame that replaces the owner
/// (a new overscroll behavior) hands the run to the successor, and the
/// scroll stays up under it.
#[test]
fn a_step_that_starts_no_run_ends_its_scroll_after_its_frame_unless_a_run_follows() {
    for step in ["key", "wheel"] {
        let controller = ScrollController::new();
        let handle = Rc::new(std::cell::RefCell::new(None));
        let contain = Rc::new(Cell::new(false));
        let rebuild = Rc::new(ValueNotifier::new(0_u32));
        let slivers = (0..20)
            .map(|index| item(&format!("Item {index}")))
            .collect::<Vec<BoxedView>>();
        let (scrolled, contained) = (controller.clone(), Rc::clone(&contain));
        let mut t = Tester::mount(FrameCapability {
            handle: Rc::clone(&handle),
            child: Constrain::tight(WINDOW)
                .child(ValueListenableBuilder::new(
                    Rc::clone(&rebuild) as Rc<dyn ValueListenable<u32>>,
                    move |_ctx, _, _child| {
                        let view = CustomScrollView::new(slivers.clone())
                            .controller(scrolled.clone())
                            .autofocus(true);
                        if contained.get() {
                            view.overscroll_behavior(OverscrollBehavior::Contain)
                                .boxed()
                        } else {
                            view.boxed()
                        }
                    },
                ))
                .boxed(),
        });
        let position = controller.position();
        // The activity's edges: a transition is logged once.
        let edges = Rc::new(std::cell::RefCell::new(Vec::<bool>::new()));
        let (logged, log) = (controller.clone(), Rc::clone(&edges));
        let logger = position.add_activity_listener(Rc::new(move || {
            let scrolling = logged.position().is_scrolling();
            let mut log = log.borrow_mut();
            if log.last() != Some(&scrolling) {
                log.push(scrolling);
            }
        }));
        let take_step = |t: &mut Tester| {
            if step == "key" {
                t.press_keys(&["ArrowDown"]);
            } else {
                let pulse = Wheel::at(at(150.0)).precise().scroll(0.0, 30.0);
                t.perform(&Gesture::new().wheel(pulse).build());
            }
        };

        take_step(&mut t);
        assert!(controller.pixels() > 0.0, "{step}: premise: the step moves");
        assert_eq!(
            edges.take(),
            [true, false],
            "{step}: the step scrolls, and its frame ends the scroll"
        );

        for replaced in [false, true] {
            let case = format!("{step}, owner replaced: {replaced}");
            let target = controller.pixels() + 200.0;
            let armed = Rc::new(Cell::new(true));
            let (watched, animated, arm) =
                (controller.clone(), controller.clone(), Rc::clone(&armed));
            let frame = handle.borrow().clone().expect("premise: a window's frames");
            let (flipped, rebuilt) = (Rc::clone(&contain), Rc::clone(&rebuild));
            let listener = position.add_activity_listener(Rc::new(move || {
                if !watched.position().is_scrolling() || !arm.replace(false) {
                    return;
                }
                if replaced {
                    flipped.set(!flipped.get());
                    rebuilt.notify();
                }
                let animated = animated.clone();
                frame
                    .schedule(move |_| {
                        animated
                            .animate_to(
                                target,
                                Duration::from_millis(300),
                                SharedCurve::new(curves::LINEAR),
                            )
                            .expect("no build is running");
                    })
                    .expect("the window takes post-frame callbacks");
            }));
            take_step(&mut t);
            assert!(
                !armed.get(),
                "{case}: premise: the step raised the activity"
            );
            assert_eq!(
                edges.borrow().as_slice(),
                [true],
                "{case}: the run started before the step's end carries the scroll on"
            );
            t.pump();
            assert!(
                controller.pixels() < target && position.is_scrolling(),
                "{case}: premise: the run moves, at {}",
                controller.pixels()
            );
            t.settle();
            assert!(
                controller.pixels() == target,
                "{case}: premise: the run settles, at {}",
                controller.pixels()
            );
            assert_eq!(
                edges.take(),
                [true, false],
                "{case}: one scroll, ended by the run's settle"
            );
            listener.detach();
        }
        logger.detach();
        t.finish();
    }
}

/// A nested list's remainder keeps the outer scroll view scrolling for as
/// long as something moves it: a lift at speed hands the outer view a run,
/// which scrolls on in the user's direction and ends the scroll when it
/// rests; a snap policy that takes the view over with a jump ends it at the
/// lift; and a trackpad's momentum the list cannot take moves it and
/// returns the header as a drag does.
#[test]
fn a_nested_remainder_scrolls_the_outer_view_until_its_motion_ends() {
    if crate::common::is_not_for_recomputation(
        "a header hidden by 50 and one hidden by 100 are drawn alike",
    ) {
        return;
    }
    // A lift at speed.
    let (mut t, controller, finger) = hidden_over_a_list_at_its_start(None);
    finger.flick(&mut t, &[at(200.0), at(210.0), at(220.0), at(230.0)]);
    let position = controller.position();
    let lifted = controller.pixels();
    assert!(lifted < 100.0, "premise: the remainder moved it: {lifted}");
    assert_eq!(
        (position.is_scrolling(), position.user_scroll_direction()),
        (true, ScrollDirection::Forward),
        "the outer view's run scrolls on in the user's direction"
    );
    t.pump();
    assert!(
        controller.pixels() < lifted,
        "the run moves it: {}",
        controller.pixels()
    );
    t.settle();
    assert!(!position.is_scrolling(), "the run ends the scroll at rest");
    t.finish();

    // A snap policy that jumps the view.
    let jumps = Rc::new(std::cell::RefCell::new(None::<ScrollController>));
    let jumper = Rc::clone(&jumps);
    let snap: SharedSnapPolicy = Rc::new(SnapBy(Box::new(move |metrics| {
        if let Some(controller) = jumper.borrow_mut().take() {
            controller.jump_to(100.0).expect("no build is running");
        }
        metrics.pixels
    })));
    let (mut t, controller, finger) = hidden_over_a_list_at_its_start(Some(snap));
    drag_to(&mut t, &finger, 220.0);
    assert_eq!(controller.pixels(), 70.0, "premise: the remainder moved it");
    *jumps.borrow_mut() = Some(controller.clone());
    release_at_rest(&mut t, &finger);
    assert!(jumps.borrow().is_none(), "premise: the policy jumped");
    assert_eq!(controller.pixels(), 100.0, "the jump takes the view over");
    assert!(
        !controller.position().is_scrolling(),
        "the lift ends the scroll the jump left with no run"
    );
    t.finish();

    // A trackpad's momentum.
    let (controller, inner) = (ScrollController::new(), ScrollController::new());
    let mut t = Tester::mount(nested_body(&controller, &inner, None));
    controller.jump_to(100.0).expect("no build is running");
    t.pump();
    let momentum = (0..3).fold(
        Wheel::at(at(150.0))
            .precise()
            .in_phase(ScrollPhase::MomentumBegan, 0.0, 0.0),
        |wheel, _| wheel.in_phase(ScrollPhase::MomentumChanged, 0.0, -10.0),
    );
    t.perform(&Gesture::new().wheel(momentum).build());
    t.pump();
    let position = controller.position();
    assert_eq!(
        (inner.pixels(), controller.pixels()),
        (0.0, 70.0),
        "premise: the outer view takes the momentum"
    );
    assert_eq!(
        header_state(&mut t),
        (30.0, -20.0),
        "the momentum returns the header, in the user's direction"
    );
    t.perform(
        &Gesture::new()
            .wheel(
                Wheel::at(at(150.0))
                    .precise()
                    .in_phase(ScrollPhase::MomentumEnded, 0.0, 0.0),
            )
            .build(),
    );
    t.settle();
    assert!(
        !position.is_scrolling(),
        "the momentum's end ends the scroll"
    );
    assert_eq!(header_state(&mut t).0, HEADER, "and snaps the header open");
    t.finish();
}

/// A lift at rest under a snap policy springs the view to its target,
/// whichever way that lies, and the spring keeps the direction the user
/// scrolled in, which a floating header's snap reads when the run ends: a
/// drag toward the end that springs back toward the start still reads
/// `Reverse`, for the view's own drag and for a nested list's remainder.
#[test]
fn a_spring_after_a_lift_at_rest_keeps_the_users_direction() {
    let anchors = |far: f64| -> SharedSnapPolicy {
        Rc::new(AnchorSnap::try_new([0.0, far]).expect("ascending anchors"))
    };
    // The view's own drag.
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view_with(
        &controller,
        SliverFloatingHeader::new(header_child()),
        Some(anchors(150.0)),
    ));
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(200.0));
    drag_to(&mut t, &finger, 170.0);
    drag_to(&mut t, &finger, 140.0);
    let dragged = controller.pixels();
    assert!(
        dragged > 0.0 && dragged < 75.0,
        "premise: nearer the anchor at the start: {dragged}"
    );
    release_at_rest(&mut t, &finger);
    t.pump();
    let position = controller.position();
    assert!(
        controller.pixels() < dragged && position.is_scrolling(),
        "premise: the spring runs back toward the start: {}",
        controller.pixels()
    );
    assert_eq!(
        position.user_scroll_direction(),
        ScrollDirection::Reverse,
        "own drag: the spring keeps the user's direction"
    );
    t.settle();
    assert_eq!(controller.pixels(), 0.0, "premise: the spring rests");
    t.finish();

    // The view's own drag, with the content extents changed under the
    // spring, which rebuilds it from the spring's own velocity.
    let controller = ScrollController::new();
    let mut t = Tester::mount(scroll_view_with(
        &controller,
        SliverFloatingHeader::new(header_child()),
        Some(anchors(150.0)),
    ));
    finger.press(&mut t, at(200.0));
    drag_to(&mut t, &finger, 170.0);
    drag_to(&mut t, &finger, 140.0);
    release_at_rest(&mut t, &finger);
    t.pump();
    let position = controller.position();
    let springing = controller.pixels();
    assert!(
        position.is_scrolling() && position.user_scroll_direction() == ScrollDirection::Reverse,
        "premise: the spring runs back toward the start, at {springing}"
    );
    t.replace_root(scroll_view_of(
        &controller,
        SliverFloatingHeader::new(header_child()),
        Some(anchors(150.0)),
        21,
    ));
    t.pump();
    t.pump();
    assert!(
        controller.pixels() < springing && position.is_scrolling(),
        "premise: the rebuilt spring runs on toward the start: {} from {springing}, scrolling {}",
        controller.pixels(),
        position.is_scrolling()
    );
    assert_eq!(
        position.user_scroll_direction(),
        ScrollDirection::Reverse,
        "rebuilt: the spring keeps the user's direction"
    );
    t.settle();
    assert_eq!(controller.pixels(), 0.0, "premise: the spring rests");
    t.finish();

    // A nested list's remainder, the list at its end.
    let (controller, inner) = (ScrollController::new(), ScrollController::new());
    let mut t = Tester::mount(nested_body(&controller, &inner, Some(anchors(100.0))));
    inner.jump_to(1600.0).expect("no build is running");
    t.pump();
    finger.press(&mut t, at(200.0));
    drag_to(&mut t, &finger, 170.0);
    drag_to(&mut t, &finger, 140.0);
    assert_eq!(
        (inner.pixels(), controller.pixels()),
        (1600.0, 30.0),
        "premise: the outer view takes the remainder"
    );
    release_at_rest(&mut t, &finger);
    t.pump();
    let position = controller.position();
    assert!(
        controller.pixels() < 30.0 && position.is_scrolling(),
        "premise: the spring runs back toward the start: {}",
        controller.pixels()
    );
    assert_eq!(
        position.user_scroll_direction(),
        ScrollDirection::Reverse,
        "nested: the spring keeps the user's direction"
    );
    t.settle();
    assert_eq!(controller.pixels(), 0.0, "premise: the spring rests");
    t.finish();
}

/// A press that catches a settle spring and lifts at rest springs the view
/// to the snap target again, scrolling in the direction the user last
/// scrolled in: the press's stop ended the scroll, which resets the
/// position's own direction. The spring, toward a target before the
/// drag's end, returns more of the header, and its end snaps it open.
/// An activity listener that panics as that spring
/// raises the scroll leaves it running: the panic reaches the lift, and the
/// spring rests on the target and ends the scroll. A rebuild under the
/// spring that gives the scroll view another owner keeps the direction.
#[test]
fn a_press_that_catches_a_spring_and_lifts_springs_in_the_users_direction() {
    // Whether the listener panics, and whether a rebuild under the spring
    // gives the scroll view another owner.
    for (panics, replaced) in [(false, false), (true, false), (false, true)] {
        let controller = ScrollController::new();
        let view = |contain: bool| {
            let mut slivers = vec![
                SliverFloatingHeader::new(header_child())
                    .into_view()
                    .boxed(),
            ];
            slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
            let snap: SharedSnapPolicy =
                Rc::new(AnchorSnap::try_new([0.0, 270.0]).expect("ascending anchors"));
            let view = CustomScrollView::new(slivers)
                .controller(controller.clone())
                .snap_policy(snap);
            Constrain::tight(WINDOW).child(if contain {
                view.overscroll_behavior(OverscrollBehavior::Contain)
            } else {
                view
            })
        };
        let mut t = Tester::mount(view(false));
        let finger = HeldPointer::touch();
        hide_and_press(&mut t, &controller, &finger, 200.0);
        drag_to(&mut t, &finger, 220.0);
        assert_eq!(
            header_state(&mut t).0,
            20.0,
            "premise: the drag returns 20 of the header"
        );
        release_at_rest(&mut t, &finger);
        t.pump();
        t.pump();
        let caught = controller.pixels();
        assert!(
            caught > 270.0 && caught < 280.0,
            "premise: the spring runs toward 270: {caught}"
        );
        if replaced {
            t.replace_root(view(true));
        }
        finger.press(&mut t, at(200.0));
        let position = controller.position();
        assert!(
            !position.is_scrolling(),
            "premise: the press stops the spring"
        );
        let armed = Rc::new(Cell::new(panics));
        let (watched, arm) = (controller.clone(), Rc::clone(&armed));
        let listener = position.add_activity_listener(Rc::new(move || {
            assert!(
                !(watched.position().is_scrolling() && arm.replace(false)),
                "activity listener failure"
            );
        }));
        assert_eq!(
            raised(|| finger.release(&mut t)).as_deref(),
            panics.then_some("activity listener failure"),
            "panics {panics}, replaced {replaced}: the listener's panic reaches the lift"
        );
        t.pump();
        assert_eq!(
            (position.is_scrolling(), position.user_scroll_direction()),
            (true, ScrollDirection::Forward),
            "panics {panics}, replaced {replaced}: the spring scrolls in the user's direction"
        );
        t.settle();
        listener.detach();
        assert_eq!(
            controller.pixels(),
            270.0,
            "panics {panics}, replaced {replaced}: the spring rests on the target"
        );
        assert!(
            !position.is_scrolling(),
            "panics {panics}, replaced {replaced}: and ends the scroll"
        );
        let shown = header_state(&mut t).0;
        assert_eq!(
            shown, HEADER,
            "panics {panics}, replaced {replaced}: the spring returns more of the header, and its end snaps it open"
        );
        t.finish_unchecked("an input step unwound with the panic the test raises");
    }
}

/// A [`SliverFloatingHeader`] under a [`GlobalKey`], so that a test can move
/// its state between viewports.
#[derive(Clone, StatefulView)]
struct KeyedHeader {
    #[view(key)]
    key: GlobalKey<KeyedHeaderState>,
}

struct KeyedHeaderState;

impl StatefulView for KeyedHeader {
    type State = KeyedHeaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedHeaderState
    }
}

impl ViewState<KeyedHeader> for KeyedHeaderState {
    fn build(&self, _view: &KeyedHeader, _ctx: &dyn BuildContext) -> impl IntoView {
        SliverFloatingHeader::new(header_child())
    }
}

/// A header that leaves its scroll view for a viewport no scrollable drives
/// stops following the scroll view: the scroll view's next scroll asks it
/// for no rebuild. Back in the scroll view it follows it again, and the end
/// of a scroll there snaps it.
#[test]
fn a_floating_header_follows_only_the_scroll_view_it_is_in() {
    let (controller, key) = (ScrollController::new(), GlobalKey::new());
    let tree = |inside: bool| {
        let header = || KeyedHeader { key: key.clone() }.boxed();
        let mut scrolled = Vec::new();
        let mut fixed = Vec::new();
        if inside {
            scrolled.push(header());
        } else {
            fixed.push(header());
        }
        scrolled.extend((0..20).map(|index| item(&format!("Item {index}"))));
        fixed.push(item("Fixed"));
        Constrain::tight(WINDOW).child(Column::new(vec![
            SizedBox::new(WINDOW.width, 300.0)
                .child(CustomScrollView::new(scrolled).controller(controller.clone()))
                .boxed(),
            SizedBox::new(WINDOW.width, 100.0)
                .child(Viewport::new(ScrollPosition::fixed(0.0), fixed))
                .boxed(),
        ]))
    };
    // The header's rebuilds over the frames of a programmatic scroll to
    // `target`, which raises the activity of the scroll view's position
    // and ends it: the scroll starts and ends without input, so every
    // frame it runs is a frame of the pump that reports it.
    let edge_rebuilds = |t: &mut Tester, target: f64| {
        controller
            .animate_to(
                target,
                Duration::from_millis(100),
                SharedCurve::new(curves::LINEAR),
            )
            .expect("no build is running");
        t.pump_for(Duration::from_millis(200));
        assert!(
            controller.pixels() == target && !controller.position().is_scrolling(),
            "premise: the scroll view scrolled to {target}, and stopped"
        );
        t.frame().report().build.count(RebuildReason::AnimationTick)
    };
    let mut t = Tester::mount(tree(true));
    assert!(
        edge_rebuilds(&mut t, 100.0) > 0,
        "premise: in the scroll view, the scroll's edge rebuilds the header"
    );
    t.replace_root(tree(false));
    t.pump();
    assert_eq!(
        top_of(&mut t, "Header"),
        300.0,
        "premise: the header moved to the fixed viewport"
    );
    assert_eq!(
        edge_rebuilds(&mut t, 200.0),
        0,
        "the scroll view's scroll rebuilds nothing"
    );

    t.replace_root(tree(true));
    t.pump();
    controller.jump_to(300.0).expect("no build is running");
    t.pump();
    assert_eq!(
        header_state(&mut t),
        (0.0, -HEADER),
        "premise: back in the scroll view, the jump hides the header"
    );
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(100.0));
    drag_to(&mut t, &finger, 130.0);
    assert_eq!(
        header_state(&mut t).0,
        30.0,
        "premise: the drag returns 30 of the header"
    );
    release_at_rest(&mut t, &finger);
    t.settle();
    assert_eq!(
        header_state(&mut t).0,
        HEADER,
        "the end of the scroll snaps the header open"
    );
    t.finish();
}

/// A floating [`SliverPersistentHeader`] [`HEADER`] long that snaps over
/// 64 ms, recording the shrink offset of each build.
struct SnappingDelegate {
    builds: Rc<std::cell::RefCell<Vec<f64>>>,
}

impl SliverPersistentHeaderDelegate for SnappingDelegate {
    fn build(&self, _ctx: &dyn BuildContext, shrink_offset: f64, _overlaps: bool) -> BoxedView {
        self.builds.borrow_mut().push(shrink_offset);
        SizedBox::new(WINDOW.width, HEADER).into_view().boxed()
    }

    fn min_extent(&self) -> f64 {
        0.0
    }

    fn max_extent(&self) -> f64 {
        HEADER
    }

    fn snap_configuration(&self) -> Option<FloatingHeaderSnapConfiguration> {
        Some(FloatingHeaderSnapConfiguration::new(
            SharedCurve::new(curves::LINEAR),
            Duration::from_millis(64),
        ))
    }
}

/// A floating [`SliverPersistentHeader`] under a [`GlobalKey`], so that a
/// test can move its state between scroll views.
#[derive(Clone, StatefulView)]
struct KeyedPersistentHeader {
    #[view(key)]
    key: GlobalKey<KeyedPersistentHeaderState>,
    builds: Rc<std::cell::RefCell<Vec<f64>>>,
}

struct KeyedPersistentHeaderState;

impl StatefulView for KeyedPersistentHeader {
    type State = KeyedPersistentHeaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        KeyedPersistentHeaderState
    }
}

impl ViewState<KeyedPersistentHeader> for KeyedPersistentHeaderState {
    fn build(&self, view: &KeyedPersistentHeader, _ctx: &dyn BuildContext) -> impl IntoView {
        SliverPersistentHeader::new(SnappingDelegate {
            builds: Rc::clone(&view.builds),
        })
        .floating(true)
    }
}

/// A floating header moved to another scroll view while a drag back on
/// the first one is under way starts over on the new one: the drag's
/// direction is not the new view's, so a programmatic scroll there, which
/// carries no direction of the user, ends with no snap; the end of a user
/// scroll there snaps it.
#[test]
fn a_header_moved_to_another_scroll_view_mid_drag_follows_only_its_scrolls() {
    let (first, second, key) = (
        ScrollController::new(),
        ScrollController::new(),
        GlobalKey::new(),
    );
    let builds = Rc::new(std::cell::RefCell::new(Vec::new()));
    let tree = |in_first: bool| {
        let view = |controller: &ScrollController, holds: bool| {
            let mut slivers = Vec::new();
            if holds {
                slivers.push(
                    KeyedPersistentHeader {
                        key: key.clone(),
                        builds: Rc::clone(&builds),
                    }
                    .boxed(),
                );
            }
            slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
            SizedBox::new(WINDOW.width, 200.0)
                .child(CustomScrollView::new(slivers).controller(controller.clone()))
                .boxed()
        };
        Constrain::tight(WINDOW).child(Column::new(vec![
            view(&first, in_first),
            view(&second, !in_first),
        ]))
    };
    let shrink = || *builds.borrow().last().expect("the header built");
    let mut t = Tester::mount(tree(true));
    first.jump_to(300.0).expect("no build is running");
    second.jump_to(300.0).expect("no build is running");
    t.pump();
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(100.0));
    drag_to(&mut t, &finger, 120.0);
    let position = first.position();
    assert_eq!(
        (position.is_scrolling(), position.user_scroll_direction()),
        (true, ScrollDirection::Forward),
        "premise: the drag scrolls the first view back"
    );

    t.replace_root(tree(false));
    t.pump();
    assert_eq!(
        shrink(),
        HEADER,
        "premise: the header is hidden in the second view"
    );
    second
        .animate_to(
            310.0,
            Duration::from_millis(100),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(200));
    t.pump_for(Duration::from_millis(200));
    assert!(
        second.pixels() == 310.0 && !second.position().is_scrolling(),
        "premise: the second view scrolled to 310, and stopped"
    );
    assert_eq!(
        shrink(),
        HEADER,
        "the end of the programmatic scroll snaps nothing: {:?}",
        builds.borrow()
    );

    release_at_rest(&mut t, &finger);
    t.settle();
    assert_eq!(
        shrink(),
        HEADER,
        "the first view's end snaps nothing either"
    );
    let other = HeldPointer::touch();
    other.press(&mut t, at(300.0));
    drag_to(&mut t, &other, 320.0);
    release_at_rest(&mut t, &other);
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        shrink(),
        0.0,
        "the end of a user scroll back on the second view snaps the header open"
    );
    t.finish();
}

/// A floating header moved, mid-snap, into a scroll view whose scroll is
/// under way stops the snap its old view's settle started, as that scroll's
/// rising edge would have: it then moves only with the new view's scroll.
#[test]
fn a_header_moved_into_a_scrolling_view_stops_the_snap_of_its_old_view() {
    let (first, second, key) = (
        ScrollController::new(),
        ScrollController::new(),
        GlobalKey::new(),
    );
    let builds = Rc::new(std::cell::RefCell::new(Vec::new()));
    let tree = |in_first: bool| {
        let view = |controller: &ScrollController, holds: bool| {
            let mut slivers = Vec::new();
            if holds {
                slivers.push(
                    KeyedPersistentHeader {
                        key: key.clone(),
                        builds: Rc::clone(&builds),
                    }
                    .boxed(),
                );
            }
            slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
            SizedBox::new(WINDOW.width, 200.0)
                .child(CustomScrollView::new(slivers).controller(controller.clone()))
                .boxed()
        };
        Constrain::tight(WINDOW).child(Column::new(vec![
            view(&first, in_first),
            view(&second, !in_first),
        ]))
    };
    let shrink = || *builds.borrow().last().expect("the header built");
    let mut t = Tester::mount(tree(true));
    first.jump_to(300.0).expect("no build is running");
    second.jump_to(300.0).expect("no build is running");
    t.pump();
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(300.0));
    drag_to(&mut t, &finger, 320.0);
    assert!(
        second.position().is_scrolling(),
        "premise: the finger drags the second view"
    );

    let pulse = Wheel::at(at(100.0)).precise().scroll(0.0, -30.0);
    t.perform(&Gesture::new().wheel(pulse).build());
    t.pump();
    t.pump();
    t.pump();
    let snapping = shrink();
    assert!(
        snapping < HEADER - 30.0,
        "premise: the wheel's settle snaps the returned header open: {:?}",
        builds.borrow()
    );

    t.replace_root(tree(false));
    let moved = shrink();
    assert!(
        moved > 0.0,
        "premise: the header is still partly hidden: {moved}"
    );
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        shrink(),
        moved,
        "the old view's snap stops in the scrolling view: {:?}",
        builds.borrow()
    );
    finger.release(&mut t);
    t.finish();
}

/// A key's step taken while a finger drags the view starts no deferred end
/// of its own: the drag carries the scroll on, the view goes on following
/// the finger as a scroll, and the lift ends it where the drag left it.
#[test]
fn a_key_pressed_during_a_drag_leaves_the_drag_scrolling() {
    let controller = ScrollController::new();
    let slivers = (0..20)
        .map(|index| item(&format!("Item {index}")))
        .collect::<Vec<BoxedView>>();
    let mut t = Tester::mount(
        Constrain::tight(WINDOW).child(
            CustomScrollView::new(slivers)
                .controller(controller.clone())
                .autofocus(true),
        ),
    );
    let position = controller.position();
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(300.0));
    drag_to(&mut t, &finger, 260.0);
    drag_to(&mut t, &finger, 240.0);
    assert!(position.is_scrolling(), "premise: the drag scrolls");
    let dragged = controller.pixels();

    t.press_keys(&["ArrowDown"]);
    t.pump();
    let stepped = controller.pixels();
    assert!(stepped > dragged, "premise: the key steps the view");
    assert!(
        position.is_scrolling(),
        "the frame after the key's step leaves the drag scrolling"
    );
    drag_to(&mut t, &finger, 200.0);
    assert!(
        controller.pixels() > stepped && position.is_scrolling(),
        "the drag goes on as a scroll, at {}",
        controller.pixels()
    );
    release_at_rest(&mut t, &finger);
    t.settle();
    assert!(!position.is_scrolling(), "the lift ends the scroll");
    t.finish();
}

/// A nested list's settle run in a sequence its user scroll handed to the
/// outer view at the list's edge reaches the outer view as motion of the
/// framework: it moves the outer view against the user's drag, and the
/// outer view reports the direction the user scrolled it in, not the run's.
#[test]
fn a_nested_settle_handed_to_the_outer_view_reports_the_users_direction() {
    let (controller, inner) = (ScrollController::new(), ScrollController::new());
    let toward_the_end: SharedSnapPolicy = Rc::new(SnapBy(Box::new(|_| 30.0)));
    let body = SliverToBoxAdapter::new().child(
        SizedBox::new(WINDOW.width, WINDOW.height).child(
            ListView::builder(40, ITEM, |index| {
                (index < 40).then(|| {
                    SizedBox::new(WINDOW.width, ITEM)
                        .child(Text::new(format!("Row {index}")))
                        .into_view()
                        .boxed()
                })
            })
            .controller(inner.clone())
            .snap_policy(toward_the_end),
        ),
    );
    let slivers: Vec<BoxedView> = vec![
        SliverFloatingHeader::new(header_child())
            .into_view()
            .boxed(),
        body.into_view().boxed(),
        item("After"),
    ];
    let within_sequence = flui_interaction::gesture::GestureSettingsSource::new(
        crate::nested_scroll::remainder_preset(
            flui_interaction::gesture::RemainderHandoff::AtEdgeWithinSequence,
        ),
    );
    let mut t = Tester::mount(
        Constrain::tight(WINDOW).child(crate::scroll::FlingProfile {
            provider: within_sequence.provider(),
            child: CustomScrollView::new(slivers)
                .controller(controller.clone())
                .boxed(),
        }),
    );
    controller.jump_to(100.0).expect("no build is running");
    t.pump();
    let heard = Rc::new(std::cell::RefCell::new(Vec::new()));
    let (watched, log) = (controller.clone(), Rc::clone(&heard));
    let listener = controller
        .position()
        .add_activity_listener(Rc::new(move || {
            let position = watched.position();
            log.borrow_mut().push((
                position.is_scrolling(),
                position.user_scroll_direction(),
                watched.pixels(),
            ));
        }));

    let finger = HeldPointer::touch();
    finger.press(&mut t, at(150.0));
    drag_to(&mut t, &finger, 190.0);
    drag_to(&mut t, &finger, 220.0);
    let dragged = controller.pixels();
    assert_eq!(
        (dragged, inner.pixels()),
        (70.0, 0.0),
        "premise: the list at its start hands the drag to the outer view"
    );
    let at_release = controller.position().user_scroll_direction();
    assert_eq!(
        at_release,
        ScrollDirection::Forward,
        "premise: the drag back scrolls the outer view forward"
    );
    release_at_rest(&mut t, &finger);
    t.settle();
    assert!(
        inner.pixels() == 0.0 && controller.pixels() > dragged,
        "premise: the list's settle toward its end moved the outer view, to {}",
        controller.pixels()
    );
    let moved: Vec<ScrollDirection> = heard
        .borrow()
        .iter()
        .filter(|(scrolling, _, pixels)| *scrolling && *pixels > dragged)
        .map(|(_, direction, _)| *direction)
        .collect();
    assert_eq!(
        moved
            .iter()
            .find(|direction| **direction != ScrollDirection::Idle),
        Some(&at_release),
        "the run reports the direction of the release, which the drag's end reset: {:?}",
        heard.borrow()
    );
    assert!(
        !moved.contains(&ScrollDirection::Reverse),
        "the outer view reports no direction of the run: {:?}",
        heard.borrow()
    );
    listener.detach();
    t.finish();
}
