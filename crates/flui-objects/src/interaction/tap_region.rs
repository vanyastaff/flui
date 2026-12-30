//! `RenderTapRegion` and `RenderTapRegionScope`: the marks a hit path carries for the tap
//! regions of the gesture binding (ADR-0424 §2).
//!
//! Layout and paint are the child's. Each object puts its mark on its own hit entry, which
//! the binding reads when it builds the record of a down: a `TapRegionMember` names the
//! region the down was in, a `TapRegionScopeMark` hides from the down the regions the last
//! paint drew under the scope.

use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::{
    HitMetadata, HitTestBehavior, TapRegionId, TapRegionMember, TapRegionScopeMark,
};
use flui_rendering::layout::{Hit, Hooks, Render, RenderConfig, SubtreeAnchor, Targets, Through};

/// A wrapper that is the render side of one tap region.
///
/// It is on the hit path of every point inside its box, whether or not its child takes the
/// hit, and of every hit its child takes outside the box; it never blocks what is painted
/// below it. Its entry carries the region's [`TapRegionMember`]. While mounted it names itself
/// in its [`SubtreeAnchor`], from which the region's cell asks whether the window shows it.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderTapRegion {
    #[affects(none)]
    region: TapRegionId,
    #[affects(none)]
    anchor: SubtreeAnchor,
}

impl RenderTapRegion {
    /// The render side of `region`, named in `anchor`.
    #[must_use]
    pub const fn new(region: TapRegionId, anchor: SubtreeAnchor) -> Self {
        Self { region, anchor }
    }

    /// The region its entry names.
    #[must_use]
    pub const fn region(&self) -> TapRegionId {
        self.region
    }

    /// Where it is named.
    #[must_use]
    pub const fn anchor(&self) -> &SubtreeAnchor {
        &self.anchor
    }
}

impl Render for RenderTapRegion {
    type Children = Through;

    // A translucent descendant's hit is the region's too, and one outside the box.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|_| Hit::behind_child(HitTestBehavior::Translucent).joining())
        .bounds_no_hits()
        .targets(|node| {
            Targets::NONE.with_metadata(Some(HitMetadata::new(TapRegionMember::new(node.region))))
        })
        .identity(|node| Some(&node.anchor));
}

impl Inspect for RenderTapRegion {
    fn kind(&self) -> &'static str {
        "RenderTapRegion"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("region", &self.region.get());
    }
}

/// A wrapper whose entry marks a tap region scope.
///
/// A down whose path passes the scope reaches none of the regions the last paint drew under
/// it. It is on the path of every hit its child takes, blocking or not, and takes none of
/// its own.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderTapRegionScope;

impl Render for RenderTapRegionScope {
    type Children = Through;

    // A translucent descendant's hit passes the scope as a blocking one does.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|_| Hit::CHILD.joining())
        .targets(|_| {
            Targets::NONE.with_metadata(Some(HitMetadata::constant(|| &TapRegionScopeMark)))
        });
}
