//! [`RenderStack`] lays its children over each other; [`RenderIndexedStack`] shows one of them.

pub use super::stack_fit::StackFit;
use crate::proxy::clip::behavior_change;
use crate::shown::clip_to_box;
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, Kids, KidsOf, LayoutContext, Limit, Line, Many, Render, RenderConfig,
    Room,
};
use flui_rendering::parent_data::StackParentData;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderResult, RenderUpdateImpact};
use smallvec::SmallVec;

/// The children of a page's stack that are laid out without an allocation.
const INLINE: usize = 16;

/// What pins a child to the edges of a stack, or gives it a size of its own. A child that says none
/// of it has none, and is one of those that size the stack.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pins {
    left: Option<f64>,
    top: Option<f64>,
    right: Option<f64>,
    bottom: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
}

impl Pins {
    /// The pins of a child, its `start` and `end` turned into edges by `text_direction`.
    fn of(data: &StackParentData, text_direction: TextDirection) -> Option<Self> {
        if !data.is_positioned() {
            return None;
        }
        let (left, right) = data.horizontal.resolve(text_direction);
        Some(Self {
            left,
            top: data.top,
            right,
            bottom: data.bottom,
            width: data.width,
            height: data.height,
        })
    }

    /// The room of the child in a stack of `size`: what two opposite edges leave, else its own extent,
    /// else no bound.
    fn room(&self, size: Size) -> Room {
        let extent = |near: Option<f64>, far: Option<f64>, all: f64, own: Option<f64>| {
            near.zip(far).map(|(near, far)| all - near - far).or(own)
        };
        let width = extent(self.left, self.right, size.width, self.width);
        let height = extent(self.top, self.bottom, size.height, self.height);
        [(Axis::Horizontal, width), (Axis::Vertical, height)]
            .into_iter()
            .fold(Room::OPEN, |room, (axis, extent)| match extent {
                Some(extent) => room.give(axis, extent.max(0.0)..=extent.max(0.0)),
                None => room,
            })
    }

    /// Where the child of `child` size lies in a stack of `size`: at an edge it names, the near one
    /// before the far, and where `aligned` says along an axis it names none of.
    fn seat(&self, size: Size, child: Size, aligned: Offset) -> Offset {
        let far = |edge: Option<f64>, all: f64, own: f64| edge.map(|edge| all - edge - own);
        Offset::new(
            self.left
                .or(far(self.right, size.width, child.width))
                .unwrap_or(aligned.dx),
            self.top
                .or(far(self.bottom, size.height, child.height))
                .unwrap_or(aligned.dy),
        )
    }
}

/// A render object that lays its children over each other, the last on top.
///
/// A child that says nothing of its place is laid out by the [`fit`](Self::fit) and aligned by the
/// [`alignment`](Self::alignment), and the stack is as large as the largest of those. A child that
/// [names an edge or an extent](StackParentData::is_positioned) is laid out between its edges and
/// decides no size; along an axis it names no edge of it is aligned too. Without a child of the first
/// kind the stack fills its room, or is as small as it may be where a side of the room is open.
///
/// The line of text of the stack is the highest of its children's. What leaves the box is cut by
/// the [`clip_behavior`](Self::clip_behavior).
///
/// ```
/// use flui_objects::{RenderColoredBox, RenderStack};
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::parent_data::StackParentData;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let run = RenderTester::mount(
///     box_node(Mounted::new(RenderStack::new()))
///         .child(box_node(RenderColoredBox::red(40.0, 30.0)))
///         .child(
///             box_node(RenderColoredBox::blue(10.0, 10.0))
///                 .label("badge")
///                 .with_stack_parent_data(StackParentData::new().with_right(0.0).with_top(5.0)),
///         ),
/// )
/// .run_frame();
/// let badge = run.id("badge");
/// assert_eq!((run.offset(badge).dx, run.offset(badge).dy), (30.0, 5.0));
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderStack {
    #[affects(layout)]
    fit: StackFit,
    #[affects(layout)]
    alignment: Alignment,
    /// Turns the `start` and `end` of a child into edges.
    #[affects(layout)]
    text_direction: TextDirection,
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
}

impl RenderStack {
    /// A stack with its children loose at the top left, cut at a hard edge.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            fit: StackFit::Loose,
            alignment: Alignment::TOP_LEFT,
            text_direction: TextDirection::Ltr,
            clip_behavior: Clip::HardEdge,
        }
    }

    /// The same stack, with the children that say nothing of their place laid out by `fit`.
    #[must_use]
    pub const fn with_fit(mut self, fit: StackFit) -> Self {
        self.fit = fit;
        self
    }

    /// The same stack, with its children aligned by `alignment` where they name no edge.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// The same stack in text of `text_direction`, which says what edge `start` and `end` are.
    #[must_use]
    pub const fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// The same stack, with a child that leaves it cut by `clip_behavior`.
    #[must_use]
    pub const fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// How a child that says nothing of its place is laid out.
    #[must_use]
    pub const fn fit(&self) -> StackFit {
        self.fit
    }

    /// Where a child lies along an axis it names no edge of.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// How a child that leaves the box is cut; [`Clip::None`] cuts nothing.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The room of a child that says nothing of its place. Along an axis without an end there is
    /// nothing to expand to.
    fn room_of_unpinned(&self, room: Room) -> Room {
        match self.fit {
            StackFit::Loose => room.loosen(),
            StackFit::Passthrough => room,
            StackFit::Expand => {
                [Axis::Horizontal, Axis::Vertical]
                    .into_iter()
                    .fold(room, |inside, axis| match room.limit(axis) {
                        Limit::At(most) => inside.give(axis, most..=most),
                        Limit::Open | Limit::Content(_) => inside,
                    })
            }
        }
    }

    /// Lays every child out, and shows those `shows` says.
    fn lay_over(
        &self,
        room: Room,
        children: Kids<'_, StackParentData>,
        shows: impl Fn(usize) -> bool,
    ) -> RenderResult<Size> {
        let unpinned_room = self.room_of_unpinned(room);
        let mut unpinned: SmallVec<[_; INLINE]> = SmallVec::new();
        let mut pinned: SmallVec<[_; INLINE]> = SmallVec::new();
        let mut content = Size::ZERO;
        for (slot, child) in children.enumerate() {
            if let Some(pins) = Pins::of(&child.data(), self.text_direction) {
                pinned.push((slot, child, pins));
                continue;
            }
            let child = child.layout(unpinned_room)?;
            content = content.max(child.size());
            unpinned.push((slot, child));
        }

        let is_open = [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .any(|axis| room.limit(axis) == Limit::Open);
        let size = if unpinned.is_empty() && !is_open {
            room.fill(Size::ZERO)
        } else {
            room.clamp(content)
        };

        let aligned = |child: Size| self.alignment.along_size(size - child);
        for (slot, child) in unpinned {
            if shows(slot) {
                let at = aligned(child.size());
                child.place(at);
            }
        }
        for (slot, child, pins) in pinned {
            if shows(slot) {
                child.overlay(pins.room(size), |own| pins.seat(size, own, aligned(own)))?;
            } else {
                child.prepare(pins.room(size))?;
            }
        }
        Ok(size)
    }
}

