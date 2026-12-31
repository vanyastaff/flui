use std::cell::RefCell;
use std::num::NonZeroU32;
use std::rc::Rc;

use flui_foundation::geometry::Rect as LogicalRect;
use flui_foundation::{RenderId, SemanticsId};
use flui_protocol::tree::{Place, outline};

use super::*;
use crate::accesskit_translation::resolve_role;
use crate::configuration::SemanticsConfiguration;
use crate::node::SemanticsNode;
use crate::role::SemanticsRole;
use crate::run_alone::RunAlone as _;

fn render_id(index: u32) -> RenderId {
    RenderId::fixture(
        index,
        flui_foundation::generation::Count::try_from(
            NonZeroU32::new(3).expect("a fixture count is non-zero"),
        )
        .expect("a fixture count is within its width"),
    )
}

/// The wire handle of the fixture node built from `render_id(index)`.
fn e(index: u32) -> ElementId {
    ElementId::from_u64(AccessibilityNodeId::from(render_id(index)).as_u64())
        .expect("an accessibility id is non-zero")
}

fn noop() -> crate::SemanticsActionHandler {
    crate::SemanticsActionHandler::new(|_| {})
}

fn placement() -> Placement {
    Placement::new(
        DevicePixelRatio::try_new(2.0).expect("2 is a ratio"),
        WindowId::nth(1).expect("non-zero"),
    )
}

/// A semantics owner assembled by hand, one node per call.
struct Fixture {
    owner: SemanticsOwner,
}

impl Fixture {
    fn new() -> Self {
        Self {
            owner: SemanticsOwner::new_without_callback(),
        }
    }

    fn add(
        &mut self,
        parent: Option<SemanticsId>,
        index: u32,
        configure: impl FnOnce(&mut SemanticsConfiguration),
    ) -> SemanticsId {
        let mut node = SemanticsNode::new().with_source_render_id(render_id(index));
        node.set_rect(LogicalRect::from_xywh(0.0, 0.0, 100.0, 50.0));
        configure(node.config_mut());
        let id = self.owner.insert(node);
        match parent {
            Some(parent) => self.owner.add_child(parent, id),
            None => self.owner.set_root(Some(id)),
        }
        id
    }

    fn read(&self, query: &ReadQuery) -> Tree {
        self.owner
            .read_wire(query, placement())
            .expect("the fixture tree reads")
    }

    fn only(&self, element: ElementId) -> Node {
        let tree = self.read(&ReadQuery::new().root(element));
        at(&tree, &[]).node().clone()
    }
}

/// The node a path of child indexes leads to from `tree`'s root.
fn at<'t>(tree: &'t Tree, path: &[usize]) -> Place<'t, Node> {
    path.iter()
        .fold(tree.nodes.first().expect("a root"), |node, &index| {
            node.children().nth(index).expect("a child of that index")
        })
}

fn published_role(role: SemanticsRole, label: bool) -> accesskit::Role {
    let attrs = crate::attributes::SemanticsAttributes {
        role,
        label: label.then(|| "label".into()),
        ..Default::default()
    };
    resolve_role(&attrs, 0)
}

/// ADR-0095's "Mapping pinned": every semantics role reads as a wire role
/// other than `unknown`, except `none`, which declares no role and publishes
/// a `GenericContainer` the wire lifts into its parent rather than naming, and
/// `generic` and `presentation`, which declare a node to mean nothing.
#[test]
fn every_role_but_none_reads_as_a_wire_role() {
    for &role in SemanticsRole::ALL {
        let published = published_role(role, false);
        if matches!(
            role,
            SemanticsRole::None | SemanticsRole::Generic | SemanticsRole::Presentation
        ) {
            assert_eq!(
                published,
                accesskit::Role::GenericContainer,
                "{role} has no wire node of its own"
            );
            continue;
        }
        assert_ne!(published, accesskit::Role::GenericContainer, "{role}");
        assert_ne!(
            wire_role(published),
            Role::Unknown,
            "{role} publishes {published:?}, which reads as unknown"
        );
    }
}

/// The interactive roles read as the role UI Automation reports for them: a
/// multi-line field is an `Edit` like any other, a heading `Text` restored by
/// its ARIA role, and a named node without a role is static text.
#[test]
fn every_interactive_role_reads_as_the_role_uia_reports() {
    use SemanticsRole as S;
    let table: &[(SemanticsRole, bool, Role)] = &[
        (S::Button, false, Role::Button),
        (S::Link, false, Role::Link),
        (S::TextInput, false, Role::TextInput),
        (S::MultilineTextInput, false, Role::TextInput),
        (S::PasswordInput, false, Role::PasswordInput),
        (S::Slider, false, Role::Slider),
        (S::Image, false, Role::Image),
        (S::Heading, false, Role::Heading),
        (S::CheckBox, false, Role::CheckBox),
        (S::RadioButton, false, Role::RadioButton),
        (S::Switch, false, Role::Switch),
        (S::None, true, Role::Label),
    ];
    for &(role, label, expected) in table {
        let published = published_role(role, label);
        assert_eq!(
            wire_role(published),
            expected,
            "{role} (label: {label}) publishes {published:?}"
        );
    }
}

/// Every AccessKit role FLUI publishes, with the UI Automation control type
/// `accesskit_windows` 0.35 gives it (`node.rs` `control_type`) and the role
/// that control type is in the vocabulary of ADR-0080, with the ARIA roles and the password and
/// dialog marks published beside it. Transcribed from those
/// sources, not derived from `wire_role`.
/// The table below and `wire_role` were transcribed from one release of
/// `accesskit_windows`, which this crate cannot depend on. Bumping the adapter
/// fails here until the transcription is checked against the new release and
/// [`WIRE_ROLE_TRANSCRIBED_FROM`] moves with it.
#[test]
fn the_role_fold_was_transcribed_from_the_locked_windows_adapter() {
    assert_eq!(
        crate::accesskit_translation::coverage_matrix::locked_versions("accesskit_windows"),
        [WIRE_ROLE_TRANSCRIBED_FROM],
        "the workspace locks a different accesskit_windows: re-check `wire_role`, \
         `offers_selection_item`, `reads_selected` and the table in \
         `wire_role_matches_the_windows_adapter_for_every_role_flui_publishes` against it, \
         then update WIRE_ROLE_TRANSCRIBED_FROM"
    );
}

