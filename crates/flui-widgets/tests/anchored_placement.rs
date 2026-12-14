//! `AnchoredPlacement` places a floating child against its anchor: on its
//! preferred side when that has room, then on the next listed side, shifted
//! to stay inside the area, mirrored right-to-left, finite for any input;
//! a child with room on no side is shrunk to the roomiest side or overlaps
//! and says so. `AnchoredLayout` keeps the side a child is on across
//! rebuilds through the state's `PlacementMemory`, gives the preferred side
//! back once it has room to spare, and its area keeps clear of the keyboard
//! and the safe area. The popup menu's and the selection toolbar's own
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
        assert!(!placed.covers_anchor, "{preferred:?}: {placed:?}");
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
/// `margin` inside the area, at either edge; the side it is on is kept. A gap
/// or margin that is negative or not finite is none, and an area narrower
/// than twice the margin keeps the child on its middle line.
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

    let by_left = Rect::from_ltwh(10.0, 100.0, 20.0, 20.0);
    for bad in [-8.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let placed = AnchoredPlacement::new(PlacementSide::Below)
            .gap(bad)
            .margin(bad)
            .place(by_left, child, area(), LTR, None);
        assert!(
            close(placed.offset.dx, 0.0) && close(placed.offset.dy, 120.0),
            "a gap and margin of {bad} are none: {placed:?}"
        );
    }

    let narrow = Rect::from_ltwh(0.0, 0.0, 10.0, 300.0);
    let placed = placement.place(
        Rect::from_ltwh(3.0, 100.0, 4.0, 20.0),
        Size::new(4.0, 10.0),
        narrow,
        LTR,
        None,
    );
    assert!(
        close(placed.offset.dx, 5.0) && close(placed.offset.dy, 120.0),
        "a 10 wide area with a margin of 8 is its middle line: {placed:?}"
    );
}

/// The side a child is on is kept while it still has room there: an anchor
/// moving back and forth across the point where the preferred side has room
/// again only just leaves the child where it is, though a child placed
/// afresh there would take the preferred side. With `FLIP_BACK_SLACK` (16)
/// to spare the preferred side takes it back. A child that exceeds a room by
/// the rounding tolerance still fits it.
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

    // Rooms of 65 and 66 under the anchor: 15 and 16 to spare.
    let above = Some(PlacementSide::Above);
    let short_of_slack = Rect::from_ltwh(100.0, 215.0, 40.0, 20.0);
    let with_slack = Rect::from_ltwh(100.0, 214.0, 40.0, 20.0);
    assert_eq!(
        placement
            .place(short_of_slack, child, area(), LTR, above)
            .side,
        PlacementSide::Above,
        "15 to spare is not enough to flip back"
    );
    let back = placement.place(with_slack, child, area(), LTR, above);
    assert_eq!(back.side, PlacementSide::Below, "16 to spare takes it back");
    assert!(close(back.offset.dy, 234.0), "{back:?}");

    // On under with 1 to spare, the first listed side is kept, though over
    // has room to spare: no side before it can take the child.
    let below = Some(PlacementSide::Below);
    assert_eq!(
        placement.place(with_room, child, area(), LTR, below).side,
        PlacementSide::Below,
        "the first listed side is kept while it fits"
    );

    // Along x the spare is a width: after the anchor with 1 and 16 to spare,
    // the child before it.
    let beside = AnchoredPlacement::new(PlacementSide::End).fallback(PlacementSide::Start);
    let before = Some(PlacementSide::Start);
    for (left, side) in [(299.0, PlacementSide::Start), (284.0, PlacementSide::End)] {
        let anchor = Rect::from_ltwh(left, 100.0, 40.0, 20.0);
        let placed = beside.place(anchor, Size::new(60.0, 30.0), area(), LTR, before);
        assert_eq!(placed.side, side, "after an anchor whose left is {left}");
    }

    // An unlisted current side is not kept.
    let placed = placement.place(with_room, child, area(), LTR, Some(PlacementSide::End));
    assert_eq!(placed.side, PlacementSide::Below);

    // The room under this anchor is exactly 50.
    let exact = Rect::from_ltwh(100.0, 230.0, 40.0, 20.0);
    for (extra, side) in [(1e-6, PlacementSide::Below), (1e-5, PlacementSide::Above)] {
        let child = Size::new(60.0, 50.0 + extra);
        assert_eq!(
            placement.place(exact, child, area(), LTR, None).side,
            side,
            "a child {extra} taller than the room"
        );
    }
}

