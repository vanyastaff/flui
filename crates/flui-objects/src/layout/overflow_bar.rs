//! [`RenderOverflowBar`] lays its children out in one row where the row fits its width, and in one
//! column where it does not.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Offset, PRECISION_ERROR_TOLERANCE, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, End, Hooks, KidsOf, Laid, LayoutContext, Limit, Line, Many, Render, RenderConfig,
    Room,
};
use flui_rendering::protocol::BoxProtocol;
use smallvec::SmallVec;

use super::flex::MainAxisAlignment;
use super::gap::gap;
use crate::VerticalDirection;

/// Where a child of an overflow bar's column sits across the bar's width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum OverflowBarAlignment {
    /// At the reading direction's leading edge: the left in a left-to-right bar.
    #[default]
    Start,
    /// At the reading direction's trailing edge: the right in a left-to-right bar.
    End,
    /// Centred across the width.
    Center,
}

/// The children of a dialog's bar that are laid out without an allocation.
const INLINE: usize = 8;

/// Lays its children out in a row where the row fits the width it may take, and in a column of the
/// same children where it does not.
///
/// Each child is laid out once, no larger than the bar may be. A row is as long as its children and
/// the spacing between them, and each stands in the middle of the tallest. A column is as wide as
/// the bar may be. A row past the width by no more than a rounding error still is one.
///
/// The bar has the highest line of text of its children. It does not clip: a column taller than the
/// height it may take goes on below the bar, and is hit inside the bar alone.
///
/// ```
/// use flui_foundation::geometry::Size;
/// use flui_objects::{RenderColoredBox, RenderOverflowBar};
/// use flui_rendering::constraints::BoxConstraints;
/// use flui_rendering::layout::Mounted;
/// use flui_rendering::testing::{Probe, RenderTester, box_node};
///
/// let size_in = |width| {
///     let bar = RenderOverflowBar::new().with_spacing(10.0).with_overflow_spacing(5.0);
///     let run = RenderTester::mount(
///         box_node(Mounted::new(bar))
///             .child(box_node(RenderColoredBox::red(40.0, 20.0)))
///             .child(box_node(RenderColoredBox::blue(30.0, 20.0))),
///     )
///     .with_constraints(BoxConstraints::new(0.0, width, 0.0, 200.0))
///     .run_frame();
///     run.box_geometry(run.root())
/// };
/// assert_eq!(size_in(100.0), Size::new(80.0, 20.0));
/// assert_eq!(size_in(60.0), Size::new(60.0, 45.0));
/// ```
#[derive(Debug, Clone, Copy, RenderConfig)]
pub struct RenderOverflowBar {
    #[affects(layout)]
    spacing: f64,
    #[affects(layout)]
    alignment: Option<MainAxisAlignment>,
    #[affects(layout)]
    overflow_spacing: f64,
    #[affects(layout)]
    overflow_alignment: OverflowBarAlignment,
    #[affects(layout)]
    overflow_direction: VerticalDirection,
    /// Says at which side the row begins, and which edge of the column is the leading one.
    #[affects(layout)]
    text_direction: TextDirection,
}

