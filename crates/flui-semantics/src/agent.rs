//! The semantics tree as an agent reads it: the ADR-0080 wire [`Node`]s
//! projected from the AccessKit tree this crate publishes, and a wire
//! [`ActionRequest`] resolved back into a [`SemanticsActionRequest`].
//!
//! # One derivation for both backends
//!
//! The projection reads the tree the platform adapter is handed, built whole from
//! [`SemanticsOwner::to_accesskit_tree_update`] and then brought up to date by each
//! publication ([`KeptTree`]), through
//! `accesskit_consumer`, the layer every AccessKit adapter sits on. Filtering
//! (a hidden subtree dropped, a `GenericContainer` lifted into its parent),
//! the name a static text is given, and which UI Automation patterns a node
//! offers are therefore the adapter's own predicates, not a second copy of
//! them. What UI Automation reports for a node is what the driver's Windows lane
//! reads through the OS; the in-process read reports the same role, name,
//! state and actions without the OS in between (ADR-0095 §2, as amended there:
//! the mapping lives here, because only this crate sees both the semantics model and
//! AccessKit).
//!
//! # Roles
//!
//! `wire_role` folds an AccessKit role to the wire role a client of UI Automation
//! reads for it on Windows: the UI Automation control type
//! `accesskit_windows` 0.35 gives it, by its name in ADR-0080's
//! vocabulary, with the two refinements UI Automation publishes beside it (a
//! password field, a dialog) and the ARIA roles (cells, rows,
//! headers, a switch). `native_role` keeps the AccessKit name, so nothing the
//! fold erases is lost.
//!
//! # Rectangles
//!
//! A node's bounds are its published AccessKit bounds, with every ancestor's
//! transform applied. The published root already scales by the owner's
//! device pixel ratio, so the bounds are taken back to logical pixels by that
//! ratio, scaled to physical pixels by the placement's and covered by whole
//! pixels: the ratio is applied once.
//! They are measured from the window's drawing surface, so they are reported
//! as [`Node::surface_rect`] and `rect`, which is screen pixels, is left out:
//! the UI runtime knows no window position.

use std::borrow::Cow;
use std::collections::hash_map::Entry;

use accesskit::{Action, NodeId, Toggled, TreeId};
use accesskit_consumer::{FilterResult, NodeRef};
use flui_foundation::geometry::{
    AxisDirection, DevicePixelRatio, Rect as LogicalRect, device_rect_covering,
};
use flui_protocol::{
    act::ActionRequest, arguments::ActionForm, arguments::ArgumentValues, tree::ElementId,
    tree::Node, tree::Preorder, tree::PreorderWriter, tree::ReadQuery, tree::Rect, tree::Tree,
    tree::TreeDiagnostic, tree::WindowId, wire::ActionName, wire::CheckedState, wire::Role,
};
use rustc_hash::FxHashMap;

use crate::action::{ActionCall, CustomActionId, SemanticsAction, SemanticsActionRequest};
use crate::identity::AccessibilityNodeId;
use crate::owner::SemanticsOwner;
use crate::role::SemanticsRole;

/// How far a scrollable's content reaches past what it shows, in its own space.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct ScrollRange {
    /// The way its content goes on: down for a list, up for a reversed one.
    pub goes: AxisDirection,
    /// The pixels of content that scrolling back brings out.
    pub behind: f64,
    /// The pixels of content that scrolling on brings out.
    pub ahead: f64,
}

/// Where a presentation's tree sits: the window it is the root of, and the
/// scale from its logical pixels to the surface's physical ones.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Placement {
    /// Physical pixels per logical pixel.
    pub device_pixel_ratio: DevicePixelRatio,
    /// The handle the root of the tree carries as its `window`.
    pub window: WindowId,
}

impl Placement {
    /// The tree of `window`, drawn at `device_pixel_ratio`.
    #[must_use]
    pub fn new(device_pixel_ratio: DevicePixelRatio, window: WindowId) -> Self {
        Self {
            device_pixel_ratio,
            window,
        }
    }
}

/// Why a wire read failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WireReadError {
    /// No semantics tree has been assembled yet.
    #[error("no semantics tree has been assembled yet")]
    NoTree,
    /// The read was scoped to an element the tree does not show.
    #[error("element {element} is not in the tree")]
    NotFound {
        /// The scope the read asked for.
        element: ElementId,
    },
    /// The tree breaks what AccessKit asks of one, and a read answers this until a frame mends it. A
    /// cycle, a child under two parents and an identity two nodes share are never handed to the
    /// platform; a child that names no node is, and its adapter fails on the same update.
    #[error("the published semantics tree is malformed")]
    Malformed,
}

/// Why a wire action was refused before reaching any handler.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WireActionError {
    /// No semantics tree has been assembled yet.
    #[error("no semantics tree has been assembled yet")]
    NoTree,
    /// The element is not in the tree: it left it, or it never was.
    #[error("element {element} is not in the tree")]
    NotFound {
        /// The element the action addressed.
        element: ElementId,
    },
    /// The element refuses interaction.
    #[error("element {element} is disabled")]
    Disabled {
        /// The element the action addressed.
        element: ElementId,
    },
    /// The element does not advertise the action now: it never offered it,
    /// or its state no longer allows it (`expand` on an expanded element).
    #[error("element {element} does not offer {action}")]
    ActionUnsupported {
        /// The element the action addressed.
        element: ElementId,
        /// The action it does not offer.
        action: ActionName,
    },
    /// The element offers no command of the label asked for now.
    #[error("element {element} offers no command of that label; its `commands` are what it offers")]
    CommandUnsupported {
        /// The element the action addressed.
        element: ElementId,
    },
    /// The element offers several commands of the label asked for, which nothing on the wire tells apart.
    #[error("element {element} offers several commands of that label")]
    CommandAmbiguous {
        /// The element the action addressed.
        element: ElementId,
    },
    /// A value or a command's label that is missing, is no such thing or is given to another action.
    #[error("{reason}")]
    InvalidArgument {
        /// What is wrong with the request.
        reason: &'static str,
    },
    /// The published tree could not be read.
    #[error("the published semantics tree is malformed")]
    Malformed,
}

