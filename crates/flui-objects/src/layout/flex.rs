//! [`RenderFlex`] lays its children out one after another, in a row or a column.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, Kid, KidsOf, Laid, LayoutContext, Limit, Line, Many, Render, RenderConfig,
    Room,
};
use flui_rendering::parent_data::{FlexFit, FlexParentData};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TextBaseline;
use smallvec::SmallVec;

use super::cross_extent::CrossExtent;
pub use super::main_axis_size::MainAxisSize;
use crate::VerticalDirection;

/// Direction of the flex layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a flex lays its children out along one of two axes"
)]
pub enum FlexDirection {
    /// Children are laid out horizontally (Row).
    #[default]
    Horizontal,
    /// Children are laid out vertically (Column).
    Vertical,
}

impl FlexDirection {
    const fn axis(self) -> Axis {
        match self {
            Self::Horizontal => Axis::Horizontal,
            Self::Vertical => Axis::Vertical,
        }
    }
}

/// How children are aligned along the main axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum MainAxisAlignment {
    /// Children are placed at the start.
    #[default]
    Start,
    /// Children are placed at the end.
    End,
    /// Children are centered.
    Center,
    /// Space is distributed evenly between children.
    SpaceBetween,
    /// Space is distributed evenly around children.
    SpaceAround,
    /// Space is distributed evenly, including edges.
    SpaceEvenly,
}

impl MainAxisAlignment {
    /// The space before the first of `count` children in the order they are placed in, and the one
    /// between two of them beside their spacing, where they leave `free`. They are placed from the
    /// near edge on, also where the axis begins at the far one, as `from_far` says: the last child
    /// is the first one placed there.
    pub(super) fn share(self, free: f64, count: usize, from_far: bool) -> (f64, f64) {
        match self {
            // One child has nobody to share the space with, and stands at the start.
            Self::SpaceBetween if count > 1 => (0.0, free / (count - 1) as f64),
            Self::Start | Self::SpaceBetween => (if from_far { free } else { 0.0 }, 0.0),
            Self::End => (if from_far { 0.0 } else { free }, 0.0),
            Self::Center => (free / 2.0, 0.0),
            Self::SpaceAround => {
                let space = free / count as f64;
                (space / 2.0, space)
            }
            Self::SpaceEvenly => {
                let space = free / (count + 1) as f64;
                (space, space)
            }
        }
    }
}

/// How children are aligned along the cross axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum CrossAxisAlignment {
    /// Children are aligned at the start.
    #[default]
    Start,
    /// Children are aligned at the end.
    End,
    /// Children are centered.
    Center,
    /// Children are stretched to fill the cross axis.
    Stretch,
    /// Align children by their text baselines (horizontal flex only).
    Baseline,
}

/// The children of a page's row that are laid out without an allocation.
const INLINE: usize = 8;

/// Lays its children out one after another along an axis.
///
/// A child without a flex factor takes what it needs along the main axis. What is left of a room
/// with an end is shared among the others by their factors; in a room without one they take what they
/// need too. The flex is as long as its room, or as its children with [`MainAxisSize::Min`], and
/// as wide as the widest of them, or as those on a shared baseline reach above it and below it.
///
/// A row has the highest line of text of its children, a column that of the first that has one.
///
/// ```
/// use flui_objects::{CrossAxisAlignment, RenderColoredBox, RenderFlex};
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::parent_data::FlexParentData;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let row = RenderFlex::row()
///     .with_cross_axis_alignment(CrossAxisAlignment::Center)
///     .with_spacing(10.0);
/// let run = RenderTester::mount(
///     box_node(Mounted::new(row))
///         .child(box_node(RenderColoredBox::red(40.0, 30.0)))
///         .child(box_node(RenderColoredBox::blue(20.0, 10.0)).label("small")),
/// )
/// .run_frame();
/// let small = run.id("small");
/// assert_eq!((run.offset(small).dx, run.offset(small).dy), (50.0, 10.0));
/// ```
#[derive(Debug, Clone, Copy, RenderConfig)]
pub struct RenderFlex {
    #[affects(layout)]
    direction: FlexDirection,
    #[affects(layout)]
    main_axis_alignment: MainAxisAlignment,
    #[affects(layout)]
    main_axis_size: MainAxisSize,
    #[affects(layout)]
    cross_axis_alignment: CrossAxisAlignment,
    /// Says at which side a row begins, and at which the cross axis of a column does.
    #[affects(layout)]
    text_direction: TextDirection,
    /// The same for the vertical axis: the main one of a column, the cross one of a row.
    #[affects(layout)]
    vertical_direction: VerticalDirection,
    /// The line of [`CrossAxisAlignment::Baseline`].
    #[affects(layout)]
    text_baseline: TextBaseline,
    /// Finite.
    #[affects(layout)]
    spacing: f64,
}

