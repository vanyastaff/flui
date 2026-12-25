//! Declarative render-tree specification shared by both protocols.
//!
//! A [`TreeNode`] is a protocol-tagged spec: it carries either a
//! [`BoxProtocol`] or a [`SliverProtocol`] render object, an optional
//! `&'static str` label, and an ordered list of child specs. [`mount`]
//! walks the spec top-down and inserts every node into a live
//! [`PipelineOwner`] through [`PipelineOwner::insert_child_render_object`],
//! the path the element tree mounts through: the marks and the `attach` a
//! node gets in an application, for either protocol. The root layout pass
//! goes on into the sliver subtree.
//!
//! The tree root must be a Box render object — the layout pass drives the
//! root via [`BoxConstraints`](crate::constraints::BoxConstraints), and
//! slivers are laid out by a Box viewport/host parent, never as a bare
//! root.

use flui_foundation::RenderId;
use rustc_hash::FxHashMap;

use crate::{
    parent_data::{
        FlexParentData, MultiChildLayoutParentData, StackParentData, TableCellParentData,
    },
    pipeline::PipelineOwner,
    protocol::{BoxProtocol, SliverProtocol},
    testing::parent_data::ParentDataSeed,
    traits::RenderObject,
};

/// The render-object payload carried by a [`TreeNode`], tagged by protocol.
enum NodePayload {
    /// A Box-protocol render object.
    Box(Box<dyn RenderObject<BoxProtocol>>),
    /// A Sliver-protocol render object.
    Sliver(Box<dyn RenderObject<SliverProtocol>>),
}

/// A single node in a declarative render-tree spec.
///
/// Build one with [`box_node`] or [`sliver_node`], attach children with
/// [`child`](TreeNode::child) / [`children`](TreeNode::children), and tag a
/// node with [`label`](TreeNode::label) so it can be looked up by name
/// after mounting (see [`crate::testing::Probe::id`]).
pub struct TreeNode {
    payload: NodePayload,
    label: Option<&'static str>,
    /// Parent metadata the child's layout parent reads during
    /// `perform_layout` (stack positioning, flex factor, …).
    parent_data_seed: Option<ParentDataSeed>,
    children: Vec<TreeNode>,
}

impl std::fmt::Debug for TreeNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // `payload` boxes a type-erased render object with no Debug bound;
        // report the protocol tag plus the spec metadata.
        let protocol = match self.payload {
            NodePayload::Box(_) => "Box",
            NodePayload::Sliver(_) => "Sliver",
        };
        f.debug_struct("TreeNode")
            .field("protocol", &protocol)
            .field("label", &self.label)
            .field("children", &self.children)
            .finish_non_exhaustive()
    }
}

/// Creates a Box-protocol node from any concrete `RenderBox`-derived render
/// object.
pub fn box_node<R>(render_object: R) -> TreeNode
where
    R: RenderObject<BoxProtocol> + 'static,
{
    box_node_boxed(Box::new(render_object))
}

/// Creates a Box-protocol node from an already-boxed trait object.
///
/// Use this when the render object is only available as a
/// `Box<dyn RenderObject<BoxProtocol>>` (e.g. produced by a factory).
#[must_use]
pub fn box_node_boxed(render_object: Box<dyn RenderObject<BoxProtocol>>) -> TreeNode {
    TreeNode {
        payload: NodePayload::Box(render_object),
        label: None,
        parent_data_seed: None,
        children: Vec::new(),
    }
}

/// Creates a Sliver-protocol node from any concrete `RenderSliver`-derived
/// render object.
pub fn sliver_node<R>(render_object: R) -> TreeNode
where
    R: RenderObject<SliverProtocol> + 'static,
{
    sliver_node_boxed(Box::new(render_object))
}

/// Creates a Sliver-protocol node from an already-boxed trait object.
#[must_use]
pub fn sliver_node_boxed(render_object: Box<dyn RenderObject<SliverProtocol>>) -> TreeNode {
    TreeNode {
        payload: NodePayload::Sliver(render_object),
        label: None,
        parent_data_seed: None,
        children: Vec::new(),
    }
}

impl TreeNode {
    /// Tags this node with a label so it can be resolved to its `RenderId`
    /// after mounting via [`crate::testing::Probe::id`].
    #[must_use]
    pub fn label(mut self, label: &'static str) -> Self {
        self.label = Some(label);
        self
    }

    /// Appends a single child spec.
    #[must_use]
    pub fn child(mut self, child: TreeNode) -> Self {
        self.children.push(child);
        self
    }

    /// Appends every child spec from an iterator.
    #[must_use]
    pub fn children(mut self, children: impl IntoIterator<Item = TreeNode>) -> Self {
        self.children.extend(children);
        self
    }

    /// Attaches the parent data the view above this node would set: the harness installs
    /// it on the node at mount, as production writes it through
    /// [`PipelineOwner::update_parent_data`], and the parent owns it from then on.
    #[must_use]
    pub fn with_parent_data_seed(mut self, seed: ParentDataSeed) -> Self {
        self.parent_data_seed = Some(seed);
        self
    }

