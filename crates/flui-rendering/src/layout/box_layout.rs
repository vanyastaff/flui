//! The layout of a box, written once, and the children it is written over.

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};

use super::children::InBox;
use super::{Cx, Render, Room, Through};
use crate::constraints::BoxConstraints;
use crate::context::{DryLayoutChildRequest, DryLayoutChildResponse};
use crate::error::{RenderError, RenderResult};
use crate::pipeline::{TextSource, read_ratio};
use crate::protocol::ErasedBoxLayoutContext;
use crate::traits::TextBaseline;

/// The children a body of `T` is lent for one run: what its [`Children`](super::Children) says.
pub type KidsOf<'p, T> = <<T as Render>::Children as InBox>::Kids<'p>;

/// The layout of a box, in one body (ADR-0521 §1).
///
/// The body answers the size of the box in a [`Room`], and lays its children out and places them on
/// the way. The walk runs it to lay the box out, and also to answer a question about its size
/// before that: how wide its content is, or how high it would be at a width. The body is not told
/// which, so an answer is the size a layout takes. What it may see is what the room asks.
///
/// ```
/// use flui_foundation::geometry::{Offset, Size};
/// use flui_foundation::inspect::Inspect;
/// use flui_rendering::RenderResult;
/// use flui_rendering::layout::{BoxLayout, Cx, KidsOf, One, Render, RenderConfig, Room};
/// use flui_rendering::protocol::BoxProtocol;
///
/// /// Shows its child twice as high as it is, at the bottom.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderHeadroom {}
///
/// impl Render for RenderHeadroom {
///     type Children = One<BoxProtocol>;
/// }
///
/// impl BoxLayout for RenderHeadroom {
///     fn layout(&self, room: Room, child: KidsOf<'_, Self>, _: &mut Cx<'_, Self>) -> RenderResult<Size> {
///         let Some(child) = child else {
///             return Ok(room.clamp(Size::ZERO));
///         };
///         let child = child.layout(room.loosen())?;
///         let size = child.size();
///         child.place(Offset::new(0.0, size.height));
///         Ok(room.clamp(Size::new(size.width, size.height * 2.0)))
///     }
/// }
/// ```
///
/// The configuration is all a body reads beside its arguments, and its result and what it leaves in
/// [`Cx`] are all it answers with: a run
/// may be repeated, or thrown away with a question.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no layout as a box",
    note = "implement `flui_rendering::layout::BoxLayout` for it; a type with `Children = Through` \
            has one already"
)]
pub trait BoxLayout: Render<Children: InBox> {
    /// The size of the box in `room`. The walk brings it into the room.
    ///
    /// # Errors
    ///
    /// The errors of a child's layout, passed on by `?`, and those of the body.
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        cx: &mut Cx<'_, Self>,
    ) -> RenderResult<Size>;
}

/// The child decides everything, and without one the box is an area or nothing.
impl<T: Render<Children = Through>> BoxLayout for T {
    fn layout(
        &self,
        room: Room,
        child: Option<Kid<'_>>,
        _: &mut Cx<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(if T::HOOKS.fills_without_child {
                room.fill(Size::ZERO)
            } else {
                room.clamp(Size::ZERO)
            });
        };
        let child = child.layout(room)?;
        let size = child.size();
        child.place(Offset::ZERO);
        Ok(size)
    }
}

/// A child that is not laid out in this run yet. It has no size: [`layout`](Self::layout) gives one,
/// and takes the child, so it is laid out once.
///
/// One that is dropped is hidden: not painted, not hit and not told to assistive technology.
#[derive(Debug)]
#[must_use = "a child that is not laid out and placed is hidden"]
pub struct Kid<'p> {
    walk: &'p (dyn Walk + 'p),
    slot: usize,
    /// Neither shorter nor longer than the run, so that no child outlives it in an output.
    _run: PhantomData<fn(&'p ()) -> &'p ()>,
}

impl<'p> Kid<'p> {
    pub(super) const fn new(walk: &'p (dyn Walk + 'p), slot: usize) -> Self {
        Self {
            walk,
            slot,
            _run: PhantomData,
        }
    }

    /// The size the child would take in `room`, which may ask about its content
    /// ([`Room::asking`]). Nothing is laid out.
    ///
    /// # Errors
    ///
    /// The errors of the child's own answer that a layout does not contain.
    pub fn ask(&self, room: Room) -> RenderResult<Size> {
        self.walk.ask(self.slot, room.handed_on())
    }

    /// Lays the child out in `room`.
    ///
    /// # Errors
    ///
    /// [`RenderError::ContractViolation`] when a box that is laid out itself gives a room that asks
    /// about the content, and the errors of the child's layout that this one does not contain.
    pub fn layout(self, room: Room) -> RenderResult<Laid<'p>> {
        let room = room.handed_on();
        let size = self.walk.layout(self.slot, room)?;
        Ok(Laid {
            kid: self,
            room,
            size,
        })
    }

    /// Lays out and shows a child that does not decide the size of the box, with its top left
    /// corner at `at` of the size it takes. A question about the size leaves it out: nothing below
    /// it is asked.
    ///
    /// # Errors
    ///
    /// Those of [`layout`](Self::layout).
    pub fn overlay(self, room: Room, at: impl FnOnce(Size) -> Offset) -> RenderResult<()> {
        if self.walk.asks_size_alone() {
            return Ok(());
        }
        let child = self.layout(room)?;
        let at = at(child.size());
        child.place(at);
        Ok(())
    }
}

