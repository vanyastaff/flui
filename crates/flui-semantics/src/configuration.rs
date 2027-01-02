//! The configuration a render object fills to describe itself, and the rules
//! by which two configurations share a node or merge into one (ADR-0206).

use std::num::{NonZeroU32, NonZeroUsize};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Axis, AxisDirection};
use flui_foundation::{FocusNodeId, NativeViewId, TextDirection};

use smallvec::SmallVec;
use smol_str::SmolStr;

use crate::{
    action::{AssistiveFocusHandler, CustomActionId, SemanticsAction, SemanticsActionHandler},
    action_subject::{ActionPlan, ActionSubject, FoldPlace, SubjectSet},
    arguments::ArgumentForms,
    attributes::{RareAttributes, SemanticsAttributes},
    collection::{CellPosition, SetSize, SortDirection, TableShape},
    properties::{HeadingLevel, UNBLOCKED_USER_ACTIONS_MASK, join_strings},
    relation::{SemanticsAnchor, SemanticsRelation},
    role::{LiveSetting, SemanticsRole},
    states::{AutoComplete, Current, HasPopup, Invalid, States, Toggled},
};

mod language;

// ============================================================================
// SemanticsConfiguration
// ============================================================================

type ActionEntries = SmallVec<[(SemanticsAction, SemanticsActionHandler); 2]>;

/// Copy-on-write standard action table: `16 B` inline (`u64` bitmask + optional
/// shared list), `O(1)` bitmask queries, and `0` heap allocations on `.clone()`.
#[derive(Clone, Default)]
struct ActionTable {
    bits: u64,
    entries: Option<Rc<ActionEntries>>,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ActionTable>() == 16);

impl ActionTable {
    #[inline]
    const fn bits(&self) -> u64 {
        self.bits
    }

    #[inline]
    const fn is_empty(&self) -> bool {
        self.bits == 0
    }

    #[inline]
    fn contains_key(&self, action: SemanticsAction) -> bool {
        (self.bits & action.value()) != 0
    }

    #[inline]
    fn get(&self, action: SemanticsAction) -> Option<&SemanticsActionHandler> {
        if (self.bits & action.value()) == 0 {
            return None;
        }
        self.entries
            .as_deref()?
            .iter()
            .find_map(|(stored, handler)| (*stored == action).then_some(handler))
    }

    fn insert(&mut self, action: SemanticsAction, handler: SemanticsActionHandler) {
        let bit = action.value();
        let list = Rc::make_mut(self.entries.get_or_insert_default());
        if (self.bits & bit) != 0
            && let Some((_, existing)) = list.iter_mut().find(|(stored, _)| *stored == action)
        {
            *existing = handler;
            return;
        }
        self.bits |= bit;
        list.push((action, handler));
    }

    fn insert_if_absent(
        &mut self,
        action: SemanticsAction,
        make: impl FnOnce() -> SemanticsActionHandler,
    ) {
        let bit = action.value();
        if (self.bits & bit) != 0 {
            return;
        }
        let list = Rc::make_mut(self.entries.get_or_insert_default());
        self.bits |= bit;
        list.push((action, make()));
    }

    fn remove(&mut self, action: SemanticsAction) {
        let bit = action.value();
        if (self.bits & bit) == 0 {
            return;
        }
        self.bits &= !bit;
        if let Some(rc) = &mut self.entries {
            let list = Rc::make_mut(rc);
            list.retain(|(stored, _)| *stored != action);
            if list.is_empty() {
                self.entries = None;
            }
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(SemanticsAction) -> bool) {
        if self.bits == 0 {
            return;
        }
        if let Some(rc) = &mut self.entries {
            let list = Rc::make_mut(rc);
            let mut next_bits = 0_u64;
            list.retain(|(action, _)| {
                let kept = keep(*action);
                if kept {
                    next_bits |= action.value();
                }
                kept
            });
            self.bits = next_bits;
            if list.is_empty() {
                self.entries = None;
            }
        }
    }

    #[inline]
    fn iter(&self) -> impl Iterator<Item = &(SemanticsAction, SemanticsActionHandler)> {
        self.entries
            .as_deref()
            .map_or(&[][..], SmallVec::as_slice)
            .iter()
    }

    #[inline]
    fn keys(&self) -> impl Iterator<Item = SemanticsAction> + '_ {
        self.iter().map(|(action, _)| *action)
    }

    #[inline]
    fn values(&self) -> impl Iterator<Item = &SemanticsActionHandler> {
        self.iter().map(|(_, handler)| handler)
    }

    fn into_owned_values(self) -> impl Iterator<Item = SemanticsActionHandler> {
        self.entries
            .and_then(|rc| Rc::try_unwrap(rc).ok())
            .into_iter()
            .flatten()
            .map(|(_, handler)| handler)
    }

    fn is_identical(&self, other: &Self) -> bool {
        if self.bits != other.bits {
            return false;
        }
        match (&self.entries, &other.entries) {
            (None, None) => true,
            (Some(a), Some(b)) if Rc::ptr_eq(a, b) => true,
            _ => {
                self.iter().count() == other.iter().count()
                    && self.iter().all(|(action, handler)| {
                        other
                            .get(*action)
                            .is_some_and(|other_handler| handler.is(other_handler))
                    })
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum DescendantSemanticsMerge {
    #[default]
    SeparateNodes,
    MergeIntoThisNode,
}

/// One custom action a node declares, as
/// [`SemanticsConfiguration::custom_action`] finds it.
#[derive(Clone, Copy)]
pub struct DeclaredCustomAction<'a> {
    /// The label assistive technology offers.
    pub label: &'a str,
    /// The handler that runs it.
    pub handler: &'a SemanticsActionHandler,
    /// The id the action's own configuration gave it, which its handler
    /// receives even after a merge publishes it under another.
    pub own_id: CustomActionId,
}

impl std::fmt::Debug for DeclaredCustomAction<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeclaredCustomAction")
            .field("label", &self.label)
            .field("own_id", &self.own_id)
            .finish_non_exhaustive()
    }
}

/// Configuration describing the semantic properties of a render object.
///
/// A render object fills one in its `describe_semantics_configuration`;
/// assembly merges it into the nearest node-forming ancestor or forms a node
/// of its own, and publication translates the node's attributes.
///
/// # Example
///
/// ```
/// use flui_semantics::{
///     SemanticsAction, SemanticsActionHandler, SemanticsConfiguration, SemanticsRole,
/// };
///
/// let mut config = SemanticsConfiguration::new();
/// config.set_label("Submit button");
/// config.set_role(SemanticsRole::Button);
/// config.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {
///     println!("Button tapped!");
/// }));
/// ```
#[derive(Default, Clone)]
pub struct SemanticsConfiguration {
    /// Assembly-derived reveal support, without a fabricated node callback.
    has_reveal_ancestor: bool,
    /// Whether a semantic payload setter has touched this configuration.
    ///
    /// Structural assembly directives such as boundary formation, explicit
    /// children, user-action blocking, and tags do not set this bit. The
    /// descendant-merging directive deliberately does.
    has_been_annotated: bool,

    /// Whether the semantic information in this configuration is complete.
    ///
    /// If true, children semantics won't be merged into this node.
    is_semantics_boundary: bool,

    /// Whether this node stops an outer merge without merging its own
    /// descendants (ADR-0214 §3): it keeps a node of its own under a merging
    /// ancestor, and its descendants form their nodes as they would outside
    /// any merge.
    is_merge_boundary: bool,

    /// Whether pointer-related user actions from this configuration and its
    /// subtree are blocked from assistive-technology dispatch.
    ///
    /// On a standalone boundary this masks the node's exported action bits.
    /// When the configuration contributes to an ancestor through absorption,
    /// the mask applies only to this contributing subtree; actions already
    /// registered by the receiving ancestor remain available unless that
    /// ancestor independently blocks them.
    blocks_user_actions: bool,

    /// Drops preceding sibling contributions up to the nearest formed boundary.
    blocks_previous_siblings: bool,
    /// What few nodes declare, kept out of line: a node that declares none
    /// holds a null pointer for it.
    rare: Option<Box<RareParts>>,
    index_origin: Option<crate::SemanticsIndexOrigin>,
    /// The focus node this node stands for ([`Self::set_focus_node`]).
    focus_node: Option<FocusNodeId>,

    /// Whether contributing children must form explicit semantics nodes.
    ///
    /// Rendering assembly applies this structural directive before immutable
    /// platform snapshots are produced. It is tree-shape input, not adapter
    /// payload, so snapshots expose its resulting child nodes rather than the
    /// directive itself.
    explicit_child_nodes: bool,

    /// How descendant semantics boundary nodes are handled under this
    /// configuration.
    ///
    /// Set alongside `is_semantics_boundary = true` by `RenderMergeSemantics`
    /// (`MergeSemantics` widget). The assembly walk
    /// (`flui-rendering`'s `run_semantics`) honors this by
    /// suppressing every descendant's own boundary decision for the rest of
    /// that subtree, absorbing all descendant configs into this one node.
    descendant_semantics_merge: DescendantSemanticsMerge,

    /// Actions that can be performed on this node. Custom actions keep their
    /// handlers out of line instead, one per action.
    actions: ActionTable,

    /// What this node publishes (ADR-0206).
    attributes: SemanticsAttributes,
}

/// The parts of a configuration few nodes declare.
#[derive(Default, Clone)]
struct RareParts {
    /// The collection the node declares and where its membership policy
    /// comes from.
    collection: Option<(crate::SemanticsCollection, crate::SemanticsCollectionOrigin)>,

    /// Each custom action's handler and the id its own configuration gave it,
    /// in the order of `attributes.rare().custom_actions`, which holds their labels.
    /// A merge renumbers the published id; the handler still receives this one.
    custom_handlers: SmallVec<[(CustomActionId, SemanticsActionHandler); 2]>,

    /// Told when the assistive technology's cursor enters or leaves the
    /// subtree of the node this configuration forms or merges into. Merging
    /// keeps every contributor's.
    assistive_focus_handlers: SmallVec<[AssistiveFocusHandler; 1]>,

    /// The subjects whose owner, in the fold this configuration is the
    /// result of, acted on them but offers none of their handlers (a blocked
    /// or disabled control): the fold one level up still reads this
    /// configuration as acting on them (ADR-0392 §3). Rare, so it costs a
    /// node nothing until a fold withholds a subject.
    withheld_subjects: SubjectSet,

    /// Whether a custom action was added here, or to a part merged into this one, without the
    /// label that would have named it.
    unlabelled_custom_action: bool,
}

impl PartialEq for SemanticsConfiguration {
    fn eq(&self, other: &Self) -> bool {
        let actions_are_identical = self.actions.is_identical(&other.actions);

        self.has_reveal_ancestor == other.has_reveal_ancestor
            && self.has_been_annotated == other.has_been_annotated
            && self.is_semantics_boundary == other.is_semantics_boundary
            && self.is_merge_boundary == other.is_merge_boundary
            && self.blocks_user_actions == other.blocks_user_actions
            && self.blocks_previous_siblings == other.blocks_previous_siblings
            && self.declared_collection() == other.declared_collection()
            && self.index_origin == other.index_origin
            && self.focus_node == other.focus_node
            && self.has_unlabelled_custom_action() == other.has_unlabelled_custom_action()
            && self.explicit_child_nodes == other.explicit_child_nodes
            && self.descendant_semantics_merge == other.descendant_semantics_merge
            && actions_are_identical
            && self.custom_handlers().len() == other.custom_handlers().len()
            && self
                .custom_handlers()
                .iter()
                .zip(other.custom_handlers())
                .all(|((a_id, a), (b_id, b))| a_id == b_id && a.is(b))
            && self.assistive_focus_handlers().len() == other.assistive_focus_handlers().len()
            && self
                .assistive_focus_handlers()
                .iter()
                .zip(other.assistive_focus_handlers())
                .all(|(a, b)| Rc::ptr_eq(a, b))
            && self.attributes == other.attributes
    }
}

impl SemanticsConfiguration {
    /// Creates a new empty configuration.
    pub fn new() -> Self {
        Self::default()
    }

    /// The custom actions' handlers, in the order of their labels.
    fn custom_handlers(&self) -> &[(CustomActionId, SemanticsActionHandler)] {
        self.rare
            .as_deref()
            .map_or(&[], |rare| rare.custom_handlers.as_slice())
    }

    fn declared_collection(
        &self,
    ) -> Option<(crate::SemanticsCollection, crate::SemanticsCollectionOrigin)> {
        self.rare.as_deref().and_then(|rare| rare.collection)
    }

    /// Whether a custom action was added without its label, and so is not offered.
    pub(crate) fn has_unlabelled_custom_action(&self) -> bool {
        self.rare
            .as_deref()
            .is_some_and(|rare| rare.unlabelled_custom_action)
    }

    fn rare_mut(&mut self) -> &mut RareParts {
        self.rare.get_or_insert_default()
    }

    /// Retires action captures through an enclosing operation's failure custody.
    ///
    /// Each handler is retired independently; attributes and container buffers
    /// are destroyed normally. Each handler's destructor runs under the scope's
    /// containment, after a prior failure too; a destructor failure stays in
    /// `recovery`, which decides when to propagate it, and the first failure
    /// wins (ADR-0281).
    pub fn retire(self, recovery: &mut flui_foundation::panic::RecoveryScope<'_>) {
        let Self {
            actions,
            rare,
            attributes,
            ..
        } = self;
        for handler in actions.into_owned_values() {
            recovery.retire(handler);
        }
        if let Some(rare) = rare {
            let RareParts {
                custom_handlers,
                assistive_focus_handlers,
                ..
            } = *rare;
            for (_, handler) in custom_handlers {
                recovery.retire(handler);
            }
            for handler in assistive_focus_handlers {
                recovery.retire(handler);
            }
        }
        drop(attributes);
    }

    /// What this configuration publishes (ADR-0206).
    #[inline]
    #[must_use]
    pub(crate) fn attributes(&self) -> &SemanticsAttributes {
        &self.attributes
    }

    /// Returns whether this configuration contributes semantic payload.
    #[inline]
    pub fn has_been_annotated(&self) -> bool {
        self.has_been_annotated
    }

    /// Whether everything this configuration says is an action handler: no
    /// states, no role, and no label, value, hint or tooltip.
    ///
    /// The shape of the annotation a `GestureDetector` mounts to advertise
    /// its tap to assistive technology, which merges into the control's own
    /// node above it. Diagnostics and widget tests use it to tell that
    /// helper node from the control's wrapper.
    pub fn is_actions_only(&self) -> bool {
        self.has_been_annotated
            && !self.actions.is_empty()
            && self.attributes.states.is_empty()
            && self.attributes.live.is_none()
            && self.attributes.role == SemanticsRole::None
            && self.attributes.label.is_none()
            && self.attributes.value.is_none()
            && self.attributes.hint.is_none()
            && self.attributes.rare().tooltip.is_none()
    }

    /// Whether everything this configuration says is that its node can take
    /// the keyboard focus and whether it has it: only the focusable and
    /// focused states, no actions, role, label, value, hint or tooltip.
    ///
    /// The shape of the annotation a `Focus` widget mounts, which merges into
    /// the control's own node above it; the counterpart of
    /// [`Self::is_actions_only`] for diagnostics and widget tests.
    pub fn is_focus_state_only(&self) -> bool {
        let states = self.attributes.states;
        let focus_only = States {
            focusable: states.focusable,
            focused: states.focused,
            ..States::default()
        };
        self.has_been_annotated
            && !states.is_empty()
            && states == focus_only
            && self.attributes.live.is_none()
            && self.actions.is_empty()
            && self.custom_handlers().is_empty()
            && self.attributes.role == SemanticsRole::None
            && self.attributes.label.is_none()
            && self.attributes.value.is_none()
            && self.attributes.hint.is_none()
            && self.attributes.rare().tooltip.is_none()
    }

