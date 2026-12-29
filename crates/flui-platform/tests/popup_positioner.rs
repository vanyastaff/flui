//! What a placement says to a compositor that places popups itself (ADR-0536 §4).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_platform::WindowExtent;
use flui_platform::popup::{
    NoFit, PlacementAlignment, PlacementSide, PopupPage, PopupPlacement, Positioner,
};

const ANCHOR: Rect = Rect::from_ltrb(400.0, 300.0, 460.0, 320.0);
const CHILD: Size = Size::new(100.0, 50.0);
const SIDES: [PlacementSide; 4] = [
    PlacementSide::Above,
    PlacementSide::Below,
    PlacementSide::Start,
    PlacementSide::End,
];

fn asked(placement: PopupPlacement, direction: TextDirection) -> Positioner {
    let size = WindowExtent::try_new(CHILD).expect("an extent");
    PopupPage::new(size, ANCHOR, placement)
        .direction(direction)
        .positioner()
}

/// Where a compositor puts the popup by xdg-shell's rules over a window of `bounds`, on the first
/// side or flipped to the other: a flip inverts the anchor and the gravity, not the offset.
fn put(asked: &Positioner, bounds: Rect, flipped: bool) -> Offset<f64> {
    let (rect, offset) = asked.anchor_within(bounds);
    let on = |start: f64, extent: f64, at: i8| start + extent * f64::from(at + 1) / 2.0;
    let from = |point: f64, extent: f64, gravity: i8| point - extent * f64::from(1 - gravity) / 2.0;
    let sign = |axis: usize| if flipped && asked.flip[axis] { -1 } else { 1 };
    let x = on(rect.left(), rect.width(), sign(0) * asked.anchor.x);
    let y = on(rect.top(), rect.height(), sign(1) * asked.anchor.y);
    Offset::new(
        from(x, asked.size.width, sign(0) * asked.gravity.x) + offset.dx,
        from(y, asked.size.height, sign(1) * asked.gravity.y) + offset.dy,
    )
}

/// Where there is room, a compositor puts a popup where FLUI puts it: over every side, alignment
/// and direction.
///
/// Red-check: leave the reading direction out of the side.
/// ```diff
/// src/window/popup/positioner.rs
///          let placement = &self.placement;
/// -        let edge_of = |side| Edge::of(side, self.direction);
/// +        let edge_of = |side| Edge::of(side, TextDirection::Ltr);
/// ```
/// Red-check: leave the reading direction out of the alignment.
/// ```diff
/// src/window/popup/positioner.rs
/// -        let starts = if vertical && self.direction == TextDirection::Rtl {
/// +        let starts = if false {
/// ```
/// Red-check: leave the gravity on the side of the anchor.
/// ```diff
/// src/window/popup/positioner.rs
/// -            gravity: corner(-along),
/// +            gravity: corner(along),
/// ```
/// Red-check: drop what the window cuts off the gap.
/// ```diff
/// src/window/popup/positioner.rs
/// -            (start, end, (gap - held) * f64::from(away))
/// +            (start, end, 0.0)
/// ```
#[test]
fn a_placement_maps_to_the_positioner_it_means() {
    let area = Rect::from_ltrb(0.0, 0.0, 1000.0, 800.0);
    for side in SIDES {
        for alignment in [
            PlacementAlignment::Start,
            PlacementAlignment::Center,
            PlacementAlignment::End,
        ] {
            for direction in [TextDirection::Ltr, TextDirection::Rtl] {
                let placement = PopupPlacement::new(side).alignment(alignment).gap(8.0);
                let placed = placement.place(ANCHOR, CHILD, area, direction, None);
                let asked = asked(placement, direction);
                let case = format!("{side:?} {alignment:?} {direction:?}: {asked:?}");
                // The gap stays whole where the anchor fills its window too.
                for window in [area, ANCHOR] {
                    assert_eq!(put(&asked, window, false), placed.offset, "{case}");
                }
            }
        }
    }
}

/// A popup the compositor flips keeps its gap to the anchor: it stands where FLUI puts one that
/// fits on its fallback side alone.
///
/// Red-check: tell the gap as an offset.
/// ```diff
/// src/window/popup/positioner.rs
/// -            let (start, end) = ((low - gap).max(from), (high + gap).min(to));
/// -            let held = if away < 0 { low - start } else { end - high };
/// -            (start, end, (gap - held) * f64::from(away))
/// +            (low, high, gap * f64::from(away))
/// ```
#[test]
fn a_flipped_popup_keeps_its_gap() {
    use PlacementSide::{Above, Below, End, Start};
    let window = Rect::from_ltrb(0.0, 0.0, 1000.0, 800.0);
    for (side, other) in [(Above, Below), (Below, Above), (Start, End), (End, Start)] {
        for direction in [TextDirection::Ltr, TextDirection::Rtl] {
            let area = match (side, direction) {
                (Above, _) => Rect::from_ltrb(0.0, 280.0, 1000.0, 800.0),
                (Below, _) => Rect::from_ltrb(0.0, 0.0, 1000.0, 340.0),
                (Start, TextDirection::Ltr) | (End, TextDirection::Rtl) => {
                    Rect::from_ltrb(380.0, 0.0, 1000.0, 800.0)
                }
                _ => Rect::from_ltrb(0.0, 0.0, 480.0, 800.0),
            };
            let placement = PopupPlacement::new(side).fallback(other).gap(8.0);
            let placed = placement.place(ANCHOR, CHILD, area, direction, None);
            assert_eq!(placed.side, other, "{side:?} {direction:?}");
            let asked = asked(placement, direction);
            let case = format!("{side:?} {direction:?}: {asked:?}");
            assert_eq!(put(&asked, window, true), placed.offset, "{case}");
        }
    }
}

