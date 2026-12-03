//! `SliverFloatingHeader`: it leaves with the content and returns on a scroll
//! back, snaps when a user scroll ends with it partly shown, on a controller
//! its state binds to the window's frames when it is created, and hears a
//! scroll a nested scrollable hands to its scroll view.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, Simulation, Vsync, curves};
use flui_foundation::geometry::Size;
use flui_objects::{RenderParagraph, RenderSliverFloatingHeader};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ScrollPhase;
use flui_rendering::view::ScrollDirection;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    AnchorSnap, BouncingScrollPhysics, ClampingScrollPhysics, CustomScrollView,
    FloatingHeaderSnapConfiguration, FloatingHeaderSnapMode, HeaderFrame, HeaderLayout, ListView,
    ScrollController, ScrollMetrics, ScrollPhysics, ScrollView, SharedSnapPolicy, SizedBox,
    SliverFloatingHeader, SliverToBoxAdapter, SnapPolicy, Text,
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
    let mut slivers = vec![header.into_view().boxed()];
    slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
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
    // and on a rebuild: linear over 100 ms has ended by 120 ms, where the
    // default snap still runs.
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
        t.pump_for(Duration::from_millis(120));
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

/// A physics whose ballistic simulation panics the first time a release asks
/// for one, and clamps at the extents.
#[derive(Debug)]
struct BallisticPanicsOnce {
    armed: Cell<bool>,
    clamping: ClampingScrollPhysics,
}

impl ScrollPhysics for BallisticPanicsOnce {
    fn apply_boundary_conditions(&self, metrics: &ScrollMetrics, proposed_pixels: f64) -> f64 {
        self.clamping
            .apply_boundary_conditions(metrics, proposed_pixels)
    }

    fn create_ballistic_simulation(
        &self,
        metrics: &ScrollMetrics,
        velocity_px_per_sec: f64,
    ) -> Option<Box<dyn Simulation>> {
        assert!(!self.armed.replace(false), "physics failure");
        self.clamping
            .create_ballistic_simulation(metrics, velocity_px_per_sec)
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

/// A snap policy or a physics that panics when a release asks it where to go
/// starts no run: its panic reaches the lift, once, the scroll view stops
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
    let physics = || {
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
                .physics(Rc::new(BallisticPanicsOnce {
                    armed: Cell::new(true),
                    clamping: ClampingScrollPhysics::new(),
                })),
        );
        (Tester::mount(view), controller, "physics failure")
    };
    for (mut t, controller, message) in [snap(), physics()] {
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
/// once; and the next drag scrolls as usual. A key that starts a scroll
/// under a listener that panics still moves the view, in the user's
/// direction.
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

    // A key's step: the listener panics as the key starts the scroll, and
    // the key still moves the view, scrolling in the user's direction.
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
    let (watched, log, armed) = (controller.clone(), Rc::clone(&heard), Cell::new(true));
    let listener = controller
        .position()
        .add_activity_listener(Rc::new(move || {
            let position = watched.position();
            log.borrow_mut()
                .push((position.is_scrolling(), position.user_scroll_direction()));
            assert!(
                !(position.is_scrolling() && armed.replace(false)),
                "activity listener failure"
            );
        }));
    assert_eq!(
        raised(|| t.press_keys(&["ArrowDown"])).as_deref(),
        Some("activity listener failure"),
        "the rising edge's panic reaches the key"
    );
    t.settle();
    assert!(controller.pixels() > 0.0, "the key moves the view");
    assert!(
        heard.borrow().contains(&(true, ScrollDirection::Reverse)),
        "scrolling in the user's direction: {:?}",
        heard.borrow()
    );
    listener.detach();
    t.finish_unchecked("an input step unwound with the panic the test raises");
}

/// A nested list's remainder keeps the outer scroll view scrolling for as
/// long as something moves it: a lift at speed hands the outer view a run,
/// which scrolls on in the user's direction and ends the scroll when it
/// rests; a snap policy that takes the view over with a jump ends it at the
/// lift; and a trackpad's momentum the list cannot take moves it and
/// returns the header as a drag does.
#[test]
fn a_nested_remainder_scrolls_the_outer_view_until_its_motion_ends() {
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
