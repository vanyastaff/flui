//! `AnchoredPlacement` places a floating child against its anchor: on its
//! preferred side when that has room, then on the next listed side, shifted
//! to stay inside the area, mirrored right-to-left, finite for any input;
//! a child with room on no side is shrunk to the roomiest side or overlaps
//! and says so. `AnchoredLayout` keeps the side a child is on across
//! rebuilds through the state's `PlacementMemory`, and its area keeps clear
//! of the keyboard. The popup menu's and the selection toolbar's own
//! placement rows are in `context_menu_area` and `selection_menu`.

use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Rect, Size};
use flui_platform::{KeyboardPlacement, SoftKeyboard, WindowInsets};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_widgets::{
    AnchoredLayout, AnchoredPlacement, CustomSingleChildLayout, NoFit, PlacementAlignment,
    PlacementArea, PlacementMemory, PlacementSide, Semantics, SizedBox,
};

const LTR: TextDirection = TextDirection::Ltr;
const RTL: TextDirection = TextDirection::Rtl;

/// The area every pure row places in: a 400 × 300 overlay.
fn area() -> Rect {
    Rect::from_ltwh(0.0, 0.0, 400.0, 300.0)
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-9
}

/// Whether `child` at `offset` lies inside `area`.
fn inside(area: Rect, (x, y): (f64, f64), child: Size) -> bool {
    x >= area.left() - 1e-9
        && y >= area.top() - 1e-9
        && x + child.width <= area.right() + 1e-9
        && y + child.height <= area.bottom() + 1e-9
}

/// The side its first listed side names, the child centred on the anchor and
/// `gap` off it, when that side has room; a later side with room is not
/// taken over it.
#[test]
fn a_placement_takes_its_preferred_side_when_it_fits() {
    let anchor = Rect::from_ltwh(100.0, 100.0, 50.0, 20.0);
    let child = Size::new(80.0, 40.0);
    for (preferred, other, expected) in [
        (PlacementSide::Below, PlacementSide::Above, (85.0, 124.0)),
        (PlacementSide::Above, PlacementSide::Below, (85.0, 56.0)),
        (PlacementSide::End, PlacementSide::Start, (154.0, 90.0)),
        (PlacementSide::Start, PlacementSide::End, (16.0, 90.0)),
    ] {
        let placed = AnchoredPlacement::new(preferred)
            .fallback(other)
            .gap(4.0)
            .place(anchor, child, area(), LTR, None);
        assert_eq!(placed.side, preferred, "{preferred:?} has room");
        assert!(
            close(placed.offset.dx, expected.0) && close(placed.offset.dy, expected.1),
            "{preferred:?}: the child is at {:?}, expected {expected:?}",
            placed.offset
        );
        assert!(!placed.covers_anchor && placed.anchor_in_area);
    }
}

/// A side without room passes to the next listed one, in the order listed:
/// below and after the anchor have none by the bottom-right corner, so the
/// child goes over it; with room after it, after it, though over has room too.
#[test]
fn a_placement_falls_back_in_order() {
    let child = Size::new(60.0, 40.0);
    let placement = AnchoredPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::End)
        .fallback(PlacementSide::Above)
        .fallback(PlacementSide::End);
    let corner = Rect::from_ltwh(360.0, 270.0, 30.0, 20.0);
    let placed = placement.place(corner, child, area(), LTR, None);
    assert_eq!(
        placed.side,
        PlacementSide::Above,
        "only over the anchor has room"
    );
    assert!(close(placed.offset.dy, 230.0), "{:?}", placed.offset);

    let bottom = Rect::from_ltwh(100.0, 270.0, 30.0, 20.0);
    let placed = placement.place(bottom, child, area(), LTR, None);
    assert_eq!(placed.side, PlacementSide::End, "after comes before over");
    assert!(close(placed.offset.dx, 130.0), "{:?}", placed.offset);
}

/// A child centred on an anchor by an edge is moved along its side to stay
/// `margin` inside the area, at either edge; the side it is on is kept.
#[test]
fn a_placement_shifts_to_stay_inside() {
    let child = Size::new(120.0, 40.0);
    let placement = AnchoredPlacement::new(PlacementSide::Below).margin(8.0);
    for (name, anchor, x) in [
        (
            "by the left edge",
            Rect::from_ltwh(10.0, 100.0, 20.0, 20.0),
            8.0,
        ),
        (
            "by the right edge",
            Rect::from_ltwh(370.0, 100.0, 20.0, 20.0),
            272.0,
        ),
        (
            "in the middle",
            Rect::from_ltwh(190.0, 100.0, 20.0, 20.0),
            140.0,
        ),
    ] {
        let placed = placement.place(anchor, child, area(), LTR, None);
        assert_eq!(placed.side, PlacementSide::Below, "{name}");
        assert!(
            close(placed.offset.dx, x) && close(placed.offset.dy, 120.0),
            "{name}: the child is at {:?}, expected x {x}",
            placed.offset
        );
    }
}