#[test]
fn wire_role_matches_the_windows_adapter_for_every_role_flui_publishes() {
    use accesskit::Role as A;
    let table: &[(A, &str, Role)] = &[
        (A::AlertDialog, "Window, IsDialog", Role::Dialog),
        (A::Dialog, "Window, IsDialog", Role::Dialog),
        (A::Window, "Window", Role::Window),
        (A::Tab, "TabItem", Role::Tab),
        (A::TabList, "Tab", Role::TabList),
        (A::TabPanel, "Pane", Role::Pane),
        (A::ScrollView, "Pane", Role::Pane),
        (A::Keyboard, "Pane", Role::Pane),
        (A::Table, "Table", Role::Table),
        (A::Cell, "DataItem, aria cell", Role::Cell),
        (A::Row, "DataItem, aria row", Role::Row),
        (
            A::ColumnHeader,
            "DataItem, aria columnheader",
            Role::ColumnHeader,
        ),
        (A::RadioGroup, "Group", Role::Group),
        (A::Complementary, "Group", Role::Group),
        (A::ContentInfo, "Group", Role::Group),
        (A::Main, "Group", Role::Group),
        (A::Navigation, "Group", Role::Group),
        (A::Region, "Group", Role::Group),
        (A::Form, "Group", Role::Group),
        (A::Heading, "Text, aria heading", Role::Heading),
        (A::GenericContainer, "Group", Role::Group),
        (A::Menu, "Menu", Role::Menu),
        (A::MenuBar, "MenuBar", Role::MenuBar),
        (A::MenuItem, "MenuItem", Role::MenuItem),
        (A::MenuItemCheckBox, "CheckBox", Role::CheckBox),
        (A::MenuItemRadio, "RadioButton", Role::RadioButton),
        (A::Alert, "Text", Role::Label),
        (A::Label, "Text", Role::Label),
        (A::Status, "StatusBar", Role::Status),
        (A::List, "List", Role::List),
        (A::ListItem, "ListItem", Role::ListItem),
        (A::SpinButton, "Spinner", Role::SpinButton),
        (A::ComboBox, "ComboBox", Role::ComboBox),
        (A::Tooltip, "ToolTip", Role::Tooltip),
        (A::ProgressIndicator, "ProgressBar", Role::ProgressIndicator),
        (A::Switch, "Button, aria switch", Role::Switch),
        (A::CheckBox, "CheckBox", Role::CheckBox),
        (A::RadioButton, "RadioButton", Role::RadioButton),
        (A::Button, "Button", Role::Button),
        (A::Link, "Hyperlink", Role::Link),
        (A::TextInput, "Edit", Role::TextInput),
        (A::MultilineTextInput, "Edit", Role::TextInput),
        (A::PasswordInput, "Edit, IsPassword", Role::PasswordInput),
        (A::Slider, "Slider", Role::Slider),
        (A::Image, "Image", Role::Image),
        (A::ScrollBar, "ScrollBar", Role::ScrollBar),
        (A::Splitter, "Separator", Role::Splitter),
        (A::SearchInput, "Edit", Role::TextInput),
        (A::EmailInput, "Edit", Role::TextInput),
        (A::NumberInput, "Edit", Role::TextInput),
        (A::PhoneNumberInput, "Edit", Role::TextInput),
        (A::UrlInput, "Edit", Role::TextInput),
        (A::DateInput, "Edit", Role::TextInput),
        (A::TimeInput, "Edit", Role::TextInput),
        (A::ListBox, "List", Role::List),
        (A::ListBoxOption, "ListItem", Role::ListItem),
        (A::Tree, "Tree", Role::Tree),
        (A::TreeItem, "TreeItem", Role::TreeItem),
        (A::TreeGrid, "DataGrid", Role::Grid),
        (A::Grid, "DataGrid", Role::Grid),
        (A::GridCell, "DataItem, aria gridcell", Role::GridCell),
        (A::Toolbar, "ToolBar", Role::Toolbar),
        (A::RowGroup, "Group", Role::Group),
        (A::RowHeader, "DataItem, aria rowheader", Role::RowHeader),
        (A::Paragraph, "Group", Role::Group),
        (A::Figure, "Group", Role::Group),
        (A::Caption, "Text", Role::Label),
        (A::Article, "Group", Role::Group),
        (A::Feed, "Group", Role::Group),
        (A::Group, "Group", Role::Group),
        (A::Note, "Group", Role::Group),
        (A::Blockquote, "Group", Role::Group),
        (A::Code, "Text", Role::Label),
        (A::Emphasis, "Text", Role::Label),
        (A::Strong, "Text", Role::Label),
        (A::ContentInsertion, "Group", Role::Group),
        (A::ContentDeletion, "Group", Role::Group),
        (A::Term, "ListItem", Role::ListItem),
        (A::Definition, "Group", Role::Group),
        (A::Time, "Text", Role::Label),
        (A::Math, "Group", Role::Group),
        (A::Meter, "ProgressBar", Role::ProgressIndicator),
        (A::Document, "Document", Role::Document),
        (A::Application, "Pane", Role::Pane),
        (A::Banner, "Group", Role::Group),
        (A::Search, "Group", Role::Group),
        (A::Log, "Group", Role::Group),
        (A::Marquee, "Text", Role::Label),
        (A::Timer, "Pane", Role::Pane),
        (A::Pane, "Pane", Role::Pane),
    ];

    // What FLUI publishes: every role, static text, a bare container, and
    // the root's window.
    let mut published: Vec<A> = SemanticsRole::ALL
        .iter()
        .map(|&role| published_role(role, false))
        .collect();
    published.push(published_role(SemanticsRole::None, true));
    published.push(A::Window);

    for role in &published {
        assert!(
            table.iter().any(|(listed, _, _)| listed == role),
            "FLUI publishes {role:?}, which the table does not pin"
        );
    }
    for &(role, control_type, expected) in table {
        assert_eq!(
            wire_role(role),
            expected,
            "{role:?} is UI Automation's {control_type}"
        );
    }
}

