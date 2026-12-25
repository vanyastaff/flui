//! `RenderMetadata`: attaches an opaque value to the hit-test entry of its child's place.

use std::any::Any;
use std::fmt;

use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::pointer::{HitMetadata, HitTestBehavior};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hit, Hooks, Render, RenderConfig, Targets, Through},
};

/// A render object that attaches a value to every hit that lands on it.
///
/// That makes the node findable: a searcher walks a hit path it got from somewhere else and
/// downcasts, never needing to know this type exists. A drag finds its targets so. Layout and
/// paint are the child's.
///
/// The child is hit first, whatever the [`HitTestBehavior`]: one tagged subtree inside another
/// is found before the one around it. Where the child is not hit, the behaviour decides.
#[doc(alias = "RenderMetaData")]
#[derive(RenderConfig)]
pub struct RenderMetadata {
    #[affects(by = found_by_the_next_hit_test)]
    metadata: Option<HitMetadata>,
    #[affects(none)]
    behavior: HitTestBehavior,
}

/// A change of the value marks nothing, and two values are not compared: a hit test reads the
/// one that is mounted.
const fn found_by_the_next_hit_test<T>(_shown: &T, _next: &T) -> RenderUpdateImpact {
    RenderUpdateImpact::NONE
}

impl RenderMetadata {
    /// A child whose hits carry `metadata`, itself hit by `behavior` where the child is not.
    #[must_use]
    pub const fn new(metadata: Option<HitMetadata>, behavior: HitTestBehavior) -> Self {
        Self { metadata, behavior }
    }

    /// The value the hits carry.
    #[must_use]
    pub const fn metadata(&self) -> Option<&HitMetadata> {
        self.metadata.as_ref()
    }

    /// The value as a `T`, or `None` where there is none or it holds another type.
    #[must_use]
    pub fn metadata_as<T: Any>(&self) -> Option<&T> {
        self.metadata.as_ref()?.downcast_ref::<T>()
    }
}

impl fmt::Debug for RenderMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderMetadata")
            .field("has_metadata", &self.metadata.is_some())
            .field("behavior", &self.behavior)
            .finish()
    }
}

impl Inspect for RenderMetadata {
    fn kind(&self) -> &'static str {
        "RenderMetadata"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("has_metadata", &self.metadata.is_some())
            .default(&false);
        out.field("behavior", &self.behavior);
    }
}

impl Render for RenderMetadata {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|node| Hit::behind_child(node.behavior))
        .targets(|node| Targets::NONE.with_metadata(node.metadata.clone()));
}
