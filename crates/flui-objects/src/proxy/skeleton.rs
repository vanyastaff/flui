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
//! The node subscribes to its phase in `attach`; a tick marks paint only.
//! Paint reads the cached phase, never the animation. Where the sweep is stated as a motion track
//! (ADR-0439 §2) the node paints once: the gradient over all the way it goes, moved by the track
//! inside the box that stands still, the same colours a paint a tick would give. Without a band, or
//! without an anchor above it, the skeleton paints its flat base colour.

use flui_animation::ProxyAnimation;
use flui_foundation::Leaf;
use flui_foundation::geometry::{Point, RRect, Rect, Size};
use flui_layer::{MotionTrack, RepeatTrack, TransformTrack};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{BoxDryLayoutContext, BoxLayoutContext, PaintContext},
    delegates::InkMotion,
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderBox,
};

use crate::animation_sample::AnimationSample;
use crate::shimmer::ShimmerBand;

/// A placeholder box in a flat base colour, highlighted by the shimmer band
/// of its nearest paint anchor.
///
/// It fills the space its constraints allow: the full width times
/// [`width_factor`](Self::width_factor) when the width is bounded and the
/// full height when the height is bounded, the minimum on an unbounded axis.
/// Corners round by [`corner_radius`](Self::corner_radius), clamped to half
/// the shorter side, so an infinite radius draws a circle in a square box
/// and a stadium otherwise.
#[derive(Debug)]
pub struct RenderSkeleton {
    base: Color,
    corner_radius: f64,
    width_factor: f64,
    band: Option<ShimmerBand>,
    phase: AnimationSample<f64>,
    sweep: Option<RepeatTrack>,
}

impl RenderSkeleton {
    /// A placeholder in `base`, swept by `band` (if any) at `phase`, which
    /// runs `0..1` once per sweep.
    #[must_use]
    pub fn new(base: Color, band: Option<ShimmerBand>, phase: ProxyAnimation<f64>) -> Self {
        Self {
            base,
            corner_radius: 0.0,
            width_factor: 1.0,
            band,
            phase: AnimationSample::new(phase, 0.0, |value| value.is_finite()),
            sweep: None,
        }
    }

    /// The flat colour, and the band's colour outside the highlight.
    #[must_use]
    pub fn base(&self) -> Color {
        self.base
    }

    /// Sets the base colour.
    pub fn set_base(&mut self, base: Color) -> RenderUpdateImpact {
        if self.base == base {
            return RenderUpdateImpact::NONE;
        }
        self.base = base;
        RenderUpdateImpact::PAINT
    }

    /// The radius the corners round by before clamping.
    #[must_use]
    pub fn corner_radius(&self) -> f64 {
        self.corner_radius
    }

    /// Sets the corner radius; a negative or NaN radius draws square corners.
    pub fn set_corner_radius(&mut self, radius: f64) -> RenderUpdateImpact {
        if self.corner_radius.to_bits() == radius.to_bits() {
            return RenderUpdateImpact::NONE;
        }
        self.corner_radius = radius;
        RenderUpdateImpact::PAINT
    }

    /// The share of a bounded width the placeholder takes.
    #[must_use]
    pub fn width_factor(&self) -> f64 {
        self.width_factor
    }

    /// Sets the share of a bounded width the placeholder takes, clamped to
    /// `0..=1`; a NaN factor takes the full width.
    pub fn set_width_factor(&mut self, factor: f64) -> RenderUpdateImpact {
        let factor = if factor.is_nan() {
            1.0
        } else {
            factor.clamp(0.0, 1.0)
        };
        if self.width_factor.to_bits() == factor.to_bits() {
            return RenderUpdateImpact::NONE;
        }
        self.width_factor = factor;
        RenderUpdateImpact::LAYOUT
    }

    /// The band sweeping the placeholder, if any.
    #[must_use]
    pub fn band(&self) -> Option<ShimmerBand> {
        self.band
    }

    /// Sets the band; `None` paints the flat base colour.
    pub fn set_band(&mut self, band: Option<ShimmerBand>) -> RenderUpdateImpact {
        if self.band == band {
            return RenderUpdateImpact::NONE;
        }
        self.band = band;
        RenderUpdateImpact::PAINT
    }

    /// The motion the raster side sweeps the band by, if it does.
    #[must_use]
    pub fn sweep(&self) -> Option<RepeatTrack> {
        self.sweep
    }

    /// Has the raster side sweep the band by `sweep`, which goes from `0` to `1` once a round, in
    /// place of the phase; `None` sweeps it by the phase.
    pub fn set_sweep(&mut self, sweep: Option<RepeatTrack>) -> RenderUpdateImpact {
        if self.sweep == sweep {
            return RenderUpdateImpact::NONE;
        }
        self.sweep = sweep;
        RenderUpdateImpact::PAINT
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

    /// The last sampled phase.
    #[must_use]
    pub fn phase(&self) -> f64 {
        self.phase.get()
    }

    fn radius(&self, size: Size) -> f64 {
        let half_side = size.width.min(size.height) / 2.0;
        if self.corner_radius > 0.0 {
            self.corner_radius.min(half_side)
        } else {
            0.0
        }
    }

    fn layout_size(&self, constraints: BoxConstraints) -> Size {
        let width = if constraints.max_width.is_finite() {
            constraints.max_width * self.width_factor
        } else {
            constraints.min_width
        };
        let height = if constraints.max_height.is_finite() {
            constraints.max_height
        } else {
            constraints.min_height
        };
        constraints.constrain(Size::new(width, height))
    }
}

impl flui_foundation::inspect::Inspect for RenderSkeleton {
    fn kind(&self) -> &'static str {
        "RenderSkeleton"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("base", &self.base);
        out.field("corner_radius", &self.corner_radius)
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        out.field("width_factor", &self.width_factor)
            .unit(flui_foundation::inspect::Unit::Fraction);
        out.field("band", &self.band.is_some()).default(&false);
        out.field("tracked", &self.sweep.is_some()).default(&false);
    }
}

impl RenderBox for RenderSkeleton {
    type Arity = Leaf;
    type ParentData = BoxParentData;

    /// The default `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.layout_size(*ctx.constraints()))
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        _ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        Ok(self.layout_size(constraints))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        let size = ctx.size();
        let rect = Rect::from_origin_size(Point::ZERO, size);
        let shape = RRect::from_rect_circular(rect, self.radius(size));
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

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.phase.attach(&handle, RenderUpdateImpact::PAINT);
    }

    fn detach(&mut self) {
        self.phase.detach();
    }
}