impl RenderFlex {
    /// A row, its children at the start of both axes and without space between them.
    #[must_use]
    pub const fn row() -> Self {
        Self::along(FlexDirection::Horizontal)
    }

    /// A column, its children at the start of both axes and without space between them.
    #[must_use]
    pub const fn column() -> Self {
        Self::along(FlexDirection::Vertical)
    }

    /// A row or a column, as `direction` says.
    #[must_use]
    pub const fn along(direction: FlexDirection) -> Self {
        Self {
            direction,
            main_axis_alignment: MainAxisAlignment::Start,
            main_axis_size: MainAxisSize::Max,
            cross_axis_alignment: CrossAxisAlignment::Start,
            text_direction: TextDirection::Ltr,
            vertical_direction: VerticalDirection::Down,
            text_baseline: TextBaseline::Alphabetic,
            spacing: 0.0,
        }
    }

    /// The same flex, with the space its children leave put where `alignment` says.
    #[must_use]
    pub const fn with_main_axis_alignment(mut self, alignment: MainAxisAlignment) -> Self {
        self.main_axis_alignment = alignment;
        self
    }

    /// The same flex, as long as `size` says.
    #[must_use]
    pub const fn with_main_axis_size(mut self, size: MainAxisSize) -> Self {
        self.main_axis_size = size;
        self
    }

    /// The same flex, with each child placed across it by `alignment`.
    #[must_use]
    pub const fn with_cross_axis_alignment(mut self, alignment: CrossAxisAlignment) -> Self {
        self.cross_axis_alignment = alignment;
        self
    }

    /// The same flex, with the children of [`CrossAxisAlignment::Baseline`] on their line of
    /// `baseline`.
    #[must_use]
    pub const fn with_text_baseline(mut self, baseline: TextBaseline) -> Self {
        self.text_baseline = baseline;
        self
    }

    /// The same flex in text of `text_direction`: a row begins at the right in text that is read from
    /// there, and the cross axis of a column does.
    #[must_use]
    pub const fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// The same flex, with the vertical axis begun at the edge `direction` starts from.
    #[must_use]
    pub const fn with_vertical_direction(mut self, direction: VerticalDirection) -> Self {
        self.vertical_direction = direction;
        self
    }