/// A child laid out in this run, with its size. [`place`](Self::place) shows it, once.
///
/// One that is dropped is hidden: not painted, not hit and not told to assistive technology.
#[derive(Debug)]
#[must_use = "a child that is not placed is hidden"]
pub struct Laid<'p> {
    kid: Kid<'p>,
    room: Room,
    size: Size,
}

impl Laid<'_> {
    /// The size the child took.
    #[must_use]
    pub const fn size(&self) -> Size {
        self.size
    }

    /// Whether the size is what the child takes. It is not where the layout of a descendant failed and
    /// its last size stands in: nothing is to be remembered or proposed of it.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        self.kid.walk.is_sound()
    }

    /// The distance from the top of the child to its line of `kind`, or `None` where it has
    /// none.
    ///
    /// # Errors
    ///
    /// The errors of the child's own answer that a layout does not contain.
    pub fn line(&self, kind: TextBaseline) -> RenderResult<Option<f64>> {
        self.kid
            .walk
            .line(self.kid.slot, self.room.answered_by(self.size), kind)
    }

    /// Shows the child with its top left corner at `at`, in the coordinates of the box.
    pub fn place(self, at: Offset) {
        self.show(at, None);
    }

    /// The same for a child aligned in `area`, a part of the box in its coordinates. A box that
    /// keeps where its child lies ([`Kept`](super::Kept)) keeps the area too, for its hooks to read
    /// by [`Shown::child_area`](super::Shown::child_area).
    pub fn place_in(self, area: Rect, at: Offset) {
        self.show(at, Some(area));
    }

    fn show(self, at: Offset, area: Option<Rect>) {
        let rect = Rect::from_origin_size(Point::new(at.dx, at.dy), self.size);
        let shown = Placed { rect, area };
        self.kid.walk.place(self.kid.slot, self.room, shown);
    }
}

/// Where a run puts a child.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub(super) rect: Rect,
    /// The area it was aligned in.
    pub(super) area: Option<Rect>,
}

/// What a run does with the children: lays them out, or asks them.
pub(super) trait Walk: std::fmt::Debug {
    /// The size child `slot` takes in `room`.
    fn layout(&self, slot: usize, room: Room) -> RenderResult<Size>;

    /// The size child `slot` would take in `room`, and nothing else.
    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size>;

    /// The distance from the top of child `slot`, laid out in `room`, to its line of `kind`.
    fn line(
        &self,
        slot: usize,
        room: BoxConstraints,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>>;

    /// Whether no child laid out so far rests on a stand-in for a failed descendant.
    fn is_sound(&self) -> bool;

    /// Whether the run answers nothing but the size of the box.
    fn asks_size_alone(&self) -> bool;

    /// The ratio of the presentation, whose change runs the box again: the read records it.
    fn device_pixel_ratio(&self) -> DevicePixelRatio;

    /// Shows child `slot`, laid out in `room`, in `shown`.
    fn place(&self, slot: usize, room: Room, shown: Placed);
}

/// The run whose result is shown.
pub(super) struct Commit<'a> {
    /// Borrowed for one call at a time: the layout of a child has a context of its own.
    walk: RefCell<&'a mut (dyn ErasedBoxLayoutContext + 'a)>,
    /// Where the run placed the first child.
    placed: Cell<Option<Placed>>,
    /// The kind of the box, for the error that blames it.
    kind: &'static str,
}

impl<'a> Commit<'a> {
    pub(super) const fn new(
        walk: &'a mut (dyn ErasedBoxLayoutContext + 'a),
        kind: &'static str,
    ) -> Self {
        Self {
            walk: RefCell::new(walk),
            placed: Cell::new(None),
            kind,
        }
    }

    /// Where the run placed the first child; `None` for one it hid.
    pub(super) fn placed(&self) -> Option<Placed> {
        self.placed.get()
    }
}

