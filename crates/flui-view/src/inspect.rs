//! The element tree as an [`InspectTree`] (ADR-0242), each element with the children it owns: the
//! ones it built, then the rows a lazy host such as a list keeps in its child manager.
//!
//! A node is an element, named by its generational [`ElementId`] (`v3`, `v3.2` after the slot
//! is reused), so an id from before a removal answers
//! [`SnapshotError::Gone`](flui_foundation::inspect::SnapshotError::Gone) rather than another
//! element. Its kind is the view that created it (`Padding`, with any type arguments); the tree
//! adds the element's own facts (its element kind, the module of its view, key, lifecycle,
//! dirtiness), and the view adds its configuration through
//! [`View::inspect`](crate::View::inspect). An element that owns a render object links to it.

use flui_foundation::ElementId;
use flui_foundation::inspect::{
    DebugField, Fields, Inspect, InspectId, InspectTree, Level, Link, Links, NodeView, ToValue,
    Value, kind_args_of, kind_of, module_of,
};

use crate::element::Lifecycle;
use crate::element::child_manager::ChildManagerRegistry;
use crate::tree::ElementTree;
use crate::view::ElementBase;

impl ToValue for Lifecycle {
    fn to_value(&self) -> Value<'_> {
        Value::Variant {
            ty: "Lifecycle",
            name: match self {
                Self::Initial => "Initial",
                Self::Active => "Active",
                Self::Inactive => "Inactive",
                Self::Defunct => "Defunct",
            },
        }
    }
}

impl Inspect for dyn ElementBase {
    fn kind(&self) -> &'static str {
        kind_of(self.view_type_name())
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        kind_args_of(self.view_type_name(), args);
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.inspect_view(out);
    }
}

fn element_id(tree: &ElementTree, id: InspectId) -> Option<ElementId> {
    match id.link() {
        Link::Element(name) => tree.named(name),
        _ => None,
    }
}

/// An element tree with the managers of its lazy hosts, which hold the rows the tree does not
/// list among a host's children.
pub(crate) struct ElementInspect<'a> {
    pub(crate) tree: &'a ElementTree,
    pub(crate) managers: &'a ChildManagerRegistry,
}

impl InspectTree for ElementInspect<'_> {
    type Node = dyn ElementBase;

    fn root(&self) -> Option<InspectId> {
        self.tree.root().map(InspectId::from)
    }

    /// `None` for an element that is building, which the tree holds out of its slot.
    fn node(&self, id: InspectId) -> Option<NodeView<'_, dyn ElementBase>> {
        let id = element_id(self.tree, id)?;
        let element = self.tree.get(id)?.element_opt()?;
        Some(NodeView {
            object: element,
            rect: None,
            links: Links {
                element: Some(id.name()),
                render: element.render_id().map(flui_foundation::RenderId::name),
                ..Links::default()
            },
        })
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        let mut children = Vec::new();
        if let Some(id) = element_id(self.tree, id) {
            self.tree
                .extend_owned_children(id, self.managers, &mut children);
        }
        children.into_iter().map(InspectId::from)
    }

    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        let Some((node_id, node)) =
            element_id(self.tree, id).and_then(|id| Some((id, self.tree.get(id)?)))
        else {
            return;
        };
        let Some(element) = node.element_opt() else {
            return;
        };
        out.field("element", element.debug_kind());
        out.field("module", module_of(element.view_type_name()))
            .level(Level::Detail);
        if let Some(key) = node.key() {
            #[expect(
                deprecated,
                reason = "a view Key is an open set of user key types with no typed value"
            )]
            out.value("key", Value::Debug(DebugField::new(&key)));
        }
        out.field("lifecycle", &element.lifecycle())
            .default(&Lifecycle::Active);
        out.field("dirty", &element.is_dirty())
            .level(Level::Detail)
            .default(&false);
        out.field("depth", &node.depth()).level(Level::Debug);
        out.field("slot", &node.slot()).level(Level::Debug);
        if let Some(slot) = node
            .parent()
            .and_then(|parent| self.tree.get(parent)?.element_opt()?.lazy_slot_of(node_id))
        {
            out.field("lazy_slot", &format!("{slot:?}"))
                .level(Level::Debug);
        }
        if let Some(site) = element.creation_site().location() {
            out.field("created_at", &site.to_string())
                .level(Level::Debug);
        }
        if let Some(site) = element.declared_at().location() {
            out.field("declared_at", &site.to_string())
                .level(Level::Debug);
        }
    }
}