/// The side a child is on is kept while it still has room there: an anchor
/// moving back and forth across the point where the preferred side has room
/// again only just leaves the child where it is, though a child placed
/// afresh there would take the preferred side.
#[test]
fn a_placement_does_not_flip_back_and_forth_at_the_threshold() {
    let child = Size::new(60.0, 50.0);
    let placement = AnchoredPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above);
    // The room under the anchor is 49 at the first height and 51 at the second.
    let without_room = Rect::from_ltwh(100.0, 231.0, 40.0, 20.0);
    let with_room = Rect::from_ltwh(100.0, 229.0, 40.0, 20.0);
    assert_eq!(
        placement.place(with_room, child, area(), LTR, None).side,
        PlacementSide::Below,
        "placed afresh, the child takes its preferred side"
    );

    let mut current = None;
    let mut sides = Vec::new();
    for anchor in [without_room, with_room, without_room, with_room, with_room] {
        let placed = placement.place(anchor, child, area(), LTR, current);
        current = Some(placed.side);
        sides.push(placed.side);
    }
    assert_eq!(
        sides,
        [PlacementSide::Above; 5],
        "the child stays over the anchor"
    );

    // An unlisted current side is not kept.
    let placed = placement.place(with_room, child, area(), LTR, Some(PlacementSide::End));
    assert_eq!(placed.side, PlacementSide::Below);
}

/// A floating child whose anchor a signal moves, laid out by
/// `AnchoredLayout` with the memory its state was born with.
#[derive(Clone, StatefulView)]
struct Floating {
    anchor: SharedSignal<Rect>,
    placement: AnchoredPlacement,
    child: Size,
}

struct FloatingState {
    memory: PlacementMemory,
}

impl StatefulView for Floating {
    type State = FloatingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        self.anchor.bind(ctx);
        FloatingState {
            memory: PlacementMemory::new(),
        }
    }
}

impl ViewState<Floating> for FloatingState {
    fn build(&self, view: &Floating, ctx: &dyn BuildContext) -> impl IntoView {
        let layout = AnchoredLayout::new(
            view.placement,
            view.anchor.get(ctx),
            PlacementArea::of(ctx),
            LTR,
            self.memory.clone(),
        );
        CustomSingleChildLayout::new(layout).child(
            Semantics::new()
                .container(true)
                .identifier("floating")
                .label("floating")
                .child(SizedBox::new(view.child.width, view.child.height)),
        )
    }
}

/// Over-or-under placement of a 60 × 50 child, preferring under.
fn under_or_over() -> AnchoredPlacement {
    AnchoredPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::Above)
        .no_fit(NoFit::Overlap)
}

fn mount_floating(anchor: &SharedSignal<Rect>) -> Tester {
    Tester::mount_in(
        Floating {
            anchor: anchor.clone(),
            placement: under_or_over(),
            child: Size::new(60.0, 50.0),
        },
        TestWindow::new(WindowSpec::new(400, 300)),
    )
}

/// The top edge of the floating child in the window.
fn floating_top(t: &mut Tester) -> f64 {
    t.rect(&find::id("floating")).y
}

/// A rebuild of the popup with its anchor moved to where under has room
/// again only just keeps the child over the anchor, where it went first; a
/// popup opened afresh there goes under.
#[test]
fn a_placement_keeps_its_side_across_a_rebuild() {
    let anchor = SharedSignal::new(Rect::from_ltwh(100.0, 231.0, 40.0, 20.0));
    let mut t = mount_floating(&anchor);
    assert!(
        (floating_top(&mut t) - 181.0).abs() < 0.5,
        "no room under: over the anchor"
    );

    anchor.set(Rect::from_ltwh(100.0, 229.0, 40.0, 20.0));
    t.pump();
    assert!(
        (floating_top(&mut t) - 179.0).abs() < 0.5,
        "rebuilt with room under, the child stays over the anchor"
    );
    t.finish();

    let moved = SharedSignal::new(Rect::from_ltwh(100.0, 229.0, 40.0, 20.0));
    let mut fresh = mount_floating(&moved);
    assert!(
        (floating_top(&mut fresh) - 249.0).abs() < 0.5,
        "a new popup there goes under the anchor"
    );
    fresh.finish();
}