    /// The same flex, with `spacing` between a child and the next. A negative one pulls each child
    /// back over the one before it; one that is not finite is none.
    #[must_use]
    pub const fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = if spacing.is_finite() { spacing } else { 0.0 };
        self
    }

    /// Whether the children go along a row or a column.
    #[must_use]
    pub const fn direction(&self) -> FlexDirection {
        self.direction
    }

    /// Whether this is a row.
    #[must_use]
    pub const fn is_horizontal(&self) -> bool {
        matches!(self.direction, FlexDirection::Horizontal)
    }

    /// Whether this is a column.
    #[must_use]
    pub const fn is_vertical(&self) -> bool {
        matches!(self.direction, FlexDirection::Vertical)
    }

    /// Where the children stand across the flex.
    #[must_use]
    pub const fn cross_axis_alignment(&self) -> CrossAxisAlignment {
        self.cross_axis_alignment
    }

    /// The direction of the text around the flex.
    #[must_use]
    pub const fn text_direction(&self) -> TextDirection {
        self.text_direction
    }

    /// Whether `axis` begins at its far edge, the right or the bottom one.
    fn begins_at_far_edge(&self, axis: Axis) -> bool {
        match axis {
            Axis::Horizontal => self.text_direction.is_rtl(),
            Axis::Vertical => self.vertical_direction == VerticalDirection::Up,
        }
    }

    /// Whether the children stand on a shared line, which a column has none of.
    fn is_on_line(&self) -> bool {
        self.cross_axis_alignment == CrossAxisAlignment::Baseline && self.is_horizontal()
    }

    /// The room of a child that takes what it needs along the flex.
    fn room_of_inflexible(&self, room: Room) -> Room {
        let cross = self.direction.axis().opposite();
        let is_stretched = self.cross_axis_alignment == CrossAxisAlignment::Stretch;
        match room.limit(cross) {
            Limit::At(most) => room.give(cross, if is_stretched { most } else { 0.0 }..=most),
            Limit::Open | Limit::Content(_) => room.open(cross),
        }
        .open(self.direction.axis())
    }

    /// Lays `child` out in `room` and takes it into the extent across the flex.
    fn sit<'p, L: OwnLine>(
        &self,
        child: Kid<'p, FlexParentData>,
        room: Room,
        across: &mut CrossExtent,
    ) -> RenderResult<(Laid<'p>, L)> {
        let child = child.layout(room)?;
        let line = L::of(&child, self.text_baseline)?;
        let cross = self.direction.axis().opposite();
        across.take(cross.select_size(child.size()), line.distance());
        Ok((child, line))
    }

    /// Where a child begins across the flex that leaves `left` of it, with its line at `own`, where the
    /// shared one is at `line`.
    fn across(&self, left: f64, line: Option<f64>, own: Option<f64>) -> f64 {
        let from_far = self.begins_at_far_edge(self.direction.axis().opposite());
        match self.cross_axis_alignment {
            CrossAxisAlignment::Start if from_far => left,
            CrossAxisAlignment::End if !from_far => left,
            CrossAxisAlignment::Start | CrossAxisAlignment::End | CrossAxisAlignment::Stretch => {
                0.0
            }
            CrossAxisAlignment::Center => left / 2.0,
            CrossAxisAlignment::Baseline => line.zip(own).map_or(0.0, |(line, own)| line - own),
        }
    }

    /// The one layout of the flex, which keeps an `L` of each child beside it.
    fn lay_out<L: OwnLine>(&self, room: Room, children: KidsOf<'_, Self>) -> RenderResult<Size> {
        let main = self.direction.axis();
        let cross = main.opposite();
        let count = children.len();
        let limit = room.limit(main);
        let own_room = self.room_of_inflexible(room);

        let mut seats: SmallVec<[(Seat<'_>, L); INLINE]> = SmallVec::with_capacity(count);
        let mut across = CrossExtent::default();
        let mut length = 0.0;
        let mut factors = 0_i64;
        // The greatest length of a child for each unit of its factor, where the content is asked for: one
        // that is given it by the factors has room for every child.
        let mut unit = 0.0_f64;
        for child in children {
            let data = child.data();
            let factor = data.flex.unwrap_or(0).max(0);
            factors += i64::from(factor);
            if factor > 0 && matches!(limit, Limit::At(_)) {
                seats.push((Seat::Waits(Some(child), factor, data.fit), L::default()));
                continue;
            }
            let (child, line) = self.sit::<L>(child, own_room, &mut across)?;
            let own = main.select_size(child.size());
            if factor > 0 && matches!(limit, Limit::Content(_)) {
                unit = unit.max(own / f64::from(factor));
            } else {
                length += own;
            }
            seats.push((Seat::Taken(child), line));
        }
        length += self.spacing * count.saturating_sub(1) as f64 + unit * factors as f64;

        if factors > 0
            && let Limit::At(most) = limit
        {
            let free = (most - length).max(0.0);
            let mut shared = 0.0;
            for (seat, line) in &mut seats {
                let Seat::Waits(child, factor, fit) = seat else {
                    continue;
                };
                let Some(child) = child.take() else {
                    continue;
                };
                let share = free * (f64::from(*factor) / factors as f64);
                let least = match *fit {
                    FlexFit::Tight => share,
                    FlexFit::Loose => 0.0,
                };
                let room = own_room.give(main, least..=share);
                let (child, own) = self.sit(child, room, &mut across)?;
                shared += main.select_size(child.size());
                (*seat, *line) = (Seat::Taken(child), own);
            }
            length += shared;
        }

        let extent = match limit {
            Limit::At(most) if self.main_axis_size == MainAxisSize::Max => most,
            _ => length,
        };
        let size = room.clamp(main.make_size_with_cross(extent, across.extent()));

        // Children that need more than there is stand from the near edge and leave at the far one, wherever
        // the axis begins.
        let free = (main.select_size(size) - length).max(0.0);
        let from_far = self.begins_at_far_edge(main);
        let (mut at, between) = self.main_axis_alignment.share(free, count, from_far);
        let place = |(child, line): (Laid<'_>, L)| {
            let own = child.size();
            let left = cross.select_size(size) - cross.select_size(own);
            let along = Offset::new(at, self.across(left, across.baseline(), line.distance()));
            at += main.select_size(own) + self.spacing + between;
            child.place(match main {
                Axis::Horizontal => along,
                Axis::Vertical => Offset::new(along.dy, along.dx),
            });
        };
        let seats = seats.into_iter();
        let seats = seats.filter_map(|(seat, line)| match seat {
            Seat::Taken(child) => Some((child, line)),
            Seat::Waits(..) => None,
        });
        if from_far {
            seats.rev().for_each(place);
        } else {
            seats.for_each(place);
        }
        Ok(size)
    }
}

/// How far below its top the line of a child is, for a flex that has them all on one. A flex that has not
/// keeps `()`, which takes no room beside the child.
trait OwnLine: Copy + Default {
    fn of(child: &Laid<'_>, kind: TextBaseline) -> RenderResult<Self>;

    fn distance(self) -> Option<f64>;
}

impl OwnLine for () {
    fn of(_: &Laid<'_>, _: TextBaseline) -> RenderResult<Self> {
        Ok(())
    }

    fn distance(self) -> Option<f64> {
        None
    }
}

impl OwnLine for Option<f64> {
    fn of(child: &Laid<'_>, kind: TextBaseline) -> RenderResult<Self> {
        child.line(kind)
    }

    fn distance(self) -> Option<f64> {
        self
    }
}

/// One child on the way through a layout.
enum Seat<'p> {
    /// It takes a share of what the others leave, by its factor: it has its room once they are laid out.
    Waits(Option<Kid<'p, FlexParentData>>, i32, FlexFit),
    Taken(Laid<'p>),
}

// A child that waits is held in the place it is laid out into.
const _: () = assert!(size_of::<Seat<'_>>() == size_of::<Laid<'_>>());

impl Default for RenderFlex {
    fn default() -> Self {
        Self::row()
    }
}

impl Inspect for RenderFlex {
    fn kind(&self) -> &'static str {
        "RenderFlex"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("direction", &self.direction);
        out.field("main_axis_alignment", &self.main_axis_alignment);
        out.field("main_axis_size", &self.main_axis_size)
            .default(&MainAxisSize::Max);
        out.field("cross_axis_alignment", &self.cross_axis_alignment);
        if self.cross_axis_alignment == CrossAxisAlignment::Baseline {
            out.field("text_baseline", &self.text_baseline);
        }
        out.field("text_direction", &self.text_direction);
        out.field("spacing", &self.spacing)
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
    }
}

impl Render for RenderFlex {
    type Children = Many<BoxProtocol, FlexParentData>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .line(|flex, _| {
            if flex.is_horizontal() {
                Line::Highest
            } else {
                Line::Child
            }
        })
        // A negative spacing lays children over each other. The space an alignment adds is never
        // negative.
        .in_sequence(|flex| (flex.spacing >= 0.0).then(|| flex.direction.axis()))
        .holds_children();
}

impl BoxLayout for RenderFlex {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if self.is_on_line() {
            self.lay_out::<Option<f64>>(room, children)
        } else {
            self.lay_out::<()>(room, children)
        }
    }
}