/// The FLUI action a wire action reaches, as AccessKit's Windows adapter
/// routes the UI Automation call behind it: `invoke`, `toggle` and `select`
/// click; `expand` and `collapse` are the discrete actions, which the owner
/// routes to a click-only node's click handler (mapping decision 5);
/// `set_value` sets text, or the number on a numeric node without a text value
/// ([`SemanticsOwner::resolve_wire_action`]); `scroll_into_view` is
/// `ScrollIntoView`; `show_context_menu` and `command`, which UI Automation offers no pattern
/// for, are `ShowContextMenu` and `CustomAction`.
///
/// `None` for a wire action FLUI has no route for; `ActionName` is
/// `#[non_exhaustive]`, so a tool added to the vocabulary lands here.
#[must_use]
pub(crate) fn semantics_action_for_wire(action: ActionName) -> Option<SemanticsAction> {
    Some(match action {
        ActionName::Invoke | ActionName::Toggle | ActionName::Select => SemanticsAction::Click,
        ActionName::Expand => SemanticsAction::Expand,
        ActionName::Collapse => SemanticsAction::Collapse,
        ActionName::SetValue => SemanticsAction::SetValue,
        ActionName::Focus => SemanticsAction::Focus,
        ActionName::ScrollIntoView => SemanticsAction::ScrollIntoView,
        ActionName::ShowContextMenu => SemanticsAction::ShowContextMenu,
        ActionName::Command => SemanticsAction::CustomAction,
        _ => return None,
    })
}

/// Whether `action` is one of the names a click goes by, after what the element is.
fn clicks(action: ActionName) -> bool {
    semantics_action_for_wire(action) == Some(SemanticsAction::Click)
}

/// The `accesskit_windows` release [`wire_role`], `offers_selection_item` and
/// `reads_selected` were transcribed from; a test fails when the workspace
/// locks another one.
#[cfg(test)]
const WIRE_ROLE_TRANSCRIBED_FROM: &str = "0.35.3";

/// The wire role a client of UI Automation reads for a node AccessKit publishes as
/// `role` on Windows: UI Automation's control type for it
/// (`accesskit_windows` 0.35, `NodeWrapper::control_type`) by the name of ADR-0080, with the ARIA roles it
/// publishes beside that and the refinements of a password field and a dialog.
///
/// The match names every AccessKit role: `accesskit::Role` is not
/// `#[non_exhaustive]`, so a release that adds one stops this compiling until
/// its fold is decided.
#[must_use]
#[expect(
    clippy::too_many_lines,
    reason = "one arm per UI Automation control type, naming every AccessKit role"
)]
pub(crate) fn wire_role(role: accesskit::Role) -> Role {
    use accesskit::Role as A;
    match role {
        // Custom.
        A::Unknown | A::TextRun | A::PdfActionableHighlight => Role::Unknown,
        // DataItem, with the ARIA roles that tell its kinds apart.
        A::Cell => Role::Cell,
        A::GridCell => Role::GridCell,
        A::RowHeader => Role::RowHeader,
        A::ColumnHeader => Role::ColumnHeader,
        A::Row | A::LayoutTableCell | A::LayoutTableRow => Role::Row,
        // Text.
        A::Label
        | A::Abbr
        | A::Alert
        | A::Caption
        | A::Code
        | A::Emphasis
        | A::FigureCaption
        | A::Legend
        | A::LineBreak
        | A::Mark
        | A::Marquee
        | A::RubyAnnotation
        | A::Strong
        | A::Time => Role::Label,
        // Text, restored by its ARIA role.
        A::Heading => Role::Heading,
        // Image.
        A::Image | A::Canvas | A::SvgRoot | A::GraphicsSymbol | A::DocCover => Role::Image,
        // Hyperlink.
        A::Link | A::DocBackLink | A::DocBiblioRef | A::DocGlossRef | A::DocNoteRef => Role::Link,
        // ListItem.
        A::ListItem
        | A::ListBoxOption
        | A::MenuListOption
        | A::Term
        | A::DocBiblioEntry
        | A::DocEndnote
        | A::DocFootnote => Role::ListItem,
        A::TreeItem => Role::TreeItem,
        A::MenuItem => Role::MenuItem,
        A::CheckBox | A::MenuItemCheckBox => Role::CheckBox,
        A::RadioButton | A::MenuItemRadio => Role::RadioButton,
        // Edit, a password field refined by `IsPassword`.
        A::PasswordInput => Role::PasswordInput,
        A::TextInput
        | A::MultilineTextInput
        | A::SearchInput
        | A::DateInput
        | A::DateTimeInput
        | A::WeekInput
        | A::MonthInput
        | A::TimeInput
        | A::EmailInput
        | A::NumberInput
        | A::PhoneNumberInput
        | A::UrlInput => Role::TextInput,
        // Button, a switch restored by its ARIA role.
        A::Switch => Role::Switch,
        A::Button | A::DefaultButton | A::ColorWell | A::DisclosureTriangle => Role::Button,
        // Pane.
        A::Pane
        | A::Application
        | A::EmbeddedObject
        | A::ImeCandidate
        | A::Keyboard
        | A::ScrollView
        | A::TabPanel
        | A::Timer
        | A::TitleBar
        | A::GraphicsObject => Role::Pane,
        // List.
        A::List | A::DescriptionList | A::ListBox | A::MenuListPopup => Role::List,
        // Table.
        A::Table | A::LayoutTable => Role::Table,
        A::Menu => Role::Menu,
        A::MenuBar => Role::MenuBar,
        // Window, a dialog refined by `IsDialog`.
        A::Dialog | A::AlertDialog => Role::Dialog,
        A::Window => Role::Window,
        A::ComboBox | A::EditableComboBox => Role::ComboBox,
        // Document.
        A::Document
        | A::Terminal
        | A::Iframe
        | A::RootWebArea
        | A::WebView
        | A::PdfRoot
        | A::GraphicsDocument => Role::Document,
        // DataGrid.
        A::Grid | A::TreeGrid | A::ListGrid => Role::Grid,
        A::Meter | A::ProgressIndicator => Role::ProgressIndicator,
        A::ScrollBar => Role::ScrollBar,
        A::Slider => Role::Slider,
        A::SpinButton => Role::SpinButton,
        // Separator.
        A::Splitter | A::DocPageBreak => Role::Splitter,
        A::Status => Role::Status,
        A::Tab => Role::Tab,
        A::TabList => Role::TabList,
        A::Toolbar => Role::Toolbar,
        A::Tooltip => Role::Tooltip,
        A::Tree => Role::Tree,
        // Group.
        A::ListMarker
        | A::Paragraph
        | A::GenericContainer
        | A::RowGroup
        | A::Article
        | A::Audio
        | A::Banner
        | A::Blockquote
        | A::Caret
        | A::Complementary
        | A::Comment
        | A::ContentDeletion
        | A::ContentInsertion
        | A::ContentInfo
        | A::Definition
        | A::Details
        | A::Feed
        | A::Figure
        | A::Footer
        | A::Form
        | A::Group
        | A::Header
        | A::IframePresentational
        | A::Log
        | A::Main
        | A::Math
        | A::Navigation
        | A::Note
        | A::PluginObject
        | A::RadioGroup
        | A::Region
        | A::Ruby
        | A::Search
        | A::Section
        | A::SectionFooter
        | A::SectionHeader
        | A::Suggestion
        | A::Video
        | A::DocAbstract
        | A::DocAcknowledgements
        | A::DocAfterword
        | A::DocAppendix
        | A::DocBibliography
        | A::DocChapter
        | A::DocColophon
        | A::DocConclusion
        | A::DocCredit
        | A::DocCredits
        | A::DocDedication
        | A::DocEndnotes
        | A::DocEpigraph
        | A::DocEpilogue
        | A::DocErrata
        | A::DocExample
        | A::DocForeword
        | A::DocGlossary
        | A::DocIndex
        | A::DocIntroduction
        | A::DocNotice
        | A::DocPageFooter
        | A::DocPageHeader
        | A::DocPageList
        | A::DocPart
        | A::DocPreface
        | A::DocPrologue
        | A::DocPullquote
        | A::DocQna
        | A::DocSubtitle
        | A::DocTip
        | A::DocToc => Role::Group,
    }
}