    #[inline]
    fn mark_annotated(&mut self) {
        self.has_been_annotated = true;
    }

    // ========================================================================
    // Boundary Configuration
    // ========================================================================

    /// Returns whether this is a semantics boundary.
    #[inline]
    pub fn is_semantics_boundary(&self) -> bool {
        self.is_semantics_boundary
    }

    /// Sets whether this is a semantics boundary.
    ///
    /// When true, the semantic information from this node won't merge with
    /// its parent, creating a distinct semantics node.
    pub fn set_semantics_boundary(&mut self, value: bool) {
        self.is_semantics_boundary = value;
    }

    /// Returns whether this node is a merge boundary (ADR-0214 §3).
    #[inline]
    pub fn is_merge_boundary(&self) -> bool {
        self.is_merge_boundary
    }

    /// Makes this node a merge boundary (ADR-0214 §3): it forms a node of its
    /// own even under a merging ancestor, as a nested merger does, but merges
    /// none of its descendants, so a control inside it keeps its own node. A
    /// `SelectionArea` is one, so its paragraphs and controls stay addressable
    /// inside a merged list tile.
    pub fn set_merge_boundary(&mut self, value: bool) {
        self.is_merge_boundary = value;
    }

    /// Whether this node makes selections for the texts it holds: a merge
    /// boundary that takes `SetTextSelection` (ADR-0214 §4). A request on
    /// one of those texts is routed here, and a document beneath this one
    /// holds its own texts.
    #[must_use]
    pub fn makes_document_selections(&self) -> bool {
        self.is_merge_boundary
            && self.effective_actions_as_bits() & SemanticsAction::SetTextSelection.value() != 0
    }

    /// Returns whether pointer-related user actions are blocked.
    #[inline]
    pub fn blocks_user_actions(&self) -> bool {
        self.blocks_user_actions
    }

    /// Whether this contribution hides preceding siblings in presentation order.
    /// The directive crosses transparent wrappers and stops at a formed boundary;
    /// it does not block this subtree's own labels or actions.
    pub fn blocks_previous_siblings(&self) -> bool {
        self.blocks_previous_siblings
    }

    /// Sets the preceding-sibling barrier without introducing a semantics node.
    pub fn set_blocks_previous_siblings(&mut self, value: bool) {
        self.blocks_previous_siblings = value;
    }

    /// Declares an explicit collection boundary with its logical member total.
    /// This never derives a total from the current resident children.
    pub fn set_collection(&mut self, collection: crate::SemanticsCollection) {
        self.describe_collection(collection, crate::SemanticsCollectionOrigin::Authored);
    }

    /// Declares a lazy host whose members carry that host's typed identity.
    pub fn set_lazy_collection(&mut self, collection: crate::SemanticsCollection) {
        self.describe_collection(collection, crate::SemanticsCollectionOrigin::Lazy);
    }

    fn describe_collection(
        &mut self,
        collection: crate::SemanticsCollection,
        origin: crate::SemanticsCollectionOrigin,
    ) {
        self.rare_mut().collection = Some((collection, origin));
        self.set_semantics_boundary(true);
        self.set_explicit_child_nodes(true);
        self.set_role(match collection.kind() {
            crate::SemanticsCollectionKind::List => SemanticsRole::List,
            crate::SemanticsCollectionKind::Grid => SemanticsRole::Grid,
            crate::SemanticsCollectionKind::Tree => SemanticsRole::Tree,
        });
        self.attributes.collection.set_set_size(Some(
            collection
                .count()
                .map_or(SetSize::Unknown, SetSize::Known)
                .normalized(),
        ));
    }

    /// The collection declared by this node itself, if any.
    #[must_use]
    pub fn collection(&self) -> Option<crate::SemanticsCollection> {
        self.declared_collection().map(|(collection, _)| collection)
    }

    /// The source of this node's collection membership policy.
    #[must_use]
    pub fn collection_origin(&self) -> Option<crate::SemanticsCollectionOrigin> {
        self.declared_collection().map(|(_, origin)| origin)
    }

    /// The declaration responsible for this node's member index.
    #[must_use]
    pub fn index_origin(&self) -> Option<crate::SemanticsIndexOrigin> {
        self.index_origin
    }

    /// Records an automatically stamped index belonging to `host`. The render
    /// assembler obtains that identity from the actual parent of a lazy slot.
    pub fn set_collection_index(&mut self, host: flui_foundation::RenderId, index: usize) {
        self.set_position_in_set(index);
        self.index_origin = Some(crate::SemanticsIndexOrigin::Collection(host));
    }

    /// Withholds a set's total when an unrelated unknown member below it
    /// would otherwise inherit that total through the platform's ancestor walk.
    /// The node stays a set whose size is not known, so its role is unchanged;
    /// the original authored or lazy declaration remains available for
    /// subsequent assembly.
    pub fn omit_collection_total(&mut self) {
        if self.attributes.collection.set_size().is_some() {
            self.attributes
                .collection
                .set_set_size(Some(SetSize::Unknown));
        }
    }

    /// Sets whether pointer-related user actions from this configuration and
    /// its subtree are blocked.
    ///
    /// On merge, the policy filters only this configuration's contribution;
    /// it does not remove actions registered by the receiving ancestor.
    pub fn set_blocks_user_actions(&mut self, value: bool) {
        self.blocks_user_actions = value;
    }

    /// Returns whether contributing children are requested to form explicit
    /// semantics nodes.
    #[inline]
    pub fn explicit_child_nodes(&self) -> bool {
        self.explicit_child_nodes
    }

    /// Requests that contributing children form explicit semantics nodes.
    pub fn set_explicit_child_nodes(&mut self, value: bool) {
        self.explicit_child_nodes = value;
    }

    /// Returns whether the entire descendant subtree merges into this
    /// node's semantics node.
    #[inline]
    pub fn is_merging_semantics_of_descendants(&self) -> bool {
        self.descendant_semantics_merge == DescendantSemanticsMerge::MergeIntoThisNode
    }

    /// Sets whether the entire descendant subtree merges into this node's
    /// semantics node (`RenderMergeSemantics` parity — see the field doc).
    pub fn set_merging_semantics_of_descendants(&mut self, value: bool) {
        self.descendant_semantics_merge = if value {
            DescendantSemanticsMerge::MergeIntoThisNode
        } else {
            DescendantSemanticsMerge::SeparateNodes
        };
        self.mark_annotated();
    }

    // ========================================================================
    // Role
    // ========================================================================

    /// Makes this node a heading at `level` of the outline.
    pub fn set_heading_level(&mut self, level: HeadingLevel) {
        self.attributes.role = SemanticsRole::Heading;
        self.attributes.heading_level = Some(level);
        self.mark_annotated();
    }

    /// Returns the outline level of this heading, when one was given.
    #[inline]
    #[must_use]
    pub fn heading_level(&self) -> Option<HeadingLevel> {
        self.attributes.heading_level
    }

    // ========================================================================
    // States
    // ========================================================================

    /// The states this configuration declares.
    #[inline]
    #[must_use]
    pub fn states(&self) -> &States {
        &self.attributes.states
    }

    fn declare(&mut self, update: impl FnOnce(&mut States)) {
        update(&mut self.attributes.states);
        self.mark_annotated();
    }

    /// Sets the checked state of a checkable role, or the pressed state of a
    /// button; `None` declares none.
    pub fn set_toggled(&mut self, toggled: Option<Toggled>) {
        self.declare(|states| states.toggled = toggled);
    }

    /// Returns the checked or pressed state, when declared.
    #[inline]
    #[must_use]
    pub fn toggled(&self) -> Option<Toggled> {
        self.attributes.states.toggled
    }

    /// Declares whether this node is selected.
    pub fn set_selected(&mut self, value: bool) {
        self.declare(|states| states.selected = Some(value));
    }

    /// Returns whether this node is selected.
    #[inline]
    pub fn is_selected(&self) -> bool {
        self.attributes.states.selected == Some(true)
    }

    /// Declares whether this expandable node is expanded.
    pub fn set_expanded(&mut self, value: bool) {
        self.declare(|states| states.expanded = Some(value));
    }

    /// Returns the expanded state, when this node is expandable.
    #[inline]
    #[must_use]
    pub fn expanded(&self) -> Option<bool> {
        self.attributes.states.expanded
    }

    /// Returns whether this node is expanded.
    #[inline]
    pub fn is_expanded(&self) -> bool {
        self.attributes.states.expanded == Some(true)
    }

    /// Declares whether this node accepts interaction; `None` declares
    /// nothing.
    pub fn set_enabled(&mut self, enabled: Option<bool>) {
        self.declare(|states| states.enabled = enabled);
    }

    /// Returns whether this node accepts interaction, when declared.
    #[inline]
    pub fn is_enabled(&self) -> Option<bool> {
        self.attributes.states.enabled
    }

    /// Declares whether this node's value is read-only.
    pub fn set_read_only(&mut self, value: bool) {
        self.declare(|states| states.read_only = Some(value));
    }

    /// Returns whether this node's value is read-only.
    #[inline]
    pub fn is_read_only(&self) -> bool {
        self.attributes.states.read_only == Some(true)
    }

    /// Declares whether this node can take the keyboard focus.
    pub fn set_focusable(&mut self, value: bool) {
        self.declare(|states| states.focusable = Some(value));
    }

    /// Returns whether this node can take the keyboard focus.
    #[inline]
    pub fn is_focusable(&self) -> bool {
        self.attributes.states.focusable == Some(true)
    }

    /// Names the node of the focus tree this node stands for, so that what the keyboard visits is
    /// told from what the tree reads. It is published to no platform; a merge keeps the receiver's.
    pub fn set_focus_node(&mut self, node: FocusNodeId) {
        self.focus_node = Some(node);
    }

    /// The node of the focus tree this node stands for.
    #[must_use]
    pub fn focus_node(&self) -> Option<FocusNodeId> {
        self.focus_node
    }

    /// Declares whether this node has the keyboard focus.
    pub fn set_focused(&mut self, value: bool) {
        self.declare(|states| states.focused = Some(value));
    }

    /// Returns whether this node has the keyboard focus.
    #[inline]
    pub fn is_focused(&self) -> bool {
        self.attributes.states.focused == Some(true)
    }

    /// Declares whether this node is hidden from assistive technology.
    pub fn set_hidden(&mut self, value: bool) {
        self.declare(|states| states.hidden = Some(value));
    }

    /// Returns whether this node is hidden.
    #[inline]
    pub fn is_hidden(&self) -> bool {
        self.attributes.states.hidden == Some(true)
    }

    /// Declares whether this node is modal: while it is shown, assistive
    /// technology reaches only it and its descendants. A dialog is.
    pub fn set_modal(&mut self, value: bool) {
        self.declare(|states| states.modal = Some(value));
    }

    /// Returns whether this node is modal.
    #[inline]
    pub fn is_modal(&self) -> bool {
        self.attributes.states.modal == Some(true)
    }

    /// Declares whether this form control must be filled before submitting.
    pub fn set_required(&mut self, value: bool) {
        self.declare(|states| states.required = Some(value));
    }

    /// Returns whether this form control must be filled.
    #[inline]
    pub fn is_required(&self) -> bool {
        self.attributes.states.required == Some(true)
    }

    /// Declares whether this form control's value failed validation, and how.
    /// [`Invalid::False`] declares that it was validated and passed.
    pub fn set_invalid(&mut self, invalid: Invalid) {
        self.declare(|states| states.invalid = Some(invalid));
    }

    /// Whether this form control's value failed validation, and how; `None`
    /// when not declared.
    #[inline]
    pub fn invalid(&self) -> Option<Invalid> {
        self.attributes.states.invalid
    }

    /// Declares this node the current item of its set, and of which kind.
    pub fn set_current(&mut self, current: Current) {
        self.declare(|states| states.current = Some(current));
    }

    /// Which kind of current item this node is, `None` when it is not one.
    #[inline]
    pub fn current(&self) -> Option<Current> {
        self.attributes.states.current
    }

    /// Declares what this node opens when activated.
    pub fn set_has_popup(&mut self, popup: HasPopup) {
        self.declare(|states| states.has_popup = Some(popup));
    }

    /// What this node opens when activated, `None` when not declared.
    #[inline]
    pub fn has_popup(&self) -> Option<HasPopup> {
        self.attributes.states.has_popup
    }

    /// Declares how this text field or combo box completes typed text.
    pub fn set_auto_complete(&mut self, auto_complete: AutoComplete) {
        self.declare(|states| states.auto_complete = Some(auto_complete));
    }

    /// How this node completes typed text, `None` when not declared.
    #[inline]
    pub fn auto_complete(&self) -> Option<AutoComplete> {
        self.attributes.states.auto_complete
    }

    /// Declares the axis this control runs along: a slider, a scroll bar, a
    /// separator, a tab list, a toolbar, a menu or a list box.
    pub fn set_orientation(&mut self, orientation: Axis) {
        self.declare(|states| states.orientation = Some(orientation));
    }

    /// The axis this control runs along, `None` when not declared.
    #[inline]
    pub fn orientation(&self) -> Option<Axis> {
        self.attributes.states.orientation
    }

    /// Declares whether this node scopes a route. Read by the framework,
    /// not published.
    pub fn set_scopes_route(&mut self, value: bool) {
        self.declare(|states| states.scopes_route = Some(value));
    }

    /// Returns whether this node scopes a route.
    #[inline]
    pub fn scopes_route(&self) -> bool {
        self.attributes.states.scopes_route == Some(true)
    }

    /// Declares whether this node names a route. Read by the framework, not
    /// published.
    pub fn set_names_route(&mut self, value: bool) {
        self.declare(|states| states.names_route = Some(value));
    }

    /// Returns whether this node names a route.
    #[inline]
    pub fn names_route(&self) -> bool {
        self.attributes.states.names_route == Some(true)
    }

    /// Makes this node a live region, whose changes assistive technology
    /// announces without the user moving to it: politely, after what is being
    /// read, or assertively, interrupting it; `Off` keeps it silent inside an
    /// enclosing region.
    pub fn set_live_region(&mut self, setting: LiveSetting) {
        self.attributes.live = Some(setting);
        self.mark_annotated();
    }

    /// How this live region's changes are announced, or `None` when the node
    /// declares no setting: then its role's ARIA default applies, else the
    /// enclosing region's.
    #[must_use]
    pub fn live_region(&self) -> Option<LiveSetting> {
        self.attributes.live
    }

    /// Declares whether a change announces the whole region rather than only
    /// what changed (`aria-atomic`). Undeclared, an `Alert` or `Status` is
    /// atomic and anything else is not.
    pub fn set_live_atomic(&mut self, atomic: bool) {
        self.attributes.live_atomic = Some(atomic);
        self.mark_annotated();
    }

    /// Whether a change announces the whole region, `None` when not declared.
    #[must_use]
    pub fn live_atomic(&self) -> Option<bool> {
        self.attributes.live_atomic
    }

    /// Declares whether this node is being updated (`aria-busy`): a screen
    /// reader holds back the announcements of its subtree until it is not.
    pub fn set_busy(&mut self, busy: bool) {
        self.declare(|states| states.busy = Some(busy));
    }

