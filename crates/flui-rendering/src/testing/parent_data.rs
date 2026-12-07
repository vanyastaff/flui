//! Cloneable parent-data presets for the render-object test harness.
//!
//! Widget configuration that lives on the child's parent data (stack positioning, flex factors,
//! a sliver child's index) is written by the view layer through
//! [`PipelineOwner::update_parent_data`](crate::pipeline::PipelineOwner::update_parent_data).
//! Harness tests mount render objects without views, so a [`ParentDataSeed`] is that write: the
//! harness installs it on the child at mount, the parent's layout reads and writes it where it
//! lies, and the child's configuration record describes it as it describes a view's.
//!
//! Attach a seed to a [`TreeNode`](super::tree::TreeNode) via
//! [`TreeNode::with_parent_data_seed`](super::tree::TreeNode::with_parent_data_seed)
//! (or the `with_stack_parent_data` / `with_flex_parent_data` helpers).

use crate::parent_data::{
    BoxParentData, FlexParentData, MultiChildLayoutParentData, ParentData,
    SliverCrossAxisParentData, SliverMultiBoxAdapterParentData, SliverPhysicalParentData,
    StackParentData, TableCellParentData,
};

/// A harness-side clone of the parent metadata a widget would normally
/// write onto its child before layout.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum ParentDataSeed {
    /// Track allocation for a cross-axis sliver group.
    SliverCrossAxis(SliverCrossAxisParentData),
    /// [`StackParentData`] for `RenderStack` (see `flui_objects::RenderStack`) children.
    Stack(StackParentData),
    /// [`FlexParentData`] for `RenderFlex` (see `flui_objects::RenderFlex`) children.
    Flex(FlexParentData),
    /// [`MultiChildLayoutParentData`] for `RenderCustomMultiChildLayoutBox`
    /// children.
    MultiChildLayout(MultiChildLayoutParentData),
    /// Default box offset slot (rarely needed — most parents use
    /// [`StackParentData`] / [`FlexParentData`] instead).
    Box(BoxParentData),
    /// [`SliverPhysicalParentData`] for single-child sliver adapters.
    SliverPhysical(SliverPhysicalParentData),
    /// [`SliverMultiBoxAdapterParentData`] for [`RenderSliverList`] and
    /// `RenderSliverGrid` children — stamps the logical index so the
    /// virtualizer band walk can find the child in `logical_to_slot`.
    ///
    /// [`RenderSliverList`]: crate::traits::RenderSliver
    SliverMultiBoxAdapter(SliverMultiBoxAdapterParentData),
    /// [`TableCellParentData`] for `RenderTable` (see `flui_objects::RenderTable`)
    /// children — cell vertical alignment.
    Table(TableCellParentData),
}

impl ParentDataSeed {
    /// The seed as the parent data the harness installs on its node at mount.
    #[must_use]
    pub fn to_box(&self) -> Box<dyn ParentData> {
        match self {
            Self::SliverCrossAxis(data) => Box::new(*data),
            Self::Stack(data) => Box::new(data.clone()),
            Self::Flex(data) => Box::new(data.clone()),
            Self::MultiChildLayout(data) => Box::new(data.clone()),
            Self::Box(data) => Box::new(data.clone()),
            Self::SliverPhysical(data) => Box::new(data.clone()),
            Self::SliverMultiBoxAdapter(data) => Box::new(data.clone()),
            Self::Table(data) => Box::new(data.clone()),
        }
    }
}
