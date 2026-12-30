//! The layout of a box, written once, and the children it is written over.

use std::cell::{Cell, RefCell};
use std::marker::PhantomData;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, Rect, Size};
use smallvec::SmallVec;

use super::children::InBox;
use super::{Cx, Render, Room, Through};
use crate::constraints::BoxConstraints;
use crate::context::{AskChild, DryLayoutChildRequest, Route};
use crate::error::{RenderError, RenderResult};
use crate::parent_data::{BoxParentData, ParentData};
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
pub struct Kid<'p, D = BoxParentData> {
    walk: &'p (dyn Walk + 'p),
    slot: usize,
    /// Neither shorter nor longer than the run, so that no child outlives it in an output.
    _run: PhantomData<fn(&'p ()) -> &'p ()>,
    _data: PhantomData<fn() -> D>,
}

impl<D: ParentData + Clone + Default> Kid<'_, D> {
    /// What the box is told of the child, or the default where it is told nothing: a copy, the same
    /// in a layout and in a question.
    #[must_use]
    pub fn data(&self) -> D {
        let mut told = None;
        self.walk.data(self.slot, &mut |data| {
            told = data.downcast_ref::<D>().cloned();
        });
        told.unwrap_or_default()
    }
}

impl<'p, D> Kid<'p, D> {
    pub(super) const fn new(walk: &'p (dyn Walk + 'p), slot: usize) -> Self {
        Self {
            walk,
            slot,
            _run: PhantomData,
            _data: PhantomData,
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
        let slot = u32::try_from(self.slot).map_err(|_| too_many())?;
        let (size, run) = self.walk.layout(self.slot, room.handed_on())?;
        Ok(Laid {
            walk: self.walk,
            slot,
            run,
            size,
            _run: PhantomData,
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

    /// Lays out a child that is not shown now, so that its geometry is there once it is. A question
    /// leaves it out, that of a line too.
    ///
    /// # Errors
    ///
    /// Those of [`layout`](Self::layout).
    pub fn prepare(self, room: Room) -> RenderResult<()> {
        if self.walk.is_question() {
            return Ok(());
        }
        // Dropped, and so hidden.
        self.layout(room).map(drop)
    }
}

/// A child laid out in this run, with its size. [`place`](Self::place) shows it, once.
///
/// One that is dropped is hidden: not painted, not hit and not told to assistive technology.
#[derive(Debug)]
#[must_use = "a child that is not placed is hidden"]
pub struct Laid<'p> {
    walk: &'p (dyn Walk + 'p),
    size: Size,
    slot: u32,
    run: Run,
    _run: PhantomData<fn(&'p ()) -> &'p ()>,
}

// A box of many children keeps one for each while it lays the others out.
const _: () = assert!(size_of::<Laid<'_>>() == 40);

/// What the walk that laid a child out finds again of it: the room it had, where a question has one
/// to ask about it further, and whether its size is a stand-in, where the result is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Run(u32);

/// A box of more children, or a run that lays out more, than a [`Laid`] tells apart.
fn too_many() -> RenderError {
    RenderError::contract_violation("box layout", "laid out more children than `u32::MAX`")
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
        self.walk.is_sound(self.run)
    }

    /// The distance from the top of the child to its line of `kind`, or `None` where it has
    /// none.
    ///
    /// # Errors
    ///
    /// The errors of the child's own answer that a layout does not contain.
    pub fn line(&self, kind: TextBaseline) -> RenderResult<Option<f64>> {
        self.walk
            .line(self.slot as usize, self.run, self.size, kind)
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
        let shown = Placed {
            rect,
            area,
            is_sound: self.is_sound(),
        };
        self.walk.place(self.slot as usize, self.run, shown);
    }
}

/// Where a run puts a child, or the children it puts, in the bounds of them all.
#[derive(Debug, Clone, Copy)]
pub(super) struct Placed {
    pub(super) rect: Rect,
    /// The area it was aligned in.
    pub(super) area: Option<Rect>,
    /// Whether the size is what each child takes, by [`Laid::is_sound`].
    pub(super) is_sound: bool,
}

/// What a run does with the children: lays them out, or asks them.
pub(super) trait Walk: std::fmt::Debug {
    /// The size child `slot` takes in `room`.
    fn layout(&self, slot: usize, room: Room) -> RenderResult<(Size, Run)>;

    /// The size child `slot` would take in `room`, and nothing else.
    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size>;

    /// Whether the size `run` answered is no stand-in for a failed layout below the child.
    fn is_sound(&self, run: Run) -> bool;

    /// The distance from the top of child `slot`, which `run` laid out and which took `size`, to its
    /// line of `kind`.
    fn line(
        &self,
        slot: usize,
        run: Run,
        size: Size,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>>;

    /// Lends what the box is told of child `slot`, if it is told anything.
    fn data(&self, slot: usize, read: &mut dyn FnMut(&dyn ParentData));

    /// Whether nothing the run does is shown.
    fn is_question(&self) -> bool;

    /// Whether the run answers nothing but the size of the box.
    fn asks_size_alone(&self) -> bool;

    /// The ratio of the presentation, whose change runs the box again: the read records it.
    fn device_pixel_ratio(&self) -> DevicePixelRatio;

    /// Shows child `slot`, which `run` laid out, in `shown`.
    fn place(&self, slot: usize, run: Run, shown: Placed);
}

/// The run whose result is shown.
pub(super) struct Commit<'a> {
    /// Borrowed for one call at a time: the layout of a child has a context of its own.
    walk: RefCell<&'a mut (dyn ErasedBoxLayoutContext + 'a)>,
    /// Where the run placed the children: the first, and the bounds of them all from the second on.
    placed: Cell<Option<Placed>>,
    /// The kind of the box, for the error that blames it.
    kind: &'static str,
}

impl<'a> Commit<'a> {
    const SOUND: Run = Run(0);
    const STAND_IN: Run = Run(1);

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

    /// Where the run placed the children; `None` where it hid each.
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
    fn layout(&self, slot: usize, room: Room) -> RenderResult<(Size, Run)> {
        let constraints = room.constraints().ok_or_else(|| {
            RenderError::contract_violation(
                self.kind,
                "laid a child out in a room that asks about its content",
            )
        })?;
        let mut walk = self.walk.borrow_mut();
        let failures = walk.descendant_failures();
        let size = walk.layout_child(slot, constraints)?;
        // Hidden until it is placed.
        walk.leave_out_child(slot);
        let is_sound = walk.descendant_failures() == failures;
        Ok((
            size,
            if is_sound {
                Self::SOUND
            } else {
                Self::STAND_IN
            },
        ))
    }

    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size> {
        self.walk.borrow_mut().ask_child(slot, room)
    }

    fn is_sound(&self, run: Run) -> bool {
        run == Self::SOUND
    }

    fn line(&self, slot: usize, _: Run, _: Size, kind: TextBaseline) -> RenderResult<Option<f64>> {
        self.walk
            .borrow()
            .child_distance_to_actual_baseline(slot, kind)
    }

    fn data(&self, slot: usize, read: &mut dyn FnMut(&dyn ParentData)) {
        if let Some(data) = self.walk.borrow().child_parent_data_dyn(slot) {
            read(data);
        }
    }

    fn is_question(&self) -> bool {
        false
    }

    fn asks_size_alone(&self) -> bool {
        false
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        self.walk.borrow().device_pixel_ratio()
    }

    fn place(&self, slot: usize, _: Run, shown: Placed) {
        let at = shown.rect.origin();
        let at = Offset::new(at.x, at.y);
        self.walk.borrow_mut().position_child(slot, at);
        self.placed.set(Some(match self.placed.get() {
            Some(before) => Placed {
                rect: before.rect.union(&shown.rect),
                area: before.area,
                is_sound: before.is_sound && shown.is_sound,
            },
            None => shown,
        }));
    }
}

/// Whose line a question about one is after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader {
    /// That of the first child that has one.
    First,
    /// That of the child in this slot, one the box has.
    Of(usize),
    /// The highest of the children.
    Highest,
}

