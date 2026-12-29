//! The semantics tree as the inspection model sees it ([`flui_foundation::inspect`]), as the
//! element, render and layer trees are: a node describes what assistive technology is told of
//! it, and the tree walks the nodes from the root in their children's order.
//!
//! A configuration writes its role, its names, the states it declares, its live region, its
//! place in a set and its row, its scroll position, whether it blocks the siblings before it or
//! makes document selections, and the actions and custom actions it offers; a render object that
//! annotates its subtree writes them through it. A node writes its configuration and its
//! transform, and the tree gives its rect, the rect a reveal scrolls to and whether it clips its
//! children, as facts, and its links. Nothing a process mints is a field: no [`SemanticsId`], no
//! accessibility id, no anchor, no dirty flag.
//!
//! Not described yet, so a change to one alone moves no record: relations, the collection and
//! its collection and index origins, table shape and cell position, the size of a set, the
//! sort direction, the numeric range, the scroll direction, text content, the document
//! selection, the hosted runs and the focus node.

use std::num::{NonZeroU32, NonZeroUsize};

use flui_foundation::geometry::Axis;
use flui_foundation::inspect::{
    Fields, Inspect, InspectId, InspectTree, Link, Links, NodeView, ToValue, Value,
};
use flui_foundation::{NativeViewId, RenderId, SemanticsId, TextDirection};

use crate::properties::HeadingLevel;
use crate::states::{AutoComplete, Current, HasPopup, Invalid, Toggled};
use crate::{
    LiveSetting, SemanticsAction, SemanticsConfiguration, SemanticsNode, SemanticsRole,
    SemanticsTree,
};

impl Inspect for SemanticsConfiguration {
    fn kind(&self) -> &'static str {
        "SemanticsConfiguration"
    }

    /// What the module describes of a configuration; each field but the two lists of actions
    /// carries the value at which it says nothing, so a description that leaves defaults out
    /// keeps only what was annotated.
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
        out.field("fallback_label", &self.fallback_label())
            .default(&None::<&str>);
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
        out.field("live_region", &self.live_region())
            .default(&None::<LiveSetting>);
        out.field("live_atomic", &self.live_atomic())
            .default(&None::<bool>);
        out.field("identifier", &self.identifier())
            .default(&None::<&str>);
        out.field("role_description", &self.role_description())
            .default(&None::<&str>);
        out.field("keyboard_shortcut", &self.keyboard_shortcut())
            .default(&None::<&str>);
        out.field("language", &self.language())
            .default(&None::<&str>);
        out.field("url", &self.url()).default(&None::<&str>);
        out.field("native_view", &self.native_view().map(NativeViewId::get))
            .default(&None::<u64>);
        let direction = self.text_direction().map(|direction| Value::Variant {
            ty: "TextDirection",
            name: match direction {
                TextDirection::Ltr => "Ltr",
                TextDirection::Rtl => "Rtl",
            },
        });
        out.field("text_direction", &direction)
            .default(&None::<Value<'static>>);
        out.field("position_in_set", &self.position_in_set())
            .default(&None::<usize>);
        out.field("row_index", &self.row_index().map(NonZeroUsize::get))
            .default(&None::<usize>);
        out.field("level", &self.level().map(NonZeroU32::get))
            .default(&None::<u32>);
        out.field("multiselectable", &self.multiselectable())
            .default(&None::<bool>);
        out.field("scroll_position", &self.scroll_position())
            .default(&None::<f64>);
        out.field("scroll_extent_min", &self.scroll_extent_min())
            .default(&None::<f64>);
        out.field("scroll_extent_max", &self.scroll_extent_max())
            .default(&None::<f64>);
        out.field("blocks_previous_siblings", &self.blocks_previous_siblings())
            .default(&false);
        out.field(
            "makes_document_selections",
            &self.makes_document_selections(),
        )
        .default(&false);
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
        let custom_actions = self
            .effective_custom_actions()
            .map(|(_, label)| label)
            .collect::<Vec<&str>>();
        out.field("custom_actions", &custom_actions);
    }
}

impl Inspect for SemanticsNode {
    fn kind(&self) -> &'static str {
        "SemanticsNode"
    }

    /// What its configuration says ([`SemanticsConfiguration`]'s description).
    fn inspect(&self, out: &mut Fields<'_>) {
        self.config().inspect(out);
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
            // A node's rect is in a space of its own, which its ancestors' origins place:
            // `facts` says where it lies in the window.
            rect: None,
            links: Links {
                render: node.source_render_id().map(RenderId::name),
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

    /// Its geometry in the window, whichever nodes' origins add up to it: its rect, the
    /// unclipped rect a reveal scrolls to, and whether it clips its children.
    fn facts(&self, id: InspectId, out: &mut Fields<'_>) {
        if let Link::Semantics(id) = id.link()
            && let Some(node) = self.get(id)
        {
            let origin = self.window_origin(id);
            out.field("rect", &node.rect().translate_offset(origin));
            out.field("reveal_rect", &node.reveal_rect().translate_offset(origin));
            out.field("clips_children", &node.clips_children())
                .default(&false);
            out.field("popup_page", &node.is_popup_page())
                .default(&false);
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
variant_value!(LiveSetting {
    Off,
    Polite,
    Assertive
});