impl Default for RenderStack {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspect for RenderStack {
    fn kind(&self) -> &'static str {
        "RenderStack"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("alignment", &self.alignment).unit(Unit::Fraction);
        out.field("fit", &self.fit);
        out.field("clip_behavior", &self.clip_behavior);
    }
}

impl Render for RenderStack {
    type Children = Many<BoxProtocol, StackParentData, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| clip_to_box(shown.size, shown.node.clip_behavior, shown.overflows()))
        .line(|_, _| Line::Highest);
}

impl BoxLayout for RenderStack {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        self.lay_over(room, children, |_| true)
    }
}

/// A [`RenderStack`] that shows one of its children, or none.
///
/// Every child is laid out as the stack does it, so the size does not depend on which is shown and
/// a hidden one keeps its state. A hidden child is neither painted, hit nor told to assistive
/// technology, and has no say in the line of text and the clip.
///
/// ```
/// use flui_objects::{RenderColoredBox, RenderIndexedStack};
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{RenderTester, box_node};
///
/// let second = RenderIndexedStack::new().with_index(Some(1));
/// let run = RenderTester::mount(
///     box_node(Mounted::new(second))
///         .child(box_node(RenderColoredBox::red(40.0, 30.0)))
///         .child(box_node(RenderColoredBox::blue(10.0, 10.0))),
/// )
/// .run_frame();
/// assert_eq!(run.draw_list().colors().len(), 1);
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderIndexedStack {
    #[affects(part)]
    stack: RenderStack,
    #[affects(by = index_change)]
    index: Option<usize>,
}

/// The layout, which places the child that is shown, and what assistive technology is told, also
/// where the box keeps its size.
#[expect(clippy::ref_option, reason = "the derive lends the field as it is")]
fn index_change(shown: &Option<usize>, next: &Option<usize>) -> RenderUpdateImpact {
    if shown == next {
        RenderUpdateImpact::NONE
    } else {
        RenderUpdateImpact::LAYOUT | RenderUpdateImpact::SEMANTICS
    }
}

impl RenderIndexedStack {
    /// The first child of `RenderStack::new()`.
    #[must_use]
    pub const fn new() -> Self {
        Self::of(RenderStack::new())
    }

    /// The first child of `stack`.
    #[must_use]
    pub const fn of(stack: RenderStack) -> Self {
        Self {
            stack,
            index: Some(0),
        }
    }

    /// The same stack, showing the child at `index`, or nothing by `None`.
    #[must_use]
    pub const fn with_index(mut self, index: Option<usize>) -> Self {
        self.index = index;
        self
    }

    /// The stack the children are laid out by.
    #[must_use]
    pub const fn stack(&self) -> &RenderStack {
        &self.stack
    }

    /// The child that is shown, if any.
    #[must_use]
    pub const fn index(&self) -> Option<usize> {
        self.index
    }
}

impl Default for RenderIndexedStack {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspect for RenderIndexedStack {
    fn kind(&self) -> &'static str {
        "RenderIndexedStack"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.stack.inspect(out);
        out.field("index", &self.index);
    }
}

impl Render for RenderIndexedStack {
    type Children = Many<BoxProtocol, StackParentData, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip(|shown| {
            clip_to_box(
                shown.size,
                shown.node.stack.clip_behavior,
                shown.overflows(),
            )
        })
        .line(|_, _| Line::Highest)
        // Read of a node no layout has reached too, unlike where the layout placed a child.
        .visits(|shown, slot| shown.node.index == Some(slot));
}

impl BoxLayout for RenderIndexedStack {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        debug_assert!(
            children.len() == 0 || self.index.is_none_or(|index| index < children.len()),
            "RenderIndexedStack index ({:?}) must reference an existing child",
            self.index
        );
        self.stack
            .lay_over(room, children, |slot| self.index == Some(slot))
    }
}