/// Whether UI Automation offers the `SelectionItem` pattern for `node`
/// (`accesskit_windows` 0.35, `is_selection_item_pattern_supported`).
fn offers_selection_item(node: &NodeRef<'_>) -> bool {
    use accesskit::Role as A;
    match node.role() {
        A::RadioButton | A::MenuItemRadio => {
            matches!(node.toggled(), Some(Toggled::True | Toggled::False))
        }
        A::ListBoxOption | A::ListItem | A::MenuListOption | A::Tab | A::TreeItem => {
            node.is_selected().is_some()
        }
        A::GridCell => true,
        _ => false,
    }
}

/// Whether the `SelectionItem` pattern reports `node` selected
/// (`accesskit_windows` 0.35, `is_selected`).
fn reads_selected(node: &NodeRef<'_>) -> bool {
    match node.role() {
        accesskit::Role::RadioButton | accesskit::Role::MenuItemRadio => {
            node.toggled() == Some(Toggled::True)
        }
        _ => node.is_selected().unwrap_or(false),
    }
}

/// The tools that act on `node`, in this order:
/// its UI Automation patterns (`Invoke`, `Toggle`, `Value`, `SelectionItem`,
/// `ExpandCollapse`, `ScrollItem`), then focus, then the context menu, which
/// no UI Automation pattern offers.
///
/// `set_value`, `expand`, `collapse`, `scroll_into_view`, `focus` and
/// `show_context_menu` are listed only when the node carries the AccessKit
/// action that performs them, so an advertised action always reaches a
/// handler: UI Automation offers the `Value` pattern on any node with a value,
/// but calling it on one with no `SetValue` action does nothing.
fn wire_actions(
    node: &NodeRef<'_>,
    filter: &impl Fn(&NodeRef<'_>) -> FilterResult,
) -> Vec<ActionName> {
    let supports = |action| node.supports_action(action, filter);
    let mut actions = Vec::new();
    if node.is_invocable(filter) {
        actions.push(ActionName::Invoke);
    }
    if node.toggled().is_some() && !offers_selection_item(node) {
        actions.push(ActionName::Toggle);
    }
    if supports(Action::SetValue) && !node.is_read_only() {
        actions.push(ActionName::SetValue);
    }
    if offers_selection_item(node) {
        actions.push(ActionName::Select);
    }
    if node.supports_expand_collapse() {
        // Only the transition the state allows, as UI Automation lists
        // it; a leaf offers neither.
        match node.data().is_expanded() {
            Some(false) if supports(Action::Expand) => actions.push(ActionName::Expand),
            Some(true) if supports(Action::Collapse) => actions.push(ActionName::Collapse),
            _ => {}
        }
    }
    if supports(Action::ScrollIntoView) {
        actions.push(ActionName::ScrollIntoView);
    }
    if supports(Action::Focus) {
        actions.push(ActionName::Focus);
    }
    if supports(Action::ShowContextMenu) {
        actions.push(ActionName::ShowContextMenu);
    }
    actions
}

/// The commands assistive technology is offered on `node`, each with the id it is asked for by.
fn offered_commands<'s>(
    node: &NodeRef<'s>,
    filter: &impl Fn(&NodeRef<'_>) -> FilterResult,
) -> impl Iterator<Item = (CustomActionId, &'s str)> {
    let offered = if node.supports_action(Action::CustomAction, filter) {
        node.data().custom_actions()
    } else {
        &[]
    };
    offered.iter().filter_map(|command| {
        let id = CustomActionId::from_published(command.id)?;
        Some((id, &*command.description))
    })
}

/// What an agent reads and acts on: AccessKit's common filter without its
/// clipping rule, so every built node, rows a list keeps past its viewport
/// included, as `flutter_test`'s finders search them. Whether one is shown is
/// the actionability `visible` check. It also leaves out the owner's
/// announcer nodes: they carry what assistive technology speaks, not an
/// element of the interface, so an agent neither reads nor acts on them.
#[derive(Clone, Copy)]
pub(crate) struct AgentFilter {
    announcers: Option<[NodeId; 2]>,
}

impl AgentFilter {
    pub(crate) fn of(owner: &SemanticsOwner) -> Self {
        Self {
            announcers: owner
                .announcer_node_ids()
                .map(|ids| ids.map(|id| NodeId(id.as_u64()))),
        }
    }

    pub(crate) fn apply(self, node: &NodeRef<'_>) -> FilterResult {
        if self.leaves_out(node) {
            FilterResult::ExcludeSubtree
        } else {
            unclipped_filter(node)
        }
    }

    /// [`Self::apply`] when `clean_above` already guarantees that no ancestor
    /// of `node` carries `data().is_hidden()`, avoiding an `O(depth)` parent
    /// climb on every tested child.
    pub(crate) fn apply_in(self, node: &NodeRef<'_>, clean_above: bool) -> FilterResult {
        if self.leaves_out(node) {
            FilterResult::ExcludeSubtree
        } else if clean_above {
            unclipped_filter_local(node)
        } else {
            unclipped_filter(node)
        }
    }

    /// [`Self::apply`] of a node reached through its parent, which the filter
    /// answered `parent` while `parent_clean` says neither that parent nor any
    /// node above it carries `data().is_hidden()`.
    fn apply_under(
        self,
        node: &NodeRef<'_>,
        parent: FilterResult,
        parent_clean: bool,
    ) -> FilterResult {
        if self.leaves_out(node) {
            return FilterResult::ExcludeSubtree;
        }
        let own = if parent_clean {
            own_filter_local(node)
        } else {
            own_filter(node)
        };
        own.unwrap_or(match parent {
            FilterResult::ExcludeSubtree => FilterResult::ExcludeSubtree,
            _ => FilterResult::Include,
        })
    }

    /// Whether the node is none of the interface's. A field's text runs carry
    /// its text for assistive technology; an agent reads the text as the
    /// field's value.
    fn leaves_out(self, node: &NodeRef<'_>) -> bool {
        node.role() == accesskit::Role::TextRun
            || self
                .announcers
                .is_some_and(|announcers| announcers.contains(&node.locate().0))
    }
}

/// AccessKit's common filter without its clipping rule: a focused node is
/// kept, a hidden one and every node under it are left out, and a graft, a
/// generic container or a text run is passed through. Matches
/// `accesskit_consumer`'s `common_filter_base`: `NodeRef::is_hidden` already
/// inherits `hidden` from every ancestor, so when `own_filter` answers `None`
/// no ancestor hides the subtree.
fn unclipped_filter(node: &NodeRef<'_>) -> FilterResult {
    own_filter(node).unwrap_or(FilterResult::Include)
}

/// [`unclipped_filter`] when no ancestor of `node` carries `data().is_hidden()`.
fn unclipped_filter_local(node: &NodeRef<'_>) -> FilterResult {
    own_filter_local(node).unwrap_or(FilterResult::Include)
}

/// What a node says for itself in [`unclipped_filter`]; none when its parents
/// decide.
fn own_filter(node: &NodeRef<'_>) -> Option<FilterResult> {
    if node.is_focused() {
        Some(FilterResult::Include)
    } else {
        unfocused_filter(node)
    }
}

/// [`own_filter`] when no ancestor of `node` carries `data().is_hidden()`, so
/// `node.is_hidden()` reduces to `node.data().is_hidden()` in `O(1)`.
fn own_filter_local(node: &NodeRef<'_>) -> Option<FilterResult> {
    if node.is_focused() {
        Some(FilterResult::Include)
    } else if node.data().is_hidden() {
        Some(FilterResult::ExcludeSubtree)
    } else if node.is_graft()
        || matches!(
            node.role(),
            accesskit::Role::GenericContainer | accesskit::Role::TextRun
        )
    {
        Some(FilterResult::ExcludeNode)
    } else {
        None
    }
}

/// [`own_filter`] of a node that does not hold the focus.
fn unfocused_filter(node: &NodeRef<'_>) -> Option<FilterResult> {
    if node.is_hidden() {
        Some(FilterResult::ExcludeSubtree)
    } else if node.is_graft()
        || matches!(
            node.role(),
            accesskit::Role::GenericContainer | accesskit::Role::TextRun
        )
    {
        Some(FilterResult::ExcludeNode)
    } else {
        None
    }
}

/// Whether the tree shows `node`, one it shows now, only while it holds the
/// focus.
fn needs_the_focus(node: &NodeRef<'_>) -> bool {
    unfocused_filter(node).is_some()
}

/// A read's budget and what it left out.
struct Walk<'q> {
    owner: &'q SemanticsOwner,
    query: &'q ReadQuery,
    placement: Placement,
    /// The ratio the owner scales its published root by, which every
    /// AccessKit bounding box already carries.
    published_ratio: f64,
    remaining: usize,
    truncated: bool,
    /// Whether the node AccessKit is told is focused really claims focus:
    /// AccessKit falls back to the root when nothing does.
    root_claims_focus: bool,
    diagnostics: Vec<TreeDiagnostic>,
    /// How many nodes each lifted identifier `diagnostics` reports it under,
    /// up to [`MAX_PARENTS_PER_IDENTIFIER`].
    lifted: Vec<(String, usize)>,
    /// How many lifted identifiers `diagnostics` reports, up to
    /// [`MAX_LIFTED_IDENTIFIERS`].
    lifted_reported: usize,
    filter: AgentFilter,
}

