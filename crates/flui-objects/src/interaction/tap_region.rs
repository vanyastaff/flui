//! `RenderTapRegion` and `RenderTapRegionScope`: the marks a hit path carries for the tap
//! regions of the gesture binding (ADR-0424 §2).
//!
//! Layout and paint are the child's. Each object puts its mark on its own hit entry, which
//! the binding reads when it builds the record of a down: a `TapRegionMember` names the
//! region the down was in, a `TapRegionScopeMark` hides from the down the regions the last
//! paint drew under the scope.

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, Single};
use flui_interaction::pointer::{HitMetadata, TapRegionId, TapRegionMember, TapRegionScopeMark};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;
use flui_rendering::{context::BoxHitTestContext, parent_data::BoxParentData, traits::RenderBox};

use crate::SubtreeAnchor;

/// A proxy box that is the render side of one tap region.
///
/// It is on the hit path of every point inside its box, whether or not its child takes the
/// hit, and of every hit its child takes outside the box; it never blocks what is painted
/// below it. Its entry carries the region's [`TapRegionMember`]. While mounted it publishes
/// its own `RenderId` into its [`SubtreeAnchor`], from which the region's cell asks whether
/// the window shows it.
#[derive(Debug)]
pub struct RenderTapRegion {
    region: TapRegionId,
    anchor: SubtreeAnchor,
    mounted_id: Option<RenderId>,
    has_child: bool,
}

impl RenderTapRegion {
    /// The render side of `region`, publishing into `anchor` while mounted.
    #[must_use]
    pub fn new(region: TapRegionId, anchor: SubtreeAnchor) -> Self {
        Self {
            region,
            anchor,
            mounted_id: None,
            has_child: false,
        }
    }

    /// The region its entry names.
    #[must_use]
    pub const fn region(&self) -> TapRegionId {
        self.region
    }

    /// Names another region. The mark is read at each hit test, so nothing is marked.
    pub fn set_region(&mut self, region: TapRegionId) {
        self.region = region;
    }

    /// The anchor it publishes into.
    #[must_use]
    pub fn anchor(&self) -> &SubtreeAnchor {
        &self.anchor
    }

    /// Changes the anchor; a mounted object moves its id to the new one.
    pub fn set_anchor(&mut self, anchor: SubtreeAnchor) {
        if let Some(id) = self.mounted_id {
            self.anchor.clear(id);
            anchor.publish(id);
        }
        self.anchor = anchor;
    }
}

impl flui_foundation::inspect::Inspect for RenderTapRegion {
    fn kind(&self) -> &'static str {
        "RenderTapRegion"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("region", &self.region.get());
    }
}

impl RenderBox for RenderTapRegion {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    /// A hit in the child is the region's; a point in the box the child does not take puts
    /// the region on the path without stopping the hit test of what is below.
    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        let child_hit = self.has_child && ctx.hit_test_child_at_offset(0, Offset::ZERO);
        if !child_hit && ctx.is_within_own_size() {
            ctx.register_self_hit_entry();
        }
        child_hit
    }

    /// A translucent descendant's hit outside the box is the region's too.
    fn joins_hits_below(&self) -> bool {
        true
    }

    fn metadata(&self) -> Option<HitMetadata> {
        Some(HitMetadata::new(TapRegionMember::new(self.region)))
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.mounted_id = Some(handle.id());
        self.anchor.publish(handle.id());
    }

    fn detach(&mut self) {
        if let Some(id) = self.mounted_id.take() {
            self.anchor.clear(id);
        }
    }
}

/// A proxy box whose entry marks a tap region scope.
///
/// A down whose path passes the scope reaches none of the regions the last paint drew under
/// it. It is on the path of every hit its child takes, blocking or not, and takes none of
/// its own.
#[derive(Debug, Clone, Default)]
pub struct RenderTapRegionScope {
    has_child: bool,
}

impl RenderTapRegionScope {
    /// A scope over its child.
    #[must_use]
    pub const fn new() -> Self {
        Self { has_child: false }
    }
}

impl flui_foundation::inspect::Inspect for RenderTapRegionScope {
    fn kind(&self) -> &'static str {
        "RenderTapRegionScope"
    }

    fn inspect(&self, _out: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RenderTapRegionScope {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    /// A translucent descendant's hit passes the scope as a blocking one does.
    fn joins_hits_below(&self) -> bool {
        true
    }

    fn metadata(&self) -> Option<HitMetadata> {
        Some(HitMetadata::new(TapRegionScopeMark))
    }
}