/// Start and end follow the reading direction, for the side and for the
/// alignment along it.
#[test]
fn a_placement_mirrors_in_rtl() {
    let anchor = Rect::from_ltwh(150.0, 100.0, 40.0, 20.0);
    let child = Size::new(60.0, 30.0);
    let start = AnchoredPlacement::new(PlacementSide::Start).alignment(PlacementAlignment::Start);
    let ltr = start.place(anchor, child, area(), LTR, None);
    let rtl = start.place(anchor, child, area(), RTL, None);
    assert!(
        close(ltr.offset.dx, 90.0) && close(ltr.offset.dy, 100.0),
        "{ltr:?}"
    );
    assert!(
        close(rtl.offset.dx, 190.0) && close(rtl.offset.dy, 100.0),
        "{rtl:?}"
    );

    let below = AnchoredPlacement::new(PlacementSide::Below).alignment(PlacementAlignment::Start);
    let ltr = below.place(anchor, child, area(), LTR, None);
    let rtl = below.place(anchor, child, area(), RTL, None);
    assert!(
        close(ltr.offset.dx, 150.0),
        "LTR hangs from the left edge: {ltr:?}"
    );
    assert!(
        close(rtl.offset.dx, 130.0),
        "RTL hangs from the right edge: {rtl:?}"
    );

    // By the edge it would run past, the child hangs from the anchor's other edge.
    let by_left = Rect::from_ltwh(20.0, 100.0, 10.0, 20.0);
    let rtl = below.place(by_left, child, area(), RTL, None);
    assert!(
        close(rtl.offset.dx, 20.0),
        "RTL by the left edge flips: {rtl:?}"
    );
    assert_eq!(
        start.room(anchor, area(), PlacementSide::Start, RTL),
        Size::new(210.0, 300.0)
    );
}

/// A child larger than the area stands at its start, the right in
/// right-to-left text; a child of no finite size or an anchor of none still
/// gets a finite offset, and a child no larger than the area stays inside it
/// wherever its anchor is, out of the area included.
#[test]
fn a_placement_of_a_child_larger_than_the_area_is_finite() {
    let placement = AnchoredPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::Above)
        .no_fit(NoFit::Overlap);
    let anchor = Rect::from_ltwh(100.0, 100.0, 20.0, 20.0);
    let huge = Size::new(1000.0, 1000.0);
    let ltr = placement.place(anchor, huge, area(), LTR, None);
    assert!(
        close(ltr.offset.dx, 0.0) && close(ltr.offset.dy, 0.0),
        "{ltr:?}"
    );
    let rtl = placement.place(anchor, huge, area(), RTL, None);
    assert!(
        close(rtl.offset.dx, -600.0) && close(rtl.offset.dy, 0.0),
        "{rtl:?}"
    );

    for (child, anchor) in [
        (Size::new(f64::INFINITY, f64::INFINITY), anchor),
        (Size::new(f64::NAN, 40.0), anchor),
        (
            Size::new(60.0, 40.0),
            Rect::from_ltwh(f64::NAN, f64::INFINITY, 1.0, 1.0),
        ),
    ] {
        for direction in [LTR, RTL] {
            let placed = placement.place(anchor, child, area(), direction, None);
            assert!(
                placed.offset.dx.is_finite() && placed.offset.dy.is_finite(),
                "{child:?} against {anchor:?} {direction:?}: {placed:?}"
            );
        }
    }

    // An anchor at infinity in an area of no bound still gives a finite corner.
    let unbounded = Rect::from_ltwh(0.0, 0.0, f64::INFINITY, f64::INFINITY);
    let far = Rect::from_ltwh(f64::INFINITY, f64::INFINITY, 1.0, 1.0);
    let placed = placement.place(far, Size::new(60.0, 40.0), unbounded, LTR, None);
    assert!(
        placed.offset.dx.is_finite() && placed.offset.dy.is_finite(),
        "{placed:?}"
    );

    let child = Size::new(60.0, 40.0);
    for anchor in [
        Rect::from_ltwh(-500.0, -500.0, 10.0, 10.0),
        Rect::from_ltwh(395.0, 295.0, 30.0, 30.0),
        Rect::from_ltwh(0.0, 0.0, 400.0, 300.0),
        Rect::from_ltwh(1000.0, 140.0, 10.0, 10.0),
    ] {
        let placed = placement.place(anchor, child, area(), LTR, None);
        let offset = (placed.offset.dx, placed.offset.dy);
        assert!(inside(area(), offset, child), "{anchor:?}: {placed:?}");
    }
    let out = placement.place(
        Rect::from_ltwh(-500.0, -500.0, 10.0, 10.0),
        child,
        area(),
        LTR,
        None,
    );
    assert!(!out.anchor_in_area, "an anchor out of the area says so");
}