/// `node`'s bounds in the window's logical pixels. The published root's
/// transform scales by the owner's ratio, so AccessKit's box is in its
/// physical pixels; this takes it back.
pub(crate) fn logical_bounds(node: &NodeRef<'_>, published_ratio: f64) -> Option<LogicalRect> {
    if !(published_ratio.is_normal() && published_ratio > 0.0) {
        return None;
    }
    let bounds = node.bounding_box()?;
    let unscale = published_ratio.recip();
    if !unscale.is_normal() {
        return None;
    }
    let (l, t, r, b) = (
        bounds.x0 * unscale,
        bounds.y0 * unscale,
        bounds.x1 * unscale,
        bounds.y1 * unscale,
    );
    if !(l.is_finite() && t.is_finite() && r.is_finite() && b.is_finite()) {
        return None;
    }
    Some(LogicalRect::from_ltrb(l, t, r, b))
}

/// `logical` covered by whole pixels at the placement's ratio, so the ratio
/// is applied once.
fn surface_rect(logical: LogicalRect, placement: Placement) -> Rect {
    let device = device_rect_covering(logical, placement.device_pixel_ratio);
    Rect {
        x: device.left(),
        y: device.top(),
        width: device.width().max(0).unsigned_abs(),
        height: device.height().max(0).unsigned_abs(),
    }
}

