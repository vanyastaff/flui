//! `RenderRotatedBox`: one child, turned by a whole number of quarter turns.

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::layout::{
    BoxLayout, Hooks, Kept, KidsOf, LaidOutNode, LayoutContext, Line, One, Presented, Render,
    RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::{RenderResult, RenderUpdateImpact};

/// A render object that turns its child by a whole number of quarter turns, in layout too: the
/// box is as large as the turned child, and an odd turn exchanges the width and the height.
///
/// An even turn keeps the child's line of text where it was, so the box aligns with a row of text
/// as its child would. Under an odd turn the line stands upright and the box has none.
///
/// Without a child it takes the least room, whatever the turn.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderRotatedBox {
    /// Clockwise; reduced to the turn within a full one where it is used.
    #[affects(by = turn_change)]
    quarter_turns: i32,
}

/// What a change of the turn moves: nothing for the same turn some full ones apart, the layout
/// where the axes are exchanged, and else the matrix alone. A half turn is a layer, and none is
/// not; both odd turns are layers.
fn turn_change(shown: &i32, next: &i32) -> RenderUpdateImpact {
    if shown.rem_euclid(4) == next.rem_euclid(4) {
        RenderUpdateImpact::NONE
    } else if is_odd(*shown) != is_odd(*next) {
        RenderUpdateImpact::LAYOUT
    } else if is_odd(*next) {
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    } else {
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

const fn is_odd(quarter_turns: i32) -> bool {
    quarter_turns % 2 != 0
}

impl RenderRotatedBox {
    /// A box that turns its child by `quarter_turns` times 90°: clockwise, or against the clock for
    /// a negative number.
    #[must_use]
    pub const fn new(quarter_turns: i32) -> Self {
        Self { quarter_turns }
    }

    /// The number of quarter turns, as it was given.
    #[must_use]
    pub const fn quarter_turns(&self) -> i32 {
        self.quarter_turns
    }

    /// `size` with its sides exchanged by an odd turn: the size of the box for that of the child,
    /// and the other way round.
    const fn turned(&self, size: Size) -> Size {
        if is_odd(self.quarter_turns) {
            Size::new(size.height, size.width)
        } else {
            size
        }
    }
}

/// The turn about the centre of the child, which is brought to the centre of the box; nothing to
/// turn without a child.
fn turned_about_centre(laid_out_node: &LaidOutNode<'_, RenderRotatedBox>) -> Option<Presented> {
    let size = laid_out_node.size;
    let child = laid_out_node.child_rect()?.size();
    Some(Presented::through(
        Matrix4::translation(size.width / 2.0, size.height / 2.0, 0.0)
            * Matrix4::quarter_turns(laid_out_node.node.quarter_turns)
            * Matrix4::translation(-child.width / 2.0, -child.height / 2.0, 0.0),
    ))
}

impl Inspect for RenderRotatedBox {
    fn kind(&self) -> &'static str {
        "RenderRotatedBox"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("quarter_turns", &self.quarter_turns);
    }
}

impl Render for RenderRotatedBox {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .line(|turn, _| {
            if is_odd(turn.quarter_turns) {
                Line::None
            } else {
                Line::Child
            }
        })
        .present(turned_about_centre);
}

impl BoxLayout for RenderRotatedBox {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let Some(child) = child else {
            return Ok(room.clamp(Size::ZERO));
        };
        let inside = if is_odd(self.quarter_turns) {
            room.flipped()
        } else {
            room
        };
        let child = child.layout(inside)?;
        let size = self.turned(child.size());
        child.place(Offset::ZERO);
        Ok(size)
    }
}
