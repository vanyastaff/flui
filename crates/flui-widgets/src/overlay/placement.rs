//! [`AnchoredLayout`] lays a floating child (a menu, a selection toolbar) out
//! by a [`PopupPlacement`]: inside its window's overlay, or, for the page of an
//! anchored popup route on a popup of the window, on the monitor around it or where the window
//! system puts it.
//!
//! The side is remembered across rebuilds by a [`PlacementMemory`] the
//! popup's state owns, since a delegate is made anew on each build. The area in
//! the overlay is the overlay less what covers the window
//! ([`PlacementArea::of`]): the keyboard and the safe area, taken by this one
//! function for every caller. On a monitor it is the monitor's work area.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::{Rc, Weak};

use flui_foundation::TextDirection;
use flui_foundation::geometry::{EdgeInsets, Offset, Point, Rect, Size};
use flui_platform::WindowExtent;
use flui_platform::popup::{Placed, PlacementSide, PopupPage, PopupPlacement};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::SingleChildLayoutDelegate;
use flui_view::WindowPopup;
use flui_view::environment::{MediaQuery, MediaQueryData};
use flui_view::prelude::BuildContext;

/// An inset that takes room and never gives any: negative or not finite is
/// none.
fn non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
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
    /// [`PopupPlacement`] reads as an empty area at the start.
    fn within(&self, bounds: Rect) -> Rect {
        Rect::from_ltrb(
            bounds.left() + self.insets.left,
            bounds.top() + self.insets.top,
            bounds.right() - self.insets.right,
            bounds.bottom() - self.insets.bottom,
        )
    }
}

/// The layout delegate that places its child by a [`PopupPlacement`]
/// inside the [`PlacementArea`] of its own size: it limits the child to
/// [`PopupPlacement::limit`], places it with the side its
/// [`PlacementMemory`] holds as the current one, and remembers the side it
/// chose. The memory takes no part in [`should_relayout`]: a new memory is a
/// new popup, which lays out anyway.
///
/// [`should_relayout`]: SingleChildLayoutDelegate::should_relayout
#[derive(Debug, Clone)]
pub struct AnchoredLayout {
    placement: PopupPlacement,
    anchor: Rect,
    area: PlacementArea,
    direction: TextDirection,
    memory: PlacementMemory,
    popup: Option<OnPopup>,
}

/// The popup of the window an [`AnchoredLayout`]'s child is shown on.
#[derive(Debug, Clone)]
struct OnPopup {
    /// Told where each layout places the child. Weak, since a layout may
    /// outlive the page that owns the popup to the end of a frame.
    popup: Weak<WindowPopup>,
    room: PopupRoom,
}

/// Where the window system put a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedPage {
    /// In the delegate's own coordinates.
    pub(crate) rect: Rect,
    pub(crate) side: PlacementSide,
    /// The size the window was asked for, where the rectangle has no room for it.
    pub(crate) cut_from: Option<Size>,
}

impl PlacedPage {
    /// How much smaller than what was asked for a rectangle may be and still hold it: a window
    /// system counts in whole pixels.
    const ROUNDING: f64 = 1.0;

    /// A page the window system put at `rect` on `side`, `asked` to show one of that size.
    pub(crate) fn new(rect: Rect, side: PlacementSide, asked: Size) -> Self {
        let cut = |asked: f64, given: f64| asked - given >= Self::ROUNDING;
        let is_cut = cut(asked.width, rect.width()) || cut(asked.height, rect.height());
        Self {
            rect,
            side,
            cut_from: is_cut.then_some(asked),
        }
    }
}

/// The room around a popup, and who places it there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum PopupRoom {
    /// The frame places it, on this work area in the delegate's own coordinates.
    Monitor(Rect),
    /// The window system places it, on an output of this size.
    Output {
        size: Size,
        /// Where the window system put it last. The page is not shown before.
        placed: Option<PlacedPage>,
    },
}

impl PopupRoom {
    /// The area a popup of `anchor` is placed in: where only the output's size is known, that much
    /// on every side of the anchor.
    fn around(self, anchor: Rect) -> Rect {
        match self {
            Self::Monitor(area) => area,
            Self::Output { size, .. } => Rect::from_ltrb(
                anchor.left() - size.width,
                anchor.top() - size.height,
                anchor.right() + size.width,
                anchor.bottom() + size.height,
            ),
        }
    }