impl Walk<'_> {
    fn rect(&self, node: &NodeRef<'_>) -> Option<Rect> {
        let logical = logical_bounds(node, self.published_ratio)?;
        Some(surface_rect(logical, self.placement))
    }

    /// `start` and its filtered descendants within the depth and node budget, `window` on the first
    /// of them where it is a window's root. The walk keeps its own stack, so a deep tree does not
    /// grow the thread's.
    fn tree(
        mut self,
        start: &NodeRef<'_>,
        id: ElementId,
        window: Option<WindowId>,
    ) -> (Preorder<Node>, bool, Vec<TreeDiagnostic>) {
        let mut tree = PreorderWriter::new();
        if self.remaining == 0 {
            return (tree.finish(), true, self.diagnostics);
        }
        self.remaining -= 1;
        let root_clean = if start.parent().is_none() {
            !start.data().is_hidden()
        } else {
            !start.is_hidden()
        };
        let (mut root, children) = self.node(start, id, 0, root_clean);
        root.window = window;
        tree.open(root);
        // What is left of the children of each open node, and whether neither
        // that open node nor anything above it carries `data().is_hidden()`.
        let mut path = vec![(children, root_clean)];
        while let Some((siblings, parent_clean)) = path.last_mut() {
            let Some(child) = siblings.next() else {
                path.pop();
                tree.close();
                continue;
            };
            if self.remaining == 0 {
                self.truncated = true;
                if let Some(parent) = tree.innermost() {
                    parent.omitted_children = Some(1 + siblings.len());
                }
                *siblings = Vec::new().into_iter();
                continue;
            }
            let Some(child_id) = element_id(&child) else {
                continue;
            };
            self.remaining -= 1;
            let child_clean = *parent_clean && !child.data().is_hidden();
            let depth = path.len();
            let (node, children) = self.node(&child, child_id, depth, child_clean);
            tree.open(node);
            path.push((children, child_clean));
        }
        (tree.finish(), self.truncated, self.diagnostics)
    }

    /// `node` as a wire node, and those of its filtered children the depth lets the read go on to.
    fn node<'s>(
        &mut self,
        node: &NodeRef<'s>,
        id: ElementId,
        depth: usize,
        node_clean: bool,
    ) -> (Node, std::vec::IntoIter<NodeRef<'s>>) {
        let mut out =
            self.owner
                .with_forms(wire_node_in(node, id, self.root_claims_focus, node_clean));
        out.surface_rect = self.rect(node);
        let filter = self.filter;
        let children: Vec<NodeRef<'s>> = node
            .filtered_children(|child| filter.apply_in(child, node_clean))
            .collect();
        // An identifier on a node the read lifts into this one selects
        // nothing: reported with this node, so an author learns why
        // (ADR-0240 §3). A lifted node has one published parent, so an
        // identifier repeats here only among this node's lifted descendants.
        // A row template repeating one identifier reports its first rows
        // only, so it does not crowd out the rest.
        let mut here: Vec<String> = Vec::new();
        lifted_identifiers(filter, node, node_clean, &mut |identifier| {
            if self.lifted_reported >= MAX_LIFTED_IDENTIFIERS
                || here.iter().any(|known| known == identifier)
            {
                return;
            }
            // At most `MAX_LIFTED_IDENTIFIERS` entries, so a scan.
            match self
                .lifted
                .iter_mut()
                .find(|(known, _)| known == identifier)
            {
                Some((_, parents)) if *parents >= MAX_PARENTS_PER_IDENTIFIER => return,
                Some((_, parents)) => *parents += 1,
                None => self.lifted.push((identifier.to_owned(), 1)),
            }
            self.lifted_reported += 1;
            here.push(identifier.to_owned());
            self.diagnostics
                .push(TreeDiagnostic::UnpublishedIdentifier {
                    identifier: identifier.to_owned(),
                    parent: id,
                });
        });
        // Every child of a node the read reaches is checked, even one the
        // budget then leaves out: the clash is the parent's, and its ids
        // read on with `root`.
        let siblings = children
            .iter()
            .filter_map(|child| Some((element_id(child)?, child.author_id())));
        for (identifier, elements) in duplicate_sibling_identifiers(siblings) {
            self.diagnostics.push(TreeDiagnostic::DuplicateIdentifier {
                identifier: identifier.to_owned(),
                parent: id,
                elements,
            });
        }
        if self.query.max_depth.is_some_and(|max| depth >= max) && !children.is_empty() {
            out.omitted_children = Some(children.len());
            self.truncated = true;
            return (out, Vec::new().into_iter());
        }
        (out, children.into_iter())
    }
}

/// The most nodes one read reports a lifted identifier under: a row template
/// that lifts one identifier in every row names its first rows, and the
/// rest of the cap stays for other identifiers.
const MAX_PARENTS_PER_IDENTIFIER: usize = 4;

/// The most lifted identifiers one read reports: a tree that hides
/// thousands of them would otherwise grow the reply past what one line of
/// the protocol carries. An author fixes the first ones and reads again.
const MAX_LIFTED_IDENTIFIERS: usize = 256;

/// Calls `found` with the identifier of each node `filter` lifts into
/// `node`: a descendant it passes through (`ExcludeNode`), reached through
/// such nodes only, in tree order. The walk keeps its own stack, so a deep
/// chain of lifted nodes does not grow the thread's.
fn lifted_identifiers<'a>(
    filter: AgentFilter,
    node: &NodeRef<'a>,
    node_clean: bool,
    found: &mut impl FnMut(&str),
) {
    let mut pending: Vec<NodeRef<'a>> = node.children().rev().collect();
    while let Some(child) = pending.pop() {
        if filter.apply_in(&child, node_clean) != FilterResult::ExcludeNode {
            continue;
        }
        if let Some(identifier) = child.author_id() {
            found(identifier);
        }
        pending.extend(child.children().rev());
    }
}

/// The identifiers `siblings` share, each with the siblings carrying it, in
/// the order each first appears. ADR-0240 §4 makes an identifier unique among
/// its siblings, as AccessKit's `author_id` requires; it is not required to
/// be unique anywhere else.
fn duplicate_sibling_identifiers<'a, K>(
    siblings: impl IntoIterator<Item = (K, Option<&'a str>)>,
) -> Vec<(&'a str, Vec<K>)> {
    let mut named = siblings
        .into_iter()
        .filter_map(|(key, identifier)| Some((key, identifier?)));
    let Some((first_key, first_id)) = named.next() else {
        return Vec::new();
    };
    let Some((second_key, second_id)) = named.next() else {
        return Vec::new();
    };
    let mut seen: Vec<(&'a str, Vec<K>)> = Vec::new();
    let mut index: FxHashMap<&'a str, usize> = FxHashMap::default();
    for (key, identifier) in [(first_key, first_id), (second_key, second_id)]
        .into_iter()
        .chain(named)
    {
        match index.entry(identifier) {
            Entry::Occupied(at) => seen[*at.get()].1.push(key),
            Entry::Vacant(slot) => {
                slot.insert(seen.len());
                seen.push((identifier, vec![key]));
            }
        }
    }
    seen.retain(|(_, keys)| keys.len() > 1);
    seen
}

/// Every identifier clash in a published tree, among the children as an
/// agent read and assistive technology filter them, parents in tree order.
#[cfg(debug_assertions)]
pub(crate) fn identifier_clashes(
    state: &accesskit_consumer::TreeState,
) -> Vec<crate::owner::DuplicateIdentifier> {
    let accessibility_id = |node: &NodeRef<'_>| AccessibilityNodeId::from_u64(node.locate().0.0);
    let mut clashes = Vec::new();
    let root = state.root();
    let mut pending = vec![(root, !root.data().is_hidden())];
    while let Some((node, clean)) = pending.pop() {
        let children: Vec<NodeRef<'_>> = if clean {
            node.filtered_children(unclipped_filter_local).collect()
        } else {
            node.filtered_children(unclipped_filter).collect()
        };
        if let Some(parent) = accessibility_id(&node) {
            let siblings = children
                .iter()
                .filter_map(|child| Some((accessibility_id(child)?, child.author_id())));
            for (identifier, siblings) in duplicate_sibling_identifiers(siblings) {
                clashes.push(crate::owner::DuplicateIdentifier {
                    identifier: identifier.into(),
                    parent,
                    siblings,
                });
            }
        }
        pending.extend(children.into_iter().rev().map(|child| {
            let child_clean = clean && !child.data().is_hidden();
            (child, child_clean)
        }));
    }
    clashes
}

/// The wire handle of a published node: its generational accessibility id.
pub(crate) fn element_id(node: &NodeRef<'_>) -> Option<ElementId> {
    AccessibilityNodeId::from_u64(node.locate().0.0).and_then(wire_element_id)
}

