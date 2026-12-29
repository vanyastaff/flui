//! Accessibility annotations of a sliver, without a box adapter.

use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::layout::{Hooks, Render, RenderConfig, Through};
use flui_semantics::SemanticsConfiguration;

/// Describes a sliver subtree to accessibility while preserving its geometry.
/// Boundary, merge, reading-order and sibling-barrier policies use the same
/// configuration and assembly rules as box annotations.
#[derive(Debug, Default, RenderConfig)]
pub struct RenderSliverSemanticsAnnotations {
    #[affects(semantics)]
    configuration: SemanticsConfiguration,
    #[affects(semantics)]
    exclude_descendants: bool,
    #[affects(semantics)]
    reading_rank: i32,
}

impl RenderSliverSemanticsAnnotations {
    /// Creates an annotation from an authored configuration.
    #[must_use]
    pub const fn from_configuration(configuration: SemanticsConfiguration) -> Self {
        Self {
            configuration,
            exclude_descendants: false,
            reading_rank: 0,
        }
    }

    /// Whether descendants contribute no accessible content. Off by default.
    #[must_use]
    pub const fn with_exclude_descendants(mut self, exclude: bool) -> Self {
        self.exclude_descendants = exclude;
        self
    }

    /// Where the subtree is read among its siblings: a lower rank first.
    #[must_use]
    pub const fn with_reading_rank(mut self, rank: i32) -> Self {
        self.reading_rank = rank;
        self
    }
}

impl Inspect for RenderSliverSemanticsAnnotations {
    fn kind(&self) -> &'static str {
        "RenderSliverSemanticsAnnotations"
    }

    /// What it annotates, as `RenderSemanticsAnnotations` writes it, so the `Configuration`
    /// seam sees an annotation the update left behind.
    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("exclude_descendants", &self.exclude_descendants)
            .default(&false);
        out.field("reading_rank", &self.reading_rank).default(&0);
        Inspect::inspect(&self.configuration, out);
    }
}

impl Render for RenderSliverSemanticsAnnotations {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .semantics(|node, semantics| *semantics = node.configuration.clone())
        .excludes_semantics(|node| node.exclude_descendants)
        .reading_rank(|node| node.reading_rank);
}
