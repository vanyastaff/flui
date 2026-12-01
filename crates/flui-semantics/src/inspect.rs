//! The semantics tree as the inspection model sees it ([`flui_foundation::inspect`]), as the
//! element, render and layer trees are: a node describes what assistive technology is told of
//! it, and the tree walks the nodes from the root in their children's order.
//!
//! A configuration writes its role, its names, the states it declares and the actions it offers,
//! and a render object that annotates its subtree writes them through it; a node writes its
//! configuration and its transform, and the tree gives its rect, as a fact, and its links.
//! Nothing a process mints is a field: no [`SemanticsId`], no accessibility id, no anchor, no
//! dirty flag. A relation, a collection, a numeric range, a scroll position and text content are
//! not described yet.

use flui_foundation::SemanticsId;
use flui_foundation::geometry::Axis;
use flui_foundation::inspect::{
    Fields, Inspect, InspectId, InspectTree, Link, Links, NodeView, ToValue, Value,
};

use crate::properties::HeadingLevel;
use crate::states::{AutoComplete, Current, HasPopup, Invalid, Toggled};
use crate::{SemanticsAction, SemanticsConfiguration, SemanticsNode, SemanticsRole, SemanticsTree};

impl Inspect for SemanticsConfiguration {
    fn kind(&self) -> &'static str {
        "SemanticsConfiguration"
    }

    /// Its role, its names, the states it declares and the actions it offers; each but the
    /// actions carries the value at which it says nothing, so a description that leaves
    /// defaults out keeps only what was annotated.
    fn inspect(&self, out: &mut Fields<'_>) {
        out.value(
            "role",
            Value::Variant {
                ty: "SemanticsRole",
                name: self.role().name(),
            },
        )
        .default_value(Value::Variant {
            ty: "SemanticsRole",
            name: SemanticsRole::default().name(),
        });
        out.field("label", &self.label()).default(&None::<&str>);
        out.field("value", &self.value()).default(&None::<&str>);
        out.field("hint", &self.hint()).default(&None::<&str>);
        out.field("tooltip", &self.tooltip()).default(&None::<&str>);
        out.field("placeholder", &self.placeholder())
            .default(&None::<&str>);
        out.field("heading_level", &self.heading_level())
            .default(&None::<HeadingLevel>);
        let states = self.states();
        out.field("toggled", &states.toggled())
            .default(&None::<Toggled>);
        out.field("selected", &states.selected())
            .default(&None::<bool>);
        out.field("expanded", &states.expanded())
            .default(&None::<bool>);
        out.field("enabled", &states.enabled())
            .default(&None::<bool>);
        out.field("read_only", &states.read_only())
            .default(&None::<bool>);
        out.field("focusable", &states.focusable())
            .default(&None::<bool>);
        out.field("focused", &states.focused())
            .default(&None::<bool>);
        out.field("hidden", &states.hidden()).default(&None::<bool>);
        out.field("modal", &states.modal()).default(&None::<bool>);
        out.field("required", &states.required())
            .default(&None::<bool>);
        out.field("busy", &states.busy()).default(&None::<bool>);
        out.field("invalid", &states.invalid())
            .default(&None::<Invalid>);
        out.field("current", &states.current())
            .default(&None::<Current>);
        out.field("has_popup", &states.has_popup())
            .default(&None::<HasPopup>);
        out.field("auto_complete", &states.auto_complete())
            .default(&None::<AutoComplete>);
        out.field("orientation", &states.orientation())
            .default(&None::<Axis>);
        out.field("scopes_route", &states.scopes_route())
            .default(&None::<bool>);
        out.field("names_route", &states.names_route())
            .default(&None::<bool>);
        let offered = self.effective_actions_as_bits();
        let actions = SemanticsAction::ALL
            .iter()
            .filter(|action| offered & action.value() != 0)
            .map(|action| Value::Variant {
                ty: "SemanticsAction",
                name: action.name(),
            })
            .collect::<Vec<Value<'static>>>();
        out.field("actions", &actions);
    }
}

impl Inspect for SemanticsNode {
    fn kind(&self) -> &'static str {
        "SemanticsNode"
    }

    /// What its configuration says ([`SemanticsConfiguration`]'s description), then its
    /// transform.
    fn inspect(&self, out: &mut Fields<'_>) {
        self.config().inspect(out);
        out.field("transform", &self.transform());
    }
}

impl InspectTree for SemanticsTree {
    type Node = SemanticsNode;

    fn root(&self) -> Option<InspectId> {
        SemanticsTree::root(self).map(InspectId::from)
    }

    fn node(&self, id: InspectId) -> Option<NodeView<'_, SemanticsNode>> {
        let Link::Semantics(id) = id.link() else {
            return None;
        };
        let node = self.get(id)?;
        Some(NodeView {
            object: node,
            // A node's rect is in the space its `transform` maps to its parent's, not its
            // parent's coordinates: it is a fact of the node, not the view's bounds.
            rect: None,
            links: Links {
                render: node.source_render_id(),
                semantics: Some(id),
                ..Links::default()
            },
        })
    }

    fn children(&self, id: InspectId) -> impl Iterator<Item = InspectId> + '_ {
        let children: &[SemanticsId] = match id.link() {
            Link::Semantics(id) => SemanticsTree::children(self, id).unwrap_or_default(),
            _ => &[],
        };
        children.iter().copied().map(InspectId::from)
    }

    /// Its rect, as the node keeps it.
    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        if let Link::Semantics(id) = id.link()
            && let Some(node) = self.get(id)
        {
            out.field("rect", &node.rect());
        }
    }
}

impl ToValue for HeadingLevel {
    fn to_value(&self) -> Value<'_> {
        Value::Int(i64::from(self.get()))
    }
}

/// A fieldless enum of this crate described by its variant's name.
macro_rules! variant_value {
    ($ty:ident { $($variant:ident),+ $(,)? }) => {
        impl ToValue for $ty {
            fn to_value(&self) -> Value<'_> {
                Value::Variant {
                    ty: stringify!($ty),
                    name: match self {
                        $(Self::$variant => stringify!($variant),)+
                    },
                }
            }
        }
    };
}

variant_value!(Toggled { Off, On, Mixed });
variant_value!(Invalid {
    False,
    True,
    Grammar,
    Spelling
});
variant_value!(Current {
    Page,
    Step,
    Location,
    Date,
    Time,
    True
});
variant_value!(HasPopup {
    Menu,
    ListBox,
    Tree,
    Grid,
    Dialog
});
variant_value!(AutoComplete { Inline, List, Both });