    /// Where the window system put the popup.
    fn placed(self) -> Option<PlacedPage> {
        match self {
            Self::Monitor(_) => None,
            Self::Output { placed, .. } => placed,
        }
    }
}

impl AnchoredLayout {
    /// Places the child by `placement` against `anchor`, a rectangle in the
    /// delegate's own coordinates, inside `area`, with start and end read in
    /// `direction`, remembering its side in `memory`.
    #[must_use]
    pub fn new(
        placement: PopupPlacement,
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
            popup: None,
        }
    }

    /// As the layout of a child shown on `popup`: in `room`, past the edge of
    /// whatever holds the delegate, and each place told to `popup`. A child the window system gave
    /// less than it was asked for is laid out at what it was given, and asks for the same still.
    pub(crate) fn on_popup(mut self, popup: &Rc<WindowPopup>, room: PopupRoom) -> Self {
        self.popup = Some(OnPopup {
            popup: Rc::downgrade(popup),
            room,
        });
        self
    }

    /// The rectangle the child is placed against, in the delegate's own
    /// coordinates.
    pub(crate) fn anchor(&self) -> Rect {
        self.anchor
    }

    /// Places a child of `child_size` in a delegate of `size`, from the side
    /// its memory holds, remembers the side it went on and tells the popup
    /// it is shown on, if it is on one.
    pub(crate) fn place_child(&self, size: Size, child_size: Size) -> Placed {
        let placed = self.place_child_dry(size, child_size);
        self.memory.0.set(Some(placed.side));
        self.tell_popup(child_size, Point::ZERO + placed.offset, self.placement);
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

    fn room(&self) -> Option<PopupRoom> {
        self.popup.as_ref().map(|on| on.room)
    }

    /// Where the window system put the child, if it is the one to place it and did.
    fn placed_page(&self) -> Option<PlacedPage> {
        self.room()?.placed()
    }

    /// Tell the popup the child is shown on, if it is on one, that the child of
    /// size `wanted` stands at `at`.
    fn tell_popup(&self, wanted: Size, at: Point<f64>, placement: PopupPlacement) {
        let popup = self.popup.as_ref().and_then(|on| on.popup.upgrade());
        if let Some((popup, extent)) = popup.zip(WindowExtent::try_new(wanted).ok()) {
            let page = PopupPage::new(extent, self.anchor, placement)
                .at(at)
                .direction(self.direction);
            popup.follow_layout(page);
        }
    }

    fn area_of(&self, size: Size) -> Rect {
        if let Some(on) = &self.popup {
            return on.room.around(self.anchor);
        }
        self.area
            .within(Rect::from_ltwh(0.0, 0.0, size.width, size.height))
    }
}

impl SingleChildLayoutDelegate for AnchoredLayout {
    fn constraints_for_child(&self, constraints: BoxConstraints) -> BoxConstraints {
        if let Some(PlacedPage {
            rect,
            cut_from: Some(_),
            ..
        }) = self.placed_page()
        {
            return BoxConstraints::tight(rect.size());
        }
        // A child on a popup is held by its room alone.
        let loose = match self.room() {
            Some(PopupRoom::Monitor(_)) => BoxConstraints::UNCONSTRAINED,
            Some(PopupRoom::Output { size, .. }) => BoxConstraints::loose(size),
            None => constraints.loosen(),
        };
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
        let Some(page) = self.placed_page() else {
            return self.place_child(size, child_size).offset;
        };
        let wanted = page.cut_from.unwrap_or(child_size);
        self.tell_popup(wanted, page.rect.min, self.placement.starting_on(page.side));
        Offset::new(page.rect.left(), page.rect.top())
    }

    fn dry_position_for_child(&self, size: Size, child_size: Size) -> Offset<f64> {
        self.placed_page().map_or_else(
            || self.place_child_dry(size, child_size).offset,
            |page| Offset::new(page.rect.left(), page.rect.top()),
        )
    }

    fn should_relayout(&self, old_delegate: &dyn SingleChildLayoutDelegate) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| {
                old.placement != self.placement
                    || old.anchor != self.anchor
                    || old.area != self.area
                    || old.direction != self.direction
                    || old.room() != self.room()
            })
    }
}