/// The wire handle of the element `render` contributes to the published tree: the accessibility
/// id of its node, the id a published node carries. The one mapping from a render
/// object to the handle an agent's answers name.
#[must_use]
pub fn element_id_of(render: flui_foundation::RenderId) -> ElementId {
    wire_element_id(AccessibilityNodeId::from(render))
        .expect("BUG: an accessibility id derived from a render id is non-zero")
}

/// The wire handle of the node with accessibility id `id`; `None` for the zero id no node has.
fn wire_element_id(id: AccessibilityNodeId) -> Option<ElementId> {
    ElementId::from_u64(id.as_u64())
}

impl SemanticsOwner {
    /// The render object that contributes `element` to the published tree: its own, or for a region
    /// (a link of a paragraph) the one that authored it. `None` when the tree does not hold it.
    #[must_use]
    pub fn render_object_of(&self, element: ElementId) -> Option<flui_foundation::RenderId> {
        let node = self.tree().get(self.node_of(element)?)?;
        node.source_render_id()
            .or_else(|| node.hosted_region().map(|(host, _)| host))
    }

    /// Which way the content goes on of the scrollable whose node `render` contributes, and how much of it
    /// lies either way of what shows. `None` where the node says of no scrolling, or there is none, and for
    /// the slider in a scroll view that stands for its position: the scroll view says the same.
    #[must_use]
    pub fn scroll_range_of(&self, render: flui_foundation::RenderId) -> Option<ScrollRange> {
        let id = AccessibilityNodeId::from(render);
        let config = self
            .tree()
            .get(self.tree().find_by_accessibility_id(id)?)?
            .config();
        if config.role() == SemanticsRole::Slider {
            return None;
        }
        let at = config.scroll_position().unwrap_or(0.0);
        // An extent the node does not name has no end that is known.
        Some(ScrollRange {
            goes: config.scroll_axis_direction()?,
            behind: config
                .scroll_extent_min()
                .map_or(f64::INFINITY, |min| at - min),
            ahead: config
                .scroll_extent_max()
                .map_or(f64::INFINITY, |max| max - at),
        })
    }

    pub(crate) fn node_of(&self, element: ElementId) -> Option<flui_foundation::SemanticsId> {
        let id = AccessibilityNodeId::from_u64(element.as_u64())?;
        self.tree().find_by_accessibility_id(id)
    }
}

/// Whether UI Automation exposes `node` through the `Value` pattern, which
/// the desktop backend reads and writes ahead of `RangeValue`: a text value
/// that is not the node's name.
fn has_text_value(node: &NodeRef<'_>) -> bool {
    node.value().is_some() && !node.label_comes_from_value()
}

/// `node`'s own fields, without children or bounds.
pub(crate) fn wire_node(node: &NodeRef<'_>, id: ElementId, root_claims_focus: bool) -> Node {
    wire_node_with_filter(node, id, root_claims_focus, &unclipped_filter)
}

/// [`wire_node`] when `node_clean` already tells whether neither `node` nor
/// any ancestor carries `data().is_hidden()`.
pub(crate) fn wire_node_in(
    node: &NodeRef<'_>,
    id: ElementId,
    root_claims_focus: bool,
    node_clean: bool,
) -> Node {
    let filter: fn(&NodeRef<'_>) -> FilterResult = if node_clean {
        unclipped_filter_local
    } else {
        unclipped_filter
    };
    wire_node_with_filter(node, id, root_claims_focus, &filter)
}

fn wire_node_with_filter(
    node: &NodeRef<'_>,
    id: ElementId,
    root_claims_focus: bool,
    filter: &impl Fn(&NodeRef<'_>) -> FilterResult,
) -> Node {
    let ak_role = node.role();
    let fields = WireFields {
        node,
        root_claims_focus,
    };
    let mut out = Node::new(id, wire_role(ak_role), format!("{ak_role:?}"));
    out.name = fields.name().map(Cow::into_owned);
    out.description = fields.description().map(str::to_owned);
    out.identifier = fields.identifier().map(str::to_owned);
    out.value = fields.value().map(Cow::into_owned);
    out.disabled = fields.disabled();
    out.focused = fields.focused();
    out.focusable = node.is_focusable(filter);
    out.checked = fields.checked();
    out.expanded = fields.expanded();
    out.selected = fields.selected();
    // AccessKit's level is zero-based; the wire's, like `aria-level`, starts at 1.
    if matches!(
        ak_role,
        accesskit::Role::Heading | accesskit::Role::TreeItem
    ) {
        out.level = node
            .data()
            .level()
            .and_then(|level| level.checked_add(1))
            .and_then(|level| u8::try_from(level).ok());
    }
    out.actions = wire_actions(node, filter);
    out.commands = offered_commands(node, filter)
        .map(|(_, label)| label.to_owned())
        .collect();
    out
}

/// The fields of a wire node a locator reads, each derived from the published node where it is
/// asked for: what a search compares is what [`wire_node`] reports, and a search copies no text
/// the node holds whole.
#[derive(Clone, Copy)]
struct WireFields<'n, 's> {
    node: &'n NodeRef<'s>,
    /// See [`Walk::root_claims_focus`].
    root_claims_focus: bool,
}

impl<'s> WireFields<'_, 's> {
    /// UI Automation's `Name`: a static text is named by its value.
    fn name(self) -> Option<Cow<'s, str>> {
        let node = self.node;
        let name = if node.label_comes_from_value() {
            text_value(node)
        } else {
            match node.data().label() {
                Some(label) => Some(Cow::Borrowed(label)),
                None => node.label().map(Cow::Owned),
            }
        };
        name.filter(|name| !name.is_empty())
    }

    /// UI Automation's `FullDescription`: a role ARIA forbids a name carries its text here.
    fn description(self) -> Option<&'s str> {
        self.node
            .data()
            .description()
            .filter(|text| !text.is_empty())
    }

    /// The author's identifier (ADR-0240), as published in `author_id`. It is not
    /// `automation_id`, which only an OS backend fills (ADR-0080).
    fn identifier(self) -> Option<&'s str> {
        self.node.data().author_id()
    }

    /// The `Value` pattern's value: not for a static text, whose value is its name, and never a
    /// password field's. A numeric node without text reads its `RangeValue` number, spelled as the
    /// desktop backend spells it.
    fn value(self) -> Option<Cow<'s, str>> {
        let node = self.node;
        if node.label_comes_from_value() || node.role() == accesskit::Role::PasswordInput {
            return None;
        }
        if has_text_value(node) {
            text_value(node)
        } else {
            node.numeric_value()
                .map(|number| Cow::Owned(number.to_string()))
        }
    }

    fn disabled(self) -> bool {
        self.node.is_disabled()
    }

    fn focused(self) -> bool {
        self.node.is_focused() && (!self.node.is_root() || self.root_claims_focus)
    }

    fn checked(self) -> Option<CheckedState> {
        let toggled = self.node.toggled()?;
        (!offers_selection_item(self.node)).then_some(match toggled {
            Toggled::True => CheckedState::True,
            Toggled::False => CheckedState::False,
            Toggled::Mixed => CheckedState::Mixed,
        })
    }

    fn expanded(self) -> Option<bool> {
        self.node
            .supports_expand_collapse()
            .then(|| self.node.data().is_expanded())
            .flatten()
    }

    /// A selection item reads its selection as UI Automation's `SelectionItem` does (a radio
    /// button's is its toggled state); any other node with a selected state reports it too, as
    /// Flutter 3.50.1's `SemanticsFlag.isSelected` belongs to no role. The normalized outline
    /// keeps only the first kind, the one an OS backend can read.
    fn selected(self) -> Option<bool> {
        if offers_selection_item(self.node) {
            Some(reads_selected(self.node))
        } else {
            self.node.is_selected()
        }
    }
}