    /// Whether this node is being updated, `None` when not declared.
    #[inline]
    pub fn busy(&self) -> Option<bool> {
        self.attributes.states.busy
    }

    // ========================================================================
    // Label, Value, Hint
    // ========================================================================

    /// Sets the label.
    pub fn set_label(&mut self, label: impl AsRef<str>) {
        self.attributes.label = Some(SmolStr::new(label));
        self.mark_annotated();
    }

    /// Sets the label from a shared text handle without copying an already
    /// reference-counted buffer.
    pub fn set_shared_label(&mut self, label: impl Into<SmolStr>) {
        self.attributes.label = Some(label.into());
        self.mark_annotated();
    }

    /// Returns the label.
    #[inline]
    pub fn label(&self) -> Option<&str> {
        self.attributes.label.as_deref()
    }

    /// Sets the value.
    pub fn set_value(&mut self, value: impl AsRef<str>) {
        self.attributes.value = Some(SmolStr::new(value));
        self.mark_annotated();
    }

    /// Sets the value from a shared text handle without copying an already
    /// reference-counted buffer.
    pub fn set_shared_value(&mut self, value: impl Into<SmolStr>) {
        self.attributes.value = Some(value.into());
        self.mark_annotated();
    }

    /// Returns the value.
    #[inline]
    pub fn value(&self) -> Option<&str> {
        self.attributes.value.as_deref()
    }

    /// Publishes a validated numeric range. A node without a role becomes a
    /// slider; one with a role (a progress bar, a spin button, a scroll
    /// adjuster) keeps it.
    pub fn set_numeric_range(&mut self, range: crate::NumericRange) {
        self.attributes.numeric_range = Some(Rc::new(range));
        if self.attributes.role == SemanticsRole::None {
            self.attributes.role = SemanticsRole::Slider;
        }
        self.mark_annotated();
    }

    /// The validated range currently described by this node.
    #[must_use]
    pub fn numeric_range(&self) -> Option<crate::NumericRange> {
        self.attributes.numeric_range.as_deref().copied()
    }

    /// Sets the hint.
    pub fn set_hint(&mut self, hint: impl AsRef<str>) {
        self.attributes.hint = Some(SmolStr::new(hint));
        self.mark_annotated();
    }

    /// Returns the hint.
    #[inline]
    pub fn hint(&self) -> Option<&str> {
        self.attributes.hint.as_deref()
    }

    /// Names the node when it is published as a group and nothing else names
    /// it: no label of its own or of the content merged into it, and no node
    /// labelling it. A name the content gives always wins, so the two are
    /// never read out together.
    ///
    /// For a widget that groups content it did not write and knows what that
    /// content is called, as a list row does. An empty name is no name.
    pub fn set_fallback_label(&mut self, label: impl AsRef<str>) {
        let label = label.as_ref();
        self.attributes.rare_mut().fallback_label = (!label.is_empty()).then(|| label.into());
        self.mark_annotated();
    }

    /// Returns the name the node has when nothing else names it.
    #[inline]
    pub fn fallback_label(&self) -> Option<&str> {
        self.attributes.rare().fallback_label.as_deref()
    }

    /// Sets the tooltip.
    pub fn set_tooltip(&mut self, tooltip: impl AsRef<str>) {
        self.attributes.rare_mut().tooltip = Some(SmolStr::new(tooltip));
        self.mark_annotated();
    }

    /// Returns the tooltip.
    #[inline]
    pub fn tooltip(&self) -> Option<&str> {
        self.attributes.rare().tooltip.as_deref()
    }

    /// Sets what an empty text field shows in place of a value, which
    /// assistive technology reads while the field is empty.
    pub fn set_placeholder(&mut self, placeholder: impl AsRef<str>) {
        self.attributes.rare_mut().placeholder = Some(SmolStr::new(placeholder));
        self.mark_annotated();
    }

    /// Returns the placeholder.
    #[inline]
    pub fn placeholder(&self) -> Option<&str> {
        self.attributes.rare().placeholder.as_deref()
    }

    /// Sets the keys that activate or focus this node, in the
    /// `aria-keyshortcuts` grammar: chords separated by spaces, keys of a
    /// chord by `+` (`"Control+S"`, `"Alt+Shift+N Control+N"`).
    pub fn set_keyboard_shortcut(&mut self, shortcut: impl AsRef<str>) {
        self.attributes.rare_mut().keyboard_shortcut = Some(SmolStr::new(shortcut));
        self.mark_annotated();
    }

    /// Returns the keyboard shortcut.
    #[inline]
    pub fn keyboard_shortcut(&self) -> Option<&str> {
        self.attributes.rare().keyboard_shortcut.as_deref()
    }

    /// Sets the address a link leads to, or an image was loaded from.
    pub fn set_url(&mut self, url: impl AsRef<str>) {
        self.attributes.rare_mut().url = Some(SmolStr::new(url));
        self.mark_annotated();
    }

    /// Returns the address.
    #[inline]
    pub fn url(&self) -> Option<&str> {
        self.attributes.rare().url.as_deref()
    }

    /// Says that this node is where the system's own view `view` stands (ADR-0577 §7): the host
    /// puts what the view tells the screen reader in its place. The node keeps to itself, says
    /// nothing of its own, and is lost in a forced merge.
    pub fn set_native_view(&mut self, view: NativeViewId) {
        self.attributes.rare_mut().native_view = Some(view);
        self.is_semantics_boundary = true;
        self.mark_annotated();
    }

    /// The view of the system that stands here.
    #[inline]
    pub fn native_view(&self) -> Option<NativeViewId> {
        self.attributes.rare().native_view
    }

    /// Sets the words a screen reader says for this node's role in place of
    /// the role's own name (`aria-roledescription`), such as "slide" for a
    /// group in a carousel. The role still decides how the node behaves.
    pub fn set_role_description(&mut self, description: impl AsRef<str>) {
        self.attributes.rare_mut().role_description = Some(SmolStr::new(description));
        self.mark_annotated();
    }

    /// Returns the role description.
    #[inline]
    pub fn role_description(&self) -> Option<&str> {
        self.attributes.rare().role_description.as_deref()
    }

    /// Sets the stable identifier tests and automation select this node by
    /// (ADR-0240), published as AccessKit `author_id`: UI Automation's
    /// `AutomationId`, macOS `AXIdentifier`, AT-SPI's accessible id, iOS's
    /// `accessibilityIdentifier` (Android's `viewIdResourceName` waits on
    /// `accesskit_android`: [docs/gaps.md](https://github.com/vanyastaff/flui/blob/main/docs/gaps.md#no-accessibility-on-mobile-and-the-web)).
    ///
    /// It is never announced, and it is not semantic payload: setting it
    /// marks nothing annotated and makes no boundary, so adding one never
    /// changes the tree's shape or what a screen reader says. It names the
    /// node this configuration forms or joins: [`absorb`](Self::absorb)
    /// carries it into the node that takes this configuration, first wins, so
    /// a control absorbed into the `Semantics` above it, or merged by
    /// `MergeSemantics`, names that node unless the node names itself
    /// (ADR-0407). A configuration that contributes nothing else is absorbed
    /// by nobody, and its identifier names no node. A node with no role,
    /// label or text, or with the `Generic` or `Presentation` role, is lifted
    /// into its parent by the agent and the AccessKit adapters, its identifier
    /// with it, and a wire read reports that identifier as unpublished.
    pub fn set_identifier(&mut self, identifier: impl Into<Arc<str>>) {
        self.attributes.identifier = Some(identifier.into());
    }

    /// Returns the stable identifier, if the author set one.
    #[inline]
    pub fn identifier(&self) -> Option<&str> {
        self.attributes.identifier.as_deref()
    }

    // ========================================================================
    // Text Direction
    // ========================================================================

    /// Sets the text direction.
    pub fn set_text_direction(&mut self, direction: TextDirection) {
        self.attributes.text_direction = Some(direction);
        self.mark_annotated();
    }

    /// Returns the text direction.
    #[inline]
    pub fn text_direction(&self) -> Option<TextDirection> {
        self.attributes.text_direction
    }

    // ========================================================================
    // Actions
    // ========================================================================

    /// Adds an action handler.
    ///
    /// A custom action is added with its label through
    /// [`Self::add_custom_action`]; a bare `CustomAction` handler names
    /// nothing to run and is not registered. The publication of the node reports it
    /// ([`SemanticsDiagnostic::UnlabelledCustomAction`](crate::SemanticsDiagnostic)).
    pub fn add_action(&mut self, action: SemanticsAction, handler: SemanticsActionHandler) {
        if action == SemanticsAction::CustomAction {
            self.rare_mut().unlabelled_custom_action = true;
            self.mark_annotated();
            return;
        }
        self.actions.insert(action, handler);
        self.mark_annotated();
    }

    /// Removes an action; `CustomAction` removes every custom action.
    pub fn remove_action(&mut self, action: SemanticsAction) {
        if action == SemanticsAction::CustomAction {
            // Every custom action goes: each label with its handler.
            if let Some(rare) = self.attributes.rare_if_declared() {
                rare.custom_actions.clear();
            }
            if let Some(rare) = &mut self.rare {
                rare.custom_handlers.clear();
                rare.unlabelled_custom_action = false;
            }
        }
        self.actions.remove(action);
        self.mark_annotated();
    }

    /// Returns whether an action is available.
    #[inline]
    pub fn has_action(&self, action: SemanticsAction) -> bool {
        self.actions.contains_key(action)
            || (action == SemanticsAction::CustomAction && !self.custom_handlers().is_empty())
    }

    /// Returns the registered action handler for a given action.
    ///
    /// This intentionally exposes registration state for tree assembly. Code
    /// dispatching an action received from a platform must also verify that the
    /// action's bit is present in [`Self::effective_actions_as_bits`].
    pub fn action_handler(&self, action: SemanticsAction) -> Option<&SemanticsActionHandler> {
        self.actions.get(action)
    }

    /// What the click assistive technology is offered takes: nothing where there is no click, or one without
    /// arguments.
    pub(crate) fn offered_click_arguments(&self) -> ArgumentForms {
        let is_offered = self.effective_actions_as_bits() & SemanticsAction::Click.value() != 0;
        let click = self.action_handler(SemanticsAction::Click);
        click
            .filter(|_| is_offered)
            .map_or_default(|click| click.arguments().clone())
    }

    /// The standard actions registered here, before blocking policy.
    pub(crate) fn registered_actions(&self) -> impl Iterator<Item = SemanticsAction> + '_ {
        self.actions.keys()
    }

    /// See the field: subjects a forced merge's owner acted on but withheld.
    pub(crate) fn withheld_subjects(&self) -> SubjectSet {
        self.rare
            .as_deref()
            .map_or_else(SubjectSet::default, |rare| rare.withheld_subjects)
    }

    /// Adds `subjects` to [`withheld_subjects`](Self::withheld_subjects).
    pub(crate) fn withhold_subjects(&mut self, subjects: SubjectSet) {
        if subjects != SubjectSet::default() {
            let rare = self.rare_mut();
            rare.withheld_subjects = rare.withheld_subjects.union(subjects);
        }
    }

    /// Forgets the declared expanded state, for a forced merge that cannot
    /// route its transition (ADR-0392 §1).
    pub(crate) fn clear_expanded(&mut self) {
        self.attributes.states.expanded = None;
    }

    /// Whether this configuration declares any of a scrollable's metrics
    /// (position, axis, extents), which are one group.
    pub(crate) fn declares_scroll_group(&self) -> bool {
        let rare = self.attributes.rare();
        rare.scroll_position.is_some()
            || rare.scroll_axis_direction.is_some()
            || rare.scroll_extent_max.is_some()
            || rare.scroll_extent_min.is_some()
    }

    /// All registered standard and custom handler ownership, including blocked
    /// actions, for an assembler retaining captures until its pass is validated.
    ///
    /// This does not authorize dispatch. Platform action routing must still use
    /// the effective action mask and the current delivered offer.
    pub fn registered_action_handlers(&self) -> impl Iterator<Item = &SemanticsActionHandler> {
        self.actions
            .values()
            .chain(self.custom_handlers().iter().map(|(_, handler)| handler))
    }

    /// Tell `handler` when the assistive technology's cursor enters or leaves
    /// the subtree of the node this configuration forms or merges into.
    /// Annotates the configuration, as an action does, so a handler alone
    /// merges into the node above it.
    pub fn add_assistive_focus_handler(&mut self, handler: AssistiveFocusHandler) {
        self.rare_mut().assistive_focus_handlers.push(handler);
        self.mark_annotated();
    }

    /// The handlers told when the assistive technology's cursor enters or
    /// leaves this node's subtree, in the order they were added and merged.
    #[must_use]
    pub fn assistive_focus_handlers(&self) -> &[AssistiveFocusHandler] {
        self.rare
            .as_deref()
            .map_or(&[], |rare| rare.assistive_focus_handlers.as_slice())
    }

    /// Record the ancestor reveal route discovered during render assembly.
    /// This structural directive does not annotate otherwise transparent nodes.
    pub fn set_has_reveal_ancestor(&mut self, value: bool) {
        self.has_reveal_ancestor = value;
    }

    /// Returns a bitmask of registered actions before blocking policy.
    pub fn actions_as_bits(&self) -> u64 {
        let custom = if self.custom_handlers().is_empty() {
            0
        } else {
            SemanticsAction::CustomAction.value()
        };
        self.actions.bits() | custom
    }

    /// Returns the action bits that may be exposed to assistive technology.
    ///
    /// When user actions are blocked, every action but `Blur` is removed.
    /// Publication and action routing both use this policy rather than
    /// [`Self::actions_as_bits`].
    pub fn effective_actions_as_bits(&self) -> u64 {
        let actions = self.actions_as_bits()
            | if self.has_reveal_ancestor {
                SemanticsAction::ScrollIntoView.value()
            } else {
                0
            };
        if self.blocks_user_actions {
            actions & UNBLOCKED_USER_ACTIONS_MASK
        } else {
            actions
        }
    }

    // ========================================================================
    // Custom Actions
    // ========================================================================

    /// Adds a custom action, labelled as assistive technology offers it, with
    /// the handler that runs it, and returns the id it is published under.
    ///
    /// A node offers any number of custom actions, each with its own handler;
    /// the handler receives [`ActionCall::CustomAction`](crate::ActionCall::CustomAction)
    /// with this id.
    pub fn add_custom_action(
        &mut self,
        label: impl AsRef<str>,
        handler: SemanticsActionHandler,
    ) -> CustomActionId {
        let id = CustomActionId::at(self.custom_handlers().len());
        self.attributes
            .rare_mut()
            .custom_actions
            .push(SmolStr::new(label));
        self.rare_mut().custom_handlers.push((id, handler));
        self.mark_annotated();
        id
    }

    /// Adds a custom action whose handler receives `own_id`, for a widget
    /// that offers a changing subset of a fixed list: the handler keeps the id
    /// it names the action by while the actions offered before it come and
    /// go. The id this node publishes is still the action's place in this
    /// node's list.
    pub fn add_custom_action_as(
        &mut self,
        own_id: CustomActionId,
        label: impl AsRef<str>,
        handler: SemanticsActionHandler,
    ) {
        self.attributes
            .rare_mut()
            .custom_actions
            .push(SmolStr::new(label));
        self.rare_mut().custom_handlers.push((own_id, handler));
        self.mark_annotated();
    }