/// Every tool of the ADR-0080 wire vocabulary, as accesskit_windows 0.35.3
/// turns its UI Automation call into an AccessKit action (`node.rs`), and the
/// FLUI action that action reaches. The in-process route
/// (`semantics_action_for_wire`) must reach the same FLUI action, so an
/// agent's `invoke` means one thing whichever backend carries it.
///
/// Text `set_value` lands on `SetText`; numeric requests use their typed
/// route, and expand/collapse retain their explicit direction.
#[test]
fn every_wire_action_routes_to_a_semantics_action() {
    use crate::accesskit_translation::semantics_action_for;
    use accesskit::Action as Ak;

    let table: &[(ActionName, Ak, SemanticsAction)] = &[
        // `Invoke` -> `click()` -> Click (node.rs:1340-1343, 953).
        (ActionName::Invoke, Ak::Click, SemanticsAction::Click),
        // `Toggle` -> `click()` -> Click (node.rs:1336-1338, 953).
        (ActionName::Toggle, Ak::Click, SemanticsAction::Click),
        // `Value`/`RangeValue.SetValue` -> SetValue (node.rs:1352, 1366).
        (
            ActionName::SetValue,
            Ak::SetValue,
            SemanticsAction::SetValue,
        ),
        // `SelectionItem.Select` -> Click (node.rs:977-997).
        (ActionName::Select, Ak::Click, SemanticsAction::Click),
        // `SetFocus` -> Focus (node.rs:1130).
        (ActionName::Focus, Ak::Focus, SemanticsAction::Focus),
        // `ExpandCollapse` -> Expand / Collapse, only toward the state the
        // node lacks (node.rs:955-975).
        (ActionName::Expand, Ak::Expand, SemanticsAction::Expand),
        (
            ActionName::Collapse,
            Ak::Collapse,
            SemanticsAction::Collapse,
        ),
        // `ScrollItem` -> ScrollIntoView (node.rs:1374).
        (
            ActionName::ScrollIntoView,
            Ak::ScrollIntoView,
            SemanticsAction::ScrollIntoView,
        ),
        // No UI Automation pattern offers it, and no adapter of the locked AccessKit releases sends
        // it: the request is AccessKit's `ShowContextMenu`, which reaches the same action.
        (
            ActionName::ShowContextMenu,
            Ak::ShowContextMenu,
            SemanticsAction::ShowContextMenu,
        ),
        // Nor a command: the request is AccessKit's `CustomAction` with the id its label stands for.
        (
            ActionName::Command,
            Ak::CustomAction,
            SemanticsAction::CustomAction,
        ),
    ];

    let listed: Vec<ActionName> = table.iter().map(|(name, _, _)| *name).collect();
    assert_eq!(
        listed,
        ActionName::ALL,
        "one row per wire action, in ActionName::ALL's order: a wire action \
         without a row here has no pinned route into FLUI",
    );
    for &(name, platform, expected) in table {
        assert_eq!(
            semantics_action_for(platform),
            Some(expected),
            "`{name}` arrives as {platform:?} and must reach {expected:?}",
        );
        assert_eq!(
            semantics_action_for_wire(name),
            Some(expected),
            "`{name}` routes differently in process than through UI Automation",
        );
    }
}

#[test]
fn a_read_before_the_first_assembly_is_no_tree_and_busy() {
    let owner = SemanticsOwner::new_without_callback();
    let read = owner.read_wire(&ReadQuery::new(), placement());
    assert_eq!(read, Err(WireReadError::NoTree));
}

/// A `GenericContainer` is lifted into its parent and a hidden node takes its
/// subtree with it, as `accesskit_consumer::common_filter` does for every
/// adapter.
#[test]
fn generic_containers_are_lifted_and_hidden_subtrees_dropped() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let container = f.add(Some(root), 2, |_| {});
    f.add(Some(container), 3, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Kept");
    });
    let hidden = f.add(Some(root), 4, |c| {
        c.set_hidden(true);
        c.set_label("Hidden group");
    });
    f.add(Some(hidden), 5, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Hidden button");
    });

    let tree = f.read(&ReadQuery::new());
    assert_eq!(
        outline(&tree.nodes),
        format!(
            "- window [ref={}] [window=w1]\n  - button \"Kept\" [ref={}]\n",
            e(1),
            e(3)
        )
    );
    assert_eq!((tree.nodes.len(), tree.truncated), (2, false));
    assert_eq!(at(&tree, &[]).native_role, "Window");
    assert_eq!(
        f.owner.read_wire(&ReadQuery::new().root(e(2)), placement()),
        Err(WireReadError::NotFound { element: e(2) }),
        "a lifted container has no handle of its own"
    );
}

/// A role ARIA forbids a name reaches an agent with its text as the
/// description, as UI Automation reports it, rather than not at all.
#[test]
fn a_paragraph_reads_its_text_as_its_description() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Paragraph);
        c.set_label("Terms apply");
    });

    let paragraph = f.only(e(2));
    assert_eq!(paragraph.name, None);
    assert_eq!(paragraph.description.as_deref(), Some("Terms apply"));
}

#[test]
fn focus_is_reported_where_a_node_claims_it_and_nowhere_else() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Idle");
    });
    assert!(
        !at(&f.read(&ReadQuery::new()), &[]).focused,
        "AccessKit's fallback focus on the root is not a claim"
    );
    f.add(Some(root), 3, |c| {
        c.set_role(SemanticsRole::TextInput);
        c.set_focused(true);
    });
    let tree = f.read(&ReadQuery::new());
    let focused: Vec<ElementId> = tree
        .nodes
        .iter()
        .filter(|n| n.focused)
        .map(|n| n.id)
        .collect();
    assert_eq!(focused, [e(3)]);
    assert!(!at(&tree, &[]).focused);
}