/// The text `node`'s value shows: masked where it is a password, the text of its runs where it
/// holds none itself.
fn text_value<'s>(node: &NodeRef<'s>) -> Option<Cow<'s, str>> {
    match node.data().value() {
        Some(value) if node.role() != accesskit::Role::PasswordInput => Some(Cow::Borrowed(value)),
        _ => node.value().map(Cow::Owned),
    }
}

impl SemanticsOwner {
    /// Runs `read` over the AccessKit tree the adapter holds, or would be handed at the next
    /// flush, with whether the root really claims focus.
    ///
    /// The tree of the last publication is kept between reads and follows the publications after
    /// it; one with changes that wait for a flush is built once for the state it is in
    /// ([`KeptTree`]). `read` may read again.
    pub(crate) fn with_published<R>(
        &self,
        read: impl FnOnce(&accesskit_consumer::TreeState, bool) -> R,
    ) -> Result<R, NoTreeReason> {
        let root_claims_focus = self
            .tree()
            .root()
            .and_then(|root| self.tree().get(root))
            .is_some_and(|root| root.config().is_focused());
        let now = self.tree_stamp();
        let tree_request = if self.is_delivered() {
            TreeRequest::Delivered
        } else {
            TreeRequest::Now
        };
        let trees = self.agent_trees();
        if let KeptTreeMatch::Nothing = trees.read(tree_request, &now) {
            if self.tree().root().is_none() {
                return Err(NoTreeReason::NoTree);
            }
            // A tree that cannot be published (a cycle, two nodes under one identity) is no tree
            // that has yet to come.
            let built = self.to_accesskit_tree_update(None).and_then(kept::whole);
            trees.keep(tree_request, &now, built);
        }
        match trees.read(tree_request, &now) {
            KeptTreeMatch::Tree(tree) => Ok(read(tree.state(), root_claims_focus)),
            KeptTreeMatch::Malformed => Err(NoTreeReason::Malformed),
            KeptTreeMatch::Nothing => unreachable!("BUG: what was built is kept"),
        }
    }

    /// `node` with the arguments its click and its commands take. They are read off the configuration that
    /// gave the commands their labels: the tree a read asks is that of the owner's present state, delivered
    /// or not.
    pub(super) fn with_forms(&self, mut node: Node) -> Node {
        let mut clicks = node
            .actions
            .iter()
            .copied()
            .filter(|&action| clicks(action))
            .peekable();
        if clicks.peek().is_none() && node.commands.is_empty() {
            return node;
        }
        let config = self
            .node_of(node.id)
            .and_then(|id| Some(self.tree().get(id)?.config()));
        let Some(config) = config else {
            return node;
        };
        let click = config.offered_click_arguments();
        let clicks = clicks.map(|action| ActionForm::new(action, click.to_vec()));
        let commands = config.offered_custom_actions().map(|command| {
            ActionForm::command(command.label, command.handler.arguments().to_vec())
        });
        let forms = clicks.chain(commands);
        let forms: Vec<ActionForm> = forms.filter(|form| !form.arguments.is_empty()).collect();
        node.forms = forms;
        node
    }

    /// The tree as an agent reads it: ADR-0080's wire nodes, projected from
    /// the AccessKit tree this owner publishes (see the module doc).
    ///
    /// # Errors
    ///
    /// [`WireReadError::NoTree`] before the first assembly,
    /// [`WireReadError::NotFound`] when `query.root` names no element in the
    /// tree, [`WireReadError::Malformed`] when the published tree breaks
    /// AccessKit's contract.
    pub fn read_wire(
        &self,
        query: &ReadQuery,
        placement: Placement,
    ) -> Result<Tree, WireReadError> {
        let read = self.with_published(|state, root_claims_focus| {
            let (start, id, is_window_root) = match query.root {
                None => {
                    let root = state.root();
                    let id = element_id(&root).ok_or(WireReadError::Malformed)?;
                    (root, id, true)
                }
                Some(id) => {
                    let node = state
                        .node_by_tree_local_id(NodeId(id.as_u64()), TreeId::ROOT)
                        .filter(|node| AgentFilter::of(self).apply(node) == FilterResult::Include)
                        .ok_or(WireReadError::NotFound { element: id })?;
                    (node, id, node.is_root())
                }
            };
            let walk = Walk {
                owner: self,
                query,
                placement,
                published_ratio: self.device_pixel_ratio(),
                remaining: query.max_nodes.unwrap_or(usize::MAX),
                truncated: false,
                root_claims_focus,
                diagnostics: Vec::new(),
                lifted: Vec::new(),
                lifted_reported: 0,
                filter: AgentFilter::of(self),
            };
            let window = is_window_root.then_some(placement.window);
            let (nodes, truncated, diagnostics) = walk.tree(&start, id, window);
            Ok(Tree::new(nodes, truncated)
                .revision(self.revision())
                .diagnostics(diagnostics))
        });
        match read {
            Ok(result) => result,
            Err(NoTreeReason::NoTree) => Err(WireReadError::NoTree),
            Err(NoTreeReason::Malformed) => Err(WireReadError::Malformed),
        }
    }

