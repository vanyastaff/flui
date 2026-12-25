//! [`RenderAnimatedBackdropBlur`]: blurs what is behind its child as strongly as an animation says.

use flui_animation::ProxyAnimation;
use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit};
use flui_layer::{BackdropGroupKey, BlurTrack, MotionTrack, TrackTime};
use flui_painting::paint::{BlendMode, TileMode};
use flui_rendering::{
    RenderUpdateImpact,
    context::{BoxHitTestContext, BoxLayoutContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderBox,
};

use super::blur_motion::BlurMotion;

/// A render object that blurs what is already painted behind its child, inside its own box: glass
/// that frosts and clears. The standard deviation is the value of an animation, in this node's
/// units along both axes.
///
/// Each new value paints the enclosing boundary again. The whole motion can be stated at once with
/// [`set_track`](Self::set_track) (ADR-0439 §2): the raster side then draws it with no frame from
/// this tree, and the boundary is painted as the motion starts and as it settles.
///
/// Past the edges of the surface behind it the blur reads that surface mirrored, so glass at the edge
/// of a window is as opaque as elsewhere. A deviation that is not finite is not taken. At zero or
/// under it the child is painted alone and no backdrop is read, but for a pane of a group: the first
/// of a group reads the backdrop for all, and its leaving would change what the others show. Layout and hit testing are the child's. With no child it paints
/// nothing. Another filter, or one that does not move, is
/// [`RenderBackdropFilter`](super::RenderBackdropFilter)'s.
#[derive(Debug)]
pub struct RenderAnimatedBackdropBlur {
    motion: BlurMotion,
    group: Option<BackdropGroupKey>,
}

impl RenderAnimatedBackdropBlur {
    /// Blurs by the value of `sigma`; one that is not finite at the start is zero.
    #[must_use]
    pub fn new(sigma: ProxyAnimation<f64>) -> Self {
        Self {
            motion: BlurMotion::new(sigma, TileMode::Mirror),
            group: None,
        }
    }

    /// Samples the backdrop shared by `group`, or its own with `None`, the default (ADR-0230).
    pub fn set_group(&mut self, group: Option<BackdropGroupKey>) -> RenderUpdateImpact {
        if self.group == group {
            return RenderUpdateImpact::NONE;
        }
        self.group = group;
        RenderUpdateImpact::PAINT
    }

    /// The standard deviation the animation states, where a drawn track rests.
    #[must_use]
    pub fn sigma(&self) -> f64 {
        self.motion.sigma()
    }

    /// States the whole motion of the standard deviation, or takes it back with `None`, as
    /// [`RenderAnimatedBlur::set_track`](super::RenderAnimatedBlur::set_track).
    pub fn set_track(&mut self, track: Option<MotionTrack>) -> RenderUpdateImpact {
        if self.motion.set_track(track) {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::NONE
        }
    }

    /// The track the node's layer carries: `None` without one, and once the raster side drew it
    /// settled.
    #[must_use]
    pub fn drawn_track(&self) -> Option<&BlurTrack> {
        self.motion.drawn_track()
    }
}

impl Inspect for RenderAnimatedBackdropBlur {
    fn kind(&self) -> &'static str {
        "RenderAnimatedBackdropBlur"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("sigma", &self.sigma())
            .unit(Unit::LogicalPx)
            .default(&0.0_f64);
    }
}

impl RenderBox for RenderAnimatedBackdropBlur {
    type Arity = Single;
    type ParentData = BoxParentData;

    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            ctx.layout_child(0, constraints)
        } else {
            Ok(constraints.smallest())
        }
    }

    flui_rendering::forward_single_child_box_queries!();

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        ctx.is_within_own_size() && ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // A pane of a group reads the backdrop at zero too: the first to read it takes it for all,
        // so one that left would change what the others show.
        if ctx.child_count() == 0 || (self.motion.is_clear() && self.group.is_none()) {
            ctx.paint_children_in_order();
            return;
        }
        ctx.with_backdrop_filter(
            self.motion.filter(),
            BlendMode::SrcOver,
            self.group.clone(),
            PaintContext::paint_children_in_order,
        );
    }

    fn track_settled(&mut self, at: TrackTime) -> RenderUpdateImpact {
        if self.motion.settle(at) {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::NONE
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.motion.attach(&handle, RenderUpdateImpact::PAINT);
    }

    fn detach(&mut self) {
        self.motion.detach();
    }
}