impl std::fmt::Debug for Commit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Commit")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Walk for Commit<'_> {
    fn layout(&self, slot: usize, room: Room) -> RenderResult<Size> {
        let constraints = room.constraints().ok_or_else(|| {
            RenderError::contract_violation(
                self.kind,
                "laid a child out in a room that asks about its content",
            )
        })?;
        let mut walk = self.walk.borrow_mut();
        let size = walk.layout_child(slot, constraints)?;
        // Hidden until it is placed.
        walk.leave_out_child(slot);
        Ok(size)
    }

    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size> {
        self.walk.borrow_mut().ask_child(slot, room)
    }

    fn line(
        &self,
        slot: usize,
        _: BoxConstraints,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        self.walk
            .borrow()
            .child_distance_to_actual_baseline(slot, kind)
    }

    fn is_sound(&self) -> bool {
        !self.walk.borrow().descendant_layout_degraded()
    }

    fn asks_size_alone(&self) -> bool {
        false
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.walk.borrow().device_pixel_ratio()
    }

    fn place(&self, slot: usize, _: Room, shown: Placed) {
        let at = shown.rect.origin();
        let at = Offset::new(at.x, at.y);
        self.walk.borrow_mut().position_child(slot, at);
        if slot == 0 {
            self.placed.set(Some(shown));
        }
    }
}

/// Answers a question of the walk about one child of the box asked.
type AskChild<'a> =
    dyn FnMut(usize, DryLayoutChildRequest) -> RenderResult<DryLayoutChildResponse> + 'a;

/// The run whose size is an answer, and which leaves nothing behind.
pub(super) struct Question<'a> {
    ask: RefCell<&'a mut AskChild<'a>>,
    /// Of the box asked, for what the run reads of the presentation.
    text: TextSource<'a>,
    /// Whether a line of the box is asked for, so that the children that decide no size count too.
    asks_line: bool,
    /// The first child, as the run placed it: the room it had and where its top is.
    placed: Cell<Option<(Room, f64)>>,
}

impl<'a> Question<'a> {
    pub(super) const fn new((ask, text): (&'a mut AskChild<'a>, TextSource<'a>)) -> Self {
        Self {
            ask: RefCell::new(ask),
            text,
            asks_line: false,
            placed: Cell::new(None),
        }
    }

    /// A question about a line of the box.
    pub(super) const fn about_line(route: (&'a mut AskChild<'a>, TextSource<'a>)) -> Self {
        let mut question = Self::new(route);
        question.asks_line = true;
        question
    }

    /// The distance from the top of the box to the line of its first child, where the run placed
    /// that child.
    pub(super) fn line_of_child(&self, kind: TextBaseline) -> RenderResult<Option<f64>> {
        let Some((room, top)) = self.placed.get() else {
            return Ok(None);
        };
        let Some(constraints) = room.constraints() else {
            return Err(RenderError::contract_violation(
                "dry baseline query",
                "the box laid its child out in a room that asks about the content",
            ));
        };
        let request = DryLayoutChildRequest::Baseline(constraints, kind);
        let line = (self.ask.borrow_mut())(0, request)?.baseline()?;

        Ok(line.and_then(|line| line_seen_from_above(line, top)))
    }
}

impl std::fmt::Debug for Question<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Question")
            .field("placed", &self.placed)
            .finish_non_exhaustive()
    }
}

impl Walk for Question<'_> {
    fn layout(&self, slot: usize, room: Room) -> RenderResult<Size> {
        // A child has no choice in a tight room, so nobody below is asked.
        match room.constraints() {
            Some(constraints)
                if constraints.has_tight_width() && constraints.has_tight_height() =>
            {
                Ok(constraints.smallest())
            }
            _ => self.ask(slot, room),
        }
    }

    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size> {
        let request = room.constraints().map_or(
            DryLayoutChildRequest::Content(room),
            DryLayoutChildRequest::DryLayout,
        );
        (self.ask.borrow_mut())(slot, request)?.dry_layout()
    }

    fn line(
        &self,
        slot: usize,
        room: BoxConstraints,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        let request = DryLayoutChildRequest::Baseline(room, kind);
        (self.ask.borrow_mut())(slot, request)?.baseline()
    }

    fn is_sound(&self) -> bool {
        true
    }

    fn asks_size_alone(&self) -> bool {
        !self.asks_line
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        read_ratio(self.text)
    }

    fn place(&self, slot: usize, room: Room, shown: Placed) {
        if slot == 0 {
            self.placed.set(Some((room, shown.rect.origin().y)));
        }
    }
}

/// The line of a child that stands `top` below the top of its parent, as far from that top: up to
/// `f64::MAX`, and none where the child reports no finite one.
pub(crate) fn line_seen_from_above(line: f64, top: f64) -> Option<f64> {
    (line.is_finite() && !top.is_nan()).then(|| (line + top).clamp(-f64::MAX, f64::MAX))
}