#[test]
fn advertised_actions_follow_the_uia_patterns() {
    use ActionName as N;
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Go");
        c.add_action(SemanticsAction::Click, noop());
        c.add_action(SemanticsAction::Focus, noop());
    });
    f.add(Some(root), 3, |c| {
        c.set_role(SemanticsRole::CheckBox);
        c.set_toggled(Some(crate::Toggled::Off));
        c.add_action(SemanticsAction::Click, noop());
    });
    f.add(Some(root), 4, |c| {
        c.set_role(SemanticsRole::RadioButton);
        c.set_toggled(Some(crate::Toggled::On));
        c.add_action(SemanticsAction::Click, noop());
    });
    f.add(Some(root), 5, |c| {
        c.set_role(SemanticsRole::TextInput);
        c.set_value("draft");
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(root), 6, |c| {
        c.set_role(SemanticsRole::TextInput);
        c.set_read_only(true);
        c.set_value("fixed");
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(root), 7, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_expanded(false);
        c.add_action(SemanticsAction::Expand, noop());
        c.add_action(SemanticsAction::Collapse, noop());
        c.add_action(SemanticsAction::Click, noop());
    });
    f.add(Some(root), 8, |c| {
        c.set_label("Row");
        c.add_action(SemanticsAction::ScrollIntoView, noop());
    });
    f.add(Some(root), 9, |c| {
        c.set_role(SemanticsRole::TextInput);
        c.set_role(SemanticsRole::PasswordInput);
        c.set_value("hunter2");
        c.add_action(SemanticsAction::SetValue, noop());
    });
    f.add(Some(root), 10, |c| {
        c.set_role(SemanticsRole::Slider);
        c.set_numeric_range(
            crate::NumericRange::try_new(2.5, 0.0, 10.0, 0.5).expect("finite range"),
        );
        c.add_action(SemanticsAction::SetNumericValue, noop());
    });

    let button = f.only(e(2));
    assert_eq!(button.actions, [N::Invoke, N::Focus]);
    assert!(button.focusable);

    let check = f.only(e(3));
    assert_eq!(check.actions, [N::Toggle], "a toggle is not invocable");
    assert_eq!(check.checked, Some(Checked::False));

    let radio = f.only(e(4));
    assert_eq!(
        radio.actions,
        [N::Select],
        "a radio selects, it does not toggle"
    );
    assert_eq!((radio.checked, radio.selected), (None, Some(true)));

    let field = f.only(e(5));
    assert_eq!(field.actions, [N::SetValue]);
    assert_eq!(field.value.as_deref(), Some("draft"));

    assert_eq!(f.only(e(6)).actions, [], "a read-only field takes no value");

    let expandable = f.only(e(7));
    assert_eq!(expandable.actions, [N::Expand]);
    assert_eq!(expandable.expanded, Some(false));

    let text = f.only(e(8));
    assert_eq!(text.role, Role::Label);
    assert_eq!(
        text.name.as_deref(),
        Some("Row"),
        "static text is named by its text"
    );
    assert_eq!(text.value, None, "and has no value of its own");
    assert_eq!(text.actions, [N::ScrollIntoView]);

    let password = f.only(e(9));
    assert_eq!(password.role, Role::PasswordInput);
    assert_eq!(password.value, None, "a password's value is never read");
    assert_eq!(password.actions, [N::SetValue]);

    let slider = f.only(e(10));
    assert_eq!(
        slider.value.as_deref(),
        Some("2.5"),
        "a numeric node reads its number as the desktop RangeValue does"
    );
    assert_eq!(slider.actions, [N::SetValue]);
}

/// Which handlers a disclosure fixture registers.
#[derive(Clone, Copy)]
enum Disclosure {
    /// Discrete `Expand` and `Collapse` handlers beside a tap handler.
    Explicit,
    /// Only a tap handler, as `Semantics::new().expanded(..).on_tap(..)`
    /// builds; the transition its state allows reaches that handler.
    TapOnly,
}

/// Drives one disclosure shape and state through the wire path
/// (`resolve_wire_action`) and the platform path (`semantics_action_request_for`),
/// both ending in `SemanticsOwner::resolve_action`. The node advertises and
/// accepts only the transition its state allows, and the request reaches the
/// discrete handler, or the tap handler for a tap-only node. The reverse
/// direction is refused on the wire and by the owner, for discrete handlers
/// and a tap-only node's tap handler alike.
fn disclosure_case(shape: Disclosure, expanded: bool) {
    let received = Rc::new(RefCell::new(Vec::new()));
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let log = Rc::clone(&received);
    f.add(Some(root), 2, move |c| {
        c.set_role(SemanticsRole::Button);
        c.set_expanded(expanded);
        let handler = || -> crate::SemanticsActionHandler {
            let log = Rc::clone(&log);
            crate::SemanticsActionHandler::new(move |call: ActionCall| {
                log.borrow_mut().push(call.action());
            })
        };
        c.add_action(SemanticsAction::Click, handler());
        if matches!(shape, Disclosure::Explicit) {
            c.add_action(SemanticsAction::Expand, handler());
            c.add_action(SemanticsAction::Collapse, handler());
        }
    });
    let (allowed, refused, ak_allowed, ak_refused) = if expanded {
        (
            ActionName::Collapse,
            ActionName::Expand,
            accesskit::Action::Collapse,
            accesskit::Action::Expand,
        )
    } else {
        (
            ActionName::Expand,
            ActionName::Collapse,
            accesskit::Action::Expand,
            accesskit::Action::Collapse,
        )
    };
    let discrete = if expanded {
        SemanticsAction::Collapse
    } else {
        SemanticsAction::Expand
    };
    let reaches = match shape {
        Disclosure::Explicit => discrete,
        Disclosure::TapOnly => SemanticsAction::Click,
    };

    assert_eq!(f.only(e(2)).actions, [allowed], "advertised transition");
    assert_eq!(
        f.owner
            .resolve_wire_action(&ActionRequest::new(e(2), refused)),
        Err(WireActionError::ActionUnsupported {
            element: e(2),
            action: refused
        })
    );
    let wire = f
        .owner
        .resolve_wire_action(&ActionRequest::new(e(2), allowed))
        .expect("the wire accepts the transition the state allows");
    assert_eq!(wire.action(), discrete);
    f.owner
        .resolve_action(wire)
        .expect("the owner routes the wire request")
        .run_alone()
        .expect("the call gives no arguments");

    let platform = |action| accesskit::ActionRequest {
        action,
        target_tree: accesskit::TreeId::ROOT,
        target_node: accesskit::NodeId(e(2).as_u64()),
        data: None,
    };
    let translated = crate::semantics_action_request_for(&platform(ak_allowed))
        .expect("the platform transition is routable");
    f.owner
        .resolve_action(translated)
        .expect("the owner routes the platform request")
        .run_alone()
        .expect("the call gives no arguments");
    assert_eq!(*received.borrow(), [reaches, reaches]);

    let reverse = crate::semantics_action_request_for(&platform(ak_refused))
        .expect("the reverse transition is routable");
    assert!(matches!(
        f.owner.resolve_action(reverse),
        Err(crate::SemanticsActionError::UnsupportedAction { .. })
    ));
    assert_eq!(
        *received.borrow(),
        [reaches, reaches],
        "a refused transition reaches no handler"
    );
}