    /// The custom actions this node declares, with their ids, whether or not
    /// a block on user actions hides them.
    pub fn custom_actions(&self) -> impl Iterator<Item = (CustomActionId, &str)> + '_ {
        self.attributes
            .rare()
            .custom_actions
            .iter()
            .enumerate()
            .map(|(index, label)| (CustomActionId::at(index), label.as_str()))
    }

    /// The custom actions assistive technology may request: none while user
    /// actions are blocked.
    pub fn effective_custom_actions(&self) -> impl Iterator<Item = (CustomActionId, &str)> + '_ {
        let blocked = self.blocks_user_actions;
        self.custom_actions().filter(move |_| !blocked)
    }

    /// The custom action `id` names, when the node declares one and user
    /// actions are not blocked.
    pub fn custom_action(&self, id: CustomActionId) -> Option<DeclaredCustomAction<'_>> {
        if self.blocks_user_actions {
            return None;
        }
        let index = id.index();
        let (own_id, handler) = self.custom_handlers().get(index)?;
        Some(DeclaredCustomAction {
            label: self.attributes.rare().custom_actions.get(index)?.as_str(),
            handler,
            own_id: *own_id,
        })
    }

    /// The custom actions assistive technology is offered, in id order: none
    /// while user actions are blocked.
    pub(crate) fn offered_custom_actions(&self) -> impl Iterator<Item = DeclaredCustomAction<'_>> {
        let offered = if self.blocks_user_actions {
            0
        } else {
            self.custom_handlers().len()
        };
        self.attributes
            .rare()
            .custom_actions
            .iter()
            .zip(self.custom_handlers())
            .take(offered)
            .map(|(label, (own_id, handler))| DeclaredCustomAction {
                label: label.as_str(),
                handler,
                own_id: *own_id,
            })
    }

    // ========================================================================
    // Scroll Properties
    // ========================================================================

    /// Sets the scroll position.
    pub fn set_scroll_position(&mut self, position: f64) {
        self.attributes.rare_mut().scroll_position = Some(position);
        self.mark_annotated();
    }

    /// Returns the scroll position.
    #[inline]
    pub fn scroll_position(&self) -> Option<f64> {
        self.attributes.rare().scroll_position
    }

    /// Sets the direction this node's scroll position grows in: its axis,
    /// and whether a larger position shows content further left or up
    /// (a reversed list, or a horizontal one in a right-to-left locale).
    ///
    /// The position and extents stay the scrollable's own pixels; platforms
    /// that read a scroll position from the top or left edge are given it in
    /// that order.
    pub fn set_scroll_axis_direction(&mut self, direction: AxisDirection) {
        self.attributes.rare_mut().scroll_axis_direction = Some(direction);
        self.mark_annotated();
    }

    /// Returns the explicit scroll direction. Scalar ranges without it grow
    /// from top to bottom.
    #[inline]
    #[must_use]
    pub fn scroll_axis_direction(&self) -> Option<AxisDirection> {
        self.attributes.rare().scroll_axis_direction
    }

    /// Sets the scroll extent maximum.
    pub fn set_scroll_extent_max(&mut self, max: f64) {
        self.attributes.rare_mut().scroll_extent_max = Some(max);
        self.mark_annotated();
    }

    /// Returns the scroll extent maximum.
    #[inline]
    pub fn scroll_extent_max(&self) -> Option<f64> {
        self.attributes.rare().scroll_extent_max
    }

    /// Sets the scroll extent minimum.
    pub fn set_scroll_extent_min(&mut self, min: f64) {
        self.attributes.rare_mut().scroll_extent_min = Some(min);
        self.mark_annotated();
    }

    /// Returns the scroll extent minimum.
    #[inline]
    pub fn scroll_extent_min(&self) -> Option<f64> {
        self.attributes.rare().scroll_extent_min
    }

    // ========================================================================
    // Collections: sets, trees, tables
    // ========================================================================

    /// Sets this node's zero-based place among the members of its set: the
    /// "12" of "item 12 of 100" is `11`.
    ///
    /// The size of the set belongs to the container, not to the member
    /// ([`Self::set_size_of_set`]).
    ///
    /// A position the adapters cannot convert (`i32::MAX` and past, whose
    /// one-based form overflows an `i32`) is not stored, so every reader, the
    /// assembly's set checks included, agrees it is not published.
    pub fn set_position_in_set(&mut self, index: usize) {
        if index >= i32::MAX as usize {
            self.clear_position_in_set();
        } else {
            self.index_origin = Some(crate::SemanticsIndexOrigin::Authored);
            self.attributes.collection.set_position_in_set(Some(index));
        }
        self.mark_annotated();
    }

    /// Forgets this node's place among the members of its set: the assembly
    /// withholds a position that would be announced against a size that is
    /// not its set's.
    pub fn clear_position_in_set(&mut self) {
        self.attributes.collection.set_position_in_set(None);
        self.index_origin = None;
    }

    /// Moves this node's place among the members of its set to `to`: what a member whose label is
    /// read in parts beneath it does, as a reader passes it over and stops at the first part.
    pub fn move_position_in_set(&mut self, to: &mut Self) {
        if let Some(index) = self.position_in_set() {
            to.set_position_in_set(index);
            to.index_origin = self.index_origin;
            self.clear_position_in_set();
        }
    }

    /// Forgets where this cell or header sits in its table, for the same
    /// reason as [`Self::clear_position_in_set`].
    pub fn clear_cell_position(&mut self) {
        self.attributes.collection.set_cell(None);
    }

    /// Forgets this row's own place in its table.
    pub fn clear_row_index(&mut self) {
        self.attributes.collection.set_row(None);
    }

    /// Returns this node's place among the members of its set.
    #[inline]
    #[must_use]
    pub fn position_in_set(&self) -> Option<usize> {
        self.attributes.collection.position_in_set()
    }

    /// Sets how many members the set this node contains has: the "100" of
    /// "item 12 of 100". A set whose size is not known says so with
    /// [`SetSize::Unknown`]; the number of members built so far is not its
    /// size.
    ///
    /// The container is a node of its own and so is each member: AccessKit
    /// reads a member's set size from its ancestors, so a member folded into
    /// its container would lose its "of 1". Declaring a size therefore makes
    /// this a semantics boundary with explicit child nodes, as
    /// [`Self::set_collection`] does.
    pub fn set_size_of_set(&mut self, size: SetSize) {
        self.attributes
            .collection
            .set_set_size(Some(size.normalized()));
        if self.attributes.collection.position_in_set().is_none() {
            self.set_semantics_boundary(true);
            self.set_explicit_child_nodes(true);
        }
        self.mark_annotated();
    }

    /// Returns how many members the set this node contains has.
    #[inline]
    #[must_use]
    pub fn size_of_set(&self) -> Option<SetSize> {
        self.attributes.collection.set_size()
    }

    /// Sets the depth of a tree item, a list item or a row: `1` is the top
    /// level.
    pub fn set_level(&mut self, level: NonZeroU32) {
        self.attributes.collection.set_level(Some(level));
        self.mark_annotated();
    }

    /// Returns the depth of this tree item, list item or row.
    #[inline]
    #[must_use]
    pub fn level(&self) -> Option<NonZeroU32> {
        self.attributes.collection.level()
    }

    /// Sets the number of rows and columns of the table, grid or tree grid
    /// this node is.
    pub fn set_table_shape(&mut self, shape: TableShape) {
        self.attributes.collection.set_table(Some(shape));
        self.mark_annotated();
    }

    /// Returns the number of rows and columns of the table this node is.
    #[inline]
    #[must_use]
    pub fn table_shape(&self) -> Option<TableShape> {
        self.attributes.collection.table()
    }

    /// The table shape publication keeps: the declared one when this node's
    /// role supports one, as a table, a grid or a tree grid does. A shape on a
    /// list is dropped from the published node, so it bounds no cell below.
    #[must_use]
    pub fn published_table_shape(&self) -> Option<TableShape> {
        self.table_shape().filter(|_| {
            crate::applicability::applicable(
                self.attributes.effective_role(),
                crate::applicability::RoleAttribute::TableShape,
            )
        })
    }

    /// Sets where this cell, row or header sits in its table.
    pub fn set_cell_position(&mut self, position: CellPosition) {
        self.attributes.collection.set_cell(Some(position));
        self.mark_annotated();
    }

    /// Returns where this cell, row or header sits in its table.
    #[inline]
    #[must_use]
    pub fn cell_position(&self) -> Option<CellPosition> {
        self.attributes.collection.cell()
    }

    /// Sets this row's own place in its table, counted from one as
    /// `aria-rowindex` is. A cell or a header declares its row and column
    /// together ([`Self::set_cell_position`]).
    pub fn set_row_index(&mut self, row: NonZeroUsize) {
        self.attributes.collection.set_row(Some(row));
        self.mark_annotated();
    }

    /// Returns this row's own place in its table.
    #[inline]
    #[must_use]
    pub fn row_index(&self) -> Option<NonZeroUsize> {
        self.attributes.collection.row()
    }

    /// Sets the order the column or row this header heads is sorted in.
    pub fn set_sort_direction(&mut self, direction: SortDirection) {
        self.attributes.collection.set_sort(Some(direction));
        self.mark_annotated();
    }

    /// Returns the order the column or row this header heads is sorted in.
    #[inline]
    #[must_use]
    pub fn sort_direction(&self) -> Option<SortDirection> {
        self.attributes.collection.sort()
    }

    /// Sets whether the list, tree, grid or tab list this node is allows more
    /// than one selected member.
    pub fn set_multiselectable(&mut self, multiselectable: bool) {
        self.attributes
            .collection
            .set_multiselectable(Some(multiselectable));
        self.mark_annotated();
    }

    /// Returns whether this container allows more than one selected member.
    #[inline]
    #[must_use]
    pub fn multiselectable(&self) -> Option<bool> {
        self.attributes.collection.multiselectable()
    }

    // ========================================================================
    // Text Field Properties
    // ========================================================================

    /// Declares the field's text as runs, with its selection: published as
    /// the field's `TextRun` children once the pipeline has given the runs
    /// their identities. Only a text field publishes runs.
    pub fn set_text_content(&mut self, content: crate::TextContent) {
        self.attributes.text = Some(Arc::new(content));
        self.mark_annotated();
    }

    /// Moves the text content's runs by `by`.
    pub(crate) fn translate_text(&mut self, by: flui_foundation::geometry::Offset) {
        if let Some(content) = &mut self.attributes.text {
            std::sync::Arc::make_mut(content).translate(by);
        }
    }

    /// Removes the field's text runs, as when their geometry cannot be
    /// published.
    pub fn clear_text_content(&mut self) {
        self.attributes.text = None;
    }

    /// The field's text as runs, if declared.
    #[inline]
    pub fn text_content(&self) -> Option<&crate::TextContent> {
        self.attributes.text.as_deref()
    }

    /// Declares the document's selection across the texts beneath this node
    /// (ADR-0214 §3): published as the node's text selection in the runs of
    /// the texts whose anchors it names, once both are published beneath it.
    /// `None` clears it.
    pub fn set_document_selection(&mut self, selection: Option<crate::DocumentSelection>) {
        self.attributes.rare_mut().document_selection = selection;
        self.mark_annotated();
    }

    /// The document's selection, if declared.
    #[inline]
    pub fn document_selection(&self) -> Option<&crate::DocumentSelection> {
        self.attributes.rare().document_selection.as_ref()
    }

    /// Publishes runs `runs` of the enclosing text, the nearest ancestor
    /// that declares [`text_content`](Self::text_content), as this node's
    /// children instead of that text's (ADR-0214 §2 as amended): a link of
    /// a selectable paragraph, or the text between its links, holds its own.
    /// The regions of one text cover its runs in order, without overlap.
    /// Runs are laid out in the space of the text, so the node that holds them is
    /// left in it, its [`origin`](crate::SemanticsNode::origin) zero.
    /// `None` clears it.
    pub fn set_hosted_runs(&mut self, runs: Option<std::ops::Range<usize>>) {
        self.attributes.rare_mut().hosted_runs = runs;
        self.mark_annotated();
    }

    /// The runs of the enclosing text this node holds, if any.
    #[inline]
    pub fn hosted_runs(&self) -> Option<std::ops::Range<usize>> {
        self.attributes.rare().hosted_runs.clone()
    }

    // ========================================================================
    // Relations
    // ========================================================================

    /// Declares that the node this configuration forms or merges into is
    /// named by `anchor`, so other nodes' relations to it resolve here.
    pub fn add_anchor(&mut self, anchor: SemanticsAnchor) {
        if !self.attributes.rare().anchors.contains(&anchor) {
            self.attributes.rare_mut().anchors.push(anchor);
        }
        self.mark_annotated();
    }

    /// The anchors naming this node.
    #[inline]
    pub fn anchors(&self) -> &[SemanticsAnchor] {
        &self.attributes.rare().anchors
    }

    /// Relates this node to every node `anchor` names.
    pub fn add_relation(&mut self, relation: SemanticsRelation, anchor: SemanticsAnchor) {
        let entry = (relation, anchor);
        if !self.attributes.rare().relations.contains(&entry) {
            self.attributes.rare_mut().relations.push(entry);
        }
        self.mark_annotated();
    }

    /// This node's relations, each to the nodes its anchor names.
    #[inline]
    pub fn relations(&self) -> &[(SemanticsRelation, SemanticsAnchor)] {
        &self.attributes.rare().relations
    }

    // ========================================================================
    // Role
    // ========================================================================

    /// Sets the [`SemanticsRole`] for this node.
    ///
    /// `SemanticsRole::None` is the default; pass any other variant when
    /// the node is a structural element (Button, TextField, Table, etc.)
    /// the platform adapter should expose with a specific accessibility
    /// role.
    #[inline]
    pub fn set_role(&mut self, role: SemanticsRole) {
        self.attributes.role = role;
        // A level belongs to a heading: a node that stops being one drops it,
        // so a heading it becomes again starts without a stale level.
        if role != SemanticsRole::Heading {
            self.attributes.heading_level = None;
        }
        self.mark_annotated();
    }

    /// Returns the [`SemanticsRole`] for this node. Defaults to
    /// `SemanticsRole::None`.
    #[inline]
    pub fn role(&self) -> SemanticsRole {
        self.attributes.role
    }

    /// Builder-style role setter for chained construction.
    #[must_use]
    pub fn with_role(mut self, role: SemanticsRole) -> Self {
        self.set_role(role);
        self
    }

    // ========================================================================
    // Merging and Copying
    // ========================================================================

    /// Returns whether what is absorbed beneath this configuration names a
    /// control (ADR-0332 §2): the answer the assembly carries down to
    /// [`can_absorb`](Self::can_absorb) and [`can_join`](Self::can_join).
    ///
    /// A control named by what it holds (a button, a link, a checkable
    /// control, a menu item, a tab, an option, a tree item) starts the
    /// scope. A configuration that forms a node of another kind, or declares
    /// any other role that is not content, ends it. A configuration without
    /// a role, or with a content role, that forms no node passes on
    /// `enclosing`, the answer of the configuration above it: what it
    /// absorbs travels up to the same control. A route scope ends it.
    #[must_use]
    pub fn names_a_control(&self, forms_node: bool, enclosing: bool) -> bool {
        if self.scopes_route() {
            return false;
        }
        let role = self.attributes.role;
        if is_named_by_content(role) {
            return true;
        }
        let passes_on = !forms_node && (role == SemanticsRole::None || is_naming_role(role));
        passes_on && enclosing
    }

    /// Returns whether this configuration can take `descendant`, a
    /// configuration beneath it that forms no node of its own.
    ///
    /// Labels and hints concatenate, relations and disjoint actions combine,
    /// and first-wins metadata stays compatible. Two roles, a state both
    /// declare, a live region on both sides, competing non-empty values,
    /// numeric ranges, platform views or text lengths, or a repeated action
    /// require separate nodes (ADR-0206, decision 4). A state declared
    /// `false` counts: a node's shape does not depend on its current values.
    ///
    /// So do words in another language than the one this configuration is there to state, unless
    /// they name a control (ADR-0590 §1).
    ///
    /// `names_a_control` is [`names_a_control`](Self::names_a_control) of
    /// this configuration, and it changes the role row (ADR-0332): what is
    /// absorbed here ends in a control's node, so a descendant whose role
    /// names content (an image, a heading, a text-level role) is taken
    /// whatever role this configuration has. A button over a labelled image is
    /// one named button, not a nameless button with an image beneath it.
    #[must_use]
    pub fn can_absorb(&self, descendant: &SemanticsConfiguration, names_a_control: bool) -> bool {
        !self.keeps_apart(descendant)
            && self.shares_a_node_with(descendant, names_a_control && descendant.has_naming_role())
            && (names_a_control || !self.speaks_over(descendant))
    }

    /// Returns whether this configuration and `sibling`, both absorbed by
    /// one configuration above them, can be in its node together.
    ///
    /// The rules are those of [`can_absorb`](Self::can_absorb), read between
    /// two siblings, which are in no order. Where they name a control
    /// (`names_a_control` of the configuration above them), two roles
    /// do not compete when both name content: an icon and a heading in one
    /// button are one name.
    #[must_use]
    pub fn can_join(&self, sibling: &SemanticsConfiguration, names_a_control: bool) -> bool {
        let folds = names_a_control && self.has_naming_role() && sibling.has_naming_role();
        !self.keeps_apart(sibling)
            && !sibling.keeps_apart(self)
            && self.shares_a_node_with(sibling, folds)
    }

    /// Whether `joining`, a configuration that would be folded into this one's
    /// node (as a descendant or a sibling), must form a node of its own
    /// instead (ADR-0407 §3). Read only for an annotated `joining`: one that
    /// says nothing but its identifier contributes nothing and is never
    /// folded. This configuration is read whether or not it is annotated,
    /// since an identifier annotates nothing and a container that only names
    /// itself still keeps a control named otherwise apart.
    ///
    /// - **Two identifiers.** A node publishes one, so a control named
    ///   otherwise than the node keeps its own node and the id its author
    ///   gave it.
    /// - **A view of the system.** What it says is put in its node's place.
    /// - **A disabled control joining actions.** `joining` says it is disabled
    ///   and this configuration offers a user action: folded, the node would
    ///   read as disabled and refuse that action (`SemanticsOwner` refuses
    ///   every action but focus, blur and reveal on a disabled node).
    ///   A disabled configuration that absorbs one with actions is the
    ///   author declaring the subtree disabled, and still absorbs it;
    ///   [`can_join`](Self::can_join) reads both directions, as siblings.
    fn keeps_apart(&self, joining: &SemanticsConfiguration) -> bool {
        if !joining.has_been_annotated {
            return false;
        }
        let names_another = matches!(
            (self.identifier(), joining.identifier()),
            (Some(mine), Some(theirs)) if mine != theirs
        );
        names_another || joining.native_view().is_some() || joining.disables_actions_of(self)
    }

    /// Whether this configuration offers a user action that a disabled node refuses.
    #[inline]
    pub(crate) fn has_disabling_user_actions(&self) -> bool {
        const STAY_AVAILABLE: u64 = SemanticsAction::Focus.value()
            | SemanticsAction::Blur.value()
            | SemanticsAction::ScrollIntoView.value()
            | SemanticsAction::ShowTooltip.value()
            | SemanticsAction::HideTooltip.value();
        self.actions_as_bits() & !STAY_AVAILABLE != 0
    }

    /// Whether this configuration says it is disabled while `other` offers a
    /// user action, one that a disabled node refuses.
    fn disables_actions_of(&self, other: &SemanticsConfiguration) -> bool {
        self.is_enabled() == Some(false) && other.has_disabling_user_actions()
    }

    /// Returns whether this configuration, absorbed by the configuration
    /// above it, can stay there beside `node`, a sibling that configuration
    /// refused and that is therefore a node of its own.
    ///
    /// The rules are those of [`can_join`](Self::can_join), with one
    /// difference where the two name a control (`names_a_control`): a role
    /// that names content does not compete with the role of a node it will
    /// not share, so a check box beside an icon does not keep the icon from
    /// naming the button around both. Every other row is compared: a sibling
    /// that repeats the node's action or state still forms its own node.
    /// Identifiers are not compared: the two are in different nodes already.
    #[must_use]
    pub fn can_stay_beside(&self, node: &SemanticsConfiguration, names_a_control: bool) -> bool {
        self.shares_a_node_with(node, names_a_control && self.has_naming_role())
    }

    /// Whether this configuration's role is content that names a control
    /// it is beneath. A route scope never is.
    #[inline]
    pub(crate) fn has_naming_role(&self) -> bool {
        is_naming_role(self.attributes.role) && !self.scopes_route()
    }

    /// Whether any semantic property or action has been annotated on this configuration.
    #[inline]
    pub(crate) const fn is_annotated(&self) -> bool {
        self.has_been_annotated
    }

    /// Bitmask of every symmetric single-owner predicate checked by
    /// [`Self::shares_a_node_with`] (excluding explicit-role folding):
    /// low 64 bits hold non-custom action bits; high 64 bits pack the 18
    /// [`States`] bits, 8 [`Collection`](crate::collection::Collection) bits,
    /// and 7 exclusive singleton flags.
    pub(crate) fn share_conflict_bits(&self) -> u128 {
        // Exhaustive: a new attribute does not compile until it decides here.
        let SemanticsAttributes {
            states,
            live,
            live_atomic,
            label: _,
            value,
            hint: _,
            // Compared by `keeps_apart`, which `can_absorb` and
            // `can_join` read and `can_stay_beside` does not.
            identifier: _,
            text_direction: _,
            text,
            heading_level: _,
            role: _,
            collection,
            numeric_range,
            // Destructured below.
            rare: _,
        } = &self.attributes;
        let RareAttributes {
            tooltip: _,
            placeholder: _,
            fallback_label: _,
            keyboard_shortcut: _,
            language: _,
            words_language: _,
            url: _,
            // Kept apart by `keeps_apart`.
            native_view: _,
            role_description: _,
            custom_actions: _,
            // One group, read by `declares_scroll_group`.
            scroll_position: _,
            scroll_axis_direction: _,
            scroll_extent_max: _,
            scroll_extent_min: _,
            document_selection,
            hosted_runs,
            anchors: _,
            relations: _,
        } = self.attributes.rare();
        let action_bits = self.actions_as_bits() & !SemanticsAction::CustomAction.value();
        let non_empty_value = value.as_ref().is_some_and(|v| !v.is_empty());
        let group_bits = u64::from(states.declared_bits())
            | (u64::from(collection.declared_bits()) << 18)
            | (u64::from(self.declares_scroll_group()) << 26)
            | (u64::from(live.is_some() || live_atomic.is_some()) << 27)
            | (u64::from(non_empty_value) << 28)
            | (u64::from(numeric_range.is_some()) << 29)
            | (u64::from(text.is_some()) << 30)
            | (u64::from(hosted_runs.is_some()) << 31)
            | (u64::from(document_selection.is_some()) << 32);
        u128::from(action_bits) | (u128::from(group_bits) << 64)
    }

    /// The rules the predicates share, which are symmetric; `roles_fold` says that the two
    /// roles, when both are explicit, form one node all the same.
    fn shares_a_node_with(&self, other: &SemanticsConfiguration, roles_fold: bool) -> bool {
        if !self.has_been_annotated || !other.has_been_annotated {
            return true;
        }
        if self.has_explicit_role() && other.has_explicit_role() && !roles_fold {
            return false;
        }
        (self.share_conflict_bits() & other.share_conflict_bits()) == 0
    }

    /// A role, or the route scope a page declares, which a second one
    /// cannot share a node with.
    #[inline]
    pub(crate) fn has_explicit_role(&self) -> bool {
        self.attributes.role != SemanticsRole::None || self.scopes_route()
    }

    /// Absorbs the semantic information from another configuration.
    ///
    /// The merge rules, per group (ADR-0206, decision 4):
    ///
    /// - **States** — each by its own rule ([`States`]): as the receiver
    ///   declares it, else as the contributor does; `toggled` is also taken
    ///   from a contributor that brings the role the node publishes
    ///   (ADR-0392 §2).
    /// - **Role** — by specificity, see `more_specific_role`; without a
    ///   role on either side, none.
    /// - **Actions** — each standard action changes one group of
    ///   attributes, its subject (ADR-0392). The configuration whose
    ///   declaration of the group the node publishes owns it; an owner that
    ///   acts on it (registers one of its actions, or declares itself
    ///   disabled) supplies every handler of it, and one it does not offer
    ///   is taken from nobody. Every other action keeps the first handler:
    ///   the receiver's, else the first contributor's. Assembly absorbs in
    ///   reading order (reading rank, then tree order). Eligibility is filtered
    ///   first: if `other.blocks_user_actions == true`, only actions in the
    ///   `UNBLOCKED_USER_ACTIONS_MASK` mask cross, but a blocked handler
    ///   still makes its owner act on its subject.
    /// - **Custom actions** — the contributor's follow the receiver's, each
    ///   with its own handler; a contributor that blocks user actions adds
    ///   none.
    /// - **Assistive-focus handlers** — the contributor's follow the receiver's.
    /// - **Anchors, relations** — union.
    /// - **Label / hint** — joined with a space.
    /// - **Identifier** — first wins: the receiver keeps its own and takes the
    ///   contributor's when it has none (ADR-0407 §3). Two different ones never
    ///   reach one fold of an ordinary merge, since `can_absorb` and `can_join`
    ///   refuse them; a forced merge keeps the first.
    /// - **Everything else** — first wins: the receiver keeps what it has.
    ///
    /// `blocks_user_actions` on the *parent* is unchanged by absorb —
    /// only the child's flag controls the action-mask filter applied
    /// to the child's actions during the merge.
    pub fn absorb(&mut self, other: &SemanticsConfiguration) {
        self.absorb_with(other, None);
    }

    /// Absorbs `enclosing`, an annotation whose only content is the control
    /// this configuration forms, so that a `Semantics` around a button names
    /// the button's node instead of forming one above it (ADR-0407 §2).
    ///
    /// The rules are [`absorb`](Self::absorb)'s with `enclosing` read first,
    /// as it reads above the control: its label and hint come before this
    /// node's own, and its identifier wins. The caller has asked
    /// whether `enclosing` [`can_absorb`](Self::can_absorb) this one first.
    pub fn absorb_enclosing(&mut self, enclosing: &SemanticsConfiguration) {
        let own_language = self.own_language();
        let said_words = self.says_words();
        let label = self.attributes.label.take();
        let hint = self.attributes.hint.take();
        let identifier = self.attributes.identifier.take();
        self.attributes
            .identifier
            .clone_from(&enclosing.attributes.identifier);
        self.absorb(enclosing);
        let append = |target: &mut Option<SmolStr>, own: Option<SmolStr>| {
            *target = match (target.take(), own) {
                (Some(outer), Some(own)) => Some(join_strings(&outer, &own)),
                (outer, own) => outer.or(own),
            };
        };
        append(&mut self.attributes.label, label);
        append(&mut self.attributes.hint, hint);
        self.absorb_enclosing_language(own_language, said_words, enclosing);
        if self.attributes.identifier.is_none() {
            self.attributes.identifier = identifier;
        }
    }

    /// Starts a forced merge (`MergeSemantics`) of `parts` into this
    /// configuration, the receiver: `parts` are every configuration the
    /// merge will absorb, in fold order (ADR-0392 §2).
    ///
    /// The merge plans the owner of each action's subject from all of them
    /// first, drops the receiver's own handlers the plan gives to another
    /// part, and then [`ForcedMerge::absorb`] takes each part, in the same
    /// order, by that plan.
    pub fn forced_merge<'a, I>(&mut self, parts: I) -> ForcedMerge<'_>
    where
        I: Iterator<Item = &'a SemanticsConfiguration> + Clone,
    {
        let plan = ActionPlan::new(self, parts);
        // Pinned before the fold (ADR-0223): dropping them here releases no
        // last owner.
        self.actions.retain(|action| plan.admits(action, 0));
        ForcedMerge {
            receiver: Some(self),
            plan,
            next: 1,
        }
    }

    /// [`absorb`](Self::absorb), or a forced merge's step for the part at a
    /// place of `planned`.
    fn absorb_with(
        &mut self,
        other: &SemanticsConfiguration,
        planned: Option<(&ActionPlan, FoldPlace)>,
    ) {
        if !other.has_been_annotated {
            return;
        }

        // ----- standard actions -----
        // An ordinary merge never takes a second handler for one action (two
        // conflict, `shares_a_node_with`); a forced merge takes each from the
        // part its plan admits, the first one where several are admitted.
        let effective_other_actions = other.effective_actions_as_bits();
        for (action, handler) in other.actions.iter() {
            if (action.value() & effective_other_actions) == 0 {
                continue;
            }
            match planned {
                None => {
                    self.actions.insert(*action, handler.clone());
                }
                Some((plan, place)) => {
                    if plan.admits(*action, place) {
                        self.actions.insert_if_absent(*action, || handler.clone());
                    }
                }
            }
        }
        self.focus_node = self.focus_node.or(other.focus_node);
        self.withhold_subjects(other.withheld_subjects());
        if other.has_unlabelled_custom_action() {
            self.rare_mut().unlabelled_custom_action = true;
        }
        // Custom actions append, each with its own handler, so the
        // contributor's ids follow the receiver's. A contributor that blocks
        // user actions contributes none.
        if !other.blocks_user_actions {
            let theirs = &other.attributes.rare().custom_actions;
            if !theirs.is_empty() {
                self.attributes
                    .rare_mut()
                    .custom_actions
                    .extend(theirs.iter().cloned());
            }
            let handlers = other.custom_handlers();
            if !handlers.is_empty() {
                self.rare_mut()
                    .custom_handlers
                    .extend(handlers.iter().map(|(id, handler)| (*id, handler.clone())));
            }
        }
        // The cursor in the contributor's subtree is in the merged node's:
        // every handler goes along, blocked user actions or not.
        let other_focus_handlers = other.assistive_focus_handlers();
        if !other_focus_handlers.is_empty() {
            self.rare_mut()
                .assistive_focus_handlers
                .extend(other_focus_handlers.iter().map(Rc::clone));
        }

        // Before the words are: whose they are decides.
        self.absorb_language(other);

        // Exhaustive: a new attribute does not compile until it decides here.
        let SemanticsAttributes {
            states,
            live,
            live_atomic,
            label,
            value,
            hint,
            // First wins below (ADR-0407): the node a control joins carries
            // the control's identifier unless it names itself.
            identifier,
            text_direction,
            text,
            heading_level,
            role,
            collection,
            numeric_range,
            // Absorbed below, when the contributor declared any.
            rare: _,
        } = &other.attributes;
        let mine = &mut self.attributes;

        mine.states.merge(states);
        mine.role = more_specific_role(mine.role, *role);

        // ----- label and hint (joined with a space) -----
        let concat = |target: &mut Option<SmolStr>, source: &Option<SmolStr>| match (
            target.as_ref(),
            source,
        ) {
            (_, None) => {}
            (None, Some(source)) => *target = Some(source.clone()),
            (Some(existing), Some(source)) => *target = Some(join_strings(existing, source)),
        };
        concat(&mut mine.label, label);
        concat(&mut mine.hint, hint);

        // ----- first wins -----
        fn keep<T: Clone>(target: &mut Option<T>, source: Option<&T>) {
            if target.is_none() {
                *target = source.cloned();
            }
        }
        // A live group is copied whole, never mixed from two regions.
        if mine.live.is_none() && mine.live_atomic.is_none() {
            mine.live = *live;
            mine.live_atomic = *live_atomic;
        }
        keep(&mut mine.identifier, identifier.as_ref());
        // An empty value is no claim, as in `can_absorb`: it conflicts with none, and so it must
        // not stand in the way of one.
        if mine.value.as_deref().is_none_or(str::is_empty) && value.is_some() {
            mine.value.clone_from(value);
        }
        keep(&mut mine.text_direction, text_direction.as_ref());
        keep(&mut mine.text, text.as_ref());
        keep(&mut mine.heading_level, heading_level.as_ref());
        keep(&mut mine.numeric_range, numeric_range.as_ref());

        // A receiver keeps the places it declares and takes the rest, so a
        // container that already knows its size takes a position from a member
        // folded into it. A declared collection's places stay on its own
        // boundary, and a position taken carries the declaration it came from.
        if other.declared_collection().is_none() {
            let had_position = mine.collection.position_in_set().is_some();
            mine.collection.absorb(collection);
            if !had_position && mine.collection.position_in_set().is_some() {
                self.index_origin = other.index_origin;
            }
        }

        // A contributor that declared none of the rare attributes has none
        // to give, and the receiver allocates no room for them.
        if let Some(theirs) = other.attributes.rare_declared() {
            let RareAttributes {
                tooltip,
                placeholder,
                fallback_label,
                keyboard_shortcut,
                // Taken above, by the words each of the two says.
                language: _,
                words_language: _,
                url,
                // A forced merge has one node for all its parts, which has words of its own, and
                // no node with words is a view's.
                native_view: _,
                role_description,
                // Appended above, with their handlers.
                custom_actions: _,
                scroll_position,
                scroll_axis_direction,
                scroll_extent_max,
                scroll_extent_min,
                document_selection,
                hosted_runs,
                anchors,
                relations,
            } = theirs;
            let mine = mine.rare_mut();
            for anchor in anchors {
                if !mine.anchors.contains(anchor) {
                    mine.anchors.push(anchor.clone());
                }
            }
            for entry in relations {
                if !mine.relations.contains(entry) {
                    mine.relations.push(entry.clone());
                }
            }
            // A scroll group is one scrollable's metrics: the receiver keeps
            // its own whole, or takes the contributor's whole, never a mix of
            // the two.
            if mine.scroll_axis_direction.is_none()
                && mine.scroll_position.is_none()
                && mine.scroll_extent_max.is_none()
                && mine.scroll_extent_min.is_none()
            {
                mine.scroll_axis_direction = *scroll_axis_direction;
                mine.scroll_position = *scroll_position;
                mine.scroll_extent_max = *scroll_extent_max;
                mine.scroll_extent_min = *scroll_extent_min;
            }
            keep(&mut mine.tooltip, tooltip.as_ref());
            keep(&mut mine.placeholder, placeholder.as_ref());
            keep(&mut mine.fallback_label, fallback_label.as_ref());
            keep(&mut mine.keyboard_shortcut, keyboard_shortcut.as_ref());
            keep(&mut mine.url, url.as_ref());
            keep(&mut mine.role_description, role_description.as_ref());
            keep(&mut mine.document_selection, document_selection.as_ref());
            keep(&mut mine.hosted_runs, hosted_runs.as_ref());
        }
        // A level belongs to a heading, as in `set_role`: a merge whose role is
        // not one publishes no level and keeps none to revive.
        let mine = &mut self.attributes;
        if mine.role != SemanticsRole::Heading {
            mine.heading_level = None;
        }
        // A forced merge publishes the states that belong to an action's
        // owner from that owner (ADR-0392 §2).
        if let Some((plan, place)) = planned {
            let theirs = &other.attributes.states;
            if plan.owner(ActionSubject::Toggle) == Some(place) {
                mine.states.toggled = theirs.toggled;
            }
            if plan.owner(ActionSubject::Selection) == Some(place) {
                mine.states.selected = theirs.selected;
            }
            if plan.enabled_from() == Some(place) {
                mine.states.enabled = theirs.enabled;
            }
        }

        self.has_been_annotated |= other.has_been_annotated;
    }
}