impl RenderOverflowBar {
    /// A bar without spacing, its row as long as the children and its column begun at the top, with
    /// the children at the leading edge.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            spacing: 0.0,
            alignment: None,
            overflow_spacing: 0.0,
            overflow_alignment: OverflowBarAlignment::Start,
            overflow_direction: VerticalDirection::Down,
            text_direction: TextDirection::Ltr,
        }
    }

    /// The same bar, with `spacing` between two children of the row. One that is negative or not
    /// finite is none.
    #[must_use]
    pub fn with_spacing(mut self, spacing: f64) -> Self {
        self.spacing = gap(spacing);
        self
    }

    /// The same bar, its row as wide as the bar may be, where that has an end, with the children put
    /// in it by `alignment`. With `None` the row is as wide as its children.
    #[must_use]
    pub const fn with_alignment(mut self, alignment: Option<MainAxisAlignment>) -> Self {
        self.alignment = alignment;
        self
    }

    /// The same bar, with `spacing` between two children of the column. One that is negative or not
    /// finite is none.
    #[must_use]
    pub fn with_overflow_spacing(mut self, spacing: f64) -> Self {
        self.overflow_spacing = gap(spacing);
        self
    }

    /// The same bar, with each child of the column put across it by `alignment`.
    #[must_use]
    pub const fn with_overflow_alignment(mut self, alignment: OverflowBarAlignment) -> Self {
        self.overflow_alignment = alignment;
        self
    }

    /// The same bar, with the column begun at the edge `direction` starts from.
    #[must_use]
    pub const fn with_overflow_direction(mut self, direction: VerticalDirection) -> Self {
        self.overflow_direction = direction;
        self
    }

    /// The same bar in text of `text_direction`.
    #[must_use]
    pub const fn with_text_direction(mut self, text_direction: TextDirection) -> Self {
        self.text_direction = text_direction;
        self
    }

    /// Puts `children` in a row `length` long and `depth` deep, in a bar `width` wide.
    fn place_row(&self, children: Seats<'_>, length: f64, depth: f64, width: f64) {
        let from_far = self.text_direction.is_rtl();
        // A row can be longer than the bar by the tolerance.
        let free = (width - length).max(0.0);
        let (mut along, between) =
            self.alignment
                .unwrap_or_default()
                .share(free, children.len(), from_far);
        let place = |child: Laid<'_>| {
            let own = child.size();
            child.place(Offset::new(along, (depth - own.height) / 2.0));
            along += own.width + self.spacing + between;
        };
        if from_far {
            children.into_iter().rev().for_each(place);
        } else {
            children.into_iter().for_each(place);
        }
    }

    /// Puts `children` in a column in a bar `width` wide.
    fn place_column(&self, children: Seats<'_>, width: f64) {
        let is_rtl = self.text_direction.is_rtl();
        let mut down = 0.0;
        let place = |child: Laid<'_>| {
            let own = child.size();
            let left = width - own.width;
            let across = match self.overflow_alignment {
                OverflowBarAlignment::Center => left / 2.0,
                OverflowBarAlignment::Start if is_rtl => left,
                OverflowBarAlignment::End if !is_rtl => left,
                OverflowBarAlignment::Start | OverflowBarAlignment::End => 0.0,
            };
            child.place(Offset::new(across, down));
            down += own.height + self.overflow_spacing;
        };
        match self.overflow_direction {
            VerticalDirection::Down => children.into_iter().for_each(place),
            VerticalDirection::Up => children.into_iter().rev().for_each(place),
        }
    }
}

/// The children laid out, by slot.
type Seats<'p> = SmallVec<[Laid<'p>; INLINE]>;

impl Default for RenderOverflowBar {
    fn default() -> Self {
        Self::new()
    }
}

impl Inspect for RenderOverflowBar {
    fn kind(&self) -> &'static str {
        "RenderOverflowBar"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("spacing", &self.spacing)
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("alignment", &self.alignment);
        out.field("overflow_spacing", &self.overflow_spacing)
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
        out.field("overflow_alignment", &self.overflow_alignment)
            .default(&OverflowBarAlignment::Start);
        out.field("overflow_direction", &self.overflow_direction)
            .default(&VerticalDirection::Down);
        out.field("text_direction", &self.text_direction);
    }
}

impl Render for RenderOverflowBar {
    type Children = Many<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .line(|_, _| Line::Highest)
        .holds_children();
}

impl BoxLayout for RenderOverflowBar {
    fn layout(
        &self,
        room: Room,
        children: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let own_room = room.loosen();
        let mut seats: Seats<'_> = SmallVec::with_capacity(children.len());
        let (mut widths, mut heights) = (0.0, 0.0);
        let (mut widest, mut tallest) = (0.0_f64, 0.0_f64);
        for child in children {
            let child = child.layout(own_room)?;
            let own = child.size();
            widths += own.width;
            heights += own.height;
            widest = widest.max(own.width);
            tallest = tallest.max(own.height);
            seats.push(child);
        }
        let between = seats.len().saturating_sub(1) as f64;
        let row = widths + self.spacing * between;
        let column = heights + self.overflow_spacing * between;

        let limit = room.limit(Axis::Horizontal);
        // How wide the column is, where the children stand in one. The content is narrowest so, and
        // widest in a row.
        let column_width = match limit {
            Limit::At(most) if row - most > PRECISION_ERROR_TOLERANCE => Some(most),
            Limit::Content(End::Least) => Some(widest),
            Limit::At(_) | Limit::Open | Limit::Content(End::Most) => None,
        };
        if let Some(width) = column_width {
            let size = room.clamp(Size::new(width, column));
            self.place_column(seats, size.width);
            Ok(size)
        } else {
            let width = match limit {
                Limit::At(most) if self.alignment.is_some() => most,
                _ => row,
            };
            let size = room.clamp(Size::new(width, tallest));
            self.place_row(seats, row, tallest, size.width);
            Ok(size)
        }
    }
}