    /// Resolves a wire action into the FLUI action it performs, checked
    /// against the element as this owner's tree shows it: the element is in
    /// the tree, it is not disabled, and it advertises the action. `expand`
    /// and `collapse` are advertised only toward the state the element lacks,
    /// so `expand` on an element the tree shows expanded is refused.
    ///
    /// The tree is the last committed one. A node registering the discrete
    /// `Expand`/`Collapse` actions keeps each request's direction when several
    /// precede the next frame. A tap-only expandable node toggles through its
    /// tap handler instead, so two `expand`s before the frame that shows the
    /// first one's effect both pass this check and the second collapses it
    /// again (mapping decision 5).
    ///
    /// # Errors
    ///
    /// See [`WireActionError`].
    pub fn resolve_wire_action(
        &self,
        request: &ActionRequest,
    ) -> Result<SemanticsActionRequest, WireActionError> {
        let element = request.element;
        let action_request_fields = ActionRequestFields::by(request)?;
        let checked = self.with_published(|state, root_claims_focus| {
            let node = state
                .node_by_tree_local_id(NodeId(element.as_u64()), TreeId::ROOT)
                .filter(|node| AgentFilter::of(self).apply(node) == FilterResult::Include)
                .ok_or(WireActionError::NotFound { element })?;
            let node_clean = !node.is_hidden();
            let wire = wire_node_in(&node, element, root_claims_focus, node_clean);
            // Focus and reveal move the cursor or the viewport, not the
            // control, so they stay available on a disabled element, as the
            // owner's rule has it.
            if (self.is_element_or_ancestor_disabled(element.as_u64())
                || actionability::disabled_through_ancestors(&node))
                && !matches!(
                    request.action,
                    ActionName::Focus | ActionName::ScrollIntoView
                )
            {
                return Err(WireActionError::Disabled { element });
            }
            let unsupported = WireActionError::ActionUnsupported {
                element,
                action: request.action,
            };
            match action_request_fields {
                ActionRequestFields::Command(label, arguments) => {
                    command_labelled(&node, element, label, node_clean).map(|id| {
                        ActionCall::CustomAction {
                            id,
                            arguments: arguments.clone(),
                        }
                    })
                }
                _ if !wire.actions.contains(&request.action) => Err(unsupported),
                ActionRequestFields::Click(arguments) => Ok(ActionCall::Click {
                    arguments: arguments.clone(),
                }),
                ActionRequestFields::Value(text) => value_for(&node, text),
                ActionRequestFields::Plain(action) => semantics_action_for_wire(action)
                    .and_then(ActionCall::without_payload)
                    .ok_or(unsupported),
            }
        });
        let call = match checked {
            Ok(result) => result?,
            Err(NoTreeReason::NoTree) => return Err(WireActionError::NoTree),
            Err(NoTreeReason::Malformed) => return Err(WireActionError::Malformed),
        };
        let node_id = AccessibilityNodeId::from_u64(element.as_u64())
            .ok_or(WireActionError::NotFound { element })?;
        Ok(SemanticsActionRequest::new(node_id, call))
    }
}

/// What a request asks for, with the fields its action takes. A request that leaves one out or fills
/// another is wrong whatever the tree shows, so it is told that before the element is looked at.
#[derive(Clone, Copy)]
enum ActionRequestFields<'a> {
    /// The command of this label, with these fields of its operation set otherwise.
    Command(&'a str, &'a ArgumentValues),
    /// The value to set.
    Value(&'a str),
    /// The click, with these fields of its operation set otherwise.
    Click(&'a ArgumentValues),
    /// An action that takes nothing.
    Plain(ActionName),
}

impl<'a> ActionRequestFields<'a> {
    fn by(request: &'a ActionRequest) -> Result<Self, WireActionError> {
        let ActionRequest {
            action,
            value,
            command,
            arguments,
            ..
        } = request;
        let reason = match (*action, value.as_deref(), command.as_deref()) {
            (ActionName::Command, None, Some(_)) | (_, None, None)
                if arguments.bytes() > ArgumentValues::MAX_BYTES =>
            {
                "the arguments of a call are larger than 64 KiB"
            }
            (ActionName::Command, None, Some(label)) => {
                return Ok(Self::Command(label, arguments));
            }
            (action, None, None) if clicks(action) => return Ok(Self::Click(arguments)),
            (action, _, _) if action != ActionName::Command && !arguments.is_empty() => {
                "only a click and command take arguments"
            }
            (ActionName::SetValue, Some(value), None) => return Ok(Self::Value(value)),
            (ActionName::Command, _, None) => {
                "command needs the label of one of the element's commands"
            }
            (ActionName::SetValue, None, _) => "set_value needs a value",
            (ActionName::Command, Some(_), Some(_)) | (_, Some(_), None) => {
                "only set_value takes a value"
            }
            (_, _, Some(_)) => "only command takes the label of a command",
            (action, None, None) => return Ok(Self::Plain(action)),
        };
        Err(WireActionError::InvalidArgument { reason })
    }
}

/// The call that gives `node` the value `text`: a number within its ends where the node holds one.
///
/// The desktop backend writes through the `Value` pattern whenever the node has one and falls back to
/// `RangeValue` only without it, so a node with both a text value and a number takes text here too, and
/// both backends reach the same handler.
fn value_for(node: &NodeRef<'_>, text: &str) -> Result<ActionCall, WireActionError> {
    if node.numeric_value().is_none() || has_text_value(node) {
        return Ok(ActionCall::SetValue(text.to_owned()));
    }
    let value = text
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or(WireActionError::InvalidArgument {
            reason: "numeric set_value needs a finite number",
        })?;
    if node.min_numeric_value().is_some_and(|min| value < min)
        || node.max_numeric_value().is_some_and(|max| value > max)
    {
        return Err(WireActionError::InvalidArgument {
            reason: "numeric set_value lies outside the published range",
        });
    }
    Ok(ActionCall::SetNumericValue(value))
}

/// The command `node` offers under `label`. Two of one label are the same to whoever reads them, so
/// neither is done.
fn command_labelled(
    node: &NodeRef<'_>,
    element: ElementId,
    label: &str,
    node_clean: bool,
) -> Result<CustomActionId, WireActionError> {
    let filter: fn(&NodeRef<'_>) -> FilterResult = if node_clean {
        unclipped_filter_local
    } else {
        unclipped_filter
    };
    let mut labelled = offered_commands(node, &filter).filter(|(_, of)| *of == label);
    let (id, _) = labelled
        .next()
        .ok_or(WireActionError::CommandUnsupported { element })?;
    if labelled.next().is_some() {
        return Err(WireActionError::CommandAmbiguous { element });
    }
    Ok(id)
}

/// Why no published tree could be read.
pub(crate) enum NoTreeReason {
    NoTree,
    Malformed,
}

mod actionability;
mod delta;
mod derive;
mod focus;
mod kept;
mod locate;
mod outline;
mod wait;

pub use actionability::ActionabilityReading;
pub(crate) use actionability::{is_popup_page, popup_page_of, shown_bounds};
pub use focus::FocusReading;
pub(crate) use kept::KeptTree;
use kept::{KeptTreeMatch, TreeRequest};
pub use locate::WireLocateError;
pub use wait::{EventSet, InputCounts, WaitFacts, Watch, awaits_input, counts_frames};

#[cfg(test)]
mod tests;