/// A floating child whose anchor, placement and reading direction signals
/// set, laid out by `AnchoredLayout` with the memory its state was born with.
#[derive(Clone, StatefulView)]
struct Floating {
    anchor: SharedSignal<Rect>,
    placement: SharedSignal<AnchoredPlacement>,
    direction: SharedSignal<TextDirection>,
    child: Size,
}

impl Floating {
    fn new(anchor: Rect, placement: AnchoredPlacement, child: Size) -> Self {
        Self {
            anchor: SharedSignal::new(anchor),
            placement: SharedSignal::new(placement),
            direction: SharedSignal::new(LTR),
            child,
        }
    }

    /// A 60 × 50 child placed by [`under_or_over`].
    fn under_or_over(anchor: Rect) -> Self {
        Self::new(anchor, under_or_over(), Size::new(60.0, 50.0))
    }

    fn mount(&self) -> Tester {
        Tester::mount_in(self.clone(), TestWindow::new(WindowSpec::new(400, 300)))
    }
}

struct FloatingState {
    anchor: Signal<Rect>,
    placement: Signal<AnchoredPlacement>,
    direction: Signal<TextDirection>,
    memory: PlacementMemory,
}

impl StatefulView for Floating {
    type State = FloatingState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        FloatingState {
            anchor: self.anchor.bind(ctx),
            placement: self.placement.bind(ctx),
            direction: self.direction.bind(ctx),
            memory: PlacementMemory::new(),
        }
    }
}

