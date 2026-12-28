//! [`RenderShimmerMask`]: sweeps a band of light over arbitrary content.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::Single;
use flui_foundation::geometry::Offset;
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_painting::paint::BlendMode;
use flui_painting::styling::Color;
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through, Tracked};

use crate::shimmer::ShimmerSweep;

/// Tints its child with the band an animation of a [`ShimmerSweep`] holds, across the child's
/// own bounds.
///
/// The band is a gradient from transparent through the highlight and back, composited
/// [`SrcAtop`](BlendMode::SrcAtop) over the child: it tints only what the child painted, and
/// leaves its transparent pixels and its shape alone. Without a sweep, or with one at either end,
/// the child paints under no mask. A tick repaints and lays nothing out.
#[derive(Debug, RenderConfig)]
pub struct RenderShimmerMask {
    #[affects(paint)]
    sweep: Tracked<Option<ShimmerSweep>>,
}

impl RenderShimmerMask {
    /// Follows `sweep`; at `None` the child is left as painted.
    #[must_use]
    pub fn new(sweep: Rc<dyn Animation<Option<ShimmerSweep>>>) -> Self {
        Self {
            sweep: Tracked::new(sweep),
        }
    }

    /// The last sweep read off the animation.
    #[must_use]
    pub const fn sweep(&self) -> Option<ShimmerSweep> {
        *self.sweep.value()
    }
}

impl Inspect for RenderShimmerMask {
    fn kind(&self) -> &'static str {
        "RenderShimmerMask"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("progress", &self.sweep().map(|sweep| sweep.progress))
            .unit(Unit::Fraction);
    }
}

impl Render for RenderShimmerMask {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
        let shader = shown
            .node
            .sweep()
            .filter(|sweep| sweep.progress > 0.0 && sweep.progress < 1.0)
            .and_then(|sweep| {
                sweep
                    .band
                    .gradient(sweep.progress, Offset::ZERO, shown.size, Color::TRANSPARENT)
            });
        match shader {
            Some(shader) if ctx.child_count() > 0 => ctx.with_shader_mask(
                shader,
                BlendMode::SrcAtop,
                PaintContext::<Single>::paint_child,
            ),
            _ => ctx.paint_child(),
        }
    });
}
