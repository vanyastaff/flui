//! One policy for placing a floating child (a menu, a selection toolbar)
//! against the rectangle it belongs to, its anchor: on the first side of an
//! ordered list that has room for it, then shifted along that side to stay
//! inside the area it may use.
//!
//! The order of the rules is fixed by layout. A layout delegate constrains
//! its child before it knows the child's size, and the side depends on that
//! size, so the size limit cannot depend on the side:
//! [`AnchoredPlacement::limit`] is one of two sizes that hold for every side.
//! Under [`NoFit::Shrink`] it is the room of the roomiest listed side, so the
//! child always fits there; under [`NoFit::Overlap`] it is the area less the
//! margin, and a child with room on no side is clamped into it on the
//! roomiest side, [`Placed::covers_anchor`] saying whether it covers its
//! anchor. Then [`AnchoredPlacement::place`] takes the side. The child keeps
//! the side it is on while it still fits there, unless an earlier listed side
//! holds it with `FLIP_BACK_SLACK` to spare, so an anchor at the threshold
//! does not flip the child on every frame and a child pushed to a fallback
//! goes back once there is room again. The side is remembered across rebuilds
//! by a [`PlacementMemory`] the popup's state owns, since a delegate is made
//! anew on each build.
//!
//! The area is the overlay less what covers the window ([`PlacementArea::of`]):
//! the keyboard and the safe area, taken by this one function for every caller.
//!
//! [`AnchoredLayout`] is the layout delegate over these rules. Every result is
//! finite, and inside the area when the child is no larger than it.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect, Size};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::SingleChildLayoutDelegate;
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::BuildContext;

/// How far, in logical pixels, a child may exceed a room and still fit it:
/// the rounding a size limited to a room picks up on its way through layout.
const FIT_TOLERANCE: f64 = 1e-6;

/// How much room, in logical pixels along its axis, an earlier listed side
/// must have beyond the child's size to take the child back from the side it
/// is on: less than that and the child stays, so an anchor moving across the
/// point where the earlier side fits again only just does not flip it.
const FLIP_BACK_SLACK: f64 = 16.0;

/// A side of the anchor a child is placed on. `Start` and `End` follow the
/// reading direction: `Start` is the left in left-to-right text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PlacementSide {
    /// Over the anchor.
    Above,
    /// Under the anchor.
    Below,
    /// Before the anchor in the reading direction.
    Start,
    /// After the anchor in the reading direction.
    End,
}

/// Where the child stands along the side it is placed on, against its anchor.
/// Along a side above or below the anchor, the start is the reading
/// direction's; along a side before or after it, the start is the top.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum PlacementAlignment {
    /// The child's start edge at the anchor's start edge; its end edge at the
    /// anchor's end edge where, from the start, it would run past the area.
    Start,
    /// The child's centre at the anchor's centre.
    #[default]
    Center,
    /// The child's end edge at the anchor's end edge; its start edge at the
    /// anchor's start edge where, from the end, it would run past the area.
    End,
}

/// What happens when the child fits on no listed side.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum NoFit {
    /// The child keeps its size, is clamped into the area and may cover its
    /// anchor, which [`Placed::covers_anchor`] reports.
    Overlap,
    /// The child is limited beforehand to the room of the roomiest listed
    /// side, so it always fits there. A child that must never cover its
    /// anchor (a tooltip, a list under a field) asks for this and scrolls.
    #[default]
    Shrink,
}

/// Where [`AnchoredPlacement::place`] put a child.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Placed {
    /// The child's top-left corner, in the coordinates of the area.
    pub offset: Offset<f64>,
    /// The side the child is on: the side it was already on while that still
    /// has room and no earlier side has room to spare, else the first listed
    /// side with room, else the roomiest listed side.
    pub side: PlacementSide,
    /// Whether the child's rectangle overlaps the anchor's, computed from the
    /// two: only a child with room on no side under [`NoFit::Overlap`] can.
    pub covers_anchor: bool,
}

/// The policy that places a floating child against its anchor: the sides in
/// order of preference, the alignment along a side, the gap from the anchor,
/// the margin from the area's edges and what happens when no side has room.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnchoredPlacement {
    /// The listed sides, each at most once, in order; the first `count` are set.
    sides: [PlacementSide; 4],
    count: usize,
    alignment: PlacementAlignment,
    gap: f64,
    margin: f64,
    no_fit: NoFit,
}