/// A forced merge in progress (`MergeSemantics`), from
/// [`SemanticsConfiguration::forced_merge`]: it absorbs the planned parts one
/// at a time, in the order the plan read them.
#[derive(Debug)]
#[must_use = "a forced merge absorbs its parts through `absorb`"]
pub struct ForcedMerge<'c> {
    /// `None` once [`finish`](Self::finish) handed it back.
    receiver: Option<&'c mut SemanticsConfiguration>,
    plan: ActionPlan,
    /// The place of the next part in fold order.
    next: FoldPlace,
}

impl<'c> ForcedMerge<'c> {
    /// Absorbs the next part: the one after the last absorbed, in the order
    /// `parts` listed them.
    pub fn absorb(&mut self, part: &SemanticsConfiguration) {
        let receiver = self
            .receiver
            .as_deref_mut()
            .expect("BUG: a finished merge absorbs nothing");
        receiver.absorb_with(part, Some((&self.plan, self.next)));
        self.next += 1;
    }

    /// The receiver as merged so far.
    #[must_use]
    pub fn receiver(&self) -> &SemanticsConfiguration {
        self.receiver
            .as_deref()
            .expect("BUG: a finished merge has no receiver")
    }

    /// Ends the merge and hands the merged receiver back.
    pub fn finish(mut self) -> &'c mut SemanticsConfiguration {
        let receiver = self.receiver.take().expect("BUG: a merge finishes once");
        self.plan.settle(receiver);
        receiver
    }
}

