//! `SliverFloatingHeader`: it leaves with the content and returns on a scroll
//! back, snaps when a user scroll ends with it partly shown, on a controller
//! its state binds to the window's frames when it is created, and hears a
//! scroll a nested scrollable hands to its scroll view.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::Vsync;
use flui_foundation::geometry::Size;
use flui_objects::{RenderParagraph, RenderSliverFloatingHeader};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{HeldPointer, Tester, find};
use flui_view::environment::VsyncScope;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    BouncingScrollPhysics, CustomScrollView, FloatingHeaderSnapMode, HeaderFrame, HeaderLayout,
    ListView, ScrollController, ScrollView, SizedBox, SliverFloatingHeader, SliverToBoxAdapter,
    Text,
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

/// `header`, then `items` items, in a scroll view driven by `controller`.
fn scroll_view(controller: &ScrollController, header: SliverFloatingHeader) -> impl IntoView {
    let mut slivers = vec![header.into_view().boxed()];
    slivers.extend((0..20).map(|index| item(&format!("Item {index}"))));
    Constrain::tight(WINDOW).child(CustomScrollView::new(slivers).controller(controller.clone()))
}

/// A point in the middle of the window's width, `y` from its top.
fn at(y: f64) -> LogicalPoint {
    LogicalPoint::new(150.0, y)
}

/// The header's paint extent and its effective scroll offset.
fn header_state(t: &mut Tester) -> (f64, f64) {
    let paint = t
        .frame()
        .only::<RenderSliverFloatingHeader>()
        .expect("one floating header")
        .sliver
        .expect("the header was laid out")
        .paint_extent;
    let effective = t.frame().read_all::<RenderSliverFloatingHeader, _>(
        RenderSliverFloatingHeader::effective_scroll_offset,
    );
    let [(_, Some(effective))] = effective[..] else {
        panic!("one floating header laid out: {effective:?}");
    };
    (paint, effective)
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

/// Hides the header under a jump to `pixels` and presses `finger` at `y`.
fn hide_and_press(t: &mut Tester, controller: &ScrollController, finger: &HeldPointer, y: f64) {
    controller.jump_to(300.0).expect("no build is running");
    t.pump();
    assert_eq!(
        header_state(t),
        (0.0, 300.0),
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
/// it again at the rate the content moves. A drag that lifts with a tenth of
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
        assert_eq!(top_of(&mut t, "Header"), 0.0, "{snap_mode:?}: at rest");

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
            (20.0, 30.0),
            "{snap_mode:?}: the header returns by 20"
        );
        assert_eq!(
            top_of(&mut t, "Header"),
            -30.0,
            "{snap_mode:?}: its last 20 show"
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
            (10.0, 40.0),
            "{snap_mode:?}: the header leaves as the content moves"
        );
        release_at_rest(&mut t, &finger);
        t.settle();
        assert_eq!(
            header_state(&mut t).0,
            0.0,
            "{snap_mode:?}: a tenth shown snaps hidden"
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
/// open over the snap's duration, on the window's frames, while the content
/// stays where the scroll left it; exactly half snaps it hidden. A new drag
/// stops a snap in flight where it is. The header's child reads a minimum of
/// zero and its extent through `HeaderFrame`.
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
    t.pump_for(Duration::from_millis(150));
    let (paint, _) = header_state(&mut t);
    assert!(
        paint > 30.0 && paint < HEADER,
        "the snap runs on the window's frames: {paint}"
    );
    t.settle();
    assert_eq!(
        header_state(&mut t),
        (HEADER, 0.0),
        "the snap opened the header"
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
    let mut t = Tester::mount(
        Constrain::tight(WINDOW)
            .child(CustomScrollView::new(slivers).controller(controller.clone())),
    );

    // The outer view's range is 50 + 400 + 50 - 400 = 100: its end hides
    // the header and leaves the list from -50 to 350.
    let finger = HeldPointer::touch();
    inner.jump_to(200.0).expect("no build is running");
    controller.jump_to(100.0).expect("no build is running");
    t.pump();
    assert_eq!(header_state(&mut t), (0.0, 100.0), "premise: hidden");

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
        (100.0, (0.0, 100.0)),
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
        (30.0, 20.0),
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
