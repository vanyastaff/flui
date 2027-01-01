//! The semantics tree as the inspection model sees it ([`flui_foundation::inspect`]), as the
//! element, render and layer trees are: a node describes what assistive technology is told of
//! it, and the tree walks the nodes from the root in their children's order.
//!
//! A configuration writes everything it publishes: the attributes are taken apart field by field,
//! so one that is added does not compile until it is described. Beside them it writes what decides
//! how its subtree is numbered and selected, the focus node it stands for, and the actions and
//! custom actions it offers; a render object that annotates its subtree writes them through it. A
//! node writes its configuration, and the tree gives its rect, the rect a reveal scrolls to and
//! whether it clips its children, as facts, and its links.
//!
//! What a process mints is written by who shares it ([`SharedObject`]) and never by its value: an
//! anchor, the focus node, the host of a lazy collection and a native view. So a relation reads as
//! the number of the anchor its target declares. Left out are the ids a presentation gives the
//! nodes and their text runs, and a node's dirty flag.

use std::num::{NonZeroU32, NonZeroUsize};

use flui_foundation::geometry::{Axis, AxisDirection};
use flui_foundation::inspect::{
    Fields, Inspect, InspectId, InspectTree, Link, Links, NodeView, SharedObject, ToValue, Value,
};
use flui_foundation::{RenderId, SemanticsId, TextDirection};

use crate::attributes::{RareAttributes, SemanticsAttributes};
use crate::collection::Collection;
use crate::properties::HeadingLevel;
use crate::states::{AutoComplete, Current, HasPopup, Invalid, States, Toggled};
use crate::{
    CellPosition, DocumentSelection, LiveSetting, NumericRange, SemanticsAction, SemanticsAnchor,
    SemanticsCollection, SemanticsCollectionKind, SemanticsCollectionOrigin,
    SemanticsConfiguration, SemanticsIndexOrigin, SemanticsNode, SemanticsRelation, SemanticsRole,
    SemanticsTree, SetSize, SortDirection, TableShape, TextContent,
};