impl AnchoredPlacement {
    /// A placement on `preferred`, centred on the anchor, with no gap and no
    /// margin, that shrinks a child with room on no side
    /// ([`NoFit::Shrink`]).
    #[must_use]
    pub const fn new(preferred: PlacementSide) -> Self {
        Self {
            sides: [preferred; 4],
            count: 1,
            alignment: PlacementAlignment::Center,
            gap: 0.0,
            margin: 0.0,
            no_fit: NoFit::Shrink,
        }
    }

    /// With `side` tried after the sides listed so far; a side already
    /// listed keeps its place.
    #[must_use]
    pub fn fallback(mut self, side: PlacementSide) -> Self {
        if !self.sides().any(|listed| listed == side) {
            self.sides[self.count] = side;
            self.count += 1;
        }
        self
    }

    /// With the child at `alignment` along its side.
    #[must_use]
    pub const fn alignment(mut self, alignment: PlacementAlignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// With `gap` logical pixels between the anchor and the child; a value
    /// that is negative or not finite is no gap.
    #[must_use]
    pub fn gap(mut self, gap: f64) -> Self {
        self.gap = non_negative(gap);
        self
    }

    /// With `margin` logical pixels kept between the child and every edge of
    /// the area; a value that is negative or not finite is no margin.
    #[must_use]
    pub fn margin(mut self, margin: f64) -> Self {
        self.margin = non_negative(margin);
        self
    }

    /// With `no_fit` for a child that fits on no listed side.
    #[must_use]
    pub const fn no_fit(mut self, no_fit: NoFit) -> Self {
        self.no_fit = no_fit;
        self
    }

    /// The largest size the child may take, the same whatever side it is
    /// placed on: under [`NoFit::Shrink`], the room of the roomiest listed
    /// side; under [`NoFit::Overlap`], `area` less the margin.
    #[must_use]
    pub fn limit(&self, anchor: Rect, area: Rect, direction: TextDirection) -> Size {
        let inside = self.inside(area);
        match self.no_fit {
            NoFit::Shrink => {
                let side = self.roomiest(anchor, inside, direction);
                self.room_inside(anchor, inside, side, direction)
            }
            NoFit::Overlap => Size::new(inside.width(), inside.height()),
        }
    }

    /// Where a child of size `child` goes beside `anchor` inside `area`:
    /// on `current`, the side it is already on, while it still fits there,
    /// unless a side listed before it has room for the child with
    /// `FLIP_BACK_SLACK` to spare, which then takes it back; else on the first
    /// listed side that has room for it; else on the roomiest listed side.
    /// Then it is shifted to stay inside `area` less the margin, and a child
    /// larger than that stands at its start.
    #[must_use]
    pub fn place(
        &self,
        anchor: Rect,
        child: Size,
        area: Rect,
        direction: TextDirection,
        current: Option<PlacementSide>,
    ) -> Placed {
        let inside = self.inside(area);
        // Whether `side` holds the child with `spare` left along its axis.
        let fits = |side: PlacementSide, spare: f64| {
            let room = self.room_inside(anchor, inside, side, direction);
            let (spare_x, spare_y) = match Edge::of(side, direction) {
                Edge::Top | Edge::Bottom => (0.0, spare),
                Edge::Left | Edge::Right => (spare, 0.0),
            };
            child.width + spare_x <= room.width + FIT_TOLERANCE
                && child.height + spare_y <= room.height + FIT_TOLERANCE
        };
        let current = current
            .filter(|&current| self.sides().any(|listed| listed == current) && fits(current, 0.0));
        let side = match current {
            Some(current) => self
                .sides()
                .take_while(|&side| side != current)
                .find(|&side| fits(side, FLIP_BACK_SLACK))
                .unwrap_or(current),
            None => self
                .sides()
                .find(|&side| fits(side, 0.0))
                .unwrap_or_else(|| self.roomiest(anchor, inside, direction)),
        };
        let (x, y) = self.beside(anchor, child, inside, side, direction);
        let x = within(
            x,
            child.width,
            (inside.left(), inside.right()),
            direction == TextDirection::Ltr,
        );
        let y = within(y, child.height, (inside.top(), inside.bottom()), true);
        let overlaps = |(child_start, child_end): (f64, f64), (start, end): (f64, f64)| {
            child_start < end && start < child_end
        };
        let covers_anchor = overlaps((x, x + child.width), (anchor.left(), anchor.right()))
            && overlaps((y, y + child.height), (anchor.top(), anchor.bottom()));
        Placed {
            offset: Offset::new(x, y),
            side,
            covers_anchor,
        }
    }

    /// The listed sides, in order.
    fn sides(&self) -> impl Iterator<Item = PlacementSide> + '_ {
        self.sides[..self.count].iter().copied()
    }