/// Under `NoFit::Shrink` the limit is the room of the roomiest listed side,
/// whatever side the child ends on, so a child that takes all of it fits
/// there and covers nothing; laid out, a child that wants more is held to it.
#[test]
fn a_placement_that_shrinks_fits_on_its_roomiest_side() {
    let anchor = Rect::from_ltwh(100.0, 100.0, 40.0, 20.0);
    let placement = AnchoredPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(4.0)
        .margin(8.0)
        .no_fit(NoFit::Shrink);
    let limit = placement.limit(anchor, area(), LTR);
    assert_eq!(limit, Size::new(384.0, 168.0), "the room under the anchor");
    let placed = placement.place(anchor, limit, area(), LTR, None);
    assert_eq!(placed.side, PlacementSide::Below);
    assert!(!placed.covers_anchor, "{placed:?}");
    assert!(close(placed.offset.dy, 124.0), "{placed:?}");

    let anchor_signal = SharedSignal::new(anchor);
    let mut t = Tester::mount_in(
        Floating {
            anchor: anchor_signal,
            placement,
            child: Size::new(1000.0, 1000.0),
        },
        TestWindow::new(WindowSpec::new(400, 300)),
    );
    let laid = t.rect(&find::id("floating"));
    assert!(
        (laid.height - 168.0).abs() < 0.5 && (laid.y - 124.0).abs() < 0.5,
        "the child is held to the room under the anchor: {laid:?}"
    );
    t.finish();
}

/// Under `NoFit::Overlap` a child with room on no side keeps its size, is
/// clamped into the area on the roomiest side and reports that it covers its
/// anchor; one with room covers nothing.
#[test]
fn a_placement_that_overlaps_reports_that_it_covers_its_anchor() {
    let anchor = Rect::from_ltwh(100.0, 120.0, 40.0, 20.0);
    let placement = AnchoredPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .no_fit(NoFit::Overlap);
    assert_eq!(
        placement.limit(anchor, area(), LTR),
        Size::new(400.0, 300.0)
    );
    let tall = Size::new(60.0, 200.0);
    let placed = placement.place(anchor, tall, area(), LTR, None);
    assert!(placed.covers_anchor, "{placed:?}");
    assert_eq!(placed.side, PlacementSide::Below, "under has more room");
    assert!(
        close(placed.offset.dy, 100.0),
        "clamped into the area: {placed:?}"
    );
    assert!(inside(area(), (placed.offset.dx, placed.offset.dy), tall));

    let short = Size::new(60.0, 40.0);
    let placed = placement.place(anchor, short, area(), LTR, None);
    assert!(!placed.covers_anchor, "{placed:?}");
}

/// The area a laid-out placement uses is the window less the docked
/// keyboard: a child that would go under an anchor just above the keyboard
/// goes over it, and stays clear of the keyboard.
#[test]
fn a_placement_stays_above_the_keyboard() {
    const FRAME: Duration = Duration::from_millis(16);
    let keyboard = SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
        inset: EdgeInsets::new(0.0, 0.0, 100.0, 0.0),
    })
    .expect("a docked keyboard 100 tall");
    for (insets, top) in [
        (WindowInsets::ZERO.with_keyboard(keyboard), 120.0),
        (WindowInsets::ZERO, 190.0),
    ] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(400, 300).with_insets(insets));
        host.enable_semantics();
        host.attach(&Floating {
            anchor: SharedSignal::new(Rect::from_ltwh(100.0, 170.0, 40.0, 20.0)),
            placement: under_or_over(),
            child: Size::new(60.0, 50.0),
        })
        .expect("a fresh host has no root yet");
        let _ = host.pump(FRAME);
        let _ = host.pump(FRAME);
        let tree = host
            .published_a11y_tree(host.primary_window())
            .expect("semantics are on");
        let node = tree
            .find_by_label("floating")
            .expect("the child is published");
        let bounds = tree.window_bounds(&node).expect("the child has bounds");
        assert!(
            (bounds.y0 - top).abs() < 0.5,
            "with {insets:?} the child's top is at {top}: {bounds:?}"
        );
    }
}