fn explicit_collapsed() {
    disclosure_case(Disclosure::Explicit, false);
}

fn explicit_expanded() {
    disclosure_case(Disclosure::Explicit, true);
}

fn tap_only_collapsed() {
    disclosure_case(Disclosure::TapOnly, false);
}

fn tap_only_expanded() {
    disclosure_case(Disclosure::TapOnly, true);
}

/// Expand and collapse reach a node only toward the state it lacks, through
/// its discrete handlers or, for a tap-only node, its tap handler.
#[test]
fn disclosure_requests_follow_the_expanded_state() {
    let rows: &[(&str, fn())] = &[
        ("explicit_collapsed", explicit_collapsed),
        ("explicit_expanded", explicit_expanded),
        ("tap_only_collapsed", tap_only_collapsed),
        ("tap_only_expanded", tap_only_expanded),
    ];
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| flui_foundation::panic::catch(row).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "disclosure rows failed: {failed:?}");
}

#[test]
fn set_value_reaches_the_handler_with_its_payload() {
    let received = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&received);
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, move |c| {
        c.set_role(SemanticsRole::TextInput);
        c.add_action(
            SemanticsAction::SetValue,
            crate::SemanticsActionHandler::new(move |call| {
                sink.borrow_mut().push(call);
            }),
        );
    });

    let request = f
        .owner
        .resolve_wire_action(&ActionRequest::set_value(e(2), "hello"))
        .expect("the field advertises set_value");
    assert_eq!(request.call, ActionCall::SetValue("hello".into()));
    f.owner
        .resolve_action(request)
        .expect("the resolved request reaches the node's handler")
        .run_alone()
        .expect("the call gives no arguments");
    assert_eq!(*received.borrow(), [ActionCall::SetValue("hello".into())]);

    let without_value = f
        .owner
        .resolve_wire_action(&ActionRequest::new(e(2), ActionName::SetValue));
    assert!(
        matches!(without_value, Err(WireActionError::InvalidArgument { .. })),
        "{without_value:?}"
    );
    let mut numeric = Fixture::new();
    let root = numeric.add(None, 1, |_| {});
    numeric.add(Some(root), 2, |c| {
        c.set_numeric_range(
            crate::NumericRange::try_new(0.0, 0.0, 10.0, 1.0).expect("finite fixture"),
        );
        c.add_action(SemanticsAction::SetNumericValue, noop());
    });
    let request = numeric
        .owner
        .resolve_wire_action(&ActionRequest::set_value(e(2), "2.375"))
        .expect("numeric range advertises set_value");
    assert_eq!(request.call, ActionCall::SetNumericValue(2.375));
    let _ = numeric
        .owner
        .resolve_action(request)
        .expect("exact fraction admitted despite step");
    for text in ["NaN", "inf", "not a number", "-1", "11"] {
        assert!(
            matches!(
                numeric
                    .owner
                    .resolve_wire_action(&ActionRequest::set_value(e(2), text)),
                Err(WireActionError::InvalidArgument { .. })
            ),
            "numeric wire input {text:?} was admitted"
        );
    }
}

/// A node lists the commands an assistive technology is offered there, by their labels, and the one asked
/// for by its label reaches its own handler: the one done is the one read, whatever came before it.
#[test]
fn a_command_is_read_and_done_by_its_label() {
    let done = Rc::new(RefCell::new(Vec::new()));
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let says = |what: &'static str| -> crate::SemanticsActionHandler {
        let done = Rc::clone(&done);
        crate::SemanticsActionHandler::new(move |_| done.borrow_mut().push(what))
    };
    f.add(Some(root), 2, |c| {
        c.set_label("Alice");
        c.add_action(SemanticsAction::Click, noop());
        c.add_custom_action("Archive Alice", says("archive"));
        c.add_custom_action("Pin \"Alice\"", says("pin"));
        c.add_custom_action("Mute", says("one mute"));
        c.add_custom_action("Mute", says("another"));
    });
    f.add(Some(root), 3, |c| {
        c.set_label("Bob");
        c.add_custom_action("Archive Bob", says("bob"));
        c.set_blocks_user_actions(true);
    });
    f.add(Some(root), 4, |c| {
        c.set_label("Carol");
        c.add_custom_action("Archive Carol", says("carol"));
        c.set_enabled(Some(false));
    });
    // One that is nothing else by itself is a group, which is not looked through.
    f.add(Some(root), 5, |c| {
        c.add_custom_action("Undo", says("undo"));
    });
    // Where it offers nothing it is looked through.
    f.add(Some(root), 6, |c| {
        c.add_custom_action("Redo", says("redo"));
        c.set_blocks_user_actions(true);
    });

    let alice = f.only(e(2));
    assert_eq!(
        alice.commands,
        ["Archive Alice", "Pin \"Alice\"", "Mute", "Mute"]
    );
    assert_eq!(alice.actions, [ActionName::Invoke], "none is an action");
    assert!(f.only(e(3)).commands.is_empty(), "nothing is offered there");
    let unnamed = f.only(e(5));
    assert_eq!(
        (unnamed.role, unnamed.commands),
        (Role::Group, vec!["Undo".to_owned()])
    );

    let asked = |element, label: &str| {
        let request = ActionRequest::command(element, label);
        let resolved = f.owner.resolve_wire_action(&request)?;
        f.owner
            .resolve_action(resolved)
            .expect("the owner routes what the wire resolved")
            .run_alone()
            .expect("the call gives no arguments");
        Ok(())
    };
    asked(e(2), "Pin \"Alice\"").expect("it is offered");
    asked(e(2), "Archive Alice").expect("it is offered");
    assert_eq!(*done.borrow(), ["pin", "archive"]);

    let unsupported = |element| Err(WireActionError::CommandUnsupported { element });
    assert_eq!(asked(e(2), "archive alice"), unsupported(e(2)));
    assert_eq!(asked(e(3), "Archive Bob"), unsupported(e(3)));
    assert_eq!(
        asked(e(4), "Archive Carol"),
        Err(WireActionError::Disabled { element: e(4) })
    );
    let refused = |request: ActionRequest| {
        let answer = f.owner.resolve_wire_action(&request);
        assert!(
            matches!(answer, Err(WireActionError::InvalidArgument { .. })),
            "{request:?}: {answer:?}"
        );
    };
    assert_eq!(
        asked(e(2), "Mute"),
        Err(WireActionError::CommandAmbiguous { element: e(2) })
    );
    assert_eq!(
        asked(e(6), "Redo"),
        Err(WireActionError::NotFound { element: e(6) })
    );
    refused(ActionRequest::new(e(2), ActionName::Command));
    let mut both = ActionRequest::command(e(2), "Archive Alice");
    both.value = Some("now".to_owned());
    refused(both);
    let mut click = ActionRequest::new(e(2), ActionName::Invoke);
    click.command = Some("Archive Alice".to_owned());
    refused(click);
    assert_eq!(done.borrow().len(), 2, "nothing else was done");
}