impl Inspect for SemanticsConfiguration {
    fn kind(&self) -> &'static str {
        "SemanticsConfiguration"
    }

    /// What the module describes of a configuration. A field carries the value at which it says
    /// nothing, so a description that leaves defaults out keeps only what was annotated, and one
    /// that belongs to a part the node does not have (a table, a text) is written with that part.
    /// The two lists of actions are always written.
    fn inspect(&self, out: &mut Fields<'_>) {
        self.attributes().inspect(out);
        if let Some(collection) = self.collection() {
            inspect_lazy_collection(collection, self.collection_origin(), out);
        }
        let index_origin = self.index_origin().map(|origin| match origin {
            SemanticsIndexOrigin::Authored => Value::Variant {
                ty: "SemanticsIndexOrigin",
                name: "Authored",
            },
            SemanticsIndexOrigin::Collection(host) => Value::Shared(SharedObject::minted(
                "SemanticsCollection",
                host.name().as_u64(),
            )),
        });
        out.field("index_origin", &index_origin)
            .default(&None::<Value<'static>>);
        let focus_node = self
            .focus_node()
            .map(|node| Value::Shared(SharedObject::minted("FocusNode", node.get())));
        out.field("focus_node", &focus_node)
            .default(&None::<Value<'static>>);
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

impl SemanticsAttributes {
    fn inspect(&self, out: &mut Fields<'_>) {
        let Self {
            states,
            live,
            live_atomic,
            label,
            value,
            hint,
            identifier,
            text_direction,
            text,
            heading_level,
            role,
            collection,
            numeric_range,
            rare: _,
        } = self;
        out.value("role", role_value(*role))
            .default_value(role_value(SemanticsRole::default()));
        out.field("label", &label.as_deref()).default(&None::<&str>);
        out.field("value", &value.as_deref()).default(&None::<&str>);
        out.field("hint", &hint.as_deref()).default(&None::<&str>);
        out.field("identifier", &identifier.as_deref())
            .default(&None::<&str>);
        out.field("heading_level", heading_level)
            .default(&None::<HeadingLevel>);
        out.field("text_direction", &text_direction.map(direction_value))
            .default(&None::<Value<'static>>);
        states.inspect(out);
        out.field("live_region", live).default(&None::<LiveSetting>);
        out.field("live_atomic", live_atomic).default(&None::<bool>);
        collection.inspect(out);
        if let Some(range) = numeric_range {
            range.inspect(out);
        }
        self.rare().inspect(out);
        if let Some(text) = text {
            text.inspect(out);
        }
    }
}

impl RareAttributes {
    fn inspect(&self, out: &mut Fields<'_>) {
        let Self {
            tooltip,
            placeholder,
            fallback_label,
            keyboard_shortcut,
            language,
            words_language,
            url,
            native_view,
            role_description,
            // Written with the actions, which say whether they are offered.
            custom_actions: _,
            scroll_position,
            scroll_axis_direction,
            scroll_extent_max,
            scroll_extent_min,
            document_selection,
            hosted_runs,
            anchors,
            relations,
        } = self;
        for (name, text) in [
            ("tooltip", tooltip),
            ("placeholder", placeholder),
            ("fallback_label", fallback_label),
            ("keyboard_shortcut", keyboard_shortcut),
            ("language", language),
            ("words_language", words_language),
            ("url", url),
            ("role_description", role_description),
        ] {
            out.field(name, &text.as_deref()).default(&None::<&str>);
        }
        let native_view =
            native_view.map(|view| Value::Shared(SharedObject::minted("NativeView", view.get())));
        out.field("native_view", &native_view)
            .default(&None::<Value<'static>>);
        out.field("scroll_position", scroll_position)
            .default(&None::<f64>);
        out.field("scroll_axis_direction", scroll_axis_direction)
            .default(&None::<AxisDirection>);
        out.field("scroll_extent_min", scroll_extent_min)
            .default(&None::<f64>);
        out.field("scroll_extent_max", scroll_extent_max)
            .default(&None::<f64>);
        if let Some(selection) = document_selection {
            selection.inspect(out);
        }
        if let Some(runs) = hosted_runs {
            out.field("hosted_runs_start", &runs.start);
            out.field("hosted_runs_end", &runs.end);
        }
        if !anchors.is_empty() {
            out.field("anchors", &anchors.as_slice());
        }
        for (at, (relation, _)) in relations.iter().enumerate() {
            if relations[..at]
                .iter()
                .any(|(earlier, _)| earlier == relation)
            {
                continue;
            }
            let targets = relations
                .iter()
                .filter(|(declared, _)| declared == relation)
                .map(|(_, anchor)| anchor)
                .collect::<Vec<&SemanticsAnchor>>();
            out.field(relation_name(*relation), &targets);
        }
    }
}

impl States {
    fn inspect(&self, out: &mut Fields<'_>) {
        let Self {
            toggled,
            selected,
            expanded,
            enabled,
            read_only,
            focusable,
            focused,
            hidden,
            modal,
            required,
            busy,
            invalid,
            current,
            has_popup,
            auto_complete,
            orientation,
            scopes_route,
            names_route,
        } = self;
        out.field("toggled", toggled).default(&None::<Toggled>);
        for (name, state) in [
            ("selected", selected),
            ("expanded", expanded),
            ("enabled", enabled),
            ("read_only", read_only),
            ("focusable", focusable),
            ("focused", focused),
            ("hidden", hidden),
            ("modal", modal),
            ("required", required),
            ("busy", busy),
            ("scopes_route", scopes_route),
            ("names_route", names_route),
        ] {
            out.field(name, state).default(&None::<bool>);
        }
        out.field("invalid", invalid).default(&None::<Invalid>);
        out.field("current", current).default(&None::<Current>);
        out.field("has_popup", has_popup).default(&None::<HasPopup>);
        out.field("auto_complete", auto_complete)
            .default(&None::<AutoComplete>);
        out.field("orientation", orientation).default(&None::<Axis>);
    }
}

impl Collection {
    fn inspect(&self, out: &mut Fields<'_>) {
        let Self {
            position_in_set,
            set_size,
            level,
            table,
            cell,
            row,
            sort,
            multiselectable,
        } = self;
        out.field("position_in_set", position_in_set)
            .default(&None::<usize>);
        out.field("size_of_set", set_size).default(&None::<SetSize>);
        out.field("level", &level.map(NonZeroU32::get))
            .default(&None::<u32>);
        if let Some(table) = table {
            table.inspect(out);
        }
        if let Some(cell) = cell {
            cell.inspect(out);
        }
        out.field("row_index", &row.map(NonZeroUsize::get))
            .default(&None::<usize>);
        out.field("sort_direction", sort)
            .default(&None::<SortDirection>);
        out.field("multiselectable", multiselectable)
            .default(&None::<bool>);
    }
}

impl TableShape {
    fn inspect(self, out: &mut Fields<'_>) {
        out.field("table_rows", &self.rows());
        out.field("table_columns", &self.columns());
    }
}

impl CellPosition {
    fn inspect(self, out: &mut Fields<'_>) {
        out.field("cell_row", &self.row().get());
        out.field("cell_column", &self.column().get());
        out.field("cell_row_span", &self.row_span().get())
            .default(&1_usize);
        out.field("cell_column_span", &self.column_span().get())
            .default(&1_usize);
    }
}

impl NumericRange {
    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("range_value", &self.value());
        out.field("range_min", &self.min());
        out.field("range_max", &self.max());
        out.field("range_step", &self.step());
        out.field("range_jump", &self.jump()).default(&None::<f64>);
    }
}

impl DocumentSelection {
    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("document_selection_anchor", self.anchor().text());
        out.field("document_selection_anchor_byte", &self.anchor().byte());
        out.field("document_selection_focus", self.focus().text());
        out.field("document_selection_focus_byte", &self.focus().byte());
    }
}

impl TextContent {
    /// The runs as columns: an item of each `text_run` list for a run, and of each
    /// `text_character` list for a character of any run. A word starts at a character counted from
    /// the start of the text.
    fn inspect(&self, out: &mut Fields<'_>) {
        let runs = self.runs();
        let texts: Vec<&str> = runs.clone().map(|run| run.text()).collect();
        out.field("text_runs", &texts);
        let starts: Vec<usize> = runs.clone().map(|run| run.byte_range().start).collect();
        out.field("text_run_starts", &starts);
        let lines: Vec<usize> = runs.clone().map(|run| run.line()).collect();
        out.field("text_run_lines", &lines);
        let directions: Vec<Value<'static>> = runs
            .clone()
            .map(|run| direction_value(run.direction()))
            .collect();
        out.field("text_run_directions", &directions);
        let rects: Vec<_> = runs.clone().map(|run| run.rect()).collect();
        out.field("text_run_rects", &rects);
        let lengths: Vec<u8> = runs
            .clone()
            .flat_map(|run| run.character_lengths().iter().copied())
            .collect();
        out.field("text_character_lengths", &lengths);
        let positions: Vec<f32> = runs
            .clone()
            .flat_map(|run| run.character_positions().iter().copied())
            .collect();
        out.field("text_character_positions", &positions);
        let widths: Vec<f32> = runs
            .clone()
            .flat_map(|run| run.character_widths().iter().copied())
            .collect();
        out.field("text_character_widths", &widths);
        let mut characters = 0;
        let mut word_starts: Vec<usize> = Vec::new();
        for run in runs {
            word_starts.extend(
                run.word_starts()
                    .iter()
                    .map(|&start| characters + usize::from(start)),
            );
            characters += run.character_count();
        }
        out.field("text_word_starts", &word_starts);
        if let Some(selection) = self.selection() {
            out.field("text_selection_anchor_run", &selection.anchor.run);
            out.field(
                "text_selection_anchor_character",
                &selection.anchor.character,
            );
            out.field("text_selection_focus_run", &selection.focus.run);
            out.field("text_selection_focus_character", &selection.focus.character);
        }
    }
}

fn inspect_lazy_collection(
    collection: SemanticsCollection,
    origin: Option<SemanticsCollectionOrigin>,
    out: &mut Fields<'_>,
) {
    out.field("collection", &collection.kind());
    out.field("collection_count", &collection.count());
    out.field("collection_origin", &origin);
}

fn role_value(role: SemanticsRole) -> Value<'static> {
    Value::Variant {
        ty: "SemanticsRole",
        name: role.name(),
    }
}

fn direction_value(direction: TextDirection) -> Value<'static> {
    Value::Variant {
        ty: "TextDirection",
        name: match direction {
            TextDirection::Ltr => "Ltr",
            TextDirection::Rtl => "Rtl",
        },
    }
}

/// The field that lists the anchors of the nodes `relation` leads to.
const fn relation_name(relation: SemanticsRelation) -> &'static str {
    match relation {
        SemanticsRelation::LabelledBy => "labelled_by",
        SemanticsRelation::Controls => "controls",
        SemanticsRelation::DescribedBy => "described_by",
        SemanticsRelation::Details => "details",
        SemanticsRelation::FlowTo => "flow_to",
        SemanticsRelation::ErrorMessage => "error_message",
        SemanticsRelation::ActiveDescendant => "active_descendant",
    }
}

/// The number of members, or `Unknown`.
impl ToValue for SetSize {
    fn to_value(&self) -> Value<'_> {
        match self {
            Self::Known(count) => Value::Uint(*count as u64),
            Self::Unknown => Value::Variant {
                ty: "SetSize",
                name: "Unknown",
            },
        }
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
variant_value!(SortDirection {
    Ascending,
    Descending,
    Other
});
variant_value!(SemanticsCollectionKind { List, Grid, Tree });
variant_value!(SemanticsCollectionOrigin { Authored, Lazy });
