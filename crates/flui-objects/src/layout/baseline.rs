//! `RenderBaseline`: one child, moved so that its line of text lies at a given height.

use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Hooks, KidsOf, LayoutContext, Line, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::traits::TextBaseline;

use super::shifted_box::saturate;

/// A render object that places its child so that the child's line of text, or its bottom edge
/// where it has none, lies [`baseline_offset`](Self::baseline_offset) below the top of the box.
///
/// It is as wide as the child and ends where the child does, as far as its bounds allow. The
/// child keeps its own size: a tight room does not stretch it.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderBaseline {
    #[affects(layout)]
    baseline: TextBaseline,
    #[affects(layout)]
    baseline_offset: f64,
}

impl RenderBaseline {
    /// A box that holds the line of the kind `baseline` at `baseline_offset` below its top.
    #[must_use]
    pub const fn new(baseline: TextBaseline, baseline_offset: f64) -> Self {
        Self {
            baseline,
            baseline_offset,
        }
    }

    /// The kind of line the box places.
    #[must_use]
    pub const fn baseline(&self) -> TextBaseline {
        self.baseline
    }

    /// The distance from the top of the box to the line.
    #[must_use]
    pub const fn baseline_offset(&self) -> f64 {
        self.baseline_offset
    }
}

impl Inspect for RenderBaseline {
    fn kind(&self) -> &'static str {
        "RenderBaseline"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("baseline", &self.baseline);
        out.field("baseline_offset", &self.baseline_offset)
            .unit(Unit::LogicalPx);
    }
}

impl Render for RenderBaseline {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|held, kind| {
        if kind == held.baseline {
            Line::At(held.baseline_offset)
        } else {
            Line::Child
        }
    });
}

impl BoxLayout for RenderBaseline {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let child = child.layout(room.loosen())?;
        let size = child.size();
        let line = child.line(self.baseline)?.unwrap_or(size.height);
        let top = saturate(self.baseline_offset - line);
        child.place(Offset::new(0.0, top));
        Ok(room.clamp(Size::new(size.width, top + size.height)))
    }
}