    /// `area` less the margin, its edges finite where they start and never
    /// crossing: an area narrower than twice the margin is its middle line.
    fn inside(&self, area: Rect) -> Rect {
        let span = |start: f64, end: f64| {
            let start = if start.is_finite() { start } else { 0.0 };
            let end = if end.is_nan() || end < start {
                start
            } else {
                end
            };
            if end - start >= 2.0 * self.margin {
                (start + self.margin, end - self.margin)
            } else {
                let middle = start + (end - start) / 2.0;
                (middle, middle)
            }
        };
        let (left, right) = span(area.left(), area.right());
        let (top, bottom) = span(area.top(), area.bottom());
        Rect::from_ltrb(left, top, right, bottom)
    }

    /// The room beside `anchor` on `side`, inside `inside`, past the gap.
    fn room_inside(
        &self,
        anchor: Rect,
        inside: Rect,
        side: PlacementSide,
        direction: TextDirection,
    ) -> Size {
        let (width, height) = match Edge::of(side, direction) {
            Edge::Top => (inside.width(), anchor.top() - self.gap - inside.top()),
            Edge::Bottom => (inside.width(), inside.bottom() - anchor.bottom() - self.gap),
            Edge::Left => (anchor.left() - self.gap - inside.left(), inside.height()),
            Edge::Right => (inside.right() - anchor.right() - self.gap, inside.height()),
        };
        Size::new(non_negative_room(width), non_negative_room(height))
    }

    /// The listed side with the largest room, the earlier on a tie.
    fn roomiest(&self, anchor: Rect, inside: Rect, direction: TextDirection) -> PlacementSide {
        let area_of = |side: PlacementSide| {
            let room = self.room_inside(anchor, inside, side, direction);
            let area = room.width * room.height;
            if area.is_nan() { 0.0 } else { area }
        };
        let mut sides = self.sides();
        let first = sides
            .next()
            .expect("BUG: a placement lists at least one side");
        sides
            .fold((first, area_of(first)), |(best, most), side| {
                let area = area_of(side);
                if area > most {
                    (side, area)
                } else {
                    (best, most)
                }
            })
            .0
    }

    /// The child's top-left corner on `side` of `anchor`, at the alignment,
    /// before it is shifted into the area.
    fn beside(
        &self,
        anchor: Rect,
        child: Size,
        inside: Rect,
        side: PlacementSide,
        direction: TextDirection,
    ) -> (f64, f64) {
        let ltr = direction == TextDirection::Ltr;
        let across_x = || {
            align(
                (anchor.left(), anchor.right()),
                child.width,
                (inside.left(), inside.right()),
                self.alignment,
                ltr,
            )
        };
        let across_y = || {
            align(
                (anchor.top(), anchor.bottom()),
                child.height,
                (inside.top(), inside.bottom()),
                self.alignment,
                true,
            )
        };
        match Edge::of(side, direction) {
            Edge::Top => (across_x(), anchor.top() - self.gap - child.height),
            Edge::Bottom => (across_x(), anchor.bottom() + self.gap),
            Edge::Left => (anchor.left() - self.gap - child.width, across_y()),
            Edge::Right => (anchor.right() + self.gap, across_y()),
        }
    }
}

/// A side resolved against the reading direction.
#[derive(Clone, Copy)]
enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    const fn of(side: PlacementSide, direction: TextDirection) -> Self {
        match (side, direction) {
            (PlacementSide::Above, _) => Self::Top,
            (PlacementSide::Below, _) => Self::Bottom,
            (PlacementSide::Start, TextDirection::Ltr)
            | (PlacementSide::End, TextDirection::Rtl) => Self::Left,
            (PlacementSide::Start, TextDirection::Rtl)
            | (PlacementSide::End, TextDirection::Ltr) => Self::Right,
        }
    }
}

