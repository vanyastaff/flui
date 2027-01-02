//! The render tree as an [`InspectTree`] (ADR-0242).
//!
//! [`PipelineOwner::inspect`] reads the committed tree: what each node was laid out with
//! (protocol, constraints, size or sliver geometry, offset), its dirty flags, what its render
//! object's layout computed beyond the geometry (`inspect_layout`, once a layout committed one),
//! and the semantics node it contributes, followed by its configuration: the render object's own
//! properties, then what the view that configures it set in its parent data. A node is named by its
//! [`SlotName`](flui_foundation::generation::SlotName), its slot and count (`r12`, `r12.2` after the
//! slot is reused), which the tree resolves to its own id, so a name from before a
//! removal answers [`SnapshotError::Gone`](flui_foundation::inspect::SnapshotError::Gone)
//! rather than another node.
//!
//! The render object's own fields are its `Inspect` fields and its parent data's are
//! [`ParentData::inspect`](crate::parent_data::ParentData::inspect)'s, written after the tree's
//! facts.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::inspect::{
    DebugField, Fields, Inspect, InspectId, InspectTree, Level, Link, Links, NodeView, Unit, Value,
};
use flui_foundation::{RenderId, SemanticsId};
use rustc_hash::FxHashMap;

use crate::input_regions::map_rect;
use crate::pipeline::PipelineOwner;
use crate::storage::{RenderNode, RenderTree};

impl Inspect for RenderNode {
    fn kind(&self) -> &'static str {
        match self {
            Self::Box(entry) => entry
                .try_render_object()
                .map_or("<checked-out>", |object| object.kind()),
            Self::Sliver(entry) => entry
                .try_render_object()
                .map_or("<checked-out>", |object| object.kind()),
        }
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        match self {
            Self::Box(entry) => {
                if let Some(object) = entry.try_render_object() {
                    object.kind_args(args);
                }
            }
            Self::Sliver(entry) => {
                if let Some(object) = entry.try_render_object() {
                    object.kind_args(args);
                }
            }
        }
    }

    /// The render object's fields, then what the view that configures it as a child set in its
    /// parent data (`parent.flex=2`): the node's configuration, which no layout writes.
    ///
    /// The two are different code, so a panic in one leaves the other written: each runs
    /// contained, and the first panic is raised once both have run, for the snapshot to record.
    fn inspect(&self, out: &mut Fields<'_>) {
        let mut failure = flui_foundation::panic::FirstPanic::new();
        failure.contain(|| match self {
            Self::Box(entry) => {
                if let Some(object) = entry.try_render_object() {
                    object.inspect(out);
                }
            }
            Self::Sliver(entry) => {
                if let Some(object) = entry.try_render_object() {
                    object.inspect(out);
                }
            }
        });
        if let Some(parent_data) = self.parent_data() {
            failure.contain(|| parent_data.inspect(out));
        }
        failure.resume();
    }
}

/// A pipeline's render tree, read as an [`InspectTree`].
#[derive(Debug)]
pub struct RenderInspect<'a> {
    tree: &'a RenderTree,
    root: Option<RenderId>,
    /// The semantics node each render object contributes, from the committed semantics tree.
    semantics: FxHashMap<RenderId, SemanticsId>,
}

impl PipelineOwner {
    /// The render tree from [`root_id`](Self::root_id), for a typed snapshot
    /// ([`flui_foundation::inspect::snapshot`]).
    ///
    /// Nodes link to the semantics nodes they contribute while semantics is enabled.
    #[must_use]
    pub fn inspect(&self) -> RenderInspect<'_> {
        let mut semantics = FxHashMap::default();
        if let Some(owner) = self.semantics_owner() {
            for (id, node) in owner.tree().iter() {
                if let Some(render) = node.source_render_id() {
                    semantics.entry(render).or_insert(id);
                }
            }
        }
        RenderInspect {
            tree: self.render_tree(),
            root: self.root_id(),
            semantics,
        }
    }
}

impl RenderInspect<'_> {
    /// The node a render link names in this tree: the link holds the name, which the tree
    /// resolves to its own id while the slot holds that count (ADR-0565 §4).
    fn render_id(&self, id: InspectId) -> Option<RenderId> {
        match id.link() {
            Link::Render(name) => self.tree.named(name),
            _ => None,
        }
    }
}