impl ViewState<Floating> for FloatingState {
    fn build(&self, view: &Floating, ctx: &dyn BuildContext) -> impl IntoView {
        let layout = AnchoredLayout::new(
            self.placement.get(ctx),
            self.anchor.get(ctx),
            PlacementArea::of(ctx),
            self.direction.get(ctx),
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

/// Over-or-under placement, preferring under.
fn under_or_over() -> AnchoredPlacement {
    AnchoredPlacement::new(PlacementSide::Below)
        .fallback(PlacementSide::Above)
        .no_fit(NoFit::Overlap)
}

/// The top edge of the floating child in the window.
fn floating_top(t: &mut Tester) -> f64 {
    t.rect(&find::id("floating")).y
}

/// A rebuild of the popup with its anchor moved to where under has room
/// again only just keeps the child over the anchor, where it went first; a
/// move that leaves under 16 to spare takes it back under, and a new
/// placement lays it out again. A popup opened afresh where under has room
/// only just goes under.
#[test]
fn a_placement_keeps_its_side_across_a_rebuild() {
    let floating = Floating::under_or_over(Rect::from_ltwh(100.0, 231.0, 40.0, 20.0));
    let mut t = floating.mount();
    for (anchor_top, top, what) in [
        (231.0, 181.0, "no room under: over the anchor"),
        (
            229.0,
            179.0,
            "rebuilt with room under, the child stays over the anchor",
        ),
        (213.0, 233.0, "with room to spare under, back under"),
    ] {
        floating
            .anchor
            .set(Rect::from_ltwh(100.0, anchor_top, 40.0, 20.0));
        t.pump();
        assert!((floating_top(&mut t) - top).abs() < 0.5, "{what}");
    }

    floating.placement.set(
        AnchoredPlacement::new(PlacementSide::Above)
            .fallback(PlacementSide::Below)
            .no_fit(NoFit::Overlap),
    );
    t.pump();
    assert!(
        (floating_top(&mut t) - 163.0).abs() < 0.5,
        "a placement preferring over lays the child out over the anchor"
    );
    t.finish();

    let mut fresh = Floating::under_or_over(Rect::from_ltwh(100.0, 229.0, 40.0, 20.0)).mount();
    assert!(
        (floating_top(&mut fresh) - 249.0).abs() < 0.5,
        "a new popup there goes under the anchor"
    );
    fresh.finish();
}

/// Start and end follow the reading direction, for the side and for the
/// alignment along it, and a laid-out child follows a change of direction.
#[test]
fn a_placement_mirrors_in_rtl() {
    let anchor = Rect::from_ltwh(150.0, 100.0, 40.0, 20.0);
    let child = Size::new(60.0, 30.0);
    let start = AnchoredPlacement::new(PlacementSide::Start).alignment(PlacementAlignment::Start);
    let end = AnchoredPlacement::new(PlacementSide::End).alignment(PlacementAlignment::Start);
    let below = AnchoredPlacement::new(PlacementSide::Below).alignment(PlacementAlignment::Start);
    let below_end = below.alignment(PlacementAlignment::End);
    for (name, placement, ltr_x, rtl_x) in [
        ("before the anchor", start, 90.0, 190.0),
        ("after the anchor", end, 190.0, 90.0),
        ("under, from its start edge", below, 150.0, 130.0),
        ("under, from its end edge", below_end, 130.0, 150.0),
    ] {
        let ltr = placement.place(anchor, child, area(), LTR, None);
        let rtl = placement.place(anchor, child, area(), RTL, None);
        assert!(close(ltr.offset.dx, ltr_x), "{name} LTR: {ltr:?}");
        assert!(close(rtl.offset.dx, rtl_x), "{name} RTL: {rtl:?}");
    }
    let beside = start.place(anchor, child, area(), LTR, None);
    assert!(close(beside.offset.dy, 100.0), "{beside:?}");

    // By the edge it would run past, the child hangs from the anchor's other edge.
    let by_left = Rect::from_ltwh(20.0, 100.0, 10.0, 20.0);
    let rtl = below.place(by_left, child, area(), RTL, None);
    assert!(
        close(rtl.offset.dx, 20.0),
        "RTL by the left edge flips: {rtl:?}"
    );
    let ltr = below_end.place(by_left, child, area(), LTR, None);
    assert!(
        close(ltr.offset.dx, 20.0),
        "end alignment by the left edge flips: {ltr:?}"
    );
    assert_eq!(
        start.limit(anchor, area(), RTL),
        Size::new(210.0, 300.0),
        "before the anchor right-to-left is the room on its right"
    );

    let floating = Floating::new(anchor, start.no_fit(NoFit::Overlap), child);
    let mut t = floating.mount();
    assert!((t.rect(&find::id("floating")).x - 90.0).abs() < 0.5);
    floating.direction.set(RTL);
    t.pump();
    assert!(
        (t.rect(&find::id("floating")).x - 190.0).abs() < 0.5,
        "a change of direction lays the child out again"
    );
    t.finish();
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
}

/// Under `NoFit::Shrink`, the default, the limit is the room of the roomiest
/// listed side, whatever side the child ends on, so a child that takes all of
/// it fits there and covers nothing; laid out, a child that wants more is
/// held to it on both axes.
#[test]
fn a_placement_that_shrinks_fits_on_its_roomiest_side() {
    let anchor = Rect::from_ltwh(100.0, 100.0, 40.0, 20.0);
    let placement = AnchoredPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(4.0)
        .margin(8.0);
    assert_eq!(
        placement,
        placement.no_fit(NoFit::Shrink),
        "a placement shrinks unless told otherwise"
    );
    let limit = placement.limit(anchor, area(), LTR);
    assert_eq!(limit, Size::new(384.0, 168.0), "the room under the anchor");
    let placed = placement.place(anchor, limit, area(), LTR, None);
    assert_eq!(placed.side, PlacementSide::Below);
    assert!(!placed.covers_anchor, "{placed:?}");
    assert!(close(placed.offset.dy, 124.0), "{placed:?}");

    let mut t = Floating::new(anchor, placement, Size::new(1000.0, 1000.0)).mount();
    let laid = t.rect(&find::id("floating"));
    assert!(
        (laid.width - 384.0).abs() < 0.5
            && (laid.x - 8.0).abs() < 0.5
            && (laid.height - 168.0).abs() < 0.5
            && (laid.y - 124.0).abs() < 0.5,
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
    assert_eq!(
        placement.margin(8.0).limit(anchor, area(), LTR),
        Size::new(384.0, 284.0),
        "the area less the margin"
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

/// The area a laid-out placement uses is the window less the docked keyboard
/// and the safe area: a child that would go under an anchor just above
/// either goes over it and stays clear of it, a keyboard over a safe area of
/// its height takes that height once, a keyboard or a safe area that grows
/// after the child is shown moves it, and a keyboard taller than the window
/// leaves an empty area at the window's top.
#[test]
fn a_placement_stays_above_the_keyboard() {
    const FRAME: Duration = Duration::from_millis(16);
    let docked = |bottom: f64| {
        WindowInsets::ZERO.with_keyboard(
            SoftKeyboard::try_at_rest(KeyboardPlacement::Docked {
                inset: EdgeInsets::new(0.0, 0.0, bottom, 0.0),
            })
            .expect("a docked keyboard"),
        )
    };
    let bottom_100 = EdgeInsets::new(0.0, 0.0, 100.0, 0.0);
    let safe_area = WindowInsets::ZERO
        .try_with_safe_area(bottom_100)
        .expect("a safe area 100 tall at the bottom");
    let keyboard_over_safe_area = docked(100.0)
        .try_with_safe_area(bottom_100)
        .expect("a safe area 100 tall at the bottom");
    // The anchor's top, then where the child's top is expected.
    for (name, mounted, later, anchor_top, top) in [
        ("a keyboard 100 tall", docked(100.0), None, 170.0, 120.0),
        ("nothing", WindowInsets::ZERO, None, 170.0, 190.0),
        ("a safe area 100 tall", safe_area, None, 170.0, 120.0),
        (
            "a keyboard 100 tall over a safe area 100 tall",
            keyboard_over_safe_area,
            None,
            120.0,
            140.0,
        ),
        (
            "a keyboard that rises after mount",
            WindowInsets::ZERO,
            Some(docked(100.0)),
            170.0,
            120.0,
        ),
        (
            "a safe area that grows after mount",
            WindowInsets::ZERO,
            Some(safe_area),
            170.0,
            120.0,
        ),
        (
            "a keyboard taller than the window",
            docked(400.0),
            None,
            170.0,
            0.0,
        ),
    ] {
        let mut host = HeadlessHost::new(HeadlessWindow::new(400, 300).with_insets(mounted));
        host.enable_semantics();
        host.attach(&Floating::under_or_over(Rect::from_ltwh(
            100.0, anchor_top, 40.0, 20.0,
        )))
        .expect("a fresh host has no root yet");
        let floating_top = |host: &mut HeadlessHost| {
            host.pump_until_settled(FRAME, 16)
                .expect("the placement settles");
            let tree = host
                .published_a11y_tree(host.primary_window())
                .expect("semantics are on");
            let node = tree
                .find_by_label("floating")
                .expect("the child is published");
            tree.window_bounds(&node).expect("the child has bounds").y0
        };
        if let Some(later) = later {
            assert!(
                (floating_top(&mut host) - 190.0).abs() < 0.5,
                "{name}: under the anchor before the change"
            );
            host.set_window_insets(host.primary_window(), later);
        }
        let y = floating_top(&mut host);
        assert!(
            (y - top).abs() < 0.5,
            "with {name} the child's top is at {top}, not {y}"
        );
    }
}

/// Asking a `RenderCustomSingleChildLayoutBox` over an `AnchoredLayout` for
/// its dry baseline between two layouts must not overwrite the remembered
/// side in `PlacementMemory`.
#[test]
fn a_dry_baseline_query_leaves_the_remembered_side_unchanged() {
    use std::rc::Rc;

    use flui_objects::{RenderCustomSingleChildLayoutBox, RenderSizedBox};
    use flui_rendering::constraints::BoxConstraints;
    use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, box_node};
    use flui_rendering::traits::TextBaseline;
    use flui_widgets::{AnchoredLayout, PlacementArea, PlacementMemory};

    let placement = AnchoredPlacement::new(PlacementSide::Above)
        .fallback(PlacementSide::Below)
        .gap(0.0)
        .margin(0.0);
    let memory = PlacementMemory::new();
    let area = PlacementArea::default();
    let delegate_for = |anchor_top: f64| {
        Rc::new(AnchoredLayout::new(
            placement,
            Rect::from_ltwh(100.0, anchor_top, 40.0, 20.0),
            area,
            LTR,
            memory.clone(),
        ))
    };

    let mut run = RenderTester::mount(
        box_node(RenderCustomSingleChildLayoutBox::new(delegate_for(10.0)))
            .label("layout")
            .child(box_node(RenderSizedBox::fixed(60.0, 30.0)).label("child")),
    )
    .with_size(Size::new(400.0, 300.0))
    .run_layout();
    let layout_id = run.id("layout");
    let child_id = run.id("child");

    // Layout 1: anchor at y = 10..30 -> Above has 10 px (< 30), so Below wins
    // (y = 30) and is remembered.
    let y1 = run.offset(child_id).dy;
    assert!((y1 - 30.0).abs() < 0.5, "layout 1 chooses Below: y={y1}");

    // Query dry baseline at a tiny area (height 40) where neither side fits
    // and the tie goes to Above. This must NOT overwrite `memory` to Above.
    let _ = run.dry_baseline(
        layout_id,
        BoxConstraints::tight(Size::new(400.0, 40.0)),
        TextBaseline::Alphabetic,
    );

    // Layout 2: move anchor to y = 35..55 -> Above has 35 px (only 5 px to
    // spare, below the 16 px hysteresis). Because `memory` must still hold
    // Below, layout 2 stays Below (y = 55) rather than flipping to Above (y = 5).
    run.update::<RenderCustomSingleChildLayoutBox>(layout_id, |box_ro| {
        let _ = box_ro.set_delegate(delegate_for(35.0));
    });
    run.relayout();
    let y2 = run.offset(child_id).dy;
    assert!(
        (y2 - 55.0).abs() < 0.5,
        "dry baseline query must not overwrite remembered side Below: y={y2}"
    );
}