/// Where a child `extent` long starts along an axis on which the anchor
/// spans `anchor` and the area `area`, at `alignment`; `start_is_low` when
/// the axis's start is its low end (the left in left-to-right text, the top).
fn align(
    (low, high): (f64, f64),
    extent: f64,
    (area_low, area_high): (f64, f64),
    alignment: PlacementAlignment,
    start_is_low: bool,
) -> f64 {
    let from_low = low;
    let from_high = high - extent;
    let low_first = || {
        if from_low + extent <= area_high + FIT_TOLERANCE {
            from_low
        } else {
            from_high
        }
    };
    let high_first = || {
        if from_high >= area_low - FIT_TOLERANCE {
            from_high
        } else {
            from_low
        }
    };
    match (alignment, start_is_low) {
        (PlacementAlignment::Center, _) => low + (high - low) / 2.0 - extent / 2.0,
        (PlacementAlignment::Start, true) | (PlacementAlignment::End, false) => low_first(),
        (PlacementAlignment::Start, false) | (PlacementAlignment::End, true) => high_first(),
    }
}

/// `at` moved so that `extent` from it stays inside `low..high`; an extent
/// that does not fit, or is not a number, stands at the start (`low` when
/// `start_is_low`). Always finite where `low` is.
fn within(at: f64, extent: f64, (low, high): (f64, f64), start_is_low: bool) -> f64 {
    let at = if at.is_finite() { at } else { low };
    if extent.is_nan() || extent > high - low {
        let start = if start_is_low { low } else { high - extent };
        return if start.is_finite() { start } else { low };
    }
    at.min(high - extent).max(low)
}

fn non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// A room's extent: never negative or NaN, and unbounded where the area is.
fn non_negative_room(value: f64) -> f64 {
    if value.is_nan() { 0.0 } else { value.max(0.0) }
}

/// The side a floating child was last placed on, kept across rebuilds of
/// the popup that shows it. The popup's state creates one, so a new popup
/// starts with no side, and hands it to each build's [`AnchoredLayout`],
/// which reads it before and writes it after it places the child, in
/// layout, on the thread that owns the tree. A dry baseline query of the
/// layout calls the same delegate method, which cannot tell it from a layout,
/// so it writes the side it chose for that query's size too; such a side is
/// kept only while the child fits there and no earlier side has room to
/// spare (`docs/gaps.md`).
#[derive(Clone, Default)]
pub struct PlacementMemory(Rc<Cell<Option<PlacementSide>>>);

impl PlacementMemory {
    /// A memory of no side yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl fmt::Debug for PlacementMemory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PlacementMemory")
            .field(&self.0.get())
            .finish()
    }
}

/// What a floating child keeps clear of at the window's edges: the keyboard
/// and the safe area (a cutout, the status bar), as the nearest `MediaQuery`
/// reports them.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PlacementArea {
    insets: EdgeInsets,
}

impl PlacementArea {
    /// The area of a floating child built under `ctx`: the `MediaQuery` view
    /// insets and the padding they leave, so the child's build depends on
    /// both and runs again when the keyboard moves. Nothing is taken without
    /// a `MediaQuery`. When `ctx` builds inside a laid-out [`Overlay`](crate::Overlay),
    /// the window's insets are intersected with the overlay's rectangle in
    /// window coordinates so an inset overlay only keeps clear of the portion
    /// of a safe area or keyboard that actually overlaps it.
    #[must_use]
    pub fn of(ctx: &dyn BuildContext) -> Self {
        let Some((raw_insets, media_size)) = MediaQuery::depend_on_fields(
            ctx,
            MediaQueryData::FIELD_SIZE
                | MediaQueryData::FIELD_VIEW_PADDING
                | MediaQueryData::FIELD_VIEW_INSETS,
            |data| (data.view_insets + data.padding(), data.size),
        ) else {
            return Self::default();
        };
        let edge = non_negative;
        let window_insets = EdgeInsets::new(
            edge(raw_insets.top),
            edge(raw_insets.right),
            edge(raw_insets.bottom),
            edge(raw_insets.left),
        );
        let insets = Self::in_overlay(ctx, window_insets, media_size).unwrap_or(window_insets);
        Self { insets }
    }