/// A fallback on the opposite side is a flip on that axis alone, the popup slides along the edge
/// it hangs from, and `NoFit::Shrink` lets it be cut while `NoFit::Overlap` lets it cover the anchor. A fallback on the other axis and the margin
/// change nothing: a positioner holds neither.
///
/// Red-check: flip for any fallback listed.
/// ```diff
/// src/window/popup/positioner.rs
/// -            flip: [flips && !vertical, flips && vertical],
/// +            flip: {
/// +                let any = placement.sides().count() > 1;
/// +                [any && !vertical, any && vertical]
/// +            },
/// ```
/// Red-check: slide along the edge alone under `NoFit::Overlap`.
/// ```diff
/// src/window/popup/positioner.rs
/// -            slide: [vertical || !resize, !vertical || !resize],
/// +            slide: [vertical, !vertical],
/// ```
#[test]
fn a_positioner_says_what_may_change_and_drops_the_rest() {
    use PlacementSide::{Above, Below, End, Start};
    let opposite = [(Above, Below), (Below, Above), (Start, End), (End, Start)];
    for (side, other) in opposite {
        let vertical = matches!(side, Above | Below);
        for direction in [TextDirection::Ltr, TextDirection::Rtl] {
            let alone = PopupPlacement::new(side);
            let plain = asked(alone, direction);
            assert_eq!(plain.flip, [false; 2], "{side:?}");
            assert_eq!(plain.slide, [vertical, !vertical], "{side:?}");
            assert_eq!(plain.resize, [true; 2], "{side:?}");
            let flips = asked(alone.fallback(other), direction);
            assert_eq!(flips.flip, [!vertical, vertical], "{side:?}");

            let across = if vertical { Start } else { Above };
            let dropped = alone.fallback(across).margin(12.0);
            assert_eq!(asked(dropped, direction), plain, "{side:?}");
            let whole = asked(alone.no_fit(NoFit::Overlap), direction);
            assert_eq!(whole.resize, [false; 2], "{side:?}");
            assert_eq!(whole.slide, [true; 2], "{side:?}");
        }
    }
}

/// Where the compositor put a popup says which side it is on: the opposite one if it is listed and
/// the popup lies past that edge of the anchor, a pixel of rounding aside. A popup moved over its
/// anchor counts as on the first side.
///
/// Red-check: read the first side for a flipped popup.
/// ```diff
/// src/window/popup/positioner.rs
/// -        flipped.filter(|_| past > -ROUNDING).unwrap_or(first)
/// +        first
/// ```
/// Red-check: leave the reading direction out.
/// ```diff
/// src/window/popup/positioner.rs
/// -        let edge_of = |side| Edge::of(side, self.direction);
/// -        let first = self.placement.sides[0];
/// +        let edge_of = |side| Edge::of(side, TextDirection::Ltr);
/// +        let first = self.placement.sides[0];
/// ```
#[test]
fn a_place_says_which_side_the_popup_is_on() {
    use PlacementSide::{Above, Below, End, Start};
    let page = |placement, direction| {
        let size = WindowExtent::try_new(CHILD).expect("an extent");
        PopupPage::new(size, ANCHOR, placement).direction(direction)
    };
    let at = |offset| Rect::from_origin_size(Point::ZERO + offset, CHILD);
    let window = Rect::from_ltrb(0.0, 0.0, 1000.0, 800.0);
    for (side, other) in [(Above, Below), (Below, Above), (Start, End), (End, Start)] {
        for direction in [TextDirection::Ltr, TextDirection::Rtl] {
            let alone = PopupPlacement::new(side);
            let both = page(alone.fallback(other), direction);
            let asked = both.positioner();
            let case = format!("{side:?} {direction:?}");
            assert_eq!(both.side_at(at(put(&asked, window, false))), side, "{case}");
            let flipped = at(put(&asked, window, true));
            assert_eq!(both.side_at(flipped), other, "{case}");
            assert_eq!(page(alone, direction).side_at(flipped), side, "{case}");
            assert_eq!(both.side_at(at(Offset::new(400.0, 290.0))), side, "{case}");
        }
    }
    let below = page(
        PopupPlacement::new(Below).fallback(Above),
        TextDirection::Ltr,
    );
    let over = |by: f64| at(Offset::new(400.0, 250.0 + by));
    assert_eq!(below.side_at(over(0.5)), Above, "rounded onto the anchor");
    assert_eq!(below.side_at(over(2.0)), Below, "moved over the anchor");
}
