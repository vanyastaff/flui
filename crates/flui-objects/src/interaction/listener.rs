//! `RenderListener` — single-child proxy that receives pointer events landing
//! within its bounds and routes them to its owner-local handler.
//!
//! The listener advertises a data-only [`PointerTarget`] that the pipeline attaches to its
//! [`HitTestEntry`](flui_interaction::pointer::HitTestEntry); pointer
//! dispatch resolves the target through the owner-local interaction lane and
//! invokes the registered handler (ADR-0027 — the executable callback never
//! lives in render storage). Layout and paint pass through transparently.
//! When childless it grows to the incoming maximum constraints; only `hit_test` (registering self) and
//! `pointer_target` (advertising the identity) differ from a transparent
//! proxy.

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};

use flui_interaction::pointer::{
    HitTestBehavior, PanZoomTarget, PointerTarget, ScrollTarget, SmartZoomTarget,
};
use flui_rendering::{
    constraints::BoxConstraints,
    context::{BoxHitTestContext, BoxLayoutContext},
    parent_data::BoxParentData,
    traits::{RenderBox, TextBaseline},
};
use flui_rendering::{context::BoxDryBaselineContext, context::BoxDryLayoutContext};

/// A render object that registers itself in the hit-test path and contributes
/// a data-only [`PointerTarget`], so pointer dispatch resolves and invokes the
/// owner-local handler registered for it.
///
/// `target` is `None` when the owning widget was mounted without an active
/// interaction lane (e.g. a detached harness mount); such a listener still
/// participates in hit-testing but delivers no pointer events.
///
/// `behavior` controls when the listener registers itself (default
/// [`DeferToChild`](HitTestBehavior::DeferToChild)):
///
/// * `DeferToChild` — registers only when a descendant is hit (the common case:
///   a listener wrapping a visible child; pointers landing on empty regions of
///   the listener pass through to siblings below).
/// * `Opaque` — registers for any pointer within its own bounds and blocks
///   siblings painted below.
///
/// Layout and paint are pure pass-through.
#[derive(Clone)]
pub struct RenderListener {
    target: Option<PointerTarget>,
    scroll_target: Option<ScrollTarget>,
    pan_zoom_target: Option<PanZoomTarget>,
    smart_zoom_target: Option<SmartZoomTarget>,
    behavior: HitTestBehavior,
    has_child: bool,
    claims_presses: bool,
}

impl RenderListener {
    /// Creates a listener whose hit entries carry `target`, with the given
    /// hit-test `behavior`.
    pub fn new(target: Option<PointerTarget>, behavior: HitTestBehavior) -> Self {
        Self {
            target,
            scroll_target: None,
            pan_zoom_target: None,
            smart_zoom_target: None,
            behavior,
            has_child: false,
            claims_presses: false,
        }
    }

    /// The pointer target advertised on this listener's hit entries.
    #[must_use]
    pub fn target(&self) -> Option<PointerTarget> {
        self.target.clone()
    }

    /// Replaces the pointer target identity.
    pub fn set_target(&mut self, target: Option<PointerTarget>) {
        self.target = target;
    }

    /// The arbitrated scroll-signal target advertised on this listener's hit
    /// entries, or `None` for a listener that only observes pointer signals
    /// without competing for them (see `RenderObject::scroll_target` for the
    /// observe-vs-claim contract).
    #[must_use]
    pub fn claimed_scroll_target(&self) -> Option<ScrollTarget> {
        self.scroll_target.clone()
    }

    /// Replaces the arbitrated scroll-signal target identity.
    pub fn set_scroll_target(&mut self, target: Option<ScrollTarget>) {
        self.scroll_target = target;
    }

    /// The arbitrated trackpad pan-zoom target advertised on this listener's
    /// hit entries, or `None` for a listener that only observes pan-zoom ticks
    /// without competing for them (see `RenderObject::pan_zoom_target` for
    /// the observe-vs-claim contract).
    #[must_use]
    pub fn claimed_pan_zoom_target(&self) -> Option<PanZoomTarget> {
        self.pan_zoom_target.clone()
    }

    /// Replaces the arbitrated pan-zoom target identity.
    pub fn set_pan_zoom_target(&mut self, target: Option<PanZoomTarget>) {
        self.pan_zoom_target = target;
    }