    /// Intersects `window_insets` (measured from the window's edges) with the
    /// enclosing [`Overlay`](crate::Overlay)'s laid-out rectangle, returning
    /// the insets in overlay-local coordinates. Returns `None` when `ctx` has
    /// no laid-out overlay or pipeline owner.
    fn in_overlay(
        ctx: &dyn BuildContext,
        window_insets: EdgeInsets,
        media_size: Size,
    ) -> Option<EdgeInsets> {
        if window_insets == EdgeInsets::ZERO {
            return Some(EdgeInsets::ZERO);
        }
        let handle = crate::Overlay::maybe_of(ctx)?;
        let overlay = handle.render_id()?;
        let owner = handle.pipeline_owner()?;
        owner
            .try_with_layout(|owner| {
                let window = if media_size.width > 0.0 && media_size.height > 0.0 {
                    media_size
                } else {
                    owner.box_size(owner.root_id()?)?
                };
                let overlay_size = owner.box_size(overlay)?;
                let safe_top_left = owner.global_to_local(
                    overlay,
                    Point::new(window_insets.left, window_insets.top),
                    None,
                )?;
                let safe_bottom_right = owner.global_to_local(
                    overlay,
                    Point::new(
                        window.width - window_insets.right,
                        window.height - window_insets.bottom,
                    ),
                    None,
                )?;
                Some(EdgeInsets::new(
                    non_negative(safe_top_left.y),
                    non_negative(overlay_size.width - safe_bottom_right.x),
                    non_negative(overlay_size.height - safe_bottom_right.y),
                    non_negative(safe_top_left.x),
                ))
            })
            .flatten()
    }

    /// `bounds` (the overlay's rectangle) less what this area keeps clear of.
    /// Insets larger than `bounds` cross its edges, which
    /// [`AnchoredPlacement`] reads as an empty area at the start.
    fn within(&self, bounds: Rect) -> Rect {
        Rect::from_ltrb(
            bounds.left() + self.insets.left,
            bounds.top() + self.insets.top,
            bounds.right() - self.insets.right,
            bounds.bottom() - self.insets.bottom,
        )
    }
}

/// The layout delegate that places its child by an [`AnchoredPlacement`]
/// inside the [`PlacementArea`] of its own size: it limits the child to
/// [`AnchoredPlacement::limit`], places it with the side its
/// [`PlacementMemory`] holds as the current one, and remembers the side it
/// chose. The memory takes no part in [`should_relayout`]: a new memory is a
/// new popup, which lays out anyway.
///
/// [`should_relayout`]: SingleChildLayoutDelegate::should_relayout
#[derive(Debug, Clone)]
pub struct AnchoredLayout {
    placement: AnchoredPlacement,
    anchor: Rect,
    area: PlacementArea,
    direction: TextDirection,
    memory: PlacementMemory,
}

impl AnchoredLayout {
    /// Places the child by `placement` against `anchor`, a rectangle in the
    /// delegate's own coordinates, inside `area`, with start and end read in
    /// `direction`, remembering its side in `memory`.
    #[must_use]
    pub fn new(
        placement: AnchoredPlacement,
        anchor: Rect,
        area: PlacementArea,
        direction: TextDirection,
        memory: PlacementMemory,
    ) -> Self {
        Self {
            placement,
            anchor,
            area,
            direction,
            memory,
        }
    }

    /// The rectangle the child is placed against, in the delegate's own
    /// coordinates.
    pub(crate) fn anchor(&self) -> Rect {
        self.anchor
    }

    /// Places a child of `child_size` in a delegate of `size`, from the side
    /// its memory holds, and remembers the side it went on.
    pub(crate) fn place_child(&self, size: Size, child_size: Size) -> Placed {
        let placed = self.place_child_dry(size, child_size);
        self.memory.0.set(Some(placed.side));
        placed
    }

    /// Places a child of `child_size` in a delegate of `size` from the side
    /// its memory holds without updating that memory.
    pub(crate) fn place_child_dry(&self, size: Size, child_size: Size) -> Placed {
        self.placement.place(
            self.anchor,
            child_size,
            self.area_of(size),
            self.direction,
            self.memory.0.get(),
        )
    }

    fn area_of(&self, size: Size) -> Rect {
        self.area
            .within(Rect::from_ltwh(0.0, 0.0, size.width, size.height))
    }
}

impl SingleChildLayoutDelegate for AnchoredLayout {
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        let loose = constraints.loosen();
        let limit = self.placement.limit(
            self.anchor,
            self.area_of(self.size(constraints)),
            self.direction,
        );
        BoxConstraints::new(
            0.0,
            limit.width.min(loose.max_width),
            0.0,
            limit.height.min(loose.max_height),
        )
    }

    fn position_for_child(&self, size: Size, child_size: Size) -> Offset<f64> {
        self.place_child(size, child_size).offset
    }

    fn dry_position_for_child(&self, size: Size, child_size: Size) -> Offset<f64> {
        self.place_child_dry(size, child_size).offset
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| {
                old.placement != self.placement
                    || old.anchor != self.anchor
                    || old.area != self.area
                    || old.direction != self.direction
            })
    }
}
