//! `PopupPlacement` places a popup against its anchor: on its preferred side
//! when that has room, then on the next listed side, shifted to stay inside
//! the area, mirrored right-to-left, finite for any input; a popup with room
//! on no side is shrunk to the roomiest side or overlaps and says so.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Rect, Size};
use flui_platform::popup::{NoFit, PlacementAlignment, PlacementSide, PopupPlacement};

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
        let placed = PopupPlacement::new(preferred)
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
    let placement = PopupPlacement::new(PlacementSide::Below)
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
    let placement = PopupPlacement::new(PlacementSide::Below).margin(8.0);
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
        let placed = PopupPlacement::new(PlacementSide::Below)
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
    let placement = PopupPlacement::new(PlacementSide::Below).fallback(PlacementSide::Above);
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
    let beside = PopupPlacement::new(PlacementSide::End).fallback(PlacementSide::Start);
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

/// Start and end follow the reading direction, for the side and for the
/// alignment along it.
#[test]
fn a_placement_mirrors_in_rtl() {
    let anchor = Rect::from_ltwh(150.0, 100.0, 40.0, 20.0);
    let child = Size::new(60.0, 30.0);
    let start = PopupPlacement::new(PlacementSide::Start).alignment(PlacementAlignment::Start);
    let end = PopupPlacement::new(PlacementSide::End).alignment(PlacementAlignment::Start);
    let below = PopupPlacement::new(PlacementSide::Below).alignment(PlacementAlignment::Start);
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
}

/// A child larger than the area stands at its start, the right in
/// right-to-left text; a child of no finite size or an anchor of none still
/// gets a finite offset, and a child no larger than the area stays inside it
/// wherever its anchor is, out of the area included.
#[test]
fn a_placement_of_a_child_larger_than_the_area_is_finite() {
    let placement = PopupPlacement::new(PlacementSide::Below)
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
/// listed side, whatever side the popup ends on, so a popup that takes all of
/// it fits there and covers nothing.
#[test]
fn a_placement_that_shrinks_fits_on_its_roomiest_side() {
    let anchor = Rect::from_ltwh(100.0, 100.0, 40.0, 20.0);
    let placement = PopupPlacement::new(PlacementSide::Above)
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
}

/// Under `NoFit::Overlap` a child with room on no side keeps its size, is
/// clamped into the area on the roomiest side and reports that it covers its
/// anchor; one with room covers nothing.
#[test]
fn a_placement_that_overlaps_reports_that_it_covers_its_anchor() {
    let anchor = Rect::from_ltwh(100.0, 120.0, 40.0, 20.0);
    let placement = PopupPlacement::new(PlacementSide::Above)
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

/// A placement told the side its child is on lists it first and keeps the rest in order, and
/// equals the one written in that order; a side it does not list changes nothing.
#[test]
fn a_placement_starts_on_the_side_its_child_is_on() {
    use PlacementSide::{Above, Below, End, Start};
    let placement = PopupPlacement::new(Below).fallback(Above).fallback(End);
    for (side, expected) in [
        (Below, placement),
        (
            Above,
            PopupPlacement::new(Above).fallback(Below).fallback(End),
        ),
        (
            End,
            PopupPlacement::new(End).fallback(Below).fallback(Above),
        ),
        (Start, placement),
    ] {
        assert_eq!(placement.starting_on(side), expected, "{side:?}");
    }
}