    /// Convenience wrapper for [`StackParentData`] on `RenderStack` children.
    #[must_use]
    pub fn with_stack_parent_data(self, data: StackParentData) -> Self {
        self.with_parent_data_seed(ParentDataSeed::Stack(data))
    }

    /// Convenience wrapper for [`FlexParentData`] on `RenderFlex` children.
    #[must_use]
    pub fn with_flex_parent_data(self, data: FlexParentData) -> Self {
        self.with_parent_data_seed(ParentDataSeed::Flex(data))
    }

    /// Convenience wrapper for [`MultiChildLayoutParentData`] on
    /// [`RenderCustomMultiChildLayoutBox`] children.
    ///
    /// [`RenderCustomMultiChildLayoutBox`]: crate::traits::RenderBox
    #[must_use]
    pub fn with_multi_child_layout_parent_data(self, data: MultiChildLayoutParentData) -> Self {
        self.with_parent_data_seed(ParentDataSeed::MultiChildLayout(data))
    }

    /// Convenience wrapper for [`TableCellParentData`] on [`RenderTable`] children.
    ///
    /// [`RenderTable`]: crate::traits::RenderBox
    #[must_use]
    pub fn with_table_parent_data(self, data: TableCellParentData) -> Self {
        self.with_parent_data_seed(ParentDataSeed::Table(data))
    }
}

/// Maps `&'static str` labels to the `RenderId`s minted while mounting a
/// [`TreeNode`] spec.
///
/// Produced by [`mount`] and carried by the run results so assertions can
/// reference nodes by name instead of threading raw ids around.
#[derive(Debug, Default, Clone)]
pub struct RenderLabelRegistry {
    by_label: FxHashMap<&'static str, RenderId>,
}

impl RenderLabelRegistry {
    /// Records a label -> id mapping, panicking on a duplicate label (a
    /// duplicate is a test-authoring bug, not a runtime condition).
    fn record(&mut self, label: &'static str, id: RenderId) {
        assert!(
            self.by_label.insert(label, id).is_none(),
            "duplicate node label in test tree: {label:?}"
        );
    }

    /// Returns the id for `label`, if one was registered.
    #[must_use]
    pub fn get(&self, label: &str) -> Option<RenderId> {
        self.by_label.get(label).copied()
    }
}

/// Inserts a [`TreeNode`] spec into `owner`, returning the root id and the
/// label registry.
///
/// The root must be a Box node; a Sliver root panics with a clear message.
pub fn mount(owner: &mut PipelineOwner, spec: TreeNode) -> (RenderId, RenderLabelRegistry) {
    let mut registry = RenderLabelRegistry::default();
    let root_id = match spec.payload {
        NodePayload::Box(render_object) => owner.insert(render_object),
        NodePayload::Sliver(_) => panic!(
            "the root of a test tree must be a Box render object; slivers are driven \
             by a Box viewport/host root (mount a `box_node(..)` and nest the sliver under it)"
        ),
    };
    if let Some(label) = spec.label {
        registry.record(label, root_id);
    }
    if let Some(seed) = spec.parent_data_seed {
        install_parent_data(owner, root_id, &seed);
    }
    for child in spec.children {
        mount_child(owner, root_id, child, &mut registry);
    }
    (root_id, registry)
}

/// Moves `child`, a root or a child of another node, to the end of `parent`'s
/// child list through [`PipelineOwner::set_render_children`], with the marks
/// that operation makes. No-op for a stale `parent`, and for a `child` already
/// there.
pub fn append_child(owner: &mut PipelineOwner, parent: RenderId, child: RenderId) {
    let mut children = owner.render_tree().children(parent).to_vec();
    if !children.contains(&child) {
        children.push(child);
        let _ = owner.set_render_children(parent, &children);
    }
}

/// Recursively inserts `spec` as a child of `parent_id`.
fn mount_child(
    owner: &mut PipelineOwner,
    parent_id: RenderId,
    spec: TreeNode,
    registry: &mut RenderLabelRegistry,
) {
    let id = match spec.payload {
        NodePayload::Box(render_object) => {
            owner.insert_child_render_object(parent_id, render_object)
        }
        NodePayload::Sliver(render_object) => {
            owner.insert_child_render_object(parent_id, render_object)
        }
    }
    .expect("BUG: the parent was just inserted");
    if let Some(label) = spec.label {
        registry.record(label, id);
    }
    if let Some(seed) = spec.parent_data_seed {
        install_parent_data(owner, id, &seed);
    }
    for child in spec.children {
        mount_child(owner, id, child, registry);
    }
}

/// Installs `seed` as the parent data of the node at `id`, as the view that configures a child
/// writes it ([`PipelineOwner::update_parent_data`]).
fn install_parent_data(owner: &mut PipelineOwner, id: RenderId, seed: &ParentDataSeed) {
    let installed = owner.update_parent_data(id, |parent_data| {
        parent_data.set(seed.to_box());
        crate::RenderUpdateImpact::NONE
    });
    debug_assert!(installed.is_some(), "BUG: the node was just inserted");
}
