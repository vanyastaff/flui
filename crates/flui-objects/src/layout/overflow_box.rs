//! Boxes whose child may be larger or smaller than they are:
//! [`RenderConstrainedOverflowBox`] gives its child bounds of its own, and
//! [`RenderSizedOverflowBox`] takes a size of its own.

use flui_foundation::geometry::{Axis, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::Alignment;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, KidsOf, LayoutContext, Limit, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;

/// How a [`RenderConstrainedOverflowBox`] takes its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Inspect)]
#[non_exhaustive]
pub enum OverflowBoxFit {
    /// All the room, whatever the child takes. Along an axis without an end, the child's size.
    #[default]
    Max,
    /// The child's size, as far as the room of the box allows.
    DeferToChild,
}

/// A render object that gives its child bounds of its own in place of those it is laid out in, so
/// that the child may leave the box. The child is placed by an [`Alignment`], cut by nothing, and
/// hit inside the box alone.
///
/// Each bound that is set stands in place of the one the box has. One that is negative or not a
/// number counts as 0, and where the two cross, the one that is set moves the other: a lone
/// maximum lowers the minimum, and any minimum raises the maximum.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderConstrainedOverflowBox {
    #[affects(layout)]
    alignment: Alignment,
    #[affects(layout)]
    width: OwnBounds,
    #[affects(layout)]
    height: OwnBounds,
    #[affects(layout)]
    fit: OverflowBoxFit,
}

/// The bounds a box sets along an axis: a least and a most.
#[derive(Debug, Clone, Copy, PartialEq)]
struct OwnBounds {
    least: Option<f64>,
    most: Option<f64>,
}

impl OwnBounds {
    /// The room of the child along `axis` in the `room` of the box.
    fn replace(self, room: Room, axis: Axis) -> Room {
        if self.least.is_none() && self.most.is_none() {
            return room;
        }
        let most = match (self.most, room.limit(axis)) {
            (Some(most), _) => most.max(0.0),
            (None, Limit::At(most)) => most,
            (None, Limit::Open | Limit::Content(_)) => f64::INFINITY,
        };
        let least = match self.least {
            Some(least) => least.max(0.0),
            None => room.least(axis).min(most),
        };
        let own = least..=most.max(least);
        if room.asks(axis).is_some() {
            room.within(axis, own)
        } else {
            room.give(axis, own)
        }
    }
}

impl RenderConstrainedOverflowBox {
    /// A box with the bounds given for its child: `None` leaves the one the box has.
    #[must_use]
    pub const fn new(
        alignment: Alignment,
        min_width: Option<f64>,
        max_width: Option<f64>,
        min_height: Option<f64>,
        max_height: Option<f64>,
        fit: OverflowBoxFit,
    ) -> Self {
        Self {
            alignment,
            width: OwnBounds {
                least: min_width,
                most: max_width,
            },
            height: OwnBounds {
                least: min_height,
                most: max_height,
            },
            fit,
        }
    }

    /// A box that fills its room and centres a child with the bounds of the box.
    #[must_use]
    pub const fn centered() -> Self {
        Self::new(
            Alignment::CENTER,
            None,
            None,
            None,
            None,
            OverflowBoxFit::Max,
        )
    }
}

impl Inspect for RenderConstrainedOverflowBox {
    fn kind(&self) -> &'static str {
        "RenderConstrainedOverflowBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        // A bound of infinity lets the child grow without end, and no bound leaves that of the
        // box: the two differ, so both are described as they are.
        let unit = Unit::LogicalPx;
        out.field("min_width", &self.width.least).unit(unit);
        out.field("max_width", &self.width.most).unit(unit);
        out.field("min_height", &self.height.least).unit(unit);
        out.field("max_height", &self.height.most).unit(unit);
        out.field("fit", &self.fit);
    }
}

impl Render for RenderConstrainedOverflowBox {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderConstrainedOverflowBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let inside = self.width.replace(room, Axis::Horizontal);
        let inside = self.height.replace(inside, Axis::Vertical);
        let is_bounded = [Axis::Horizontal, Axis::Vertical]
            .into_iter()
            .all(|axis| matches!(room.limit(axis), Limit::At(_)));
        let Some(child) = child else {
            return Ok(match self.fit {
                OverflowBoxFit::Max => room.fill(Size::ZERO),
                OverflowBoxFit::DeferToChild => room.clamp(Size::ZERO),
            });
        };
        if self.fit == OverflowBoxFit::Max && is_bounded {
            let size = room.fill(Size::ZERO);
            child.overlay(inside, |own| aligned_offset(self.alignment, size, own))?;
            return Ok(size);
        }
        let child = child.layout(inside)?;
        let own = child.size();
        // Asked about its content, the child does not know of the bounds it would be laid out in.
        let taken = if room.is_content() {
            inside.clamp(own)
        } else {
            own
        };
        let size = match self.fit {
            OverflowBoxFit::Max => room.fill(taken),
            OverflowBoxFit::DeferToChild => room.clamp(taken),
        };
        child.place(aligned_offset(self.alignment, size, own));
        Ok(size)
    }
}

/// A render object of a size of its own, as far as its room allows, whose child is laid out in
/// the room of the box and may leave it. The child is placed by an [`Alignment`], cut by nothing,
/// and hit inside the box alone.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderSizedOverflowBox {
    #[affects(layout)]
    alignment: Alignment,
    #[affects(layout)]
    requested_size: Size,
}

impl RenderSizedOverflowBox {
    /// A box of `requested_size`.
    #[must_use]
    pub const fn new(alignment: Alignment, requested_size: Size) -> Self {
        Self {
            alignment,
            requested_size,
        }
    }

    /// A box of `width` and `height` with its child at the centre.
    #[must_use]
    pub const fn centered(width: f64, height: f64) -> Self {
        Self::new(Alignment::CENTER, Size::new(width, height))
    }

    /// The size the box takes where its room allows it.
    #[must_use]
    pub const fn requested_size(&self) -> Size {
        self.requested_size
    }
}

impl Inspect for RenderSizedOverflowBox {
    fn kind(&self) -> &'static str {
        "RenderSizedOverflowBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("requested_width", &self.requested_size.width)
            .unit(Unit::LogicalPx);
        out.field("requested_height", &self.requested_size.height)
            .unit(Unit::LogicalPx);
    }
}

impl Render for RenderSizedOverflowBox {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderSizedOverflowBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let size = room.clamp(self.requested_size);
        if let Some(child) = child {
            child.overlay(room, |own| aligned_offset(self.alignment, size, own))?;
        }
        Ok(size)
    }
}
