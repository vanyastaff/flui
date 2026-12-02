//! Sliver-protocol accessibility annotations without a box adapter.

use flui_foundation::Single;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::SliverGeometry,
    context::{SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::RenderSliver,
};
use flui_semantics::SemanticsConfiguration;

use super::pass_through;

/// Describes a sliver subtree to accessibility while preserving its geometry.
/// Boundary, merge, reading-order and sibling-barrier policies use the same
/// configuration and assembly rules as box annotations.
#[derive(Debug, Clone, Default)]
pub struct RenderSliverSemanticsAnnotations {
    configuration: SemanticsConfiguration,
    exclude_descendants: bool,
}

impl RenderSliverSemanticsAnnotations {
    /// Creates an annotation from an authored configuration.
    pub fn from_configuration(configuration: SemanticsConfiguration) -> Self {
        Self {
            configuration,
            exclude_descendants: false,
        }
    }

    /// Replaces the description, invalidating accessibility independently of layout.
    pub fn set_configuration(
        &mut self,
        configuration: SemanticsConfiguration,
    ) -> RenderUpdateImpact {
        if self.configuration == configuration {
            return RenderUpdateImpact::NONE;
        }
        self.configuration = configuration;
        RenderUpdateImpact::SEMANTICS
    }

    /// Changes whether descendants contribute accessible content.
    pub fn set_exclude_descendants(&mut self, exclude: bool) -> RenderUpdateImpact {
        if self.exclude_descendants == exclude {
            return RenderUpdateImpact::NONE;
        }
        self.exclude_descendants = exclude;
        RenderUpdateImpact::SEMANTICS
    }
}

impl flui_foundation::inspect::Inspect for RenderSliverSemanticsAnnotations {
    fn kind(&self) -> &'static str {
        "RenderSliverSemanticsAnnotations"
    }

    /// What it annotates, as `RenderSemanticsAnnotations` writes it, so the `Configuration`
    /// seam sees an annotation the update left behind.
    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("exclude_descendants", &self.exclude_descendants)
            .default(&false);
        flui_foundation::inspect::Inspect::inspect(&self.configuration, out);
    }
}

impl RenderSliver for RenderSliverSemanticsAnnotations {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, Self::ParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        pass_through::lay_out_child(ctx, constraints)
    }

    fn hit_test(&self, ctx: &mut SliverHitTestContext<'_, Single, Self::ParentData>) -> bool {
        pass_through::hit_test_child(ctx)
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        *config = self.configuration.clone();
    }

    fn excludes_semantics_subtree(&self) -> bool {
        self.exclude_descendants
    }
}
