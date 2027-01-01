//! `RenderIntrinsicWidth`: a box as wide as its child has a use for.

use flui_foundation::geometry::{Axis, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, End, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

/// Rounds `input` up to the nearest multiple of `step` when `step` is `Some`.
/// Returns `input` unchanged when `step` is `None`.
#[inline]
fn apply_step(input: f64, step: Option<f64>) -> f64 {
    match step {
        None => input,
        Some(s) if s <= 0.0 || !s.is_finite() => input,
        Some(s) => {
            let intervals = input / s;
            // A finite input with an overflowing ratio has a quantum smaller
            // than its representable spacing; snapping cannot move it.
            if input.is_finite() && !intervals.is_finite() {
                input
            } else {
                intervals.ceil() * s
            }
        }
    }
}

/// A render object that makes its child as wide as its content has a use for, and no wider, in
/// place of all the room.
///
/// A step rounds the width up to a multiple of it, so that boxes beside each other share a few
/// widths. A step for the height also gives the child the height its content has a use for in the
/// width of the room, rounded up the same way.
///
/// Where the room leaves no choice of the width the child is not asked.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderIntrinsicWidth {
    #[affects(layout)]
    step_width: Option<f64>,
    #[affects(layout)]
    step_height: Option<f64>,
}

impl RenderIntrinsicWidth {
    /// A box whose width and height are multiples of the steps. `None`, as a step that is not
    /// positive or not finite, rounds nothing.
    #[must_use]
    pub const fn new(step_width: Option<f64>, step_height: Option<f64>) -> Self {
        Self {
            step_width,
            step_height,
        }
    }

    /// A box without steps.
    #[must_use]
    pub const fn unconstrained() -> Self {
        Self::new(None, None)
    }

    /// What the width is a multiple of.
    #[must_use]
    pub const fn step_width(&self) -> Option<f64> {
        self.step_width
    }

    /// What the height is a multiple of.
    #[must_use]
    pub const fn step_height(&self) -> Option<f64> {
        self.step_height
    }
}

impl Inspect for RenderIntrinsicWidth {
    fn kind(&self) -> &'static str {
        "RenderIntrinsicWidth"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("step_width", &self.step_width)
            .unit(Unit::LogicalPx);
        out.field("step_height", &self.step_height)
            .unit(Unit::LogicalPx);
    }
}

impl Render for RenderIntrinsicWidth {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderIntrinsicWidth {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let mut given = room;
        if !room.is_tight_along(Axis::Horizontal) {
            let content = child.ask(room.asking(Axis::Horizontal, End::Most))?;
            let width = apply_step(content.width, self.step_width);
            let width = room.clamp(Size::new(width, 0.0)).width;
            given = given.give(Axis::Horizontal, width..=width);
        }
        if self.step_height.is_some() && !room.is_tight_along(Axis::Vertical) {
            let end = room.asks(Axis::Vertical).unwrap_or(End::Most);
            let content = child.ask(room.asking(Axis::Vertical, end))?;
            let height = apply_step(content.height, self.step_height);
            let height = room.clamp(Size::new(0.0, height)).height;
            given = given.give(Axis::Vertical, height..=height);
        }
        let child = child.layout(given)?;
        let size = given.clamp(child.size());
        child.place(Offset::ZERO);
        Ok(size)
    }
}