/// What a request lacks or holds too much of is told before the element is looked at, so the answer
/// does not change with what the tree shows.
#[test]
fn a_request_of_the_wrong_shape_is_told_so_whatever_the_element_is() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_label("Send");
        c.set_enabled(Some(false));
        c.add_action(SemanticsAction::Click, noop());
    });
    let value = Some("now".to_owned());
    let command = Some("Archive Alice".to_owned());
    for element in [e(1), e(2), e(40)] {
        for (action, value, command) in [
            (ActionName::Invoke, None, command.clone()),
            (ActionName::Invoke, value.clone(), None),
            (ActionName::SetValue, None, None),
            (ActionName::SetValue, value.clone(), command.clone()),
            (ActionName::Command, None, None),
            (ActionName::Command, value.clone(), command.clone()),
        ] {
            let mut request = ActionRequest::new(element, action);
            request.value = value;
            request.command = command;
            let answer = f.owner.resolve_wire_action(&request);
            assert!(
                matches!(answer, Err(WireActionError::InvalidArgument { .. })),
                "{request:?}: {answer:?}"
            );
        }
    }
}

/// The root of a window is the window whatever it offers, and offers it as any element does.
#[test]
fn a_root_with_commands_is_the_window_still() {
    for is_barred in [false, true] {
        let mut f = Fixture::new();
        f.add(None, 1, |c| {
            c.add_custom_action("Undo", noop());
            c.set_blocks_user_actions(is_barred);
        });
        let root = f.only(e(1));
        assert_eq!(root.role, Role::Window, "barred: {is_barred}");
        assert_eq!(root.commands.len(), usize::from(!is_barred));
    }
}

/// What one node publishes for `set_value`: a text value, a numeric range,
/// and which handlers it registers.
struct ValueShape {
    text: Option<&'static str>,
    range: bool,
    set_text: bool,
    set_number: bool,
}

/// Publishes `shape`, then checks the wire value it reads, whether
/// `set_value` is advertised, and which handler a wire `set_value` of `"7"`
/// runs, with what. The desktop backend writes through the `Value` pattern
/// ahead of `RangeValue`, so `expected` is the handler it would run too.
fn value_case(shape: &ValueShape, value: Option<&str>, expected: Option<SemanticsAction>) {
    let received = Rc::new(RefCell::new(Vec::new()));
    let log = Rc::clone(&received);
    let handler = move || -> crate::SemanticsActionHandler {
        let log = Rc::clone(&log);
        crate::SemanticsActionHandler::new(move |call| log.borrow_mut().push(call))
    };
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        // A role keeps the node from being lifted as a generic container.
        if shape.range {
            c.set_role(SemanticsRole::Slider);
        } else {
            c.set_role(SemanticsRole::TextInput);
        }
        if let Some(text) = shape.text {
            c.set_value(text);
        }
        if shape.range {
            c.set_numeric_range(
                crate::NumericRange::try_new(5.0, 0.0, 10.0, 1.0).expect("finite fixture"),
            );
        }
        if shape.set_text {
            c.add_action(SemanticsAction::SetValue, handler());
        }
        if shape.set_number {
            c.add_action(SemanticsAction::SetNumericValue, handler());
        }
    });
    let node = f.only(e(2));
    assert_eq!(node.value.as_deref(), value, "wire value");
    assert_eq!(
        node.actions.contains(&ActionName::SetValue),
        expected.is_some(),
        "set_value advertised"
    );
    let request = f
        .owner
        .resolve_wire_action(&ActionRequest::set_value(e(2), "7"));
    let Some(expected) = expected else {
        assert!(
            matches!(request, Err(WireActionError::ActionUnsupported { .. })),
            "{request:?}"
        );
        return;
    };
    let request = request.expect("an advertised set_value resolves");
    f.owner
        .resolve_action(request)
        .expect("the owner resolves an advertised set_value to a handler")
        .run_alone()
        .expect("the call gives no arguments");
    let call = match expected {
        SemanticsAction::SetNumericValue => ActionCall::SetNumericValue(7.0),
        _ => ActionCall::SetValue("7".into()),
    };
    assert_eq!(*received.borrow(), [call], "the handler that ran");
}

fn numeric_handler_without_range() {
    let shape = ValueShape {
        text: Some("0"),
        range: false,
        set_text: false,
        set_number: true,
    };
    value_case(&shape, Some("0"), None);
}

fn numeric_handler_with_range() {
    let shape = ValueShape {
        text: None,
        range: true,
        set_text: false,
        set_number: true,
    };
    value_case(&shape, Some("5"), Some(SemanticsAction::SetNumericValue));
}

fn text_only() {
    let shape = ValueShape {
        text: Some("fixed"),
        range: false,
        set_text: true,
        set_number: false,
    };
    value_case(&shape, Some("fixed"), Some(SemanticsAction::SetValue));
}

fn text_and_numeric() {
    let shape = ValueShape {
        text: Some("50%"),
        range: true,
        set_text: true,
        set_number: true,
    };
    value_case(&shape, Some("50%"), Some(SemanticsAction::SetValue));
}

