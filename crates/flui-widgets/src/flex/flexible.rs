//! [`Flexible`] and [`Expanded`] — give a child of a [`Row`]/[`Column`]/[`Flex`]
//! a share of the main axis.
//!
//! Both are [`ParentDataView`]s: they contribute a [`FlexParentData`] (flex
//! factor + fit) to their child's render node, which the parent `RenderFlex`
//! reads during layout. The child is **required** — a flex child with no
//! subtree is meaningless — so it is taken by the constructor rather than a
//! fallible `.child()` builder.
//!
//! [`Row`]: crate::Row
//! [`Column`]: crate::Column
//! [`Flex`]: crate::Flex

use flui_foundation::CreationSite;
use flui_foundation::geometry::Offset;
use flui_rendering::parent_data::{FlexFit, FlexParentData};
use flui_view::{BoxedView, IntoView, ParentDataView, ViewExt, impl_parent_data_view};

/// Gives its child a share of the main axis of a [`Row`]/[`Column`]/[`Flex`],
/// proportional to `flex` relative to the other flexible siblings.
///
/// The default `fit` is
/// [`FlexFit::Loose`] (the child may be smaller than its share); [`Expanded`]
/// is the [`FlexFit::Tight`] specialization that forces the child to fill it.
///
/// [`Row`]: crate::Row
/// [`Column`]: crate::Column
/// [`Flex`]: crate::Flex
#[derive(Clone, Debug)]
pub struct Flexible {
    flex: i32,
    fit: FlexFit,
    child: BoxedView,
    site: CreationSite,
}

impl Flexible {
    /// A flexible child with `flex == 1` and a [loose](FlexFit::Loose) fit.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            flex: 1,
            fit: FlexFit::Loose,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Set the flex factor — this child's share of the main axis relative to
    /// its flexible siblings.
    #[must_use]
    pub fn flex(mut self, flex: i32) -> Self {
        self.flex = flex;
        self
    }

    /// Set how the child fits the space allotted to it
    /// ([`Loose`](FlexFit::Loose) lets it shrink, [`Tight`](FlexFit::Tight)
    /// forces it to fill).
    #[must_use]
    pub fn fit(mut self, fit: FlexFit) -> Self {
        self.fit = fit;
        self
    }
}

impl ParentDataView for Flexible {
    type ParentData = FlexParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> Self::ParentData {
        FlexParentData::new(Offset::ZERO, Some(self.flex), self.fit)
    }

    fn apply_parent_data(
        &self,
        parent_data: &mut Self::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        let flex = Some(self.flex);
        if parent_data.flex == flex && parent_data.fit == self.fit {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        parent_data.flex = flex;
        parent_data.fit = self.fit;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn debug_type_name(&self) -> &'static str {
        "Flexible"
    }

    fn typical_ancestor_description(&self) -> &'static str {
        "Flex (Row, Column, or Flex)"
    }
}

impl_parent_data_view!(Flexible, site = site);

/// A [`Flexible`] that forces its child to fill its share of the main axis
/// (a [`FlexFit::Tight`] fit).
///
/// `Flexible` fixed to `FlexFit::Tight`.
#[derive(Clone, Debug)]
pub struct Expanded {
    flex: i32,
    child: BoxedView,
    site: CreationSite,
}

impl Expanded {
    /// An expanded child with `flex == 1`.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            flex: 1,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Set the flex factor — this child's share of the main axis relative to
    /// its flexible siblings.
    #[must_use]
    pub fn flex(mut self, flex: i32) -> Self {
        self.flex = flex;
        self
    }
}

impl ParentDataView for Expanded {
    type ParentData = FlexParentData;

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn create_parent_data(&self) -> Self::ParentData {
        FlexParentData::new(Offset::ZERO, Some(self.flex), FlexFit::Tight)
    }

    fn apply_parent_data(
        &self,
        parent_data: &mut Self::ParentData,
    ) -> flui_rendering::RenderUpdateImpact {
        let flex = Some(self.flex);
        if parent_data.flex == flex && parent_data.fit == FlexFit::Tight {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        parent_data.flex = flex;
        parent_data.fit = FlexFit::Tight;
        flui_rendering::RenderUpdateImpact::LAYOUT
    }

    fn debug_type_name(&self) -> &'static str {
        "Expanded"
    }

    fn typical_ancestor_description(&self) -> &'static str {
        "Flex (Row, Column, or Flex)"
    }
}

impl_parent_data_view!(Expanded, site = site);
