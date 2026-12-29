//! `SliverSemantics`: semantics annotation that keeps the sliver protocol.

#[cfg(doc)]
use super::Semantics;
use flui_foundation::CreationSite;
use flui_objects::RenderSliverSemanticsAnnotations;
use flui_rendering::protocol::SliverProtocol;
use flui_semantics::SemanticsConfiguration;
use flui_view::{Child, ConfiguredView, IntoView, RenderObjectContext, impl_render_view};

/// Annotates an entire sliver subtree while retaining the sliver protocol.
/// Use [`Semantics`] for individual box children. A supplied configuration may
/// carry ordinary typed actions, collection metadata or relations.
#[derive(Clone, Debug)]
pub struct SliverSemantics {
    configuration: SemanticsConfiguration,
    exclude_descendants: bool,
    reading_rank: i32,
    child: Child,
    site: CreationSite,
}

impl Default for SliverSemantics {
    #[track_caller]
    fn default() -> Self {
        Self::from_configuration(SemanticsConfiguration::default())
    }
}

impl SliverSemantics {
    /// Creates an empty sliver annotation.
    #[track_caller]
    pub fn new() -> Self {
        Self::from_configuration(SemanticsConfiguration::default())
    }

    /// Creates an annotation from a complete configuration.
    #[track_caller]
    pub fn from_configuration(configuration: SemanticsConfiguration) -> Self {
        Self {
            configuration,
            exclude_descendants: false,
            reading_rank: 0,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }
    /// Supplies the accessible label.
    #[must_use]
    pub fn label(mut self, label: impl AsRef<str>) -> Self {
        self.configuration.set_label(label);
        self
    }

    /// Whether this sliver forms a semantics boundary.
    #[must_use]
    pub fn container(mut self, container: bool) -> Self {
        self.configuration.set_semantics_boundary(container);
        self
    }

    /// Keeps descendant contributions in explicit accessible nodes.
    #[must_use]
    pub fn explicit_child_nodes(mut self, explicit: bool) -> Self {
        self.configuration.set_explicit_child_nodes(explicit);
        self
    }

    /// Drops descendant accessibility without changing layout or painting.
    #[must_use]
    pub fn exclude_semantics(mut self, exclude: bool) -> Self {
        self.exclude_descendants = exclude;
        self
    }

    /// Where this sliver is read among the slivers beside it, by a screen reader and by Tab: a lower
    /// rank first, equal ranks as they are declared. See [`Semantics::reading_rank`].
    #[must_use]
    pub fn reading_rank(mut self, rank: i32) -> Self {
        self.reading_rank = rank;
        self
    }

    /// Supplies the sliver child.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl ConfiguredView for SliverSemantics {
    type Protocol = SliverProtocol;
    type Render = RenderSliverSemanticsAnnotations;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderSliverSemanticsAnnotations>,
    ) -> RenderSliverSemanticsAnnotations {
        RenderSliverSemanticsAnnotations::from_configuration(self.configuration.clone())
            .with_exclude_descendants(self.exclude_descendants)
            .with_reading_rank(self.reading_rank)
    }

    flui_view::single_child_view_children!();
}

impl_render_view!(SliverSemantics, site = site);