    /// The arbitrated smart zoom target advertised on this listener's hit
    /// entries, or `None` for a listener that does not compete for the
    /// platform's smart zoom (see `RenderObject::smart_zoom_target`).
    #[must_use]
    pub fn claimed_smart_zoom_target(&self) -> Option<SmartZoomTarget> {
        self.smart_zoom_target.clone()
    }

    /// Replaces the arbitrated smart zoom target identity.
    pub fn set_smart_zoom_target(&mut self, target: Option<SmartZoomTarget>) {
        self.smart_zoom_target = target;
    }

    /// The hit-test behavior.
    #[must_use]
    pub const fn behavior(&self) -> HitTestBehavior {
        self.behavior
    }

    /// Replaces the hit-test behavior.
    pub fn set_behavior(&mut self, behavior: HitTestBehavior) {
        self.behavior = behavior;
    }

    /// Says whether the listener takes presses: it has a pointer-down handler or adds
    /// recognizers to the gesture arena. Under an application's title bar such a listener is
    /// cut out of the move area, so it is pressed rather than dragging the window; a
    /// hover-only listener is not. The input regions are collected on composited frames, so
    /// a change marks paint.
    pub fn set_claims_presses(&mut self, claims: bool) -> flui_rendering::RenderUpdateImpact {
        if self.claims_presses == claims {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.claims_presses = claims;
        flui_rendering::RenderUpdateImpact::PAINT
    }
}

impl std::fmt::Debug for RenderListener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderListener")
            .field("has_target", &self.target.is_some())
            .field("has_scroll_target", &self.scroll_target.is_some())
            .field("has_pan_zoom_target", &self.pan_zoom_target.is_some())
            .field("has_smart_zoom_target", &self.smart_zoom_target.is_some())
            .field("behavior", &self.behavior)
            .field("has_child", &self.has_child)
            .field("claims_presses", &self.claims_presses)
            .finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for RenderListener {
    fn kind(&self) -> &'static str {
        "RenderListener"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("has_target", &self.target.is_some())
            .default(&false);
        out.field("has_scroll_target", &self.scroll_target.is_some())
            .default(&false);
        out.field("has_pan_zoom_target", &self.pan_zoom_target.is_some())
            .default(&false);
        out.field("has_smart_zoom_target", &self.smart_zoom_target.is_some())
            .default(&false);
        out.field("behavior", &self.behavior);
        out.field("claims_presses", &self.claims_presses)
            .default(&false);
    }
}

impl RenderBox for RenderListener {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    fn inspect_layout(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("has_child", &self.has_child).default(&false);
    }

    fn forwards_baseline_to_only_child(&self) -> bool {
        true
    }

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            self.has_child = true;
            let child_size = ctx.layout_child(0, constraints)?;
            ctx.position_child(0, Offset::ZERO);
            Ok(child_size)
        } else {
            self.has_child = false;
            Ok(constraints.biggest())
        }
    }

    flui_rendering::forward_single_child_intrinsics!();

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> flui_rendering::RenderResult<Size> {
        if ctx.child_count() == 0 {
            Ok(constraints.biggest())
        } else {
            ctx.child_dry_layout(0, constraints)
        }
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> flui_rendering::RenderResult<Option<f64>> {
        flui_rendering::context::proxy_queries::forward_dry_baseline(constraints, baseline, ctx)
    }

    // paint: default pass-through (splices the child in order).

    fn describe_input_regions(
        &self,
        _size: Size,
        regions: &mut flui_rendering::input_regions::InputRegionSink,
    ) {
        if self.claims_presses {
            regions.claim_presses();
        }
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // Hit-test the child first (so descendant handlers register, leaf-first).
        let child_hit = self.has_child && ctx.hit_test_child_at_offset(0, Offset::ZERO);

        let hit_target = match self.behavior {
            HitTestBehavior::Opaque => true,
            HitTestBehavior::DeferToChild | HitTestBehavior::Translucent => child_hit,
        };

        if !hit_target && self.behavior == HitTestBehavior::Translucent {
            ctx.register_self_hit_entry();
        }

        hit_target
    }

    fn pointer_target(&self) -> Option<PointerTarget> {
        self.target.clone()
    }

    fn scroll_target(&self) -> Option<ScrollTarget> {
        self.scroll_target.clone()
    }

    fn pan_zoom_target(&self) -> Option<PanZoomTarget> {
        self.pan_zoom_target.clone()
    }

    fn smart_zoom_target(&self) -> Option<SmartZoomTarget> {
        self.smart_zoom_target.clone()
    }
}