/// How many rooms a question holds without an allocation: those of a flex whose children differ in
/// factor and in fit.
const ROOMS: usize = 8;

/// A child as a question placed it: its slot, the room it had and where its top is.
type Stood = (usize, Run, f64);

/// The run whose size is an answer, and which leaves nothing behind.
pub(super) struct Question<'a> {
    ask: RefCell<&'a mut AskChild<'a>>,
    /// Of the box asked, for what the run reads of the presentation.
    text: TextSource<'a>,
    /// What the box is told of each child.
    data: &'a [Option<&'a dyn ParentData>],
    /// Whose line is asked for, so that the children that decide no size count too. `None` where the
    /// size alone is.
    reader: Option<Reader>,
    /// The children whose line may be the answer.
    placed: RefCell<SmallVec<[Stood; 8]>>,
    /// The rooms the run gave its children, by [`Run`].
    rooms: RefCell<SmallVec<[Room; ROOMS]>>,
}

impl<'a> Question<'a> {
    pub(super) fn new((ask, text, data): Route<'a>) -> Self {
        Self {
            ask: RefCell::new(ask),
            text,
            data,
            reader: None,
            placed: RefCell::default(),
            rooms: RefCell::default(),
        }
    }

    /// A question about a line of the box.
    pub(super) fn about_line(route: Route<'a>, reader: Reader) -> Self {
        let mut question = Self::new(route);
        question.reader = Some(reader);
        question
    }