impl Drop for ForcedMerge<'_> {
    /// A merge dropped before [`finish`](Self::finish) still records what
    /// its owners withheld.
    fn drop(&mut self) {
        if let Some(receiver) = self.receiver.take() {
            self.plan.settle(receiver);
        }
    }
}
/// A role that describes content, not a control or a structure: the lowest
/// rank of [`more_specific_role`], and what a control named by its contents
/// takes from beneath it (ADR-0332).
const fn is_content(role: SemanticsRole) -> bool {
    matches!(
        role,
        SemanticsRole::Image
            | SemanticsRole::Heading
            | SemanticsRole::Paragraph
            | SemanticsRole::Caption
            | SemanticsRole::Code
            | SemanticsRole::Emphasis
            | SemanticsRole::Strong
            | SemanticsRole::Insertion
            | SemanticsRole::Deletion
            | SemanticsRole::Term
            | SemanticsRole::Definition
            | SemanticsRole::Time
            | SemanticsRole::Math
            | SemanticsRole::Meter
            | SemanticsRole::ProgressBar
    )
}

/// Content whose label names the control it is beneath (ADR-0332): every
/// content role but the read-only values. A meter or a progress bar carries
/// a numeric range, which a control's node cannot publish, so it stays a
/// node of its own.
const fn is_naming_role(role: SemanticsRole) -> bool {
    is_content(role) && !matches!(role, SemanticsRole::Meter | SemanticsRole::ProgressBar)
}

/// A control that is one activatable thing named by what it holds
/// (ADR-0332): what is beneath it is its name, not a node to visit.
const fn is_named_by_content(role: SemanticsRole) -> bool {
    matches!(
        role,
        SemanticsRole::Button
            | SemanticsRole::Link
            | SemanticsRole::CheckBox
            | SemanticsRole::RadioButton
            | SemanticsRole::Switch
            | SemanticsRole::MenuItem
            | SemanticsRole::MenuItemCheckbox
            | SemanticsRole::MenuItemRadio
            | SemanticsRole::Tab
            | SemanticsRole::ListBoxOption
            | SemanticsRole::TreeItem
    )
}

/// The role one node built from two takes (ADR-0206, decision 4).
///
/// A structural role (tab, list item, dialog, …) is authored structure and
/// outranks every interactive kind, as an explicit role always did. Among
/// interactive kinds the more specific wins: a checkable role (menu checkable
/// items included), then a button, then a link, text field, slider or other
/// value control (spin button, scroll bar, separator, combo box), then
/// content (an image, a heading, a read-only value such as a meter or
/// progress bar, or a text-level role such as a paragraph). On a tie the receiver keeps its role.
/// The order is what makes a merged list tile with a radio a radio button
/// rather than a button
/// (`merge_semantics_over_a_tile_and_radio_announces_as_one_radio_button`).
pub(crate) fn more_specific_role(
    receiver: SemanticsRole,
    contributor: SemanticsRole,
) -> SemanticsRole {
    fn rank(role: SemanticsRole) -> u8 {
        match role {
            SemanticsRole::None => 0,
            role if is_content(role) => 1,
            SemanticsRole::Link
            | SemanticsRole::Slider
            | SemanticsRole::SpinButton
            | SemanticsRole::ScrollBar
            | SemanticsRole::Separator
            | SemanticsRole::ComboBox => 2,
            role if role.is_text_input() => 2,
            SemanticsRole::Button => 3,
            SemanticsRole::CheckBox
            | SemanticsRole::RadioButton
            | SemanticsRole::Switch
            | SemanticsRole::MenuItemCheckbox
            | SemanticsRole::MenuItemRadio => 4,
            _ => 5,
        }
    }
    if rank(contributor) > rank(receiver) {
        contributor
    } else {
        receiver
    }
}