fn text_and_numeric_with_only_a_numeric_handler() {
    let shape = ValueShape {
        text: Some("50%"),
        range: true,
        set_text: false,
        set_number: true,
    };
    value_case(&shape, Some("50%"), Some(SemanticsAction::SetNumericValue));
}

/// `set_value` is advertised only where a request can reach a handler. A
/// node with both a text value and a number is written as text, as the
/// desktop backend's `Value`-before-`RangeValue` precedence does, and that
/// text reaches the numeric handler of a range without a text handler.
#[test]
fn set_value_follows_the_value_pattern_precedence() {
    let rows: &[(&str, fn())] = &[
        (
            "numeric_handler_without_range",
            numeric_handler_without_range,
        ),
        ("numeric_handler_with_range", numeric_handler_with_range),
        ("text_only", text_only),
        ("text_and_numeric", text_and_numeric),
        (
            "text_and_numeric_with_only_a_numeric_handler",
            text_and_numeric_with_only_a_numeric_handler,
        ),
    ];
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, row)| flui_foundation::panic::catch(row).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "set_value rows failed: {failed:?}");
}

#[test]
fn a_disabled_node_refuses_with_disabled() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_enabled(Some(false));
        c.add_action(SemanticsAction::Click, noop());
    });
    assert!(f.only(e(2)).disabled);
    let refused = f
        .owner
        .resolve_wire_action(&ActionRequest::new(e(2), ActionName::Invoke));
    assert_eq!(refused, Err(WireActionError::Disabled { element: e(2) }));

    let gone = f
        .owner
        .resolve_wire_action(&ActionRequest::new(e(40), ActionName::Invoke));
    assert_eq!(gone, Err(WireActionError::NotFound { element: e(40) }));
}

#[test]
fn read_honours_max_depth_and_max_nodes_and_says_truncated() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let first = f.add(Some(root), 2, |c| c.set_label("first"));
    f.add(Some(first), 5, |c| c.set_label("first.a"));
    f.add(Some(first), 6, |c| c.set_label("first.b"));
    f.add(Some(root), 3, |c| c.set_label("second"));
    f.add(Some(root), 4, |c| c.set_label("third"));

    let whole = f.read(&ReadQuery::new());
    assert_eq!((whole.nodes.len(), whole.truncated), (6, false));

    let shallow = f.read(&ReadQuery::new().max_depth(0));
    assert_eq!((shallow.nodes.len(), shallow.truncated), (1, true));
    assert_eq!(at(&shallow, &[]).omitted_children, Some(3));

    let one_level = f.read(&ReadQuery::new().max_depth(1));
    assert_eq!((one_level.nodes.len(), one_level.truncated), (4, true));
    assert_eq!(at(&one_level, &[0]).omitted_children, Some(2));

    let budget = f.read(&ReadQuery::new().max_nodes(3));
    assert_eq!((budget.nodes.len(), budget.truncated), (3, true));
    assert_eq!(
        outline(&budget.nodes),
        format!(
            "- window [ref={}] [window=w1]\n  - label \"first\" [ref={}]\n    - label \
             \"first.a\" [ref={}]\n    - … 1 more children not read\n  - … 2 more \
             children not read\n",
            e(1),
            e(2),
            e(5)
        )
    );

    let scoped = f.read(&ReadQuery::new().root(e(2)));
    assert_eq!(scoped.nodes.len(), 3);
    assert_eq!(
        at(&scoped, &[]).window,
        None,
        "only a window's root names it"
    );
}

#[test]
fn a_read_tree_round_trips_through_json() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let button = f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Save");
        c.add_action(SemanticsAction::Click, noop());
    });
    f.owner
        .get_mut(button)
        .expect("the button was just added")
        .set_rect(LogicalRect::from_ltrb(10.0, 20.25, 40.5, 41.0));

    let tree = f.read(&ReadQuery::new());
    let json = serde_json::to_value(&tree).expect("a tree serializes");
    assert_eq!(
        json["protocol"],
        flui_protocol::version::PROTOCOL_VERSION.to_string()
    );
    assert_eq!(
        json["nodes"][1],
        serde_json::json!({
            "depth": 1,
            "id": e(2).to_string(),
            "role": "button",
            "native_role": "Button",
            "name": "Save",
            "surface_rect": {"x": 20, "y": 40, "width": 61, "height": 42},
            "actions": ["invoke"],
        }),
        "the surface rect covers the logical bounds at a device pixel ratio of 2, and no          screen `rect` is claimed"
    );
    let back: Tree = serde_json::from_value(json).expect("a tree deserializes");
    assert_eq!(back, tree);
}

/// The owner publishes its root scaled by the device pixel ratio, as every
/// window's pipeline sets it; a read at the same ratio reports the surface
/// pixels the node covers, not the ratio applied twice.
#[test]
fn a_surface_rect_applies_the_owners_published_ratio_once() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let button = f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Save");
        c.add_action(SemanticsAction::Click, noop());
    });
    f.owner
        .get_mut(button)
        .expect("the button was just added")
        .set_rect(LogicalRect::from_ltrb(10.0, 20.25, 40.5, 41.0));
    f.owner.set_device_pixel_ratio(2.0);

    let tree = f.read(&ReadQuery::new());
    assert_eq!(
        at(&tree, &[0]).surface_rect,
        Some(Rect {
            x: 20,
            y: 40,
            width: 61,
            height: 42
        }),
        "a 2x window's button covers its logical bounds doubled"
    );
}

#[test]
fn a_disabled_node_still_takes_focus_and_reveal() {
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_enabled(Some(false));
        c.add_action(SemanticsAction::Click, noop());
        c.add_action(SemanticsAction::Focus, noop());
        c.add_action(SemanticsAction::ScrollIntoView, noop());
    });
    for action in [ActionName::Focus, ActionName::ScrollIntoView] {
        assert!(
            f.owner
                .resolve_wire_action(&ActionRequest::new(e(2), action))
                .is_ok(),
            "{action} reaches a disabled node"
        );
    }
}