    /// Keeps `room` for what the box asks of the child it is given to.
    fn run_in(&self, room: Room) -> RenderResult<Run> {
        let mut rooms = self.rooms.borrow_mut();
        // The children of a box share a few rooms: one of the last it gave, mostly.
        let looked_at = rooms.len().saturating_sub(ROOMS);
        let given = rooms[looked_at..].iter().rposition(|given| *given == room);
        let at = given.map_or(rooms.len(), |given| looked_at + given);
        if at == rooms.len() {
            rooms.push(room);
        }
        u32::try_from(at).map(Run).map_err(|_| too_many())
    }

    fn room_of(&self, run: Run) -> Room {
        self.rooms.borrow()[run.0 as usize]
    }

    fn line_in(
        &self,
        slot: usize,
        room: BoxConstraints,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        let request = DryLayoutChildRequest::Baseline(room, kind);
        (self.ask.borrow_mut())(slot, request)?.baseline()
    }

    /// The distance from the top of the box to the line it was asked about, of the children the run
    /// placed.
    pub(super) fn line_of_children(&self, kind: TextBaseline) -> RenderResult<Option<f64>> {
        let mut placed = self.placed.take();
        if self.reader == Some(Reader::First) {
            placed.sort_unstable_by_key(|&(slot, ..)| slot);
        }
        let mut highest: Option<f64> = None;
        for &(slot, run, top) in &placed {
            let Some(constraints) = self.room_of(run).constraints() else {
                return Err(RenderError::contract_violation(
                    "dry baseline query",
                    "the box laid its child out in a room that asks about the content",
                ));
            };
            let line = self.line_in(slot, constraints, kind)?;
            if let Some(line) = line.and_then(|line| line_seen_from_above(line, top)) {
                if self.reader == Some(Reader::First) {
                    return Ok(Some(line));
                }
                highest = Some(highest.map_or(line, |highest| highest.min(line)));
            }
        }
        Ok(highest)
    }
}

impl std::fmt::Debug for Question<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Question")
            .field("reader", &self.reader)
            .field("placed", &self.placed)
            .finish_non_exhaustive()
    }
}

impl Walk for Question<'_> {
    fn layout(&self, slot: usize, room: Room) -> RenderResult<(Size, Run)> {
        // A child has no choice in a tight room, so nobody below is asked.
        let size = match room.constraints() {
            Some(constraints)
                if constraints.has_tight_width() && constraints.has_tight_height() =>
            {
                constraints.smallest()
            }
            _ => self.ask(slot, room)?,
        };
        Ok((size, self.run_in(room)?))
    }

    fn ask(&self, slot: usize, room: Room) -> RenderResult<Size> {
        let request = room.constraints().map_or(
            DryLayoutChildRequest::Content(room),
            DryLayoutChildRequest::DryLayout,
        );
        (self.ask.borrow_mut())(slot, request)?.dry_layout()
    }

    fn is_sound(&self, _: Run) -> bool {
        true
    }

    fn line(
        &self,
        slot: usize,
        run: Run,
        size: Size,
        kind: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        self.line_in(slot, self.room_of(run).answered_by(size), kind)
    }

    fn data(&self, slot: usize, read: &mut dyn FnMut(&dyn ParentData)) {
        if let Some(data) = self.data.get(slot).copied().flatten() {
            read(data);
        }
    }

    fn is_question(&self) -> bool {
        true
    }

    fn asks_size_alone(&self) -> bool {
        self.reader.is_none()
    }

    fn device_pixel_ratio(&self) -> DevicePixelRatio {
        read_ratio(self.text)
    }

    fn place(&self, slot: usize, run: Run, shown: Placed) {
        if self
            .reader
            .is_some_and(|reader| !matches!(reader, Reader::Of(read) if read != slot))
        {
            let top = shown.rect.origin().y;
            self.placed.borrow_mut().push((slot, run, top));
        }
    }
}

/// The line of a child that stands `top` below the top of its parent, as far from that top: up to
/// `f64::MAX`, and none where the child reports no finite one.
pub(crate) fn line_seen_from_above(line: f64, top: f64) -> Option<f64> {
    (line.is_finite() && !top.is_nan()).then(|| (line + top).clamp(-f64::MAX, f64::MAX))
}
