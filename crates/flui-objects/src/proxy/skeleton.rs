//! `RenderSkeleton` — a loading placeholder that paints its own share of a
//! shimmer band.
//!
//! # One band across many placeholders
//!
//! Each skeleton draws a [`LinearGradient`](flui_painting::paint::Shader::LinearGradient)
//! laid out across its nearest paint anchor (the shimmer), not across
//! itself: the gradient's points are the band's position in the anchor
//! translated by the skeleton's offset from it (`PaintContext::paint_anchor`).
//! Skeletons at different places therefore cut different windows out of one
//! band and read as a single sweep, without an offscreen group around them.
//!
//! # Dirty-marking rule
//!
//! A tick of the phase marks the paint alone.
//! Where the sweep is stated as a motion track
//! (ADR-0439 §2) the node paints once: the gradient over all the way it goes, moved by the track
//! inside the box that stands still, the same colours a paint a tick would give. Without a band, or
//! without an anchor above it, the skeleton paints its flat base colour.

use std::rc::Rc;

use flui_animation::Animation;
use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, RRect, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{MotionTrack, RepeatTrack, TransformTrack};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::RenderResult;
use flui_rendering::context::PaintContext;
use flui_rendering::delegates::InkMotion;
use flui_rendering::layout::{
    BoxLayout, Hooks, LayoutContext, Render, RenderConfig, Room, Tracked,
};

use crate::shimmer::ShimmerBand;

/// A placeholder box in a flat base colour, highlighted by the shimmer band
/// of its nearest paint anchor.
///
/// It fills the space its constraints allow: its share of the width
/// ([`with_width_factor`](Self::with_width_factor)) when that is bounded and the
/// full height when the height is bounded, the minimum on an unbounded axis.
#[derive(Debug, RenderConfig)]
pub struct RenderSkeleton {
    #[affects(paint)]
    base: Color,
    #[affects(paint)]
    band: Option<ShimmerBand>,
    /// At least 0; infinite for a stadium.
    #[affects(paint)]
    corner_radius: f64,
    /// Within `0..=1`.
    #[affects(layout)]
    width_factor: f64,
    #[affects(paint)]
    phase: Tracked<f64>,
    #[affects(paint)]
    sweep: Option<RepeatTrack>,
}

impl RenderSkeleton {
    /// A placeholder in `base`, swept by `band` (if any) at `phase`, which
    /// runs `0..1` once per sweep.
    #[must_use]
    pub fn new(base: Color, band: Option<ShimmerBand>, phase: Rc<dyn Animation<f64>>) -> Self {
        Self {
            base,
            band,
            corner_radius: 0.0,
            width_factor: 1.0,
            phase: Tracked::new(phase),
            sweep: None,
        }
    }

    /// Rounds the corners by `radius`, or by half the shorter side where that is less, so an
    /// infinite radius draws a circle in a square box and a stadium otherwise. A negative or NaN
    /// radius draws square corners.
    #[must_use]
    pub const fn with_corner_radius(mut self, radius: f64) -> Self {
        self.corner_radius = if radius > 0.0 { radius } else { 0.0 };
        self
    }

    /// Takes the share `factor` of a bounded width, brought into `0..=1`; a NaN takes all of it.
    #[must_use]
    pub const fn with_width_factor(mut self, factor: f64) -> Self {
        self.width_factor = if factor.is_nan() {
            1.0
        } else {
            factor.clamp(0.0, 1.0)
        };
        self
    }

    /// Has the raster side sweep the band by `sweep`, which goes from `0` to `1` once a round, in
    /// place of the phase; `None` sweeps it by the phase.
    #[must_use]
    pub const fn with_sweep(mut self, sweep: Option<RepeatTrack>) -> Self {
        self.sweep = sweep;
        self
    }

    /// The last phase read off the animation.
    #[must_use]
    pub const fn phase(&self) -> f64 {
        *self.phase.value()
    }

    /// The motion of the band over a placeholder of `shape` whose anchor is of `extent`, and the
    /// box that covers the shape all the way.
    fn swept(&self, band: ShimmerBand, extent: Size, shape: RRect) -> Option<(InkMotion, Rect)> {
        let sweep = MotionTrack::from(self.sweep?);
        let travel = band.travel(extent);
        // A track that never rests reads no rest distance.
        let along = |way: f64| sweep.try_scaled(way, 1.0).ok();
        let moves = TransformTrack::translation(along(travel.dx)?, along(travel.dy)?);
        let motion = InkMotion::new().transformed(moves).clipped(shape);
        let start = shape.rect.translate_offset(-travel);
        Some((motion, shape.rect.union(&start)))
    }

    fn paint(&self, size: Size, ctx: &mut PaintContext<'_, Leaf>) {
        let rect = Rect::from_origin_size(Point::ZERO, size);
        let radius = self.corner_radius.min(size.width.min(size.height) / 2.0);
        let shape = RRect::from_rect_circular(rect, radius);
        let mut paint = Paint::fill(self.base);
        if let Some(band) = self.band
            && let Some(anchor) = ctx.paint_anchor()
        {
            let swept = self.swept(band, anchor.size, shape);
            let phase = if swept.is_some() { 0.0 } else { self.phase() };
            if let Some(shader) = band.gradient(phase, -anchor.offset, anchor.size, self.base) {
                // The band's own colours carry the base's alpha; the paint's
                // alpha would scale them again.
                paint = Paint::fill(Color::WHITE).with_shader(shader);
                if let Some((motion, whole)) = swept {
                    ctx.draw_in_motion(&motion, |canvas| canvas.draw_rect(whole, &paint));
                    return;
                }
            }
        }
        ctx.canvas().draw_rrect(shape, &paint);
    }
}

impl Inspect for RenderSkeleton {
    fn kind(&self) -> &'static str {
        "RenderSkeleton"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("base", &self.base);
        out.field("corner_radius", &self.corner_radius)
            .unit(Unit::LogicalPx);
        out.field("width_factor", &self.width_factor)
            .unit(Unit::Fraction);
        out.field("band", &self.band.is_some()).default(&false);
        out.field("tracked", &self.sweep.is_some()).default(&false);
    }
}

impl Render for RenderSkeleton {
    type Children = ();

    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.paint(|shown, ctx| shown.node.paint(shown.size, ctx));
}

impl BoxLayout for RenderSkeleton {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        let most = room.fill(Size::ZERO);
        Ok(Size::new(most.width * self.width_factor, most.height))
    }
}