/// A heading reads its one-based level, a node of no selection role reads the selected state
/// its semantics carry, and a node that offers a context menu lists `show_context_menu`, which
/// reaches its handler.
#[test]
fn a_read_carries_the_heading_level_the_selection_and_the_context_menu() {
    use crate::properties::HeadingLevel;

    let received = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&received);
    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    f.add(Some(root), 2, |c| {
        c.set_label("Settings");
        c.set_heading_level(HeadingLevel::H1);
    });
    f.add(Some(root), 3, |c| {
        c.set_label("Home");
        c.set_selected(true);
    });
    f.add(Some(root), 4, |c| {
        c.set_label("Away");
        c.set_selected(false);
    });
    // A radio button with no toggled state is not offered `SelectionItem`, and ARIA lets it
    // carry no `aria-selected`, which publication drops (`applicability`): it reads no
    // selection, as UI Automation reads none, and the normalized outlines agree.
    f.add(Some(root), 6, |c| {
        c.set_role(SemanticsRole::RadioButton);
        c.set_label("Choice");
        c.set_selected(true);
    });
    f.add(Some(root), 5, move |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Tap");
        c.add_action(
            SemanticsAction::ShowContextMenu,
            crate::SemanticsActionHandler::new(move |call| {
                sink.borrow_mut().push(call);
            }),
        );
    });

    let heading = f.only(e(2));
    assert_eq!(
        (heading.role, heading.level),
        (Role::Heading, Some(1)),
        "{heading:?}"
    );
    for (element, selected) in [(e(3), true), (e(4), false)] {
        let item = f.only(element);
        assert_eq!(
            (item.role, item.selected, item.actions.as_slice()),
            (Role::Label, Some(selected), [].as_slice()),
            "{item:?}"
        );
    }
    let term = f.only(e(6));
    assert_eq!(
        (term.role, term.selected),
        (Role::RadioButton, None),
        "{term:?}"
    );
    let button = f.only(e(5));
    assert_eq!(button.level, None, "only a heading has a level");
    assert_eq!(button.actions, [ActionName::ShowContextMenu]);

    let request = f
        .owner
        .resolve_wire_action(&ActionRequest::new(e(5), ActionName::ShowContextMenu))
        .expect("the button advertises show_context_menu");
    f.owner
        .resolve_action(request)
        .expect("the resolved request reaches the node's handler")
        .run_alone()
        .expect("the call gives no arguments");
    assert_eq!(*received.borrow(), [ActionCall::ShowContextMenu]);
    assert_eq!(
        f.owner
            .resolve_wire_action(&ActionRequest::new(e(2), ActionName::ShowContextMenu)),
        Err(WireActionError::ActionUnsupported {
            element: e(2),
            action: ActionName::ShowContextMenu,
        }),
        "a node with no context menu refuses it"
    );
}

/// A heading whose level changed, and a node of no selection role whose selection changed, are
/// reported as a change of state, and a command that came as one of its actions.
#[test]
fn a_changed_level_or_selection_is_a_change_of_state() {
    use crate::properties::HeadingLevel;
    use flui_protocol::snapshot::ChangedField;

    type Configure = fn(&mut SemanticsConfiguration);
    let rows: [(&str, Configure, Configure, ChangedField); 3] = [
        (
            "a heading's level",
            |c| c.set_heading_level(HeadingLevel::H1),
            |c| c.set_heading_level(HeadingLevel::H2),
            ChangedField::State,
        ),
        (
            "a label's selection",
            |c| {
                c.set_label("Home");
                c.set_selected(false);
            },
            |c| {
                c.set_label("Home");
                c.set_selected(true);
            },
            ChangedField::State,
        ),
        (
            "what a row offers",
            |c| c.set_label("Alice"),
            |c| {
                c.set_label("Alice");
                c.add_custom_action("Archive", noop());
            },
            ChangedField::Actions,
        ),
    ];
    for (name, before, after, field) in rows {
        let snapshot = |configure: Configure| {
            let mut f = Fixture::new();
            let root = f.add(None, 1, |_| {});
            f.add(Some(root), 2, configure);
            f.owner
                .snapshot_wire(placement())
                .expect("the fixture tree reads")
        };
        let delta = snapshot(before).delta_to(&snapshot(after), false, 16);
        let changed: Vec<(ElementId, Vec<ChangedField>)> = delta
            .changed
            .iter()
            .map(|change| (change.node.id, change.changed.clone()))
            .collect();
        assert_eq!(changed, [(e(2), vec![field])], "{name}");
    }
}

#[test]
fn disabled_ancestor_refuses_descendant_user_actions_in_owner_and_agent() {
    use crate::action::{ActionCall, SemanticsAction, SemanticsActionRequest};
    use crate::owner::SemanticsActionError;

    let mut f = Fixture::new();
    let root = f.add(None, 1, |_| {});
    let group = f.add(Some(root), 2, |c| {
        c.set_role(SemanticsRole::Group);
        c.set_enabled(Some(false));
    });
    let _child = f.add(Some(group), 3, |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Inner");
        c.add_action(SemanticsAction::Click, noop());
        c.add_action(SemanticsAction::Focus, noop());
        c.add_action(SemanticsAction::ScrollIntoView, noop());
    });
    f.owner.flush();

    let child_node_id = AccessibilityNodeId::from(render_id(3));
    assert_eq!(
        f.owner
            .resolve_action(SemanticsActionRequest::new(
                child_node_id,
                ActionCall::click()
            ))
            .err(),
        Some(SemanticsActionError::Disabled {
            node_id: child_node_id
        }),
        "SemanticsOwner::resolve_action must refuse user actions on a descendant of a disabled ancestor"
    );
    for allowed in [ActionCall::Focus, ActionCall::ScrollIntoView(None)] {
        assert!(
            f.owner
                .resolve_action(SemanticsActionRequest::new(child_node_id, allowed))
                .is_ok(),
            "Focus and ScrollIntoView remain allowed in resolve_action under a disabled ancestor"
        );
    }

    assert_eq!(
        f.owner
            .resolve_wire_action(&ActionRequest::new(e(3), ActionName::Invoke))
            .err(),
        Some(WireActionError::Disabled { element: e(3) }),
        "resolve_wire_action must refuse user actions on a descendant of a disabled ancestor"
    );
    for allowed in [ActionName::Focus, ActionName::ScrollIntoView] {
        assert!(
            f.owner
                .resolve_wire_action(&ActionRequest::new(e(3), allowed))
                .is_ok(),
            "{allowed:?} remains allowed in resolve_wire_action under a disabled ancestor"
        );
    }
}