impl InspectTree for RenderInspect<'_> {
    type Node = RenderNode;

    fn root(&self) -> Option<InspectId> {
        self.root.map(InspectId::from)
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, RenderNode>> {
        let id = self.render_id(id)?;
        let node = self.tree.get(id)?;
        let rect = node.as_box().and_then(|entry| {
            let own = Rect::from_origin_size(Point::ZERO, entry.state().geometry()?);
            let Some(transform) = self.tree.child_transform(id, node) else {
                return Some(own.translate_offset(node.offset()));
            };
            let offset = node.offset();
            map_rect(
                &(Matrix4::translation(offset.dx, offset.dy, 0.0) * transform),
                own,
            )
            .ok()
        });
        Some(NodeView {
            object: node,
            rect,
            links: Links {
                render: Some(id.name()),
                semantics: self.semantics.get(&id).copied(),
                ..Links::default()
            },
        })
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        self.render_id(id)
            .and_then(|id| self.tree.get(id))
            .map_or_default(RenderNode::children)
            .iter()
            .map(|&child| child.into())
    }

    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        let Some(node) = self.render_id(id).and_then(|id| self.tree.get(id)) else {
            return;
        };
        out.field("protocol", node.protocol_name()).default("Box");
        match node {
            RenderNode::Box(entry) => {
                if let Some(constraints) = entry.state().constraints() {
                    // An unbounded maximum is infinity, which is what it is.
                    out.field("constraints_min_width", &constraints.min_width)
                        .unit(Unit::LogicalPx)
                        .level(Level::Detail);
                    out.field("constraints_min_height", &constraints.min_height)
                        .unit(Unit::LogicalPx)
                        .level(Level::Detail);
                    out.field("constraints_max_width", &constraints.max_width)
                        .unit(Unit::LogicalPx)
                        .level(Level::Detail);
                    out.field("constraints_max_height", &constraints.max_height)
                        .unit(Unit::LogicalPx)
                        .level(Level::Detail);
                }
                if let Some(size) = entry.state().geometry() {
                    out.field("size", &size).unit(Unit::LogicalPx);
                }
            }
            RenderNode::Sliver(entry) => {
                // `SliverConstraints` and `SliverGeometry` are twelve-field records with no single
                // `Value`; a typed split would rename the `geometry` fact that sliver assertions
                // read, so both stay described by their `Debug`.
                if let Some(constraints) = entry.state().constraints() {
                    #[expect(
                        deprecated,
                        reason = "SliverConstraints is a twelve-field record with no single typed value"
                    )]
                    out.value("constraints", Value::Debug(DebugField::new(constraints)))
                        .level(Level::Detail);
                }
                if let Some(geometry) = entry.state().geometry() {
                    #[expect(
                        deprecated,
                        reason = "SliverGeometry is a twelve-field record with no single typed value"
                    )]
                    out.value("geometry", Value::Debug(DebugField::new(&geometry)));
                }
            }
        }
        out.field("offset", &node.offset())
            .unit(Unit::LogicalPx)
            .default(&Offset::ZERO);
        for (name, set) in [
            ("needs_layout", node.needs_layout()),
            ("needs_paint", node.needs_paint()),
        ] {
            out.field(name, &set).level(Level::Detail).default(&false);
        }
        // What the layout computed beyond the geometry: a fact of the node like its size, and
        // not part of the configuration its own `inspect` writes. Written only once a layout
        // committed a geometry, as the size is, so a node no layout reached reports no layout
        // result. It runs the object's code, so it comes after every fact the tree writes
        // itself: a panic in it costs only its own.
        match node {
            RenderNode::Box(entry) if let Some(size) = node.laid_out_size() => {
                if let Some(object) = entry.try_render_object() {
                    object.inspect_layout(size, out);
                }
            }
            RenderNode::Sliver(entry) if let Some(size) = node.laid_out_size() => {
                if let Some(object) = entry.try_render_object() {
                    object.inspect_layout(size, out);
                }
            }
            RenderNode::Box(_) | RenderNode::Sliver(_) => {}
        }
    }
}