impl std::fmt::Debug for SemanticsConfiguration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticsConfiguration")
            .field("is_semantics_boundary", &self.is_semantics_boundary)
            .field("is_merge_boundary", &self.is_merge_boundary)
            .field(
                "is_merging_semantics_of_descendants",
                &self.is_merging_semantics_of_descendants(),
            )
            .field("role", &self.attributes.role)
            .field("states", &self.attributes.states)
            .field("label", &self.attributes.label)
            .field("value", &self.attributes.value)
            .field("hint", &self.attributes.hint)
            .field("identifier", &self.attributes.identifier)
            .field("actions", &self.actions.keys().collect::<Vec<_>>())
            .field(
                "has_unlabelled_custom_action",
                &self.has_unlabelled_custom_action(),
            )
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_compatibility_is_symmetric(
        left: &SemanticsConfiguration,
        right: &SemanticsConfiguration,
        expected: bool,
    ) {
        assert_eq!(left.shares_a_node_with(right, false), expected);
        assert_eq!(right.shares_a_node_with(left, false), expected);
    }

    #[test]
    fn compatibility_rules_for_modeled_fields() {
        let empty = SemanticsConfiguration::new();
        let mut label_a = SemanticsConfiguration::new();
        label_a.set_label("Alpha");
        let mut label_b = SemanticsConfiguration::new();
        label_b.set_label("Beta");
        assert_compatibility_is_symmetric(&empty, &label_a, true);
        assert_compatibility_is_symmetric(&label_a, &label_b, true);

        let mut tap = SemanticsConfiguration::new();
        tap.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        let mut long_press = SemanticsConfiguration::new();
        long_press.add_action(
            SemanticsAction::ShowContextMenu,
            SemanticsActionHandler::new(|_| {}),
        );
        let mut another_tap = SemanticsConfiguration::new();
        another_tap.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        assert_compatibility_is_symmetric(&tap, &long_press, true);
        assert_compatibility_is_symmetric(&tap, &another_tap, false);
        // Custom actions each carry their own handler: two sets share a node.
        let mut archive = SemanticsConfiguration::new();
        archive.add_custom_action("Archive", SemanticsActionHandler::new(|_| {}));
        let mut delete = SemanticsConfiguration::new();
        delete.add_custom_action("Delete", SemanticsActionHandler::new(|_| {}));
        assert_compatibility_is_symmetric(&archive, &delete, true);

        let mut selected_a = SemanticsConfiguration::new();
        selected_a.set_selected(true);
        let mut selected_b = SemanticsConfiguration::new();
        selected_b.set_selected(true);
        assert_compatibility_is_symmetric(&selected_a, &selected_b, false);

        // Two scrollables never share one node, whichever metrics each declares.
        let mut scroll_a = SemanticsConfiguration::new();
        scroll_a.set_scroll_position(10.0);
        let mut scroll_b = SemanticsConfiguration::new();
        scroll_b.set_scroll_extent_max(100.0);
        assert_compatibility_is_symmetric(&scroll_a, &scroll_b, false);
        assert_compatibility_is_symmetric(&scroll_a, &label_a, true);
        let mut entry_a = SemanticsConfiguration::new();
        entry_a.set_position_in_set(0);
        let mut entry_b = SemanticsConfiguration::new();
        entry_b.set_position_in_set(1);
        assert_compatibility_is_symmetric(&entry_a, &entry_b, false);

        let mut value_a = SemanticsConfiguration::new();
        value_a.set_value("first");
        let mut value_b = SemanticsConfiguration::new();
        value_b.set_value("second");
        let mut empty_value = SemanticsConfiguration::new();
        empty_value.set_value("");
        assert_compatibility_is_symmetric(&value_a, &value_b, false);
        assert_compatibility_is_symmetric(&value_a, &empty_value, true);

        let mut dialog = SemanticsConfiguration::new();
        dialog.set_role(SemanticsRole::Dialog);
        let mut list_item = SemanticsConfiguration::new();
        list_item.set_role(SemanticsRole::ListItem);
        assert_compatibility_is_symmetric(&dialog, &list_item, false);

        // Any second role conflicts, interactive kinds included, and so does a
        // page's route scope.
        for role in [
            SemanticsRole::Button,
            SemanticsRole::TextInput,
            SemanticsRole::Slider,
            SemanticsRole::Link,
            SemanticsRole::Image,
            SemanticsRole::Heading,
        ] {
            let mut second = SemanticsConfiguration::new();
            second.set_role(role);
            assert_compatibility_is_symmetric(&dialog, &second, false);
        }
        let mut route = SemanticsConfiguration::new();
        route.set_scopes_route(true);
        assert_compatibility_is_symmetric(&dialog, &route, false);

        // A state declared `false` is declared: the node's shape does not
        // depend on the state's current value.
        let mut unfocused = SemanticsConfiguration::new();
        unfocused.set_focused(false);
        let mut focused = SemanticsConfiguration::new();
        focused.set_focused(true);
        assert_compatibility_is_symmetric(&unfocused, &focused, false);
        let mut unrelated = SemanticsConfiguration::new();
        unrelated.set_selected(false);
        assert_compatibility_is_symmetric(&unfocused, &unrelated, true);

        let mut live_a = SemanticsConfiguration::new();
        live_a.set_live_region(LiveSetting::Polite);
        let mut live_b = SemanticsConfiguration::new();
        live_b.set_live_region(LiveSetting::Assertive);
        assert_compatibility_is_symmetric(&live_a, &live_b, false);

        let mut tooltip_a = SemanticsConfiguration::new();
        tooltip_a.set_tooltip("First");
        let mut tooltip_b = SemanticsConfiguration::new();
        tooltip_b.set_tooltip("Second");
        assert_compatibility_is_symmetric(&tooltip_a, &tooltip_b, true);

        let mut structural_a = SemanticsConfiguration::new();
        structural_a.set_semantics_boundary(true);
        structural_a.set_explicit_child_nodes(true);
        structural_a.set_blocks_user_actions(true);
        let mut structural_b = SemanticsConfiguration::new();
        structural_b.set_semantics_boundary(true);
        structural_b.set_explicit_child_nodes(true);
        structural_b.set_blocks_user_actions(true);
        assert_compatibility_is_symmetric(&structural_a, &structural_b, true);
    }

    /// A forced merge offers both sides' custom actions, the contributor's
    /// renumbered after the receiver's; each keeps the handler it was added
    /// with and the id its own configuration gave it. A contributor that
    /// blocks user actions adds none.
    #[test]
    fn a_forced_merge_keeps_custom_actions_with_their_handler() {
        let ran = Rc::new(std::cell::RefCell::new(Vec::new()));
        let source = |side: &'static str, labels: &[&'static str]| {
            let mut config = SemanticsConfiguration::new();
            for &label in labels {
                let ran = Rc::clone(&ran);
                config.add_custom_action(
                    label,
                    SemanticsActionHandler::new(move |_| ran.borrow_mut().push((side, label))),
                );
            }
            config
        };
        let mut merged = source("receiver", &["Archive", "Pin"]);
        merged.absorb(&source("contributor", &["Delete", "Pin"]));

        let published: Vec<(CustomActionId, &str)> = merged.effective_custom_actions().collect();
        assert_eq!(
            published,
            [
                (CustomActionId::at(0), "Archive"),
                (CustomActionId::at(1), "Pin"),
                (CustomActionId::at(2), "Delete"),
                (CustomActionId::at(3), "Pin"),
            ],
            "both sides' actions are offered, the contributor's renumbered after"
        );
        let own: Vec<CustomActionId> = published
            .iter()
            .map(|&(id, _)| {
                let declared = merged.custom_action(id).expect("a declared id");
                declared
                    .handler
                    .run(crate::ActionCall::custom_action(declared.own_id))
                    .expect("the call gives no arguments");
                declared.own_id
            })
            .collect();
        assert_eq!(
            own,
            [0, 1, 0, 1].map(CustomActionId::at),
            "each action keeps the id its own configuration gave it"
        );
        assert_eq!(
            *ran.borrow(),
            [
                ("receiver", "Archive"),
                ("receiver", "Pin"),
                ("contributor", "Delete"),
                ("contributor", "Pin"),
            ],
            "each action runs the handler it was added with"
        );

        let mut blocked = source("contributor", &["Delete"]);
        blocked.set_blocks_user_actions(true);
        let mut merged = source("receiver", &["Archive"]);
        merged.absorb(&blocked);
        assert_eq!(
            merged.custom_actions().count(),
            1,
            "a blocked part adds none"
        );
    }

    /// Removing `CustomAction` removes every custom action, label and handler
    /// together, so none stays published or invocable.
    #[test]
    fn removing_the_custom_action_removes_every_one() {
        let mut config = SemanticsConfiguration::new();
        config.add_custom_action("Archive", SemanticsActionHandler::new(|_| {}));
        config.add_custom_action("Pin", SemanticsActionHandler::new(|_| {}));
        config.remove_action(SemanticsAction::CustomAction);
        assert!(!config.has_action(SemanticsAction::CustomAction));
        assert_eq!(config.custom_actions().count(), 0);
        assert!(config.custom_action(CustomActionId::at(0)).is_none());
    }

    /// A focusable node that offers a custom action is a real control, not a
    /// bare focus annotation, however its handlers are stored.
    #[test]
    fn a_custom_action_is_more_than_focus_state() {
        let mut config = SemanticsConfiguration::new();
        config.set_focusable(true);
        assert!(config.is_focus_state_only());
        config.add_custom_action("Archive", SemanticsActionHandler::new(|_| {}));
        assert!(!config.is_focus_state_only());
    }

    /// A forced merge keeps one scrollable's metrics: a receiver with any
    /// scroll metadata keeps its group whole, and a receiver with none takes
    /// the contributor's whole.
    #[test]
    fn a_forced_merge_keeps_one_scroll_group() {
        let mut vertical = SemanticsConfiguration::new();
        vertical.set_scroll_position(10.0);
        let mut horizontal = SemanticsConfiguration::new();
        horizontal.set_scroll_axis_direction(AxisDirection::RightToLeft);
        horizontal.set_scroll_extent_max(100.0);

        let mut kept = vertical.clone();
        kept.absorb(&horizontal);
        assert_eq!(
            (
                kept.scroll_axis_direction(),
                kept.scroll_position(),
                kept.scroll_extent_max()
            ),
            (None, Some(10.0), None),
            "the receiver's group is not mixed with the contributor's"
        );

        let mut taken = SemanticsConfiguration::new();
        taken.set_label("receiver");
        taken.absorb(&horizontal);
        assert_eq!(
            (
                taken.scroll_axis_direction(),
                taken.scroll_position(),
                taken.scroll_extent_max()
            ),
            (Some(AxisDirection::RightToLeft), None, Some(100.0)),
            "a receiver without one takes the contributor's whole group"
        );
    }

    /// Two entries cannot share one place in a set, a tree or a table, so each
    /// place conflicts with itself, and agreeing does not help: two lists of
    /// three rows are two sets. A member still merges with its container.
    #[test]
    fn collection_places_conflict_one_by_one() {
        use std::num::{NonZeroU32, NonZeroUsize};

        use crate::{CellPosition, SetSize, SortDirection, TableShape};

        type Declare = fn(&mut SemanticsConfiguration);
        let one = NonZeroUsize::MIN;
        let places: [(&str, Declare); 8] = [
            ("position", |c| c.set_position_in_set(0)),
            ("size", |c| c.set_size_of_set(SetSize::Known(5))),
            ("level", |c| c.set_level(NonZeroU32::MIN)),
            ("table", |c| {
                c.set_table_shape(TableShape::new(SetSize::Known(1), SetSize::Unknown));
            }),
            ("cell", |c| {
                c.set_cell_position(CellPosition::new(NonZeroUsize::MIN, NonZeroUsize::MIN));
            }),
            ("row", |c| c.set_row_index(NonZeroUsize::MIN)),
            ("sort", |c| c.set_sort_direction(SortDirection::Ascending)),
            ("selection rule", |c| c.set_multiselectable(true)),
        ];
        // Two nodes that each declare one of these cannot be one node, even
        // when they declare the same thing: two lists of three rows are two
        // sets, not one, and agreeing sizes do not make them one.
        for (place, declare) in places {
            let (mut first, mut second) =
                (SemanticsConfiguration::new(), SemanticsConfiguration::new());
            declare(&mut first);
            declare(&mut second);
            assert!(
                !first.shares_a_node_with(&second, false),
                "two {place}s are two entries"
            );
        }

        // A member merges with its container, and carries both.
        let mut member = SemanticsConfiguration::new();
        member.set_position_in_set(3);
        let mut container = SemanticsConfiguration::new();
        container.set_size_of_set(SetSize::Known(9));
        assert_compatibility_is_symmetric(&member, &container, true);
        let mut merged = member.clone();
        merged.absorb(&container);
        assert_eq!(
            (merged.position_in_set(), merged.size_of_set()),
            (Some(3), Some(SetSize::Known(9))),
            "a member folded into its container carries both"
        );

        let spanning = CellPosition::new(one, NonZeroUsize::new(2).unwrap())
            .spanning(one, NonZeroUsize::new(3).unwrap());
        assert_eq!(
            (spanning.column().get(), spanning.column_span().get()),
            (2, 3)
        );
    }

    /// A count the adapters cannot convert is read as unknown wherever it is
    /// stored, so the assembly and the translation agree on what is published.
    #[test]
    fn a_size_past_what_the_adapters_convert_reads_as_unknown() {
        use crate::{SetSize, TableShape};

        let mut config = SemanticsConfiguration::new();
        config.set_size_of_set(SetSize::Known(usize::MAX));
        assert_eq!(config.size_of_set(), Some(SetSize::Unknown));
        config.set_size_of_set(SetSize::Known(i32::MAX as usize));
        assert_eq!(
            config.size_of_set(),
            Some(SetSize::Known(i32::MAX as usize))
        );
        let shape = TableShape::new(SetSize::Known(usize::MAX), SetSize::Known(2));
        assert_eq!(
            (shape.rows(), shape.columns()),
            (SetSize::Unknown, SetSize::Known(2))
        );
    }

    /// A forced merge gives each standard action to the part whose state it
    /// changes, in either order and whatever a later part changes, and the
    /// rest to the first part in fold order (ADR-0392).
    #[test]
    fn a_forced_merge_plans_each_action_by_its_owner() {
        use SemanticsAction as A;
        use std::cell::RefCell;

        type Declare = fn(&mut SemanticsConfiguration);
        type Part = (&'static str, Declare, &'static [A]);
        let ran = Rc::new(RefCell::new(None));
        let build = |parts: &[Part]| -> Vec<SemanticsConfiguration> {
            parts
                .iter()
                .map(|(name, declare, actions)| {
                    let mut part = SemanticsConfiguration::new();
                    declare(&mut part);
                    for action in *actions {
                        let ran = Rc::clone(&ran);
                        let name = *name;
                        part.add_action(
                            *action,
                            SemanticsActionHandler::new(move |_| *ran.borrow_mut() = Some(name)),
                        );
                    }
                    part
                })
                .collect()
        };
        // Folds `parts` into an empty receiver as `MergeSemantics` does.
        let merge = |parts: &[SemanticsConfiguration]| {
            let mut node = SemanticsConfiguration::new();
            let mut merge = node.forced_merge(parts.iter());
            for part in parts {
                merge.absorb(part);
            }
            drop(merge);
            node
        };
        // Whose handler each of `asked` runs on `node`, if it offers one.
        let runs = |node: &SemanticsConfiguration, asked: &[A]| -> Vec<Option<&'static str>> {
            asked
                .iter()
                .map(|action| {
                    *ran.borrow_mut() = None;
                    let handler = node.action_handler(*action)?;
                    if node.effective_actions_as_bits() & action.value() == 0 {
                        return None;
                    }
                    let _ = handler.run(crate::ActionCall::click());
                    *ran.borrow()
                })
                .collect()
        };
        let plain: Declare = |_| {};
        let radio: Declare = |c| {
            c.set_role(SemanticsRole::RadioButton);
            c.set_toggled(Some(Toggled::Off));
        };
        let tab: Declare = |c| {
            c.set_role(SemanticsRole::Tab);
            c.set_selected(false);
        };
        let disclosure: Declare = |c| c.set_expanded(false);
        let switch: Declare = |c| {
            c.set_role(SemanticsRole::Switch);
            c.set_toggled(Some(Toggled::Off));
        };
        let scrollable: Declare = |c| {
            c.set_scroll_position(0.0);
            c.set_scroll_extent_max(100.0);
        };
        let click: &[A] = &[A::Click];

        for (parts, asked, expected, why) in [
            (
                &[("a", plain, click), ("b", plain, click)][..],
                &[A::Click][..],
                &[Some("a")][..],
                "an activation keeps the first handler",
            ),
            (
                &[("tile", plain, click), ("radio", radio, click)],
                &[A::Click],
                &[Some("radio")],
                "a later radio owns the click of the state it announces",
            ),
            (
                &[("radio", radio, click), ("tile", plain, click)],
                &[A::Click],
                &[Some("radio")],
                "an earlier radio keeps it",
            ),
            (
                &[("tap", plain, click), ("tab", tab, click)],
                &[A::Click],
                &[Some("tab")],
                "a selectable tab owns the click that selects it",
            ),
            (
                &[("button", plain, click), ("header", disclosure, click)],
                &[A::Click],
                &[Some("header")],
                "a click-only disclosure owns the click that expands it",
            ),
            (
                &[("header", disclosure, click), ("button", plain, click)],
                &[A::Click],
                &[Some("header")],
                "and keeps it when it comes first",
            ),
            (
                &[("wrapper", disclosure, &[]), ("button", plain, click)],
                &[A::Click],
                &[Some("button")],
                "a disclosure that registers nothing leaves its click to the first registrant",
            ),
            (
                &[
                    ("button", plain, click),
                    (
                        "disabled header",
                        |c| {
                            c.set_expanded(false);
                            c.set_enabled(Some(false));
                        },
                        &[],
                    ),
                ],
                &[A::Click],
                &[Some("button")],
                "a header that registers nothing because it is disabled is no click-only disclosure",
            ),
            (
                &[
                    ("tile", plain, click),
                    (
                        "disabled radio",
                        |c| {
                            c.set_role(SemanticsRole::RadioButton);
                            c.set_toggled(Some(Toggled::Off));
                            c.set_enabled(Some(false));
                        },
                        &[],
                    ),
                ],
                &[A::Click],
                &[None],
                "a disabled radio's click is offered by nobody",
            ),
            (
                &[
                    (
                        "blocked radio",
                        |c| {
                            c.set_role(SemanticsRole::RadioButton);
                            c.set_toggled(Some(Toggled::Off));
                            c.set_blocks_user_actions(true);
                        },
                        click,
                    ),
                    ("tile", plain, click),
                ],
                &[A::Click],
                &[None],
                "a blocked radio's click is offered by nobody, in either order",
            ),
            (
                &[
                    ("first", scrollable, &[A::ScrollUp, A::Decrement]),
                    (
                        "second",
                        scrollable,
                        &[A::ScrollUp, A::ScrollDown, A::Increment],
                    ),
                ],
                &[A::ScrollUp, A::ScrollDown, A::Increment],
                &[Some("first"), None, None],
                "a scrollable at its extent keeps the actions of the metrics it publishes",
            ),
            (
                &[
                    (
                        "toggle button",
                        |c| {
                            c.set_role(SemanticsRole::Button);
                            c.set_toggled(Some(Toggled::On));
                        },
                        click,
                    ),
                    (
                        "check box",
                        |c| {
                            c.set_role(SemanticsRole::CheckBox);
                            c.set_toggled(Some(Toggled::Off));
                        },
                        click,
                    ),
                    ("tree item", |c| c.set_role(SemanticsRole::TreeItem), &[]),
                ],
                &[A::Click],
                &[Some("toggle button")],
                "under a role that declares no state, the state and its click are the first declarer's",
            ),
            (
                &[
                    ("stepper", plain, &[A::Increment]),
                    ("scrollable", scrollable, &[A::ScrollUp]),
                    (
                        "range",
                        |c| {
                            c.set_numeric_range(
                                crate::NumericRange::try_new(0.0, 0.0, 1.0, 0.1).expect("valid"),
                            );
                        },
                        &[],
                    ),
                ],
                &[A::Increment],
                &[Some("stepper")],
                "a later range moves Increment to a subject nobody acts on",
            ),
        ] {
            assert_eq!(runs(&merge(&build(parts)), asked), expected, "{why}");
        }

        // A switch beside a click-only header: Click toggles the switch, and
        // the node routes no Expand through it.
        let node = merge(&build(&[
            ("header", disclosure, click),
            ("switch", switch, click),
        ]));
        assert_eq!(runs(&node, &[A::Click]), [Some("switch")]);
        assert_eq!(
            crate::action::tap_disclosure_transition(
                node.effective_actions_as_bits(),
                node.expanded()
            ),
            None,
            "the node announces no disclosure its click cannot open"
        );

        // The node announces its click owner's `enabled`.
        let node = merge(&build(&[
            ("tile", |c| c.set_enabled(Some(true)), click),
            (
                "disabled radio",
                |c| {
                    c.set_role(SemanticsRole::RadioButton);
                    c.set_toggled(Some(Toggled::Off));
                    c.set_enabled(Some(false));
                },
                &[],
            ),
        ]));
        assert_eq!(node.is_enabled(), Some(false), "the disabled radio's state");
        // A disabled header whose click is not the node's does not disable
        // the button that owns it.
        let node = merge(&build(&[
            (
                "disabled header",
                |c| {
                    c.set_expanded(false);
                    c.set_enabled(Some(false));
                },
                &[],
            ),
            ("button", |c| c.set_enabled(Some(true)), click),
        ]));
        assert_eq!(node.is_enabled(), Some(true), "the button owns the click");

        // A nested merge whose blocked radio acted stays acting: an outer
        // merge does not give its click to a tile.
        let inner = merge(&build(&[(
            "blocked radio",
            |c| {
                c.set_role(SemanticsRole::RadioButton);
                c.set_toggled(Some(Toggled::Off));
                c.set_blocks_user_actions(true);
            },
            click,
        )]));
        let mut outer = build(&[("tile", plain, click)]);
        outer.insert(0, inner);
        assert_eq!(runs(&merge(&outer), &[A::Click]), [None]);
    }

    /// An ordinary merge, where each group and each action has one supplier,
    /// takes every action it is offered, as before ADR-0392.
    #[test]
    fn an_ordinary_merge_keeps_its_actions() {
        let mut wrapper = SemanticsConfiguration::new();
        wrapper.set_expanded(false);
        wrapper.set_enabled(Some(false));
        let mut detector = SemanticsConfiguration::new();
        detector.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        assert!(wrapper.can_absorb(&detector, false));
        wrapper.absorb(&detector);
        assert!(wrapper.has_action(SemanticsAction::Click));

        let mut value = SemanticsConfiguration::new();
        value.set_value("4");
        let mut writer = SemanticsConfiguration::new();
        writer.add_action(
            SemanticsAction::SetValue,
            SemanticsActionHandler::new(|_| {}),
        );
        assert!(value.can_absorb(&writer, false));
        value.absorb(&writer);
        assert!(value.has_action(SemanticsAction::SetValue));
    }

    /// A forced merge takes a yes/no state as the receiver declares it, or as
    /// the contributor does when the receiver declares nothing; `toggled` is
    /// also taken with the role the contributor brings (ADR-0392 §2).
    #[test]
    fn state_merge_precedence() {
        let merged = |receiver: fn(&mut SemanticsConfiguration),
                      contributor: fn(&mut SemanticsConfiguration)| {
            let mut a = SemanticsConfiguration::new();
            receiver(&mut a);
            let mut b = SemanticsConfiguration::new();
            contributor(&mut b);
            a.forced_merge(std::iter::once(&b)).absorb(&b);
            a
        };
        let kept = merged(
            |c| c.set_toggled(Some(Toggled::Off)),
            |c| c.set_toggled(Some(Toggled::On)),
        );
        assert_eq!(
            kept.toggled(),
            Some(Toggled::Off),
            "one control's state: the receiver's (ADR-0392 §2)"
        );
        let with_role = merged(
            |c| {
                c.set_role(SemanticsRole::Button);
                c.set_toggled(Some(Toggled::Off));
            },
            |c| {
                c.set_role(SemanticsRole::CheckBox);
                c.set_toggled(Some(Toggled::Mixed));
            },
        );
        assert_eq!(
            (with_role.role(), with_role.toggled()),
            (SemanticsRole::CheckBox, Some(Toggled::Mixed)),
            "the state comes with the role that gives it its meaning"
        );
        let unfocused = merged(|c| c.set_focused(false), |c| c.set_focused(true));
        assert!(!unfocused.is_focused(), "the receiver's declaration stands");
        let disabled = merged(
            |c| c.set_enabled(Some(false)),
            |c| c.set_enabled(Some(true)),
        );
        assert_eq!(
            disabled.is_enabled(),
            Some(false),
            "a disabled receiver is not enabled by a part"
        );
        let enabled = merged(|_| {}, |c| c.set_enabled(Some(true)));
        assert_eq!(
            enabled.is_enabled(),
            Some(true),
            "an undeclared state takes the contributor's"
        );
        let kept = merged(|c| c.set_enabled(Some(false)), |_| {});
        assert_eq!(kept.is_enabled(), Some(false));
        let passed = merged(
            |c| c.set_invalid(Invalid::False),
            |c| c.set_invalid(Invalid::Spelling),
        );
        assert_eq!(
            passed.invalid(),
            Some(Invalid::False),
            "a receiver that passed validation is not failed by a part"
        );
        let popup = merged(|_| {}, |c| c.set_has_popup(HasPopup::Dialog));
        assert_eq!(popup.has_popup(), Some(HasPopup::Dialog));
    }

    /// A declared `Invalid::False` is a declaration: two fields that each
    /// validated form two nodes, as two that each failed do, while a field
    /// that declares nothing merges into either.
    #[test]
    fn a_passed_validation_counts_as_declared() {
        let declared = |invalid: Option<Invalid>| {
            let mut config = SemanticsConfiguration::new();
            config.set_label("Field");
            if let Some(invalid) = invalid {
                config.set_invalid(invalid);
            }
            config
        };
        assert_compatibility_is_symmetric(
            &declared(Some(Invalid::False)),
            &declared(Some(Invalid::False)),
            false,
        );
        assert_compatibility_is_symmetric(
            &declared(Some(Invalid::False)),
            &declared(Some(Invalid::True)),
            false,
        );
        assert_compatibility_is_symmetric(&declared(None), &declared(Some(Invalid::False)), true);
        let mut current = SemanticsConfiguration::new();
        current.set_current(Current::Page);
        let mut other = SemanticsConfiguration::new();
        other.set_current(Current::Step);
        assert_compatibility_is_symmetric(&current, &other, false);
    }

    /// A level belongs to a heading: a node that becomes something else drops
    /// it, so a heading it becomes again is announced without a stale level.
    #[test]
    fn a_role_change_drops_a_heading_level() {
        let mut config = SemanticsConfiguration::new();
        config.set_heading_level(HeadingLevel::H2);
        config.set_role(SemanticsRole::Heading);
        assert_eq!(
            config.heading_level(),
            Some(HeadingLevel::H2),
            "still a heading"
        );
        config.set_role(SemanticsRole::Button);
        config.set_role(SemanticsRole::Heading);
        assert_eq!(config.heading_level(), None);

        // The same holds when a merge settles the role: a heading that absorbs
        // a button becomes the button, with no level to publish or revive.
        let mut heading = SemanticsConfiguration::new();
        heading.set_heading_level(HeadingLevel::H2);
        let mut button = SemanticsConfiguration::new();
        button.set_role(SemanticsRole::Button);
        heading.absorb(&button);
        assert_eq!(heading.role(), SemanticsRole::Button);
        assert_eq!(
            heading.heading_level(),
            None,
            "a merged button has no level"
        );
        button.absorb(&{
            let mut h3 = SemanticsConfiguration::new();
            h3.set_heading_level(HeadingLevel::H3);
            h3
        });
        assert_eq!(button.heading_level(), None, "nor takes a heading's");
    }

    /// A control named by what it holds takes a content role from beneath
    /// it and keeps its own (ADR-0332); every other pair of explicit roles
    /// still forms two nodes, and the symmetric predicate is as it was. The
    /// two lists here are the decision's, written out apart from the code's.
    #[test]
    fn a_control_named_by_its_contents_takes_content_roles() {
        use SemanticsRole as R;
        const NAMED: &[R] = &[
            R::Button,
            R::Link,
            R::CheckBox,
            R::RadioButton,
            R::Switch,
            R::MenuItem,
            R::MenuItemCheckbox,
            R::MenuItemRadio,
            R::Tab,
            R::ListBoxOption,
            R::TreeItem,
        ];
        const CONTENT: &[R] = &[
            R::Image,
            R::Heading,
            R::Paragraph,
            R::Caption,
            R::Code,
            R::Emphasis,
            R::Strong,
            R::Insertion,
            R::Deletion,
            R::Term,
            R::Definition,
            R::Time,
            R::Math,
            R::Meter,
            R::ProgressBar,
        ];
        let with = |role: R, label: &str| {
            let mut config = SemanticsConfiguration::new();
            config.set_role(role);
            config.set_label(label);
            config
        };
        // The roles whose label names the control: content without the
        // read-only values, which keep their node and their range.
        let names = |role: R| CONTENT.contains(&role) && !matches!(role, R::Meter | R::ProgressBar);
        for &receiver in R::ALL {
            for &contributor in R::ALL {
                let (node, beneath) = (with(receiver, "node"), with(contributor, "beneath"));
                let explicit = receiver != R::None && contributor != R::None;
                assert_eq!(
                    node.can_absorb(&beneath, false),
                    !explicit,
                    "{receiver} over {contributor}, outside a control"
                );
                assert_eq!(
                    node.can_join(&beneath, false),
                    !explicit,
                    "{receiver} beside {contributor}, outside a control"
                );
                // Inside a control a naming role is taken whatever takes it.
                assert_eq!(
                    node.can_absorb(&beneath, true),
                    !explicit || names(contributor),
                    "{receiver} over {contributor}, inside a control"
                );
                assert_eq!(
                    node.can_join(&beneath, true),
                    !explicit || (names(receiver) && names(contributor)),
                    "{receiver} beside {contributor}, inside a control"
                );
                if NAMED.contains(&receiver) && names(contributor) {
                    let mut merged = node;
                    merged.absorb(&beneath);
                    assert_eq!(merged.role(), receiver, "{receiver} over {contributor}");
                    assert_eq!(
                        merged.label(),
                        Some("node beneath"),
                        "{receiver} over {contributor}"
                    );
                }
            }
        }

        // The scope starts at a control, passes through a configuration
        // that forms no node and has no role or a content one, and ends at
        // every other configuration.
        for &role in R::ALL {
            let config = with(role, "node");
            let named = NAMED.contains(&role);
            let passes = role == R::None || names(role);
            for forms_node in [false, true] {
                assert_eq!(
                    config.names_a_control(forms_node, true),
                    named || (passes && !forms_node),
                    "{role}, forms a node: {forms_node}, inside a control"
                );
                assert_eq!(
                    config.names_a_control(forms_node, false),
                    named,
                    "{role}, forms a node: {forms_node}, outside a control"
                );
            }
        }

        // A page's route scope is no content, whatever role it carries.
        let mut page = with(R::Image, "page");
        page.set_scopes_route(true);
        assert!(!with(R::Button, "node").can_absorb(&page, true));
        assert!(!page.can_join(&with(R::Heading, "other"), true));
        assert!(!page.names_a_control(false, true));
        let mut button_page = with(R::Button, "page");
        button_page.set_scopes_route(true);
        assert!(!button_page.names_a_control(true, true));

        // Beside a sibling that is a node already, a naming role does not
        // compete on role inside a control; an action both handle still does.
        let (image, check_box) = (with(R::Image, "a"), with(R::CheckBox, "c"));
        assert!(image.can_stay_beside(&check_box, true));
        assert!(!image.can_stay_beside(&check_box, false));
        assert!(!with(R::Slider, "s").can_stay_beside(&check_box, true));
        let tapped = |role: R| {
            let mut config = with(role, "t");
            config.add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
            config
        };
        assert!(!tapped(R::Image).can_stay_beside(&tapped(R::CheckBox), true));
        assert!(!tapped(R::None).can_stay_beside(&tapped(R::CheckBox), true));
    }

    /// A forced merge keeps the more specific role: an authored structural
    /// role over any interactive kind, a checkable over a button, a button
    /// over a link or text field, and the receiver's role on a tie.
    #[test]
    fn role_precedence_settles_forced_merges() {
        use SemanticsRole as R;
        let rows: &[(R, R, R)] = &[
            (R::Button, R::RadioButton, R::RadioButton),
            (R::RadioButton, R::Button, R::RadioButton),
            (R::Button, R::Link, R::Button),
            (R::TextInput, R::Button, R::Button),
            (R::Tab, R::Button, R::Tab),
            (R::Heading, R::Link, R::Link),
            (R::None, R::Image, R::Image),
            (R::Link, R::Slider, R::Link),
            (R::ScrollBar, R::CheckBox, R::CheckBox),
            (R::SpinButton, R::Switch, R::Switch),
            (R::ComboBox, R::Button, R::Button),
            (R::Separator, R::Heading, R::Separator),
            (R::MenuItemCheckbox, R::Button, R::MenuItemCheckbox),
            (R::Button, R::Meter, R::Button),
            (R::ProgressBar, R::CheckBox, R::CheckBox),
        ];
        for &(receiver, contributor, expected) in rows {
            assert_eq!(
                more_specific_role(receiver, contributor),
                expected,
                "{receiver} absorbing {contributor}"
            );
        }
    }

    #[test]
    fn a_blocked_node_keeps_only_blur() {
        for &action in SemanticsAction::ALL {
            let mut config = SemanticsConfiguration::new();
            config.add_action(action, SemanticsActionHandler::new(|_| {}));
            config.set_blocks_user_actions(true);

            let expected = if action == SemanticsAction::Blur {
                action.value()
            } else {
                0
            };
            assert_eq!(
                config.effective_actions_as_bits(),
                expected,
                "unexpected blocked availability for {}",
                action.name(),
            );
        }
    }

    #[test]
    fn action_table_clone_shares_storage_and_detaches_on_write() {
        let original_handler = SemanticsActionHandler::new(|_| {});
        let replacement_handler = SemanticsActionHandler::new(|_| {});
        let extra_handler = SemanticsActionHandler::new(|_| {});

        let mut base = SemanticsConfiguration::new();
        base.add_action(SemanticsAction::Click, original_handler.clone());
        base.add_action(SemanticsAction::Focus, original_handler.clone());

        let mut cloned = base.clone();
        assert_eq!(base, cloned);

        // Mutating the clone detaches copy-on-write without touching `base`.
        cloned.add_action(SemanticsAction::Click, replacement_handler.clone());
        cloned.add_action(SemanticsAction::ScrollUp, extra_handler);
        cloned.remove_action(SemanticsAction::Focus);

        assert_ne!(base, cloned);
        assert!(base.has_action(SemanticsAction::Focus));
        assert!(!base.has_action(SemanticsAction::ScrollUp));
        assert!(
            base.action_handler(SemanticsAction::Click)
                .unwrap()
                .is(&original_handler)
        );
        assert!(
            cloned
                .action_handler(SemanticsAction::Click)
                .unwrap()
                .is(&replacement_handler)
        );

        // Clearing every action on a detached configuration returns it to equality with a fresh one.
        cloned.remove_action(SemanticsAction::Click);
        cloned.remove_action(SemanticsAction::ScrollUp);
        assert_eq!(cloned.actions_as_bits(), 0);
    }

    #[test]
    fn clearing_table_place_attributes_matches_default_collection() {
        let mut touched = SemanticsConfiguration::new();
        let one = std::num::NonZeroUsize::new(1).unwrap();
        let pos = crate::CellPosition::new(one, one);
        touched.set_cell_position(pos);
        assert_eq!(touched.cell_position(), Some(pos));

        let mut cloned = touched.clone();
        assert_eq!(touched, cloned);

        // Clearing the sole table/tree attribute on the clone drops the CoW table allocation
        // while keeping `touched` intact.
        cloned.clear_cell_position();
        assert_eq!(touched.cell_position(), Some(pos));
        assert_eq!(cloned.cell_position(), None);

        let mut untouched = SemanticsConfiguration::new();
        untouched.set_label("same");
        cloned.set_label("same");
        assert_eq!(cloned, untouched);
    }
}
