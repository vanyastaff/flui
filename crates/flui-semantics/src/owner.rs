//! SemanticsOwner - Manages the semantics tree lifecycle
//!
//! The SemanticsOwner coordinates updates to the semantics tree and
//! sends updates to the platform accessibility services.

use std::{
    rc::{Rc, Weak},
    sync::Arc,
};

use flui_foundation::geometry::Rect;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{NativeViewId, RenderId, SemanticsId};
use flui_protocol::tree::TreeRevision;
use rustc_hash::{FxHashMap, FxHashSet};
use smallvec::SmallVec;
use thiserror::Error;

use crate::{
    accesskit_translation::{Translation, Untranslatable},
    action::{
        ActionCall, ActionOutcome, HandlerIdentity, Reveal, SemanticsAction,
        SemanticsActionHandler, SemanticsActionRequest,
    },
    arguments::{ArgumentForms, WrongArguments},
    identity::AccessibilityNodeId,
    node::SemanticsNode,
    relation::SemanticsAnchor,
    stamped::{Stamp, Stamped},
    tree::SemanticsTree,
};

// ============================================================================
// CALLBACK TYPE
// ============================================================================

/// Receives each update the owner publishes, on the owner thread, inside
/// [`SemanticsOwner::flush`].
///
/// The payload is the [`TreeUpdate`](crate::TreeUpdate) a platform
/// accessibility adapter consumes, keyed by the stable
/// [`AccessibilityNodeId`] an adapter publishes and routes actions back
/// through, never by [`SemanticsId`], an arena
/// position in a tree the pipeline rebuilds every pass. See
/// [`crate::tree_to_update`].
///
/// The owner is not `Send`, so neither is its callback: one that forwards to
/// another thread captures a handle that is.
pub type SemanticsUpdateCallback = Rc<dyn Fn(&crate::TreeUpdate)>;

// ============================================================================
// ACTION RESOLUTION
// ============================================================================

/// Why an accessibility action could not be resolved against the current tree.
///
/// Platform routers intentionally treat these outcomes as graceful drops:
/// assistive technologies may act on an older snapshot after a node has been
/// removed or its actions changed. Keeping the reason typed makes that
/// forgiving behavior observable without turning stale platform input into a
/// panic.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SemanticsActionError {
    /// No rooted semantics result is currently available.
    #[error("no rooted semantics tree is available")]
    SemanticsUnavailable,

    /// The stable identity from the platform snapshot is no longer live.
    #[error("accessibility node {node_id} is no longer present")]
    NodeNotFound {
        /// Stable platform-facing node identity.
        node_id: AccessibilityNodeId,
    },

    /// A malformed tree exposes the same stable identity more than once.
    #[error("accessibility node identity {node_id} resolves to multiple live nodes")]
    AmbiguousNode {
        /// Duplicated platform-facing node identity.
        node_id: AccessibilityNodeId,
    },

    /// The current node no longer exposes the requested action.
    #[error("accessibility node {node_id} does not expose action {action:?}")]
    UnsupportedAction {
        /// Stable platform-facing node identity.
        node_id: AccessibilityNodeId,
        /// Action absent from the node's effective action mask.
        action: SemanticsAction,
    },

    /// The node publishes as disabled, so it takes no user action. Focus,
    /// blur and reveal still reach it: they move the viewport or the
    /// cursor, not the control.
    #[error("accessibility node {node_id} is disabled")]
    Disabled {
        /// Stable platform-facing node identity.
        node_id: AccessibilityNodeId,
    },

    /// The requested numeric value is absent, malformed, or outside the current range.
    #[error("accessibility node {node_id} refused an invalid numeric value")]
    InvalidNumericValue {
        /// Stable platform-facing node identity.
        node_id: AccessibilityNodeId,
    },

    /// The owning presentation has begun or completed teardown; actions are
    /// refused regardless of whether the node itself still resolves.
    #[error("presentation is closing or closed; accessibility action refused")]
    PresentationClosed,

    /// The operation does not take the values the call gives it. Nothing was done.
    #[error(transparent)]
    WrongArguments(#[from] WrongArguments),
}

/// A resolved action whose handler has been cloned out of the semantics tree.
///
/// Resolution and invocation are deliberately separate. A caller may resolve
/// this value while borrowing the presentation's pipeline owner, release that
/// borrow, and only then invoke or retire the snapshot. Reentrant handlers and
/// callback destructors can therefore reach the same owner without overlapping
/// a tree borrow.
///
/// A presentation resolves and invokes through one door,
/// `PresentationState::dispatch_semantics_action` in `flui-runtime`, which tells
/// the window's tap regions of an activation between the two steps
/// (ADR-0424 §6); [`invoke`](Self::invoke) is a disallowed method anywhere else.
#[must_use = "resolved semantics actions must be invoked or intentionally dropped"]
pub struct SemanticsActionInvocation {
    node_id: AccessibilityNodeId,
    action: SemanticsAction,
    render_object: Option<RenderId>,
    delivery: Option<ActionDelivery>,
}

enum ActionDelivery {
    Direct {
        call: ActionCall,
        handler: SemanticsActionHandler,
    },
    Reveal {
        path: Vec<Weak<()>>,
        steps: Vec<(SemanticsActionHandler, Reveal)>,
    },
}

/// Raise the first failure of a reveal delivery, or discard it while the
/// thread is already unwinding: the incoming panic is the one that propagates.
fn finish_reveal(first: FirstPanic, unwinding: bool) {
    if unwinding {
        drop(first);
    } else {
        first.resume();
    }
}

impl Drop for SemanticsActionInvocation {
    fn drop(&mut self) {
        if let Some(ActionDelivery::Reveal { steps, .. }) = self.delivery.take() {
            let mut first = FirstPanic::new();
            // User-owned captures are an independent failure boundary,
            // including when this snapshot is their last owner: each is
            // destroyed under containment (ADR-0281).
            for (handler, _) in steps {
                first.contain(|| drop(handler));
            }
            finish_reveal(first, std::thread::panicking());
        }
    }
}

impl std::fmt::Debug for SemanticsActionInvocation {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SemanticsActionInvocation")
            .field("node_id", &self.node_id)
            .field("action", &self.action)
            .field("render_object", &self.render_object)
            .field("delivery", &"<resolved callbacks>")
            .finish()
    }
}

impl SemanticsActionInvocation {
    /// Stable identity of the node whose handler was resolved.
    #[inline]
    #[must_use]
    pub const fn node_id(&self) -> AccessibilityNodeId {
        self.node_id
    }

    /// Action passed to the handler.
    #[inline]
    #[must_use]
    pub const fn action(&self) -> SemanticsAction {
        self.action
    }

    /// The render object of the node the action was resolved on: the one that formed the
    /// boundary node, or the host of a region node. `None` for an unbound node, which no tap
    /// region classifies.
    #[inline]
    #[must_use]
    pub const fn render_object(&self) -> Option<RenderId> {
        self.render_object
    }

    /// Invoke the cloned handler, and answer what came of it. A reveal is performed where every scroll view on
    /// the way shows the element, by a move or as it stood: one that does not hides it from whoever looks.
    ///
    /// No semantics-tree borrow is held while user code runs.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where the call gives values the operation does not take: nothing was done.
    pub fn invoke(mut self) -> Result<ActionOutcome, WrongArguments> {
        match self
            .delivery
            .take()
            .expect("BUG: action delivery is consumed once")
        {
            ActionDelivery::Direct { call, handler } => handler.run(call),
            ActionDelivery::Reveal { path, steps } => {
                let mut first = FirstPanic::new();
                let unwinding = std::thread::panicking();
                let mut shown = !steps.is_empty();
                for (handler, reveal) in steps {
                    let live = !unwinding && path.iter().all(|member| member.strong_count() != 0);
                    let call = ActionCall::ScrollIntoView(Some(reveal));
                    let did = live.then(|| first.contain(|| handler.run(call))).flatten();
                    shown &= did == Some(Ok(ActionOutcome::Performed));
                    first.contain(|| drop(handler));
                }
                finish_reveal(first, unwinding);
                Ok(ActionOutcome::performed_if(shown))
            }
        }
    }
}

// ============================================================================
// SEMANTICS OWNER
// ============================================================================

/// Manages the semantics tree lifecycle and platform updates.
///
/// SemanticsOwner is responsible for:
/// 1. Managing the semantics tree
/// 2. Tracking dirty nodes that need updates
/// 3. Flushing updates to the platform accessibility services
/// 4. Producing immutable full-tree snapshots for adapter handoff
///
/// # Responsibilities
///
/// - Owns the semantics tree for a render tree
/// - Manages update lifecycle (mark dirty → flush)
/// - Sends updates to platform channel
///
/// # Example
///
/// ```rust
/// use std::rc::Rc;
///
/// use flui_foundation::RenderId;
/// use flui_semantics::{
///     SemanticsConfiguration, SemanticsNode, SemanticsOwner, SemanticsRole, TreeUpdate,
/// };
///
/// // The platform callback receives each translated update.
/// let mut owner = SemanticsOwner::new(Rc::new(|update: &TreeUpdate| {
///     assert!(!update.nodes.is_empty());
/// }));
///
/// let mut button = SemanticsConfiguration::new();
/// button.set_label("Submit");
/// button.set_role(SemanticsRole::Button);
/// let id = owner.insert(
///     SemanticsNode::new()
///         .with_source_render_id(RenderId::new(1))
///         .with_config(button),
/// );
/// owner.set_root(Some(id));
///
/// assert_eq!(owner.flush(), 1);
/// ```
pub struct SemanticsOwner {
    /// The semantics tree.
    tree: Stamped<SemanticsTree>,

    /// Platform callback for sending updates.
    callback: Option<SemanticsUpdateCallback>,

    /// Whether semantics is enabled.
    enabled: bool,

    /// What the last update told the platform, keyed by stable identity.
    ///
    /// `None` until the first publish (or after
    /// [`Self::schedule_full_publish`] deliberately forgets it): the next
    /// flush is then a self-contained full update. While `Some`, a flush
    /// diffs each dirty node's translation against this mirror and publishes
    /// only what actually changed: a pass that forms a node anew dirties it
    /// whether or not it came out the same (flui-semantics ARCHITECTURE.md,
    /// semantics assembly). It holds exactly the nodes the adapter does.
    published_state: Option<PublishedState>,

    /// Forces the next flush to publish the complete tree even if the diff
    /// would be empty. Set by [`Self::send_full_tree`] and
    /// [`Self::schedule_full_publish`]; cleared once a full update is
    /// actually delivered (an unrooted tree leaves it pending, exactly like
    /// the dirty bits it travels with).
    full_publish_pending: bool,

    /// Physical pixels per logical pixel of the window this tree is
    /// published to, carried by the published root as a scale transform
    /// (see [`Self::set_device_pixel_ratio`]).
    device_pixel_ratio: f64,

    /// Arena ids of the nodes currently declaring themselves focused, maintained
    /// incrementally so a flush derives focus in O(dirty) instead of
    /// re-scanning every node:
    ///
    /// - a dirty node examined during an incremental flush is inserted or
    ///   removed by what its config now says;
    /// - every full publish rebuilds the set from a whole-tree scan (the
    ///   full path is O(tree) anyway);
    /// - dead entries are dropped at resolution time by a liveness check
    ///   over the (tiny) set itself.
    ///
    /// Keyed by **arena id, not stable id**, so an unpublishable claimant
    /// still counts: ambiguity must match what the full path
    /// (`translate_tree`) would derive: two claimants
    /// mean the root, even when only one of them could ever be published.
    /// Addressability is resolved at publish time instead: a single
    /// claimant with no stable identity also falls back to the root,
    /// exactly like the full path's failed `stable_id` lookup.
    ///
    /// Arena-id keying survives slot reuse because a recycled slot is a
    /// fresh insert, fresh inserts are dirty, and dirty nodes are always
    /// re-examined before resolution — a stale entry can only refer to a
    /// vacant slot, which the liveness check drops. A node whose focus
    /// flag changes without its dirty bit is invisible here — the
    /// identical staleness contract the payload diff itself has.
    focus_claimants: FxHashSet<SemanticsId>,

    /// The nodes declaring anchors and the nodes holding relations,
    /// maintained like [`Self::focus_claimants`] so an incremental flush can
    /// resolve relations without scanning the arena (ADR-0205).
    relations: RelationIndex,
    /// Which children past a clipping edge the adapter was told are in reach.
    reach: crate::reach::ReachTable,

    /// How many arena entries the last flush inspected as publish/diff
    /// candidates — the scaling oracle for the O(dirty) claim: a
    /// single-node change must inspect one entry, not the arena.
    ///
    /// One definition on both paths: a full publish inspects every arena
    /// entry (`tree_to_update` iterates the whole slab and pays each
    /// node's translation before the addressability check discards an
    /// unpublishable one), so it reports `tree.len()`; an incremental
    /// flush reports the dirty set's live, still-dirty survivors —
    /// including unpublishable ones, whose focus claims it must examine —
    /// plus every anchored node it resolves relations against and every clean
    /// relation source it re-translates, so an incremental flush is
    /// O(dirty + anchors + relation sources) and says so. The children
    /// looked at to find those that came into reach are counted beside it
    /// ([`Self::examined_last_flush`]).
    #[cfg(any(test, feature = "testing"))]
    examined_last_flush: usize,

    /// What publications found wrong with what authors declared and the frame
    /// driver has not yet reported, oldest first.
    diagnostics: std::collections::VecDeque<SemanticsDiagnostic>,

    /// The tree agents read, as the last publication left it.
    agent_tree: crate::agent::KeptTree,

    /// How many publications have changed what the platform was told (see
    /// [`Self::revision`]).
    revision: TreeRevision,

    /// What the last publication found wrong with the tree as a whole, so it is
    /// reported once for as long as it lasts, and again if it comes back.
    tree_finding: Option<SemanticsDiagnostic>,
    /// The identifier clashes the last check found, so each is reported once
    /// for as long as it lasts (debug builds only).
    #[cfg(debug_assertions)]
    reported_clashes: Vec<DuplicateIdentifier>,
    /// The presentation's announcement queue and announcer nodes, published
    /// as the last children of the root (ADR-0204 §4).
    announcements: Option<crate::Announcements>,
    /// The tree's routes and the innermost one the last delivery showed
    /// (ADR-0204 §5).
    routes: crate::route_change::RouteTracker,
    /// Told each route change once it is delivered, where the adapter has a
    /// native notice for it; without one the owner announces the route.
    route_change_sink: Option<crate::platform::RouteChangeSink>,
}

/// What a publication found wrong in the tree, an author error or a defect of
/// the assembly: published as declared, left out, or reason to publish nothing,
/// and reported by the frame driver.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SemanticsDiagnostic {
    /// An attribute the node's role does not support, left out of the update.
    InapplicableAttribute(InapplicableAttribute),
    /// Siblings that share an identifier, published as written.
    DuplicateIdentifier(DuplicateIdentifier),
    /// A text field whose runs have no identities, published without its
    /// runs and selection.
    TextRunsWithheld(TextRunsWithheld),
    /// The rooted nodes are no tree an adapter could take: nothing is published
    /// until an assembly mends it.
    MalformedTree(TreeDefect),
    /// More than one published node claims focus: the root is published as
    /// focused.
    AmbiguousFocus,
    /// A custom action was added without its label, and so is not offered.
    UnlabelledCustomAction {
        /// The node that declares it.
        node: AccessibilityNodeId,
    },
    /// The tree refused an edit of its assembly, and holds what it held without it.
    RefusedEdit(crate::RefusedEdit),
}

/// What makes a rooted semantics tree one AccessKit cannot take, a defect of its
/// assembly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TreeDefect {
    /// The root reaches a node twice: a cycle, or a child under two parents.
    NodeReachedTwice,
    /// Two rooted nodes publish one accessibility identity.
    SharedIdentity,
}

impl std::fmt::Display for TreeDefect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NodeReachedTwice => "it has a cycle or a shared child",
            Self::SharedIdentity => "two of its rooted nodes publish one accessibility id",
        })
    }
}

/// A role-dependent attribute a published node declared and its role does
/// not support, left out of the update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct InapplicableAttribute {
    /// The node that declared it.
    pub node: AccessibilityNodeId,
    /// The node's declared role.
    pub role: crate::SemanticsRole,
    /// The attribute the role does not support.
    pub attribute: crate::applicability::RoleAttribute,
}

/// Siblings in the published tree, as assistive technology sees it, that share
/// an identifier, which must be unique among siblings (ADR-0240 §4). Found by
/// debug builds after a publication that reshaped the tree or changed an
/// identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct DuplicateIdentifier {
    /// The identifier they share.
    pub identifier: Arc<str>,
    /// Their parent.
    pub parent: AccessibilityNodeId,
    /// The siblings carrying it, in tree order.
    pub siblings: Vec<AccessibilityNodeId>,
}

/// A text field published without its text runs and selection: the
/// presentation's synthetic identity space is exhausted, or the content was
/// declared without identities. Its value still reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TextRunsWithheld {
    /// The field.
    pub node: AccessibilityNodeId,
}

/// Reports `diagnostic` as a warning, or as an error where it is a defect of
/// the assembly. Called by the frame driver with no borrow of the pipeline
/// held, since a `tracing` subscriber is user code.
pub fn report_diagnostic(diagnostic: &SemanticsDiagnostic) {
    match diagnostic {
        SemanticsDiagnostic::InapplicableAttribute(finding) => tracing::warn!(
            node = ?finding.node,
            role = %finding.role,
            attribute = finding.attribute.aria_name(),
            "a semantics attribute its role does not support is not published"
        ),
        SemanticsDiagnostic::DuplicateIdentifier(clash) => tracing::warn!(
            identifier = &*clash.identifier,
            parent = ?clash.parent,
            siblings = ?clash.siblings,
            "siblings share a semantics identifier, which must be unique among siblings"
        ),
        SemanticsDiagnostic::TextRunsWithheld(withheld) => tracing::warn!(
            node = ?withheld.node,
            "a text field is published without its text runs and selection: they have no identities"
        ),
        SemanticsDiagnostic::MalformedTree(defect) => {
            tracing::error!("BUG: the semantics tree is not published: {defect}");
        }
        SemanticsDiagnostic::RefusedEdit(edit) => {
            tracing::error!("BUG: the semantics tree refused an edit: {edit}");
        }
        SemanticsDiagnostic::UnlabelledCustomAction { node } => tracing::warn!(
            ?node,
            "a custom action without a label is not offered: use add_custom_action"
        ),
        SemanticsDiagnostic::AmbiguousFocus => {
            tracing::warn!("semantics tree has more than one focused node; publishing the root");
        }
    }
}

/// What a publication reports about `node`: its inapplicable attributes, text runs withheld for
/// want of identities, and a custom action without a label.
fn findings_of(node: &SemanticsNode) -> impl Iterator<Item = SemanticsDiagnostic> + '_ {
    let withheld = node
        .accessibility_id()
        .filter(|_| crate::accesskit_translation::withholds_text(node.config().attributes()))
        .map(|node| SemanticsDiagnostic::TextRunsWithheld(TextRunsWithheld { node }));
    let unlabelled = node
        .accessibility_id()
        .filter(|_| node.config().has_unlabelled_custom_action())
        .map(|node| SemanticsDiagnostic::UnlabelledCustomAction { node });
    inapplicable_of(node)
        .map(SemanticsDiagnostic::InapplicableAttribute)
        .chain(withheld)
        .chain(unlabelled)
}

/// The inapplicable attributes `node` declares, when it is published.
fn inapplicable_of(node: &SemanticsNode) -> impl Iterator<Item = InapplicableAttribute> + '_ {
    let attrs = node.config().attributes();
    node.accessibility_id().into_iter().flat_map(move |id| {
        crate::applicability::inapplicable(attrs).map(move |attribute| InapplicableAttribute {
            node: id,
            role: attrs.effective_role(),
            attribute,
        })
    })
}

/// One custom action as the last delivered update offered it, kept so a
/// request is checked against the action's identity rather than its label.
struct PublishedCustomAction {
    handler: HandlerIdentity,
    own_id: crate::CustomActionId,
    label: smol_str::SmolStr,
    /// What an agent read that it takes, which its AccessKit node does not say.
    arguments: ArgumentForms,
}

impl PublishedCustomAction {
    /// Whether `declared` is this action: the same handler, the same id its
    /// own configuration gave it and the same label.
    fn is(&self, declared: &crate::DeclaredCustomAction<'_>) -> bool {
        self.own_id == declared.own_id
            && self.label == declared.label
            && self.handler.is(declared.handler)
    }
}

/// What a delivered update offered on a node beyond its AccessKit payload,
/// which names neither a custom action's handler nor which handler a value
/// write reaches.
#[derive(Default)]
struct OfferRecord {
    /// The node's custom actions, in id order.
    custom: SmallVec<[PublishedCustomAction; 2]>,
    /// What an agent read that the node's click takes, which its AccessKit node does not say either.
    click: ArgumentForms,
    /// Whether a text write was read as a number ([`reads_text_as_number`]).
    text_as_number: bool,
}

impl OfferRecord {
    /// What `node` offers, as its update publishes it.
    fn of(node: &SemanticsNode) -> Self {
        let config = node.config();
        Self {
            custom: config
                .offered_custom_actions()
                .map(|declared| PublishedCustomAction {
                    handler: HandlerIdentity::of(declared.handler),
                    own_id: declared.own_id,
                    label: declared.label.into(),
                    arguments: declared.handler.arguments().clone(),
                })
                .collect(),
            click: config.offered_click_arguments(),
            text_as_number: reads_text_as_number(config),
        }
    }

    fn is_empty(&self) -> bool {
        self.custom.is_empty() && self.click.is_empty() && !self.text_as_number
    }

    /// Whether the click and the commands of `other` take what an agent read that these do.
    fn takes_as(&self, other: &Self) -> bool {
        let mine = self.custom.iter().map(|action| &action.arguments);
        let theirs = other.custom.iter().map(|action| &action.arguments);
        self.click == other.click && mine.eq(theirs)
    }
}

/// Whether a `SetValue` text sent to this node reaches its numeric handler: a
/// range with no text handler. UI Automation writes through the `Value`
/// pattern, as a string, whenever the range also shows text
/// (`accesskit_windows` 0.35), and such a range is published writable when
/// only its numeric handler exists.
fn reads_text_as_number(config: &crate::SemanticsConfiguration) -> bool {
    config.effective_actions_as_bits() & SemanticsAction::SetValue.value() == 0
        && crate::applicability::retain_applicable(config.attributes())
            .numeric_range
            .is_some()
}

/// What the last delivered update showed of the node a request names: what
/// the adapter can have offered, so the most a request may ask of the current
/// node.
#[derive(Clone, Copy)]
enum DeliveredNode<'a> {
    /// No update is on record (none published yet, or a reconnect forgot
    /// what the adapter holds): a request is checked against the current
    /// tree alone.
    Unknown,
    /// The node as delivered and what else it offered, if anything.
    Node(&'a accesskit::Node, Option<&'a OfferRecord>),
}

impl DeliveredNode<'_> {
    /// Whether the delivered node offered what a request for `action` asks.
    fn offers(self, action: SemanticsAction) -> bool {
        match self {
            Self::Unknown => true,
            Self::Node(node, _) => crate::accesskit_translation::offered_as(action)
                .is_some_and(|offered| node.supports_action(offered)),
        }
    }

    fn is_hidden(self) -> bool {
        matches!(self, Self::Node(node, _) if node.is_hidden())
    }

    /// Whether the adapter holds the node as disabled.
    fn is_disabled(self) -> bool {
        matches!(self, Self::Node(node, _) if node.is_disabled())
    }

    fn range(self) -> Option<(f64, f64)> {
        match self {
            Self::Unknown => None,
            Self::Node(node, _) => node.min_numeric_value().zip(node.max_numeric_value()),
        }
    }

    /// Whether a text write to the delivered node reached its numeric
    /// handler, or `None` with no update on record.
    fn reads_text_as_number(self) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Node(_, record) => Some(record.is_some_and(|record| record.text_as_number)),
        }
    }

    /// Whether the delivered node showed a numeric range admitting `value`.
    fn range_admits(self, value: f64) -> bool {
        matches!(self, Self::Unknown)
            || self
                .range()
                .is_some_and(|(min, max)| value >= min && value <= max)
    }

    /// Whether custom action `id` is the action delivered under it: the same
    /// handler, the same id its own configuration gave it and the same label.
    fn custom_action_is(
        self,
        id: crate::CustomActionId,
        declared: &crate::DeclaredCustomAction<'_>,
    ) -> bool {
        match self {
            Self::Unknown => true,
            Self::Node(_, record) => record
                .and_then(|record| record.custom.get(id.index()))
                .is_some_and(|action| action.is(declared)),
        }
    }
}

/// Mirror of the adapter-visible tree as of the last delivered update.
///
/// The map holds the translated [`accesskit::Node`] per published
/// [`accesskit::NodeId`] — equality against a fresh translation is the diff.
/// Entries are pruned when their node leaves the arena, so a node that is
/// removed and later returns with identical content is correctly republished
/// (the adapter dropped it in between; the mirror must forget it too).
struct PublishedState {
    nodes: FxHashMap<accesskit::NodeId, accesskit::Node>,
    root: accesskit::NodeId,
    focus: accesskit::NodeId,
    /// What each published node offered beyond its payload; a node with
    /// nothing to record has no entry.
    offers: FxHashMap<accesskit::NodeId, OfferRecord>,
    /// The published nodes a native view stands at, with the raw value of its id.
    native_views: FxHashMap<accesskit::NodeId, u64>,
    /// What each published text held: the nodes of its runs are the ones of this content.
    texts: FxHashMap<accesskit::NodeId, Arc<crate::TextContent>>,
    /// The lists an incremental publish fills, kept empty between flushes.
    scratch: PublishScratch,
}

/// The lists an incremental publish fills and empties on every flush. The
/// mirror keeps them, so a steady flush reuses what the last one grew instead
/// of allocating both again; a full publish builds a new mirror and starts
/// them over.
#[derive(Default)]
struct PublishScratch {
    /// The nodes whose translation differs from the mirror, in delivery order.
    changed: Vec<(accesskit::NodeId, accesskit::Node)>,
    /// What each examined node now offers beyond its payload.
    offers: Vec<(accesskit::NodeId, OfferRecord)>,
    /// What each examined node now publishes as its text, if anything.
    texts: Vec<(accesskit::NodeId, Option<Arc<crate::TextContent>>)>,
}

impl PublishedState {
    /// Mirror of a self-contained full update the adapter was just given.
    ///
    /// Consumes the update (callers are done delivering it by reference) so
    /// the mirror is built by moving the translated nodes, not re-cloning
    /// every label and property the adapter just received — on the full
    /// publish path that clone was the single largest added cost.
    fn mirror_of(update: crate::TreeUpdate) -> Self {
        let native_views = update.nodes.iter().filter_map(|(id, node)| {
            let view = crate::grafted_native_view(node)?;
            Some((*id, view))
        });
        Self {
            native_views: native_views.collect(),
            root: update
                .tree
                .as_ref()
                .map(|tree| tree.root)
                .expect("BUG: a full update always carries tree metadata"),
            focus: update.focus,
            nodes: update.nodes.into_iter().collect(),
            offers: FxHashMap::default(),
            texts: FxHashMap::default(),
            scratch: PublishScratch::default(),
        }
    }

    /// Whether the adapter holds the node `id`.
    fn holds(&self, id: crate::AccessibilityNodeId) -> bool {
        self.nodes.contains_key(&accesskit::NodeId(id.as_u64()))
    }

    /// Records what every published node in `tree` offered and which text it held, after a full
    /// update delivered them.
    fn record_tree(&mut self, tree: &SemanticsTree) {
        // The same rooted, addressable walk the full update was built from:
        // an unattached alias of a published identity records nothing.
        for sid in tree.rooted_nodes().unwrap_or_default() {
            let Some(node) = tree.get(sid) else { continue };
            let Some(id) = node.accessibility_id() else {
                continue;
            };
            let id = accesskit::NodeId(id.as_u64());
            self.update_offers(id, OfferRecord::of(node));
            let text = crate::accesskit_translation::published_text(node.config().attributes());
            if let Some(text) = text {
                self.texts.insert(id, Arc::clone(text));
            }
        }
    }

    /// Records what one delivered node now offers.
    fn update_offers(&mut self, id: accesskit::NodeId, record: OfferRecord) {
        if record.is_empty() {
            self.offers.remove(&id);
        } else {
            self.offers.insert(id, record);
        }
    }

    /// Takes in the nodes of a delivered fragment.
    fn update_nodes(&mut self, nodes: impl Iterator<Item = (accesskit::NodeId, accesskit::Node)>) {
        for (id, node) in nodes {
            if let Some(view) = crate::grafted_native_view(&node) {
                self.native_views.insert(id, view);
            } else {
                self.native_views.remove(&id);
            }
            self.nodes.insert(id, node);
        }
    }

    /// Forgets the nodes the adapter `dropped`, and records what each examined node now publishes
    /// as its text. A text whose runs were dropped while it stands lists them no more; the flush
    /// in which it lists them again publishes the whole tree, since it neither sends nor holds them.
    fn settle_nodes(
        &mut self,
        dropped: &FxHashSet<accesskit::NodeId>,
        texts: impl Iterator<Item = (accesskit::NodeId, Option<Arc<crate::TextContent>>)>,
    ) {
        for id in dropped {
            self.nodes.remove(id);
            self.offers.remove(id);
            self.native_views.remove(id);
            self.texts.remove(id);
        }
        for (id, text) in texts {
            if let Some(text) = text {
                self.texts.insert(id, text);
            } else {
                self.texts.remove(&id);
            }
        }
    }
}

/// Which nodes declare anchors and which hold relations (ADR-0205).
///
/// Maintained exactly as the focus claimants are: a dirty node examined by an
/// incremental flush updates its entries, a full publish rebuilds both from a
/// whole-tree scan, and dead entries are dropped by a liveness check before
/// resolution. A target's identity can change without its sources being
/// dirty, so an incremental flush re-translates every relation source and lets
/// the mirror diff drop the unchanged ones. A document selection (ADR-0214)
/// resolves through the runs of the texts beneath its node, which change
/// without dirtying it, so its node is a source too.
#[derive(Default)]
struct RelationIndex {
    anchored: FxHashMap<SemanticsId, SmallVec<[SemanticsAnchor; 1]>>,
    sources: FxHashSet<SemanticsId>,
}

impl RelationIndex {
    fn scan(tree: &SemanticsTree) -> Self {
        let mut index = Self::default();
        for (sid, node) in tree.iter() {
            index.observe(sid, node);
        }
        index
    }

    /// Records what `node`'s configuration now declares.
    fn observe(&mut self, sid: SemanticsId, node: &SemanticsNode) {
        let config = node.config();
        if config.anchors().is_empty() {
            self.anchored.remove(&sid);
        } else {
            self.anchored
                .insert(sid, config.anchors().iter().cloned().collect());
        }
        if config.relations().is_empty() && config.document_selection().is_none() {
            self.sources.remove(&sid);
        } else {
            self.sources.insert(sid);
        }
    }

    fn retain_live(&mut self, tree: &SemanticsTree) {
        self.anchored.retain(|&sid, _| tree.contains(sid));
        self.sources.retain(|&sid| tree.contains(sid));
    }

    /// The nodes each anchor resolves to.
    fn anchor_index(&self, tree: &SemanticsTree) -> crate::accesskit_translation::AnchorIndex {
        let mut index = crate::accesskit_translation::AnchorIndex::default();
        for (&sid, anchors) in &self.anchored {
            let Some(node) = tree.get(sid) else {
                continue;
            };
            let Some(identity) = node.accessibility_id() else {
                continue;
            };
            let target = crate::accesskit_translation::AnchorTarget::of(node, identity);
            for anchor in anchors {
                index
                    .entry(anchor.clone())
                    .or_default()
                    .push(target.clone());
            }
        }
        index
    }
}

impl std::fmt::Debug for SemanticsOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticsOwner")
            .field("tree", &*self.tree)
            .field("callback", &self.callback.as_ref().map(|_| "<callback>"))
            .field("enabled", &self.enabled)
            .field(
                "published",
                &self.published_state.as_ref().map(|state| state.nodes.len()),
            )
            .field("full_publish_pending", &self.full_publish_pending)
            .field("focus_claimants", &self.focus_claimants.len())
            .finish_non_exhaustive()
    }
}

impl SemanticsOwner {
    /// Creates a new SemanticsOwner with a platform callback.
    pub fn new(callback: SemanticsUpdateCallback) -> Self {
        Self {
            tree: Stamped::new(SemanticsTree::new()),
            callback: Some(callback),
            enabled: true,
            published_state: None,
            full_publish_pending: false,
            focus_claimants: FxHashSet::default(),
            relations: RelationIndex::default(),
            reach: crate::reach::ReachTable::default(),
            device_pixel_ratio: 1.0,
            #[cfg(any(test, feature = "testing"))]
            examined_last_flush: 0,
            diagnostics: std::collections::VecDeque::new(),
            revision: TreeRevision::ZERO,
            agent_tree: crate::agent::KeptTree::default(),
            tree_finding: None,
            #[cfg(debug_assertions)]
            reported_clashes: Vec::new(),
            announcements: None,
            routes: crate::route_change::RouteTracker::default(),
            route_change_sink: None,
        }
    }

    /// Creates a new SemanticsOwner without a callback (for testing).
    ///
    /// **Testing only** — gated on `#[cfg(any(test, feature = "testing"))]`.
    /// Production code constructs through [`Self::new`] which requires a
    /// platform callback; a no-callback owner is a scaffolding-only
    /// convenience.
    #[cfg(any(test, feature = "testing"))]
    pub fn new_without_callback() -> Self {
        Self {
            tree: Stamped::new(SemanticsTree::new()),
            callback: None,
            enabled: true,
            published_state: None,
            full_publish_pending: false,
            focus_claimants: FxHashSet::default(),
            relations: RelationIndex::default(),
            reach: crate::reach::ReachTable::default(),
            device_pixel_ratio: 1.0,
            #[cfg(any(test, feature = "testing"))]
            examined_last_flush: 0,
            diagnostics: std::collections::VecDeque::new(),
            revision: TreeRevision::ZERO,
            agent_tree: crate::agent::KeptTree::default(),
            tree_finding: None,
            #[cfg(debug_assertions)]
            reported_clashes: Vec::new(),
            announcements: None,
            routes: crate::route_change::RouteTracker::default(),
            route_change_sink: None,
        }
    }

    /// Creates a SemanticsOwner with pre-allocated capacity.
    pub fn with_capacity(capacity: usize, callback: SemanticsUpdateCallback) -> Self {
        Self {
            tree: Stamped::new(SemanticsTree::with_capacity(capacity)),
            callback: Some(callback),
            enabled: true,
            published_state: None,
            full_publish_pending: false,
            focus_claimants: FxHashSet::default(),
            relations: RelationIndex::default(),
            reach: crate::reach::ReachTable::default(),
            device_pixel_ratio: 1.0,
            #[cfg(any(test, feature = "testing"))]
            examined_last_flush: 0,
            diagnostics: std::collections::VecDeque::new(),
            revision: TreeRevision::ZERO,
            agent_tree: crate::agent::KeptTree::default(),
            tree_finding: None,
            #[cfg(debug_assertions)]
            reported_clashes: Vec::new(),
            announcements: None,
            routes: crate::route_change::RouteTracker::default(),
            route_change_sink: None,
        }
    }

    /// Replaces the platform callback on a live owner.
    ///
    /// For the composition root that learns its platform bridge *after* this
    /// owner was created — an owner lazily constructed by the pipeline on
    /// enablement, wired to the real adapter once one exists.
    ///
    /// A live owner may already be **clean**: [`Self::flush`] gates on dirty
    /// nodes, so without help the new callback would first hear from us only
    /// on the next tree change — a late-wired adapter would present nothing
    /// until the user did something. So a rooted current tree is published
    /// through the new callback immediately; translation is snapshot-shaped,
    /// so this says exactly what a flush would say.
    ///
    /// The swap also resets the published-state mirror to exactly what the
    /// new callback was just told: the previous adapter's knowledge is
    /// irrelevant to this one, and diffing future flushes against it would
    /// withhold nodes the new adapter has never seen.
    ///
    /// If the new callback panics on that update, nothing is replaced: the
    /// previous callback stays installed and the mirror still describes what
    /// its adapter holds, so action resolution keeps checking against it.
    pub fn set_callback(&mut self, callback: SemanticsUpdateCallback) {
        if self.enabled {
            // As a flush does: the tree may have changed since the last one.
            self.settle_reach();
        }
        if self.enabled
            && let Ok((
                Translation {
                    update,
                    focus_is_ambiguous,
                },
                announced,
            )) = self.full_update(None, None)
        {
            callback(&update);
            let revision = self.next_revision();
            self.commit_announcements(announced.as_ref(), revision);
            self.revision = revision;
            let mut mirror = PublishedState::mirror_of(update);
            mirror.record_tree(&self.tree);
            self.published_state = Some(mirror);
            self.agent_tree.replace();
            self.full_publish_pending = false;
            // Same wholesale reset a full publish performs: claimants
            // re-seeded from the tree, stale removal notices discarded.
            self.focus_claimants = Self::scan_focus_claimants(&self.tree);
            self.relations = RelationIndex::scan(&self.tree);
            let _ = self.tree.take_removed_accessibility_ids();
            let findings: Vec<SemanticsDiagnostic> = self
                .tree
                .rooted_nodes()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|sid| self.tree.get(sid))
                .filter(|node| node.is_dirty())
                .flat_map(findings_of)
                .collect();
            self.queue_diagnostics(findings);
            self.note_tree_finding(
                focus_is_ambiguous.then_some(SemanticsDiagnostic::AmbiguousFocus),
            );
            #[cfg(debug_assertions)]
            self.check_identifier_clashes();
            self.tree.mark_all_clean();
            self.retain_reach();
            self.commit_reach();
            // The new adapter holds this route, which raises nothing.
            self.routes.reseed(&self.tree);
        } else {
            // The new adapter was told nothing; schedule a full publish once
            // enabled if a tree exists.
            self.published_state = None;
            self.agent_tree.replace();
            self.full_publish_pending = self.tree.root().is_some();
            self.routes.forget();
        }
        self.callback = Some(callback);
    }

    // ========== Enabled State ==========

    /// Returns whether semantics is enabled.
    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Enables semantics.
    pub fn enable(&mut self) {
        self.enabled = true;
        if let Some(announcements) = &self.announcements {
            announcements.set_listening(true);
        }
    }

    /// Disables semantics.
    ///
    /// When disabled, no updates are sent to the platform.
    pub fn disable(&mut self) {
        self.enabled = false;
        if let Some(announcements) = &self.announcements {
            announcements.set_listening(false);
        }
    }

    // ========== Tree Access ==========

    /// Returns a reference to the semantics tree.
    #[inline]
    pub fn tree(&self) -> &SemanticsTree {
        &self.tree
    }

    /// The current tree as an AccessKit `TreeUpdate`.
    ///
    /// This is the shape both an OS accessibility adapter and a query-by-role
    /// test harness consume, so publishing and asserting cannot drift apart:
    /// what a screen reader is told is exactly what a test can inspect.
    ///
    /// `focus` names the node the platform should treat as focused; a `None`,
    /// or an id not present in the tree, falls back to the root, because
    /// AccessKit requires a valid focus target.
    ///
    /// Returns `None` while no applicable update exists: before the first
    /// assembly pass, when the tree has no root, and for a tree with a
    /// [`TreeDefect`], which its publication reports.
    #[must_use]
    pub fn to_accesskit_tree_update(
        &self,
        focus: Option<SemanticsId>,
    ) -> Option<accesskit::TreeUpdate> {
        self.full_update(focus, None)
            .ok()
            .map(|(translation, _)| translation.update)
    }

    /// Whether the tree published last holds the node of the native view `view`: whether an
    /// assistive technology may find what is in the view. `None` while none is published.
    ///
    /// A view under a modal barrier or an excluded subtree has no node there.
    #[must_use]
    pub fn publishes_native_view(&self, view: NativeViewId) -> Option<bool> {
        let published = &self.published_state.as_ref()?.native_views;
        Some(published.values().any(|raw| *raw == view.get()))
    }

    /// Returns a mutable reference to the semantics tree.
    #[inline]
    pub fn tree_mut(&mut self) -> &mut SemanticsTree {
        &mut self.tree
    }

    /// What the last delivered update showed of `node_id`, or `None` when an
    /// update is on record and did not carry the node.
    fn delivered(&self, node_id: AccessibilityNodeId) -> Option<DeliveredNode<'_>> {
        let Some(state) = self.published_state.as_ref() else {
            return Some(DeliveredNode::Unknown);
        };
        let id = accesskit::NodeId(node_id.as_u64());
        let node = state.nodes.get(&id)?;
        Some(DeliveredNode::Node(node, state.offers.get(&id)))
    }

    /// The rooted node that publishes under `node_id`.
    ///
    /// One arena entry under the identity is unambiguous, so the lookup
    /// checks only that the entry is rooted: its ancestors up to the root
    /// are all addressable and list each other. Several entries, or a climb
    /// that fails, need the whole tree, because an
    /// unrooted one never counts toward ambiguity.
    fn locate(
        &self,
        root: SemanticsId,
        node_id: AccessibilityNodeId,
    ) -> Result<(SemanticsId, &SemanticsNode), SemanticsActionError> {
        let not_found = SemanticsActionError::NodeNotFound { node_id };
        let found = match *self.tree.nodes_with_accessibility_id(node_id) {
            [] => Err(not_found),
            // Links that are not reciprocal fail the climb, and only the walk
            // knows whether the root still reaches the entry.
            [only] => self
                .rooted(root, only)
                .map_or_else(|| self.locate_by_walk(root, node_id), Ok),
            _ => self.locate_by_walk(root, node_id),
        };
        debug_assert_eq!(
            found.as_ref().map(|(id, _)| *id),
            self.locate_by_walk(root, node_id)
                .as_ref()
                .map(|(id, _)| *id),
            "BUG: the indexed lookup must agree with the full walk",
        );
        found
    }

    /// `id` and its node when every node from `id` up to `root` is
    /// addressable, the way the full publication reaches it.
    fn rooted(&self, root: SemanticsId, id: SemanticsId) -> Option<(SemanticsId, &SemanticsNode)> {
        let node = self.tree.get(id)?;
        let mut current = id;
        // A cycle never reaches the root; the arena size bounds the climb.
        for _ in 0..=self.tree.len() {
            let ancestor = self.tree.get(current)?;
            ancestor.accessibility_id()?;
            if current == root {
                return Some((id, node));
            }
            // The walk reaches a node through its parent's child list, so
            // the climb accepts a link only when that list names the child.
            let parent = ancestor.parent()?;
            if !self.tree.get(parent)?.children().contains(&current) {
                return None;
            }
            current = parent;
        }
        None
    }

    /// The same lookup by visiting every rooted node. Orphaned arena entries
    /// were never exported and must not remain actionable. The visited set
    /// also makes malformed repeated edges and cycles finite; snapshot
    /// validation reports those structural errors separately.
    fn locate_by_walk(
        &self,
        root: SemanticsId,
        node_id: AccessibilityNodeId,
    ) -> Result<(SemanticsId, &SemanticsNode), SemanticsActionError> {
        let mut pending = SmallVec::<[SemanticsId; 32]>::new();
        let mut visited = FxHashSet::default();
        let mut resolved = None;
        pending.push(root);

        while let Some(id) = pending.pop() {
            if !visited.insert(id) {
                continue;
            }
            // An unaddressable node is not published, and neither is its
            // subtree: the walk stops there, as the full update does.
            let Some(node) = self
                .tree
                .get(id)
                .filter(|node| node.accessibility_id().is_some())
            else {
                continue;
            };
            pending.extend(node.children().iter().rev().copied());

            if node.accessibility_id() != Some(node_id) {
                continue;
            }
            if resolved.is_some() {
                return Err(SemanticsActionError::AmbiguousNode { node_id });
            }
            resolved = Some((id, node));
        }
        resolved.ok_or(SemanticsActionError::NodeNotFound { node_id })
    }

    /// Decodes a platform request against this owner's tree, as
    /// [`semantics_action_request_for`](crate::semantics_action_request_for)
    /// does, and also what only the tree can read: a request on one of a
    /// field's text runs goes to the field, and a `SetTextSelection`'s run
    /// positions become bytes of the field's value.
    ///
    /// # Errors
    ///
    /// The free function's, and [`ActionDecodeError::InvalidTextPosition`]
    /// when a selection's end is not a position in the target field's current
    /// runs.
    ///
    /// [`ActionDecodeError::InvalidTextPosition`]: crate::ActionDecodeError::InvalidTextPosition
    pub fn semantics_action_request_for(
        &self,
        request: &accesskit::ActionRequest,
    ) -> Result<SemanticsActionRequest, crate::ActionDecodeError> {
        let mut routed = request.clone();
        let target = AccessibilityNodeId::from_u64(request.target_node.0);
        let text_owner = target.and_then(|run| self.field_of_run(run));
        if let Some(field) = text_owner {
            routed.target_node = accesskit::NodeId(field.as_u64());
        }
        // A selection sent to static text, or to one of its runs, is the
        // document's to make (ADR-0214 §4). A text that blocks user actions
        // keeps the request, which it then refuses (ADR-0216 §1).
        if request.action == accesskit::Action::SetTextSelection
            && let Some(at) = text_owner.or(target)
            && !self.blocks_user_actions_at(at)
            && let Some(document) = self.document_of(at)
        {
            routed.target_node = accesskit::NodeId(document.as_u64());
            return crate::accesskit_translation::decode_request(&routed, |target, selection| {
                Some(ActionCall::SetDocumentSelection(
                    self.document_selection(target, selection)?,
                ))
            });
        }
        crate::accesskit_translation::decode_request(&routed, |target, selection| {
            let root = self.tree.root()?;
            let (_, field) = self.locate(root, target).ok()?;
            let content =
                crate::accesskit_translation::published_text(field.config().attributes())?;
            let position = |at: &accesskit::TextPosition| {
                let run = AccessibilityNodeId::from_u64(at.node.0)?;
                let index = content
                    .run_identities()?
                    .position(|published| published == run)?;
                Some(crate::TextRunPosition::new(index, at.character_index))
            };
            content
                .selection_bytes(crate::TextRunSelection::new(
                    position(&selection.anchor)?,
                    position(&selection.focus)?,
                ))
                .ok()
                .map(ActionCall::SetTextSelection)
        })
    }

    /// The texts of the document that holds the text `anchor` names, as their
    /// anchors in the order the last publication reads them, by where they are laid
    /// out: what an adapter's range over the document covers. `None` when no
    /// published text declares `anchor`, or no document holds it.
    #[must_use]
    pub fn document_texts(
        &self,
        anchor: &crate::SemanticsAnchor,
    ) -> Option<Vec<crate::SemanticsAnchor>> {
        let text = self.tree.rooted_nodes()?.into_iter().find_map(|sid| {
            let node = self.tree.get(sid)?;
            (node.config().anchors().contains(anchor)
                && crate::accesskit_translation::published_text(node.config().attributes())
                    .is_some())
            .then(|| node.accessibility_id())
            .flatten()
        })?;
        let document = self.document_of(text)?;
        let (_, document) = self.locate(self.tree.root()?, document).ok()?;
        Some(
            self.tree
                .texts_beneath(document)
                .into_iter()
                .filter_map(|node| node.config().anchors().first().cloned())
                .collect(),
        )
    }

    /// Whether the node published as `at` blocks user actions (ADR-0216 §1).
    fn blocks_user_actions_at(&self, at: AccessibilityNodeId) -> bool {
        self.tree
            .root()
            .and_then(|root| self.locate(root, at).ok())
            .is_some_and(|(_, node)| node.config().blocks_user_actions())
    }

    /// The document that makes selections for the node published as `at`:
    /// the node itself or its nearest ancestor that is a merge boundary and
    /// takes `SetTextSelection` (ADR-0214 §4). `None` for a text field, which
    /// makes its own, and for a node no such document holds.
    fn document_of(&self, at: AccessibilityNodeId) -> Option<AccessibilityNodeId> {
        let root = self.tree.root()?;
        let (mut sid, node) = self.locate(root, at).ok()?;
        if node.config().attributes().effective_role().is_text_input() {
            return None;
        }
        // Bounded by the tree's size, so a malformed parent chain cannot loop.
        for _ in 0..=self.tree.len() {
            let node = self.tree.get(sid)?;
            let config = node.config();
            if config.makes_document_selections() {
                return node.accessibility_id();
            }
            sid = node.parent()?;
        }
        None
    }

    /// A selection between two run positions as the document published as
    /// `document` reads it: each end in the text whose run it names, as that
    /// text's anchor and a byte of it. `None` unless both runs are current
    /// runs of texts this document holds: texts beneath it that no nearer
    /// document holds, so a run of another document, nested in this one or
    /// not, or one an edit retired, is refused before the document sees it. A
    /// character index past its run's end is read as the run's end.
    fn document_selection(
        &self,
        document: AccessibilityNodeId,
        selection: &accesskit::TextSelection,
    ) -> Option<crate::DocumentSelection> {
        let root = self.tree.root()?;
        let document_id = document;
        let (_, document) = self.locate(root, document).ok()?;
        let position = |at: &accesskit::TextPosition| {
            let run = AccessibilityNodeId::from_u64(at.node.0)?;
            let text = self.field_of_run(run)?;
            // The text belongs to this document, not to one nested in it.
            if self.document_of(text) != Some(document_id) {
                return None;
            }
            let (_, text) = self.locate(root, text).ok()?;
            // A text that blocks user actions is no end of an assistive
            // selection (ADR-0216 §1).
            if text.config().blocks_user_actions() {
                return None;
            }
            let anchor = text.config().anchors().first()?;
            // The run's text must be the one the document finds by its anchor.
            let (_, beneath) = self.tree.text_beneath(document, anchor)?;
            if beneath.accessibility_id() != text.accessibility_id() {
                return None;
            }
            let content = crate::accesskit_translation::published_text(text.config().attributes())?;
            let index = content
                .run_identities()?
                .position(|published| published == run)?;
            let character = at
                .character_index
                .min(content.run(index)?.character_count());
            let byte = content
                .byte_offset(crate::TextRunPosition::new(index, character))
                .ok()?;
            Some(crate::DocumentPosition::new(anchor.clone(), byte))
        };
        Some(crate::DocumentSelection::new(
            position(&selection.anchor)?,
            position(&selection.focus)?,
        ))
    }

    /// The field that publishes `run` as one of its text runs.
    fn field_of_run(&self, run: AccessibilityNodeId) -> Option<AccessibilityNodeId> {
        // Render-backed nodes clear `DOMAIN_BIT`, and authored `SemanticsRegion` nodes own a
        // live `SemanticsNode` in `stable_index`; published text runs always carry `DOMAIN_BIT`
        // and never own a `SemanticsNode` in `stable_index`.
        if (run.as_u64() & flui_foundation::generation::DOMAIN_BIT) == 0
            || self.tree.is_accessibility_id_live(run.as_u64())
        {
            return None;
        }
        if let Some(published) = &self.published_state
            && !self.tree.has_dirty_nodes()
            && !self.tree.has_unchecked_edges()
            && !self.tree.has_aliased_identities()
        {
            let root = self.tree.root()?;
            return published.texts.iter().find_map(|(owner, content)| {
                if !content.run_identities()?.any(|published| published == run) {
                    return None;
                }
                let target = AccessibilityNodeId::from_u64(owner.0)?;
                self.locate(root, target).ok().map(|_| target)
            });
        }
        self.tree.rooted_nodes()?.into_iter().find_map(|sid| {
            let node = self.tree.get(sid)?;
            let content = crate::accesskit_translation::published_text(node.config().attributes())?;
            content
                .run_identities()?
                .any(|published| published == run)
                .then(|| node.accessibility_id())
                .flatten()
        })
    }

    /// Resolves a platform request against the current rooted semantics tree,
    /// within what the last delivered update offered.
    ///
    /// A request is admitted only when both agree: the current node can serve
    /// it (its handlers are the only ones there are to run), and the node as
    /// last delivered offered it (the request can only mean what assistive
    /// technology was shown). So after a failed publication an action only the
    /// delivered node offered, and one only the undelivered node offers, are
    /// both refused until a publication succeeds. With no update on record
    /// (none published yet, or a reconnect forgot it) the current tree alone
    /// decides; a node an update on record did not carry is not found.
    ///
    /// The lookup uses the stable accessibility identity exported in the
    /// latest snapshot. It never interprets that value as a rebuild-local
    /// [`SemanticsId`]. Only effective actions are routable, so
    /// `blocks_user_actions` applies identically to snapshot export and input
    /// dispatch.
    ///
    /// An `Expand` or `Collapse` request is admitted only for the transition
    /// the node's expanded state allows, whichever handler serves it. To an
    /// expandable node that registers neither discrete action but has a click
    /// handler, it resolves to that handler with [`SemanticsAction::Click`]. A
    /// numeric setter is refused unless its value lies in the node's range. A
    /// `SetValue` text to a range without a text handler resolves to its
    /// numeric handler when the text parses as a finite number. A custom
    /// action runs its own handler, and only while its id still names the
    /// action the last publication showed under it.
    ///
    /// The returned invocation owns callback snapshots and must be invoked
    /// after the outer pipeline owner borrow has been released. Descendant
    /// reveal snapshots refuse removed, replaced or reparented geometry. Their
    /// published scroll-position basis lets receiving scrollables rebase
    /// reentrant requests without repeating cached movement.
    pub fn resolve_action(
        &self,
        request: SemanticsActionRequest,
    ) -> Result<SemanticsActionInvocation, SemanticsActionError> {
        let root = self
            .tree
            .root()
            .ok_or(SemanticsActionError::SemanticsUnavailable)?;

        let (target_id, node) = self.locate(root, request.node_id)?;
        let render_object = node
            .source_render_id()
            .or_else(|| node.hosted_region().map(|(host, _)| host));
        let not_found = SemanticsActionError::NodeNotFound {
            node_id: request.node_id,
        };
        // A node the adapter does not hold offered it nothing.
        let delivered_node = self.delivered(request.node_id).ok_or(not_found)?;
        let requested = request.action();
        let unsupported = SemanticsActionError::UnsupportedAction {
            node_id: request.node_id,
            action: requested,
        };
        if !delivered_node.offers(requested) {
            return Err(unsupported);
        }
        let config = node.config();
        // The node as publication shows it: a state its role does not support
        // was not offered, so no request is resolved through it.
        let published = crate::applicability::retain_applicable(config.attributes());
        // A disabled control, or a control inside a disabled ancestor, takes
        // no user action, whoever asks: the agent surface refuses it the same
        // way. Focus, blur and reveal move the cursor or the viewport and stay
        // available, and a tooltip only says what the control is.
        if self.is_node_or_ancestor_disabled(target_id)
            && !matches!(
                requested,
                SemanticsAction::Focus
                    | SemanticsAction::Blur
                    | SemanticsAction::ScrollIntoView
                    | SemanticsAction::ShowTooltip
                    | SemanticsAction::HideTooltip
            )
        {
            return Err(SemanticsActionError::Disabled {
                node_id: request.node_id,
            });
        }
        let actions = config.effective_actions_as_bits();
        // A hidden node is not revealed, whichever handler would serve it.
        if requested == SemanticsAction::ScrollIntoView
            && (config.is_hidden() || delivered_node.is_hidden())
        {
            return Err(unsupported);
        }
        if requested == SemanticsAction::ScrollIntoView
            && actions & requested.value() != 0
            && config.action_handler(requested).is_none()
        {
            let mut path = Vec::new();
            let mut steps = Vec::new();
            let mut current = Some(target_id);
            let mut target_rect = self
                .tree
                .window_reveal_rect(target_id)
                .unwrap_or(Rect::ZERO);
            let mut target_render_object = render_object;
            let mut ancestors = FxHashSet::default();
            while let Some(id) = current {
                if !ancestors.insert(id) {
                    break;
                }
                let Some(ancestor) = self.tree.get(id) else {
                    break;
                };
                let Some(member) = self.tree.membership(id) else {
                    break;
                };
                path.push(member);
                if id != target_id
                    && ancestor.config().effective_actions_as_bits()
                        & SemanticsAction::ScrollIntoView.value()
                        != 0
                    && let Some(handler) = ancestor
                        .config()
                        .action_handler(SemanticsAction::ScrollIntoView)
                {
                    let viewport_rect = self.tree.window_reveal_rect(id).unwrap_or(Rect::ZERO);
                    steps.push((
                        handler.clone(),
                        Reveal {
                            target_rect,
                            viewport_rect,
                            scroll_position: ancestor.config().scroll_position(),
                            target_render_object,
                        },
                    ));
                    target_rect = viewport_rect;
                    target_render_object = ancestor
                        .source_render_id()
                        .or_else(|| ancestor.hosted_region().map(|(host, _)| host));
                }
                if id == root {
                    if !steps.is_empty() {
                        return Ok(SemanticsActionInvocation {
                            node_id: request.node_id,
                            action: requested,
                            render_object,
                            delivery: Some(ActionDelivery::Reveal { path, steps }),
                        });
                    }
                    break;
                }
                current = ancestor.parent();
            }
            return Err(unsupported);
        }
        // Expand and collapse are transitions, offered only from the state
        // that allows them; a request for the state the node already
        // publishes (or from a node without one) reaches no handler. The
        // delivered node offered only the transition its own state allowed,
        // so both states must allow this one.
        if matches!(
            requested,
            SemanticsAction::Expand | SemanticsAction::Collapse
        ) && crate::action::disclosure_transition(published.states.expanded) != Some(requested)
        {
            return Err(unsupported);
        }
        let mut call = request.call;
        // A click-only expandable node receives the transition its current
        // state allows through its click handler.
        if crate::action::tap_disclosure_transition(actions, published.states.expanded)
            == Some(requested)
        {
            call = ActionCall::click();
        }
        // A string written to a range with no text handler is offered to its
        // numeric handler as a number. The delivered node decided which
        // handler the platform's text write was meant for, so a text whose
        // routing changed since is refused rather than sent to the other one.
        if let ActionCall::SetValue(_) = &call
            && delivered_node
                .reads_text_as_number()
                .is_some_and(|delivered| delivered != reads_text_as_number(config))
        {
            return Err(unsupported);
        }
        if let ActionCall::SetValue(text) = &call
            && reads_text_as_number(config)
            && let Ok(value) = text.trim().parse::<f64>()
            && value.is_finite()
        {
            call = ActionCall::SetNumericValue(value);
        }
        let routed = call.action();
        let handler = if let ActionCall::CustomAction { id, .. } = &mut call {
            // An id is a place in the node's list, so a request from an older
            // publication runs only while that place still holds the action
            // the platform was shown.
            let Some(declared) = config.custom_action(*id) else {
                return Err(unsupported);
            };
            if !delivered_node.custom_action_is(*id, &declared) {
                return Err(unsupported);
            }
            // The handler hears the id its own configuration gave the action,
            // not the one a merge published it under.
            *id = declared.own_id;
            declared.handler.clone()
        } else {
            let Some(handler) = (actions & routed.value() != 0)
                .then(|| config.action_handler(routed))
                .flatten()
                .cloned()
            else {
                return Err(unsupported);
            };
            handler
        };

        // The value must lie in the range the platform was shown as well as
        // the one the handler now serves.
        if let ActionCall::SetNumericValue(value) = call
            && !(published
                .numeric_range
                .as_ref()
                .is_some_and(|range| range.contains(value))
                && delivered_node.range_admits(value))
        {
            return Err(SemanticsActionError::InvalidNumericValue {
                node_id: request.node_id,
            });
        }

        Ok(SemanticsActionInvocation {
            node_id: request.node_id,
            action: routed,
            render_object,
            delivery: Some(ActionDelivery::Direct { call, handler }),
        })
    }

    // ========== Root Management ==========

    /// Get the root SemanticsNode ID.
    #[inline]
    pub fn root(&self) -> Option<SemanticsId> {
        self.tree.root()
    }

    /// Set the root SemanticsNode ID.
    #[inline]
    pub fn set_root(&mut self, root: Option<SemanticsId>) {
        self.tree.set_root(root);
    }

    // ========== Node Management ==========

    /// Inserts a SemanticsNode into the tree.
    pub fn insert(&mut self, node: SemanticsNode) -> SemanticsId {
        self.tree.insert(node)
    }

    /// Returns a reference to a SemanticsNode.
    #[inline]
    pub fn get(&self, id: SemanticsId) -> Option<&SemanticsNode> {
        self.tree.get(id)
    }

    /// Returns a mutable reference to a SemanticsNode.
    #[inline]
    pub fn get_mut(&mut self, id: SemanticsId) -> Option<&mut SemanticsNode> {
        self.tree.get_mut(id)
    }

    /// Removes a SemanticsNode from the tree (cascades to all descendants).
    ///
    /// Delegates to [`SemanticsTree::remove`](crate::tree::SemanticsTree::remove).
    /// For non-cascading removal,
    /// reach into [`SemanticsTree::remove_shallow`](crate::tree::SemanticsTree::remove_shallow) via
    /// [`Self::tree`] / [`Self::tree_mut`].
    pub fn remove(&mut self, id: SemanticsId) -> Option<SemanticsNode> {
        self.tree.remove(id)
    }

    /// Clears all nodes from the tree.
    pub fn clear(&mut self) {
        self.tree.clear();
    }

    /// Disposes of the SemanticsOwner.
    ///
    /// This clears all nodes, removes the callback, and disables semantics.
    /// Nothing found in the old tree is reported after it, so a caller takes the diagnostics
    /// first ([`Self::take_diagnostics`]).
    ///
    /// # Effects
    ///
    /// - Clears the semantics tree
    /// - Removes all listeners
    /// - Releases resources
    pub fn dispose(&mut self) {
        self.tree.clear();
        self.callback = None;
        self.enabled = false;
        if let Some(announcements) = &self.announcements {
            announcements.set_listening(false);
        }
        self.published_state = None;
        self.agent_tree.replace();
        self.full_publish_pending = false;
        self.focus_claimants.clear();
        self.tree_finding = None;
        self.diagnostics.clear();
        #[cfg(debug_assertions)]
        self.reported_clashes.clear();
    }

    // ========== Tree Operations ==========

    /// Adds a child to a parent SemanticsNode.
    pub fn add_child(&mut self, parent_id: SemanticsId, child_id: SemanticsId) {
        self.tree.add_child(parent_id, child_id);
    }

    /// Removes a child from a parent SemanticsNode.
    pub fn remove_child(&mut self, parent_id: SemanticsId, child_id: SemanticsId) {
        self.tree.remove_child(parent_id, child_id);
    }

    // ========== Dirty Tracking ==========

    /// Returns true if the next [`Self::flush`] would have work to do —
    /// dirty nodes, or a scheduled full publish
    /// ([`Self::schedule_full_publish`]) that is pending on an otherwise
    /// clean tree. This predicate mirrors `flush`'s own gate exactly: a
    /// frame loop consulting a narrower one would never deliver the
    /// reconnect update.
    pub fn needs_flush(&self) -> bool {
        self.enabled
            && (self.tree.has_dirty_nodes()
                || self.full_publish_pending
                || self.has_pending_announcements())
    }

    /// Whether the tree is what the last publication delivered: nothing in it waits for the next
    /// flush. A message that waits to be announced is no part of the tree an agent reads.
    pub(crate) fn is_delivered(&self) -> bool {
        self.enabled
            && !self.tree.has_dirty_nodes()
            && !self.full_publish_pending
            && self
                .published_state
                .as_ref()
                .is_some_and(|delivered| self.current_root_id() == Some(delivered.root))
    }

    /// The trees kept for agents' reads.
    pub(crate) const fn agent_trees(&self) -> &crate::agent::KeptTree {
        &self.agent_tree
    }

    /// Drops the tree kept for agents' reads; the next read builds one.
    ///
    /// The UI runtime calls it when a lease on the window ends: a window that publishes nothing
    /// more would hold the copy for a reader that left.
    pub fn release_agent_tree(&self) {
        self.agent_tree.release();
    }

    /// Whether a tree is kept for agents' reads: the oracle for when the copy goes.
    #[cfg(any(test, feature = "testing"))]
    pub fn keeps_agent_tree(&self) -> bool {
        self.agent_tree.is_kept()
    }

    /// The state the tree is in, delivered or not. Two equal stamps read the same tree, with the
    /// same regions in a pointer's reach: every step of a flush that settles either borrows the
    /// tree to do it.
    pub(crate) fn tree_stamp(&self) -> Stamp {
        self.tree.stamp()
    }

    // ========== Announcements ==========

    /// Installs the presentation's announcement queue: its two nodes publish
    /// as the last children of the root from the next flush, which is a full
    /// one so the adapter receives them.
    pub fn set_announcements(&mut self, announcements: crate::Announcements) {
        announcements.set_listening(self.enabled);
        self.announcements = Some(announcements);
        self.full_publish_pending = true;
    }

    /// Whether an accepted announcement waits for a flush that can deliver
    /// it: the owner is enabled and has a root to publish under. A frame
    /// scheduler reads it to produce the frame an idle presentation needs.
    #[must_use]
    pub fn has_undelivered_announcements(&self) -> bool {
        self.enabled && self.tree.root().is_some() && self.has_pending_announcements()
    }

    /// The assistive-focus handlers of `node` and every node above it, each
    /// once, nearest first: the subtrees a cursor on `node` is in. Empty for
    /// a node the tree does not hold.
    pub(crate) fn assistive_focus_chain(
        &self,
        node: AccessibilityNodeId,
    ) -> Vec<crate::AssistiveFocusHandler> {
        let Some(root) = self.tree.root() else {
            return Vec::new();
        };
        let Ok((start, _)) = self.locate(root, node) else {
            return Vec::new();
        };
        let mut chain: Vec<crate::AssistiveFocusHandler> = Vec::new();
        let mut visited = FxHashSet::default();
        let mut current = Some(start);
        while let Some(id) = current {
            if !visited.insert(id) {
                break;
            }
            let Some(node) = self.tree.get(id) else {
                break;
            };
            for handler in node.config().assistive_focus_handlers() {
                if !chain.iter().any(|held| Rc::ptr_eq(held, handler)) {
                    chain.push(Rc::clone(handler));
                }
            }
            current = node.parent();
        }
        chain
    }

    /// The announcer nodes' identities, when an announcement queue is
    /// installed: published for assistive technology, which speaks their
    /// value changes, and not part of the interface an agent reads.
    pub(crate) fn announcer_node_ids(&self) -> Option<[AccessibilityNodeId; 2]> {
        self.announcements.as_ref().map(|announcements| {
            [crate::Urgency::Polite, crate::Urgency::Assertive]
                .map(|urgency| announcements.node_id(urgency))
        })
    }
    fn has_pending_announcements(&self) -> bool {
        self.announcements
            .as_ref()
            .is_some_and(crate::Announcements::has_pending)
    }

    /// The announcer nodes for `prepared`, polite then assertive: static text
    /// whose value is the message, live at its urgency, with no area, named
    /// by [`Urgency::announcer_identifier`](crate::Urgency::announcer_identifier).
    fn announcer_nodes(
        announcements: &crate::Announcements,
        prepared: &crate::announce::PreparedAnnouncements,
    ) -> [(accesskit::NodeId, accesskit::Node); 2] {
        let node = |urgency: crate::Urgency, value: &str| {
            let mut node = accesskit::Node::new(accesskit::Role::Label);
            node.set_live(match urgency {
                crate::Urgency::Assertive => accesskit::Live::Assertive,
                crate::Urgency::Polite => accesskit::Live::Polite,
            });
            node.set_live_atomic();
            node.set_value(value);
            node.set_bounds(accesskit::Rect::ZERO);
            node.set_author_id(urgency.announcer_identifier());
            (
                accesskit::NodeId(announcements.node_id(urgency).as_u64()),
                node,
            )
        };
        [
            node(crate::Urgency::Polite, &prepared.polite),
            node(crate::Urgency::Assertive, &prepared.assertive),
        ]
    }

    /// Appends the announcer nodes to `root`'s children.
    fn adopt_announcers(announcements: &crate::Announcements, root: &mut accesskit::Node) {
        for urgency in [crate::Urgency::Polite, crate::Urgency::Assertive] {
            root.push_child(accesskit::NodeId(announcements.node_id(urgency).as_u64()));
        }
    }

    /// Whether `target_id` or any ancestor up to the tree root is disabled in
    /// the published applicability attributes or delivered state. Bounded by
    /// `self.tree.len()` so malformed cyclic hand-built trees terminate with
    /// zero heap allocation.
    pub(crate) fn is_node_or_ancestor_disabled(&self, target_id: SemanticsId) -> bool {
        let root = self.tree.root();
        let max_steps = self.tree.len();
        let mut cursor = Some(target_id);
        for _ in 0..max_steps {
            let Some(current_id) = cursor else {
                break;
            };
            let Some(current) = self.tree.get(current_id) else {
                break;
            };
            let published = crate::applicability::retain_applicable(current.config().attributes());
            let delivered_disabled = current
                .accessibility_id()
                .and_then(|aid| self.delivered(aid))
                .is_some_and(DeliveredNode::is_disabled);
            if published.states.enabled == Some(false) || delivered_disabled {
                return true;
            }
            if Some(current_id) == root {
                break;
            }
            cursor = current.parent();
        }
        false
    }

    pub(crate) fn is_element_or_ancestor_disabled(&self, raw_id: u64) -> bool {
        AccessibilityNodeId::from_u64(raw_id)
            .and_then(|aid| self.tree.find_by_accessibility_id(aid))
            .is_some_and(|sid| self.is_node_or_ancestor_disabled(sid))
    }

    /// Marks a specific node as dirty.
    pub fn mark_dirty(&mut self, id: SemanticsId) {
        self.tree.mark_dirty(id);
    }

    // ========== Flush to Platform ==========

    /// Publishes what changed — and only what changed — to the platform.
    ///
    /// The observable contract: an idle frame publishes nothing and returns in
    /// O(1); only nodes whose content actually changed serialize into the
    /// update. The *mechanism* is a diff: an assembly pass forms anew every
    /// node it describes and keeps the rest
    /// (flui-semantics ARCHITECTURE.md, semantics assembly), and a node formed
    /// anew is dirty though it came out the same, so the dirty bit alone cannot
    /// say what changed. The diff therefore compares each dirty node's
    /// translation, keyed by its stable [`AccessibilityNodeId`], against a
    /// private mirror of the last delivered update — payload equality is
    /// authoritative, dirty bits only bound how much is re-examined.
    ///
    /// Three shapes come out of one call:
    ///
    /// - **Clean tree** — O(1) early return, no translation, no callback.
    /// - **First publish / [`Self::schedule_full_publish`] pending / root
    ///   identity changed** — a self-contained full update carrying
    ///   [`accesskit::TreeUpdate::tree`] metadata. `tree: Some` is this
    ///   owner's promise that the update stands alone (the Linux bridge
    ///   retains exactly these to answer a late-activating screen reader).
    /// - **Otherwise** — an incremental update: changed nodes only,
    ///   `tree: None`. Structure changes ride along for free because a
    ///   node's children list is part of its payload — the parent whose
    ///   children changed is itself a changed node, which is also how an
    ///   adapter learns a removed child is gone. If nothing survives the
    ///   diff and focus is unchanged, no update is delivered at all.
    ///
    /// An unrooted tree publishes nothing and stays dirty, so the first
    /// rooted flush retries (unchanged from the pre-diff behavior; see the
    /// comment inside the private full-publish path).
    ///
    /// Returns how many nodes the delivered update carried — the whole tree
    /// for a full publish, the changed nodes for an incremental one, and 0
    /// when nothing was delivered. The pipeline's phase counters sum it.
    pub fn flush(&mut self) -> usize {
        if !self.needs_flush() {
            // An emptied tree has nothing to publish and nothing wrong with it:
            // the same defect in the next one is another.
            if self.tree.root().is_none() {
                self.tree_finding = None;
            }
            return 0;
        }
        // While two live nodes share an identity, a diff could carry the
        // unattached one's payload under the published id. The full path
        // publishes the rooted nodes and refuses only when two of those
        // alias; refused, the tree stays dirty and the first flush after the
        // defect clears delivers it.
        let needs_full = self.tree.has_aliased_identities()
            || self.full_publish_pending
            || match (&self.published_state, self.current_root_id()) {
                // A changed root identity is a different tree to the
                // adapter; a diff cannot express that transition, so it
                // escalates to a self-contained full update.
                (Some(state), Some(root)) => state.root != root,
                // Nothing published yet — or no addressable root (both
                // paths publish nothing and stay dirty; route through the
                // full path for one exit).
                _ => true,
            };

        self.settle_reach();
        let routes = self.pending_routes(needs_full);
        // Without a sink the change is spoken in the update that shows it,
        // by that update alone: a failed attempt leaves nothing queued, and
        // the retry speaks the change the tree then shows.
        let spoken = routes
            .as_ref()
            .filter(|_| self.route_change_sink.is_none())
            .and_then(|routes| routes.change.as_ref())
            .and_then(crate::platform::RouteChange::name)
            .map(str::to_owned);
        let delivered = if needs_full {
            self.publish_full(spoken.as_deref())
        } else {
            self.publish_incremental(spoken.as_deref())
        };
        // Delivered, or unchanged and so already held: a panic above, or a
        // tree the full path refused, leaves the routes and the reach of each
        // node as last told, so the retry raises the change.
        if delivered.is_some() {
            self.commit_reach();
        }
        if delivered.is_some()
            && let Some(routes) = routes
        {
            self.routes.commit(routes.next);
            if let (Some(change), Some(sink)) = (routes.change, self.route_change_sink.clone()) {
                // The sink is the adapter's: its panic, which the panic hook
                // has reported, is contained and its payload discarded before
                // anything else runs, and nothing is announced in its place,
                // which would speak twice.
                FirstPanic::new().contain(|| sink(change));
            }
        }
        delivered.unwrap_or(0)
    }

    /// Finds which nodes past a clipping edge the publication that follows has to
    /// tell of, and marks them dirty (ADR-0483 §7).
    fn settle_reach(&mut self) {
        let published_state = self.published_state.as_ref();
        self.reach.settle(
            &mut self.tree,
            |id| published_state?.nodes.get(&accesskit::NodeId(id.as_u64())),
            published_state.map(|state| state.focus),
        );
    }

    /// Records what the delivered publication told of them.
    fn commit_reach(&mut self) {
        let published_state = self.published_state.as_ref();
        self.reach
            .commit(|id| published_state.is_some_and(|state| state.holds(id)));
    }

    /// Forgets what was told of the nodes a whole publication left out.
    fn retain_reach(&mut self) {
        let published_state = self.published_state.as_ref();
        self.reach
            .retain(|id| published_state.is_some_and(|state| state.holds(id)));
    }

    /// The routes the flush in progress shows (ADR-0204 §5), with the change
    /// from the last delivered update.
    fn pending_routes(&mut self, needs_full: bool) -> Option<crate::route_change::PendingRoutes> {
        if needs_full {
            self.routes.rescan(&self.tree);
        } else {
            for sid in self
                .tree
                .dirty_ids()
                .collect::<SmallVec<[SemanticsId; 16]>>()
            {
                if let Some(node) = self.tree.get(sid).filter(|node| node.is_dirty()) {
                    self.routes.observe(sid, node);
                }
            }
        }
        self.routes.pending(&self.tree)
    }

    /// Installs the sink told each route change (ADR-0204 §5), for an adapter
    /// that conveys route changes natively; `None` makes the owner announce
    /// each named route instead.
    pub fn set_route_change_sink(&mut self, sink: Option<crate::platform::RouteChangeSink>) {
        self.route_change_sink = sink;
    }

    /// The stable identity the current root would publish under.
    fn current_root_id(&self) -> Option<accesskit::NodeId> {
        self.tree
            .root()
            .and_then(|root| self.tree.get(root))
            .and_then(SemanticsNode::accessibility_id)
            .map(|id| accesskit::NodeId(id.as_u64()))
    }

    /// The whole rooted tree as one update, the announcer nodes included, and
    /// the announcements it would deliver, `transient` among them (see
    /// `Announcements::prepare`).
    ///
    /// # Errors
    ///
    /// The tree has no root, or a defect no update can express: a publication
    /// notes that ([`Self::note_refusal`]), a read answers it.
    fn full_update(
        &self,
        focus: Option<SemanticsId>,
        transient: Option<&str>,
    ) -> Result<(Translation, Option<crate::announce::PreparedAnnouncements>), Untranslatable> {
        let mut translation = crate::accesskit_translation::translate_tree(
            &self.tree,
            focus,
            self.device_pixel_ratio,
            |node| self.reach.view(&self.tree, node),
        )?;
        let update = &mut translation.update;
        let prepared = self.announcements.as_ref().map(|announcements| {
            let prepared = announcements.prepare(transient);
            let root = update
                .tree
                .as_ref()
                .expect("BUG: a full update names its root")
                .root;
            if let Some((_, node)) = update.nodes.iter_mut().find(|(id, _)| *id == root) {
                Self::adopt_announcers(announcements, node);
            }
            update
                .nodes
                .extend(Self::announcer_nodes(announcements, &prepared));
            prepared
        });
        Ok((translation, prepared))
    }

    /// Removes from the queue what a delivered update carried, journaling it
    /// under `revision`, the revision that update makes current.
    fn commit_announcements(
        &self,
        delivered: Option<&crate::announce::PreparedAnnouncements>,
        revision: TreeRevision,
    ) {
        if let (Some(announcements), Some(delivered)) = (&self.announcements, delivered) {
            announcements.commit(delivered, revision);
        }
    }

    /// The announcements this presentation delivered after `params.since`,
    /// for an agent: assistive technology hears them as announcer node
    /// values, which an agent's reads leave out. Empty when no announcement
    /// queue is installed.
    #[must_use]
    pub fn announcement_journal(
        &self,
        params: &flui_protocol::events::AnnouncementsParams,
    ) -> flui_protocol::events::AnnouncementJournal {
        self.announcements
            .as_ref()
            .map_or_default(|announcements| announcements.journal(params.since, params.max_entries))
    }

    /// The revision the publication in progress makes current.
    fn next_revision(&self) -> TreeRevision {
        self.revision.next()
    }

    /// Publishes the complete rooted tree and resets the mirror to it.
    /// Returns the number of nodes delivered, or `None` when there is no root
    /// yet or the rooted shape is refused, which leaves the tree dirty.
    fn publish_full(&mut self, transient: Option<&str>) -> Option<usize> {
        // Translate before touching the callback so the borrow of `self.tree`
        // ends first.
        let (
            Translation {
                update,
                focus_is_ambiguous,
            },
            announced,
        ) = match self.full_update(None, transient) {
            Ok(translated) => translated,
            // No root yet, or a tree with a defect: there is no update an adapter
            // could apply. Leave the tree dirty (and any full publish pending)
            // so the next flush retries once assembly has rooted or mended it,
            // rather than silently swallowing the first real update.
            //
            // A tree that *loses* its root after publishing takes this path
            // too, and nothing withdraws the tree already sent: the adapter
            // keeps presenting it. Withdrawal is the adapter's deactivation
            // signal rather than an empty update — `TreeUpdate` has no
            // representation for "no tree" — so it is defined with the
            // adapter lifecycle rather than invented here without one. See
            // the teardown item in the Linux bridge issue.
            Err(refusal) => {
                self.note_refusal(refusal);
                return None;
            }
        };

        // Cloned out of `self.callback`, so the call holds no borrow of the
        // owner.
        let callback = self.callback.as_ref().map(Rc::clone);
        if let Some(callback) = callback {
            callback(&update);
        }
        // Delivered: a panic above leaves the messages queued for the retry.
        self.commit_announcements(announced.as_ref(), self.next_revision());

        let published = update.nodes.len();
        self.revision = self.next_revision();
        let mut mirror = PublishedState::mirror_of(update);
        mirror.record_tree(&self.tree);
        self.published_state = Some(mirror);
        self.agent_tree.replace();
        self.retain_reach();
        self.full_publish_pending = false;
        self.focus_claimants = Self::scan_focus_claimants(&self.tree);
        self.relations = RelationIndex::scan(&self.tree);
        // The mirror was rebuilt wholesale; pending removal notices predate
        // it and would only prune entries the rebuild already resolved.
        let _ = self.tree.take_removed_accessibility_ids();
        #[cfg(any(test, feature = "testing"))]
        {
            self.examined_last_flush = self.tree.len();
        }
        // Diagnostics follow node changes, not publication: a reconnect
        // republishes every node, and a clean one was reported when it changed.
        let findings: Vec<SemanticsDiagnostic> = self
            .tree
            .rooted_nodes()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|sid| self.tree.get(sid))
            .filter(|node| node.is_dirty())
            .flat_map(findings_of)
            .collect();
        self.queue_diagnostics(findings);
        self.note_tree_finding(focus_is_ambiguous.then_some(SemanticsDiagnostic::AmbiguousFocus));
        #[cfg(debug_assertions)]
        self.check_identifier_clashes();
        self.tree.mark_all_clean();
        Some(published)
    }

    /// Queues each identifier clash in the delivered tree, as assistive
    /// technology filters it, that the last check did not find: a clash is
    /// reported once for as long as it lasts, and again if it comes back.
    ///
    /// Debug builds only, after a publication that reshaped the tree or changed
    /// an identifier, since the check reads the whole
    /// tree. A clash that only a change of clipping brings into or out of view
    /// is found by the next such publication; an agent read
    /// ([`Self::read_wire`]) always reports the tree it reads.
    ///
    /// Siblings can only clash on an identifier two nodes carry, so a tree
    /// whose identifiers are all distinct is cleared without building the
    /// consumer's tree. That tree keys its maps with a per-map random seed,
    /// so how often they grow varies from run to run: a frame that built it
    /// would ask the heap for a different amount on each run.
    #[cfg(debug_assertions)]
    fn check_identifier_clashes(&mut self) {
        let Some(state) = self.published_state.as_ref() else {
            return;
        };
        let identified = state
            .nodes
            .values()
            .filter(|node| node.author_id().is_some());
        if identified.take(2).count() < 2 {
            self.reported_clashes.clear();
            return;
        }
        let mut identifiers: Vec<&str> = state
            .nodes
            .values()
            .filter_map(accesskit::Node::author_id)
            .collect();
        identifiers.sort_unstable();
        if !identifiers.windows(2).any(|pair| pair[0] == pair[1]) {
            self.reported_clashes.clear();
            return;
        }
        let update = crate::TreeUpdate {
            nodes: state
                .nodes
                .iter()
                .map(|(id, node)| (*id, node.clone()))
                .collect(),
            tree: Some(accesskit::TreeInfo::new(state.root)),
            tree_id: accesskit::TreeId::ROOT,
            focus: state.focus,
        };
        // The delivered tree passed the full publish's shape checks; a
        // consumer panic here is a defect the adapter meets first, and the
        // update is skipped.
        let Some(tree) = FirstPanic::new().contain(|| accesskit_consumer::Tree::new(update, true))
        else {
            return;
        };
        let clashes = crate::agent::identifier_clashes(tree.state());
        let new: Vec<SemanticsDiagnostic> = clashes
            .iter()
            .filter(|clash| !self.reported_clashes.contains(clash))
            .cloned()
            .map(SemanticsDiagnostic::DuplicateIdentifier)
            .collect();
        self.reported_clashes = clashes;
        self.queue_diagnostics(new);
    }

    /// Every node currently claiming the focused flag — publishable or not,
    /// because ambiguity counts all claimants — the full-scan seed for the
    /// incrementally-maintained [`Self::focus_claimants`] set.
    fn scan_focus_claimants(tree: &SemanticsTree) -> FxHashSet<SemanticsId> {
        tree.iter()
            .filter(|(_, node)| node.config().is_focused())
            .map(|(sid, _)| sid)
            .collect()
    }

    /// Diffs dirty nodes against the mirror and publishes only the changes.
    ///
    /// Cost is O(dirty + removed), not O(arena): the tree's maintained
    /// dirty set bounds what is re-translated, its removal log and the lists
    /// that changed bound the mirror prune, and focus comes from the
    /// incrementally-maintained claimant set. Each dirty node also walks to the
    /// root, to tell whether the adapter is to have it. What came into reach was
    /// found before ([`crate::reach::ReachTable::settle`]), at the cost of the
    /// children of each dirty node and of each clipping node a dirty one moved in.
    ///
    /// Returns the number of changed nodes delivered (`Some(0)` when the diff
    /// is empty and focus is unchanged, so nothing is delivered), or `None`
    /// when the update cannot say the tree's new shape itself and the full
    /// publish it escalates to is refused.
    fn publish_incremental(&mut self, transient: Option<&str>) -> Option<usize> {
        let state = self
            .published_state
            .as_mut()
            .expect("BUG: incremental publish requires a prior published state");

        // Mirror entries whose nodes left the arena, from the tree's removal
        // log. The diff treats them as absent: otherwise a node that is
        // removed and later returns with identical content would diff as
        // "unchanged" against a mirror the adapter no longer agrees with — the
        // adapter drops it when its parent is republished without it — and
        // never be re-sent. They leave the mirror only once an update is
        // delivered: until then the adapter still holds them, and action
        // resolution reads the mirror as what it holds. The liveness re-check
        // protects a node that returned: its removal notice is stale, not its
        // entry.
        // Taken before `held` borrows the mirror, and returned on every path
        // that keeps this mirror; the full publish builds a new one.
        let PublishScratch {
            mut changed,
            offers: mut offer_updates,
            texts: mut text_updates,
        } = std::mem::take(&mut state.scratch);
        debug_assert!(
            changed.is_empty() && offer_updates.is_empty() && text_updates.is_empty(),
            "BUG: a flush left its publish lists filled"
        );

        let pruned: FxHashSet<accesskit::NodeId> = self
            .tree
            .removed_accessibility_ids()
            .iter()
            .copied()
            .filter(|&raw| !self.tree.is_accessibility_id_live(raw))
            .map(accesskit::NodeId)
            .collect();
        // Constant-time membership: every diffed node, anchor target,
        // relation source and focus claimant is looked up here.
        let held = |id: &accesskit::NodeId| {
            if pruned.contains(id) {
                None
            } else {
                state.nodes.get(id)
            }
        };

        #[cfg(any(test, feature = "testing"))]
        let mut examined = 0_usize;

        let dirty: SmallVec<[SemanticsId; 16]> = self.tree.dirty_ids().collect();
        // Relations resolve against what the dirty nodes now declare, so the
        // index is brought up to date before anything is translated.
        for &sid in &dirty {
            if let Some(node) = self.tree.get(sid).filter(|node| node.is_dirty()) {
                self.relations.observe(sid, node);
            }
        }
        self.relations.retain_live(&self.tree);
        let mut anchors = if self.relations.anchored.is_empty() {
            crate::accesskit_translation::AnchorIndex::default()
        } else {
            self.relations.anchor_index(&self.tree)
        };
        // The root reaches a node an edge of the tree's own leads to. What it does
        // not reach is not published: no list would name it, and the adapter drops
        // it with the list that did. Where edges were made by hand, the full
        // publish finds the shape.
        let checked_edges = !self.tree.has_unchecked_edges();
        let is_rooted =
            |sid: SemanticsId| !checked_edges || Self::is_rooted_in_tree(&self.tree, sid);
        // A relation names only nodes the adapter holds once it has this update.
        for targets in anchors.values_mut() {
            targets.retain(|target| {
                if checked_edges {
                    AccessibilityNodeId::from_u64(target.id.0)
                        .and_then(|id| self.tree.find_by_accessibility_id(id))
                        .is_some_and(is_rooted)
                } else {
                    held(&target.id).is_some()
                }
            });
        }
        // Resolving relations reads every anchored node: counted, so the
        // oracle reports this pass's real cost.
        #[cfg(any(test, feature = "testing"))]
        {
            examined += self.relations.anchored.len();
        }

        // `changed` collects what differs from the mirror; `offer_updates`
        // what each examined node now offers beyond its payload, recorded once
        // the update carrying it is delivered (or found unchanged).
        let mut findings: Vec<SemanticsDiagnostic> = Vec::new();
        for sid in dirty {
            // The set is a conservative superset: skip members that died
            // since marking or whose bit a caller cleaned through a borrow.
            let Some(node) = self.tree.get(sid) else {
                continue;
            };
            if !node.is_dirty() {
                continue;
            }
            #[cfg(any(test, feature = "testing"))]
            {
                examined += 1;
            }

            // Focus bookkeeping counts every claimant, publishable or not
            // — ambiguity must match the full path, which counts them all.
            if node.config().is_focused() {
                self.focus_claimants.insert(sid);
            } else {
                self.focus_claimants.remove(&sid);
            }

            let Some(identity) = node.accessibility_id() else {
                // Unaddressable: never published, nothing to diff. Same
                // skip rule as `tree_to_update`.
                continue;
            };
            let id = accesskit::NodeId(identity.as_u64());
            if !is_rooted(sid) {
                continue;
            }
            offer_updates.push((id, OfferRecord::of(node)));
            let Some(data) = self.reach.view(&self.tree, node) else {
                continue;
            };
            findings.extend(findings_of(node));
            let mut translated = crate::accesskit_translation::to_published_node(
                &data,
                id == state.root,
                self.device_pixel_ratio,
                &anchors,
            );
            if id == state.root
                && let Some(announcements) = &self.announcements
            {
                Self::adopt_announcers(announcements, &mut translated);
            }
            if held(&id) != Some(&translated) {
                changed.push((id, translated));
            }
            // A field's runs change with its text or layout, which dirties it.
            let text = crate::accesskit_translation::published_text(data.attrs);
            let before = state.texts.get(&id).filter(|_| held(&id).is_some());
            for (run, translated) in
                crate::accesskit_translation::text_run_nodes(data.attrs, before.map(|text| &**text))
            {
                if held(&run) != Some(&translated) {
                    changed.push((run, translated));
                }
            }
            if text.is_some() || state.texts.contains_key(&id) {
                text_updates.push((id, text.cloned()));
            }
        }

        // A relation's target can change identity while its source stays
        // clean, so every clean source is re-translated and diffed too.
        for &sid in &self.relations.sources {
            let Some(node) = self.tree.get(sid).filter(|node| !node.is_dirty()) else {
                continue;
            };
            #[cfg(any(test, feature = "testing"))]
            {
                examined += 1;
            }
            let Some(data) = self.reach.view(&self.tree, node) else {
                continue;
            };
            let id = accesskit::NodeId(data.id.as_u64());
            // A source the last publication did not carry (an unattached node)
            // is not in the tree the adapter holds; re-translating it would
            // publish a node no parent lists.
            if held(&id).is_none() || !is_rooted(sid) {
                continue;
            }
            let mut translated = crate::accesskit_translation::to_published_node(
                &data,
                id == state.root,
                self.device_pixel_ratio,
                &anchors,
            );
            if id == state.root
                && let Some(announcements) = &self.announcements
            {
                Self::adopt_announcers(announcements, &mut translated);
            }
            if held(&id) != Some(&translated) {
                changed.push((id, translated));
            }
        }

        // An announcement changes only its node's value.
        let announced = self.announcements.as_ref().map(|announcements| {
            let prepared = announcements.prepare(transient);
            for (id, node) in Self::announcer_nodes(announcements, &prepared) {
                if held(&id) != Some(&node) {
                    changed.push((id, node));
                }
            }
            prepared
        });

        #[cfg(any(test, feature = "testing"))]
        {
            self.examined_last_flush = examined;
        }

        // A node the adapter does not hold yet, or one whose children changed,
        // reshapes the tree. The update says so itself while the shape is known
        // to be a tree of addressable nodes: every edge was made by the tree's own
        // operations, and each child a changed node lists is held or comes with
        // it. Otherwise the full publish validates the whole rooted shape before
        // anything reaches the adapter.
        let relisted = |id: &accesskit::NodeId, node: &accesskit::Node| {
            held(id).is_none_or(|published| published.children() != node.children())
        };
        let reshaped = changed.iter().any(|(id, node)| relisted(id, node));
        let sent: FxHashSet<accesskit::NodeId> = if reshaped {
            changed.iter().map(|&(id, _)| id).collect()
        } else {
            FxHashSet::default()
        };
        let shape_is_known = || {
            checked_edges
                && self.tree.every_node_is_addressable()
                && changed
                    .iter()
                    .filter(|(id, node)| relisted(id, node))
                    .flat_map(|(_, node)| node.children())
                    .all(|child| sent.contains(child) || held(child).is_some())
        };
        if reshaped && !shape_is_known() {
            changed.clear();
            offer_updates.clear();
            text_updates.clear();
            state.scratch = PublishScratch {
                changed,
                offers: offer_updates,
                texts: text_updates,
            };
            return self.publish_full(transient);
        }
        // Resolution mirrors `translate_tree`'s focus claim and stable-id
        // lookup exactly: dead claimants are dropped (the set is tiny, so
        // the liveness sweep is O(claimants)); one survivor wins if it is
        // publishable and falls back to the root if not; several are noted and
        // fall back to the root.
        let tree = &self.tree;
        self.focus_claimants.retain(|&sid| tree.contains(sid));
        // Only claimants the adapter holds once it has this update count: an
        // unattached node marked focused must not make a published one ambiguous.
        let mut claimants = self
            .focus_claimants
            .iter()
            .copied()
            .filter(|&sid| is_rooted(sid))
            .filter_map(|sid| {
                tree.get(sid)
                    .and_then(SemanticsNode::accessibility_id)
                    .map(|identity| accesskit::NodeId(identity.as_u64()))
                    .filter(|id| held(id).is_some() || sent.contains(id))
            });
        let mut focus_is_ambiguous = false;
        let focus = match (claimants.next(), claimants.next()) {
            (Some(single), None) => single,
            (Some(_), Some(_)) => {
                focus_is_ambiguous = true;
                state.root
            }
            (None, _) => state.root,
        };

        // The adapter drops what no list names once it has the update, with all
        // below that no other list took over: nodes that left the arena, ones that
        // only left the rooted tree, and text runs, which have no node there.
        let mut dropped: FxHashSet<accesskit::NodeId> = pruned.clone();
        if reshaped {
            let listed: FxHashSet<accesskit::NodeId> = changed
                .iter()
                .flat_map(|(_, node)| node.children().iter().copied())
                .collect();
            let mut parents: Vec<accesskit::NodeId> = changed
                .iter()
                .map(|&(id, _)| id)
                .chain(pruned.iter().copied())
                .collect();
            while let Some(parent) = parents.pop() {
                let children = state
                    .nodes
                    .get(&parent)
                    .map_or(&[][..], |node| node.children());
                for &child in children {
                    if !listed.contains(&child) && dropped.insert(child) {
                        parents.push(child);
                    }
                }
            }
        }

        if changed.is_empty() && focus == state.focus {
            // Everything the dirty bits pointed at translated to what the
            // adapter holds, so it hears nothing and the dirt is consumed. A
            // rebuilt handler behind an unchanged action is still that action.
            // The arguments of a click or a command are no part of its AccessKit node:
            // where they are others, an agent alone reads another tree, and the
            // revision tells it so (ADR-0526).
            let _ = self.tree.take_removed_accessibility_ids();
            state.settle_nodes(&dropped, text_updates.drain(..));
            for id in &dropped {
                self.reach.forget(*id);
            }
            let mut takes_other_arguments = false;
            let offered_nothing = OfferRecord::default();
            for (id, record) in offer_updates.drain(..) {
                let before = state.offers.get(&id).unwrap_or(&offered_nothing);
                takes_other_arguments |= !before.takes_as(&record);
                state.update_offers(id, record);
            }
            state.scratch = PublishScratch {
                changed,
                offers: offer_updates,
                texts: text_updates,
            };
            self.agent_tree.settle();
            self.tree.mark_all_clean();
            self.queue_diagnostics(findings);
            self.note_tree_finding(
                focus_is_ambiguous.then_some(SemanticsDiagnostic::AmbiguousFocus),
            );
            if takes_other_arguments {
                self.revision = self.next_revision();
            }
            return Some(0);
        }

        let mut update = crate::TreeUpdate {
            nodes: changed,
            tree: None,
            tree_id: accesskit::TreeId::ROOT,
            focus,
        };

        let callback = self.callback.as_ref().map(Rc::clone);
        if let Some(callback) = callback {
            callback(&update);
        }
        // Delivered: a panic above leaves the messages queued for the retry.
        if let (Some(announcements), Some(announced)) = (&self.announcements, &announced) {
            announcements.commit(announced, self.revision.next());
        }

        #[cfg(debug_assertions)]
        let clashes_may_differ = reshaped
            || update.nodes.iter().any(|(id, node)| {
                state.nodes.get(id).map(accesskit::Node::author_id) != Some(node.author_id())
            });
        // The mirror describes delivery, not the attempted update. A failed
        // callback leaves the dirty nodes available to retry unchanged input.
        // Delivered, the nodes move into the mirror: the adapter read them by
        // reference, so the update has no further use for them.
        self.agent_tree.publish(&update);
        let delivered = update.nodes.len();
        state.update_nodes(update.nodes.drain(..));
        let _ = self.tree.take_removed_accessibility_ids();
        state.settle_nodes(&dropped, text_updates.drain(..));
        for id in &dropped {
            self.reach.forget(*id);
        }
        for (id, record) in offer_updates.drain(..) {
            state.update_offers(id, record);
        }
        state.focus = focus;
        state.scratch = PublishScratch {
            changed: update.nodes,
            offers: offer_updates,
            texts: text_updates,
        };

        self.tree.mark_all_clean();
        self.queue_diagnostics(findings);
        self.note_tree_finding(focus_is_ambiguous.then_some(SemanticsDiagnostic::AmbiguousFocus));
        #[cfg(debug_assertions)]
        if clashes_may_differ {
            self.check_identifier_clashes();
        }
        self.revision = self.next_revision();
        Some(delivered)
    }

    /// How many arena entries the last flush inspected: the scaling oracle for
    /// the O(dirty) publish claim. A full publish inspects every arena entry; an
    /// incremental one the dirty set's live survivors, the anchored nodes and the
    /// relation sources. Both add the children looked at to find those that came
    /// into reach, each once more than its own publication reads it.
    #[cfg(any(test, feature = "testing"))]
    pub fn examined_last_flush(&self) -> usize {
        self.examined_last_flush + self.reach.looked_at()
    }

    /// Notes why the whole tree was not published; a missing root is no
    /// finding, since the first assembly makes one.
    fn note_refusal(&mut self, refusal: Untranslatable) {
        self.note_tree_finding(match refusal {
            Untranslatable::NoRoot => None,
            Untranslatable::Defect(defect) => Some(SemanticsDiagnostic::MalformedTree(defect)),
        });
    }

    /// Queues what a publication found wrong with the tree as a whole, unless
    /// the publication before it found the same: a refused tree is tried again
    /// by every flush, and two focused nodes stay two over changes elsewhere.
    fn note_tree_finding(&mut self, found: Option<SemanticsDiagnostic>) {
        if self.tree_finding != found {
            self.queue_diagnostics(found.clone());
            self.tree_finding = found;
        }
    }

    /// Queues what a publication found, a node's finding once per node and
    /// attribute within it. Nothing is reported here: a flush runs inside the
    /// pipeline's checkout and the frame driver's locks, and a `tracing`
    /// subscriber is user code that may reach either, so the driver takes the
    /// queue ([`Self::take_diagnostics`]) and reports it once they are
    /// released. A finding from an earlier publication that is still queued
    /// is a separate change: it is not merged with a new one.
    fn queue_diagnostics(&mut self, findings: impl IntoIterator<Item = SemanticsDiagnostic>) {
        let queued = self.diagnostics.len();
        for finding in findings {
            if !self
                .diagnostics
                .range(queued..)
                .any(|known| *known == finding)
            {
                self.diagnostics.push_back(finding);
            }
        }
    }

    /// Takes every diagnostic not yet reported: the edits the tree refused, then what its publications
    /// found, each oldest first. The pipeline moves them onto itself after each flush and before this
    /// owner retires, so they outlive it,
    /// and its frame driver reports them ([`report_diagnostic`]) with no
    /// lock held.
    #[must_use]
    pub fn take_diagnostics(&mut self) -> Vec<SemanticsDiagnostic> {
        // Borrowed for change only with something to take: that borrow has an agent's tree rebuilt.
        let refused = if self.tree.has_refused_edits() {
            self.tree.take_refused_edits()
        } else {
            Vec::new()
        };
        let refused = refused.into_iter().map(SemanticsDiagnostic::RefusedEdit);
        refused.chain(self.diagnostics.drain(..)).collect()
    }

    /// Forces the next flush to publish a self-contained full update, even
    /// if no node is dirty.
    ///
    /// The reconnect primitive: when assistive technology (re)activates, the
    /// adapter's state is unknown — it may have forgotten everything — so the
    /// mirror is forgotten with it. The composition root pairs this with
    /// re-seeding the assembly pass so a flush actually runs.
    pub fn schedule_full_publish(&mut self) {
        self.published_state = None;
        self.agent_tree.replace();
        self.full_publish_pending = true;
    }

    /// Sets how many physical pixels the window has per logical pixel.
    ///
    /// The tree stays in logical pixels; the ratio reaches the platform as
    /// a scale transform on the published root, because AccessKit adapters
    /// read bounds in physical pixels. A changed ratio marks the root dirty,
    /// so the next [`Self::flush`] republishes the root with the new
    /// transform (the descendants inherit it and are not resent).
    ///
    /// A non-finite, non-positive, or subnormal ratio (or one whose reciprocal
    /// is subnormal) is ignored, keeping the previous one: it would publish
    /// degenerate or non-finite bounds.
    pub fn set_device_pixel_ratio(&mut self, device_pixel_ratio: f64) {
        if !(device_pixel_ratio.is_normal()
            && device_pixel_ratio > 0.0
            && device_pixel_ratio.recip().is_normal())
        {
            tracing::warn!(
                device_pixel_ratio,
                "ignoring a non-finite, non-positive, or subnormal device pixel ratio for semantics"
            );
            return;
        }
        #[expect(
            clippy::float_cmp,
            reason = "an unchanged ratio is bit-identical, not approximately equal"
        )]
        if device_pixel_ratio == self.device_pixel_ratio {
            return;
        }
        self.device_pixel_ratio = device_pixel_ratio;
        if let Some(root) = self.tree.root() {
            self.mark_dirty(root);
        }
    }

    /// Whether `sid` reaches `tree.root()` along addressable parents, in a tree
    /// whose edges its own operations made, so a node its child names as its
    /// parent lists that child. Bounded by `tree.len()` to stay cycle-safe.
    fn is_rooted_in_tree(tree: &SemanticsTree, sid: SemanticsId) -> bool {
        let Some(root) = tree.root() else {
            return false;
        };
        let mut current = sid;
        for _ in 0..=tree.len() {
            if current == root {
                return tree
                    .get(root)
                    .is_some_and(|node| node.accessibility_id().is_some());
            }
            let Some(parent_id) = tree.get(current).and_then(SemanticsNode::parent) else {
                return false;
            };
            let Some(parent) = tree.get(parent_id) else {
                return false;
            };
            if parent.accessibility_id().is_none() {
                return false;
            }
            current = parent_id;
        }
        false
    }

    /// The device pixel ratio the published root is scaled by.
    #[must_use]
    pub fn device_pixel_ratio(&self) -> f64 {
        self.device_pixel_ratio
    }

    /// The revision of the tree an agent reads: it grows by one at
    /// every publication that told the platform something, and at one that did
    /// not where a click or a command takes other arguments than before, which only an
    /// agent is told (ADR-0526). So two readings compare by
    /// revision (`Match::revision`, `Actionability::revision`).
    ///
    /// A flush that finds nothing changed, or no root yet, leaves it as it was.
    #[must_use]
    pub fn revision(&self) -> TreeRevision {
        self.revision
    }

    /// Forces a full tree update, now.
    ///
    /// Publishes the complete tree, bypassing the incremental diff. Use when accessibility services reconnect or
    /// request the full tree.
    pub fn send_full_tree(&mut self) {
        if !self.enabled {
            return;
        }

        self.full_publish_pending = true;
        self.flush();
    }
}

#[cfg(any(test, feature = "testing"))]
impl Default for SemanticsOwner {
    fn default() -> Self {
        Self::new_without_callback()
    }
}

// ============================================================================
// TESTS
// ============================================================================

#[cfg(test)]
mod tests {

    use flui_foundation::RenderId;

    use super::*;
    use crate::run_alone::RunAlone as _;
    use crate::{AccessibilityNodeId, ActionCall, SemanticsActionRequest};

    #[test]
    fn action_resolution_rejects_orphaned_and_stale_nodes() {
        let root_render_id = RenderId::new(1);
        let orphan_render_id = RenderId::new(2);
        let stale_render_id = RenderId::new(99);
        let mut owner = SemanticsOwner::new_without_callback();
        let root = owner.insert(SemanticsNode::new().with_source_render_id(root_render_id));
        let mut orphan = SemanticsNode::new().with_source_render_id(orphan_render_id);
        orphan
            .config_mut()
            .add_action(SemanticsAction::Click, SemanticsActionHandler::new(|_| {}));
        let _orphan = owner.insert(orphan);
        owner.set_root(Some(root));

        for target in [
            AccessibilityNodeId::from(orphan_render_id),
            AccessibilityNodeId::from(stale_render_id),
        ] {
            assert_eq!(
                owner
                    .resolve_action(SemanticsActionRequest::new(target, ActionCall::click()))
                    .expect_err("nodes absent from the rooted snapshot are stale"),
                SemanticsActionError::NodeNotFound { node_id: target },
            );
        }
    }

    /// The scaling oracle counts the anchored nodes an incremental flush
    /// resolves and the clean relation sources it re-translates, so a flush
    /// doing O(anchors + sources) work cannot report O(dirty).
    #[test]
    fn an_incremental_flush_counts_the_relation_work_it_does() {
        let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
        let root = owner.insert(SemanticsNode::new().with_source_render_id(RenderId::new(1)));
        let anchor = crate::SemanticsAnchor::new();
        let mut title = SemanticsNode::new().with_source_render_id(RenderId::new(2));
        title.config_mut().set_label("Title");
        title.config_mut().add_anchor(anchor.clone());
        let title = owner.insert(title);
        let mut sources = Vec::new();
        for index in 3..6 {
            let mut source = SemanticsNode::new().with_source_render_id(RenderId::new(index));
            source.config_mut().set_label("Dialog");
            source
                .config_mut()
                .add_relation(crate::SemanticsRelation::LabelledBy, anchor.clone());
            sources.push(owner.insert(source));
        }
        owner.add_child(root, title);
        for &source in &sources {
            owner.add_child(root, source);
        }
        owner.set_root(Some(root));
        owner.flush();

        owner.mark_dirty(title);
        owner.flush();
        assert_eq!(
            owner.examined_last_flush(),
            1 + 1 + sources.len(),
            "one dirty node, the anchored title and every clean relation source"
        );
    }

    /// The children of a clipping node are gone over for those that came into
    /// reach when one of them moved, not when one changed in its place.
    #[test]
    fn a_change_in_place_costs_no_look_at_the_nodes_beside_it() {
        let place = |top: f64| flui_foundation::geometry::Rect::from_ltwh(0.0, top, 100.0, 20.0);
        let examined = |rows: usize, hidden: bool, change: &dyn Fn(&mut SemanticsNode)| {
            let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
            let root = owner.insert(SemanticsNode::new().with_source_render_id(RenderId::new(1)));
            let mut list = SemanticsNode::new().with_source_render_id(RenderId::new(2));
            list.config_mut().set_label("list");
            list.set_rect(place(0.0));
            list.set_clips_children(true);
            let list = owner.insert(list);
            owner.add_child(root, list);
            let mut first = None;
            for (index, top) in (0..rows).zip((0..).map(|index| f64::from(index) * 20.0)) {
                let mut row = SemanticsNode::new().with_source_render_id(RenderId::new(index + 3));
                row.config_mut().set_label("row");
                row.config_mut().set_hidden(hidden);
                row.set_rect(place(top));
                let row = owner.insert(row);
                owner.add_child(list, row);
                first.get_or_insert(row);
            }
            owner.set_root(Some(root));
            owner.flush();

            let first = first.expect("the list has rows");
            change(owner.get_mut(first).expect("the row is live"));
            owner.mark_dirty(first);
            owner.flush();
            owner.examined_last_flush()
        };
        let relabel = |row: &mut SemanticsNode| row.config_mut().set_label("renamed");
        for hidden in [false, true] {
            assert_eq!(examined(10, hidden, &relabel), 1, "hidden: {hidden}");
            assert_eq!(examined(1_000, hidden, &relabel), 1, "hidden: {hidden}");
        }
        let shift = |row: &mut SemanticsNode| row.set_rect(place(500.0));
        assert!(examined(10, false, &shift) > 10, "the row and its siblings");
    }

    /// The table of what was told holds the nodes past an edge the adapter has
    /// and no other, so a list does not leave there each row it let go,
    /// whichever way the adapter heard of it.
    #[test]
    fn a_row_that_is_gone_or_in_reach_leaves_nothing_in_the_table_of_reach() {
        type Publish = fn(&mut SemanticsOwner);

        let place = |top: f64, height: f64| {
            flui_foundation::geometry::Rect::from_ltwh(0.0, top, 100.0, height)
        };
        let publishes: [(&str, Publish); 3] = [
            ("change by change", |owner| {
                owner.flush();
            }),
            ("whole", |owner| {
                let root = owner.root().expect("the tree has a root");
                assert!(owner.get_mut(root).is_some(), "which any edge may leave by");
                owner.flush();
            }),
            ("to a new adapter", |owner| {
                owner.set_callback(Rc::new(|_: &crate::TreeUpdate| {}));
            }),
        ];
        for (how, publish) in publishes {
            for gone in [true, false] {
                let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
                let mut rows = Vec::new();
                for (render, top) in (3..13).zip((0..).map(|index| f64::from(index) * 20.0)) {
                    let mut row = SemanticsNode::new().with_source_render_id(RenderId::new(render));
                    row.config_mut().set_label("row");
                    row.set_rect(place(top, 20.0));
                    rows.push(owner.insert(row));
                }
                let list = |height: f64| {
                    let mut list = SemanticsNode::new().with_source_render_id(RenderId::new(2));
                    list.config_mut().set_label("list");
                    list.set_rect(place(0.0, height));
                    list.set_clips_children(true);
                    list
                };
                let tree = owner.tree_mut();
                let over = tree.insert_over(list(20.0), &rows);
                let root = SemanticsNode::new().with_source_render_id(RenderId::new(1));
                let root = tree.insert_over(root, &[over]);
                tree.set_root(Some(root));
                owner.flush();
                assert!(!owner.reach.is_empty(), "rows lie past the edge");

                if gone {
                    for &row in &rows {
                        drop(owner.remove(row));
                    }
                } else {
                    drop(owner.tree_mut().replace_over(over, list(200.0), &rows));
                }
                publish(&mut owner);
                assert!(owner.reach.is_empty(), "{how}, gone: {gone}");
            }
        }
    }

    /// An incremental flush hands its lists back to the mirror empty, so the
    /// next flush fills what this one grew, and the mirror then holds exactly
    /// the nodes the adapter was given: moved there, not copied.
    #[test]
    fn an_incremental_flush_keeps_its_lists_and_moves_what_it_delivered() {
        let delivered = Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = Rc::clone(&delivered);
        let mut owner = SemanticsOwner::new(Rc::new(move |update: &crate::TreeUpdate| {
            sink.borrow_mut().push(update.nodes.clone());
        }));
        let labelled = |render: usize, label: &str| {
            let mut node = SemanticsNode::new().with_source_render_id(RenderId::new(render));
            node.config_mut().set_label(label);
            node
        };
        let root = owner.insert(labelled(1, "List"));
        let rows: Vec<SemanticsId> = (2..5)
            .map(|render| owner.insert(labelled(render, "Row")))
            .collect();
        for &row in &rows {
            owner.add_child(root, row);
        }
        owner.set_root(Some(root));
        owner.flush();
        assert_eq!(
            owner
                .published_state
                .as_ref()
                .map(|state| state.scratch.changed.capacity()),
            Some(0),
            "a full publish starts the lists over"
        );

        let scratch_of = |owner: &SemanticsOwner| {
            let scratch = &owner.published_state.as_ref().expect("published").scratch;
            assert!(
                scratch.changed.is_empty() && scratch.offers.is_empty() && scratch.texts.is_empty(),
                "a flush hands its lists back empty"
            );
            (scratch.changed.as_ptr(), scratch.offers.as_ptr())
        };
        let mirrored = |owner: &SemanticsOwner, render: usize| {
            let id = accesskit::NodeId(AccessibilityNodeId::from(RenderId::new(render)).as_u64());
            owner
                .published_state
                .as_ref()
                .expect("published")
                .nodes
                .get(&id)
                .cloned()
        };

        owner.tree_mut().replace_node(rows[0], labelled(2, "First"));
        assert_eq!(owner.flush(), 1, "one changed node is delivered");
        let grown = scratch_of(&owner);
        let kept = &owner.published_state.as_ref().expect("published").scratch;
        assert!(
            kept.changed.capacity() > 0 && kept.offers.capacity() > 0,
            "the lists keep what the flush grew"
        );
        let sent = delivered.borrow().last().cloned().expect("an update");
        assert_eq!(sent.len(), 1);
        assert_eq!(
            mirrored(&owner, 2).as_ref(),
            Some(&sent[0].1),
            "the mirror holds the node the adapter was given"
        );

        owner.mark_dirty(rows[1]);
        assert_eq!(owner.flush(), 0, "an unchanged node delivers nothing");
        assert_eq!(scratch_of(&owner), grown, "an empty diff keeps the lists");

        owner.tree_mut().replace_node(rows[2], labelled(4, "Last"));
        assert_eq!(owner.flush(), 1);
        assert_eq!(
            scratch_of(&owner),
            grown,
            "the next change fills the lists the last one grew"
        );
        let sent = delivered.borrow().last().cloned().expect("an update");
        assert_eq!(mirrored(&owner, 4).as_ref(), Some(&sent[0].1));
        assert_eq!(
            mirrored(&owner, 2).as_ref(),
            Some(&delivered.borrow()[1][0].1),
            "an earlier delivery stays mirrored"
        );
    }

    /// An attribute the declared role does not support is reported once per
    /// change of its node: by the flush that publishes the change, not by a
    /// later flush that does not touch it.
    #[test]
    fn an_inapplicable_attribute_is_reported_once_per_change() {
        let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
        let render = RenderId::new(3);
        let button = |label: &str| {
            let mut node = SemanticsNode::new().with_source_render_id(render);
            node.config_mut().set_role(crate::SemanticsRole::Button);
            node.config_mut().set_label(label);
            node.config_mut().set_selected(true);
            node
        };
        let root = owner.insert(button("Send"));
        owner.set_root(Some(root));
        owner.flush();
        let expected = [SemanticsDiagnostic::InapplicableAttribute(
            InapplicableAttribute {
                node: AccessibilityNodeId::from(render),
                role: crate::SemanticsRole::Button,
                attribute: crate::RoleAttribute::Selected,
            },
        )];
        assert_eq!(
            owner.take_diagnostics(),
            expected,
            "the full publish reports it"
        );

        owner.flush();
        assert_eq!(
            owner.take_diagnostics(),
            [],
            "an idle flush reports nothing"
        );

        owner.schedule_full_publish();
        owner.flush();
        owner.send_full_tree();
        assert_eq!(
            owner.take_diagnostics(),
            [],
            "a reconnect republishes the node without reporting it again"
        );

        owner.tree_mut().replace_node(root, button("Send now"));
        owner.flush();
        assert_eq!(
            owner.take_diagnostics(),
            expected,
            "the flush that publishes a change reports it again"
        );
    }

    /// A request is resolved against the node as publication shows it: a
    /// paragraph's expanded state is not published, so an `Expand` request
    /// does not fall back to its click handler.
    #[test]
    fn a_state_the_role_does_not_support_routes_no_action() {
        let clicks = Rc::new(std::cell::RefCell::new(0_u32));
        let counter = Rc::clone(&clicks);
        let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
        let render = RenderId::new(3);
        let node = |role| {
            let mut node = SemanticsNode::new().with_source_render_id(render);
            node.config_mut().set_role(role);
            node.config_mut().set_expanded(false);
            let counter = Rc::clone(&counter);
            node.config_mut().add_action(
                SemanticsAction::Click,
                SemanticsActionHandler::new(move |_| *counter.borrow_mut() += 1),
            );
            node
        };
        let root = owner.insert(node(crate::SemanticsRole::Button));
        owner.set_root(Some(root));
        owner.flush();
        let expand =
            SemanticsActionRequest::new(AccessibilityNodeId::from(render), ActionCall::Expand);
        owner
            .resolve_action(expand.clone())
            .expect("a collapsed button expands through its click")
            .run_alone()
            .expect("the call gives no arguments");

        owner
            .tree_mut()
            .replace_node(root, node(crate::SemanticsRole::Paragraph));
        owner.flush();
        assert!(
            owner.resolve_action(expand).is_err(),
            "a paragraph offers no expand"
        );
        assert_eq!(*clicks.borrow(), 1);
    }

    /// Queued diagnostics are taken once, oldest first; a finding still
    /// queued and the same finding from a newer change are two reports.
    #[test]
    fn a_queued_diagnostic_and_a_newer_change_are_two_reports() {
        let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
        let selected_button = |index: usize| {
            let mut node = SemanticsNode::new().with_source_render_id(RenderId::new(index));
            node.config_mut().set_role(crate::SemanticsRole::Button);
            node.config_mut().set_selected(true);
            node
        };
        let finding = |index: usize| {
            SemanticsDiagnostic::InapplicableAttribute(InapplicableAttribute {
                node: AccessibilityNodeId::from(RenderId::new(index)),
                role: crate::SemanticsRole::Button,
                attribute: crate::RoleAttribute::Selected,
            })
        };
        let root = owner.insert(SemanticsNode::new().with_source_render_id(RenderId::new(1)));
        let first = owner.insert(selected_button(2));
        let second = owner.insert(selected_button(3));
        owner.add_child(root, first);
        owner.add_child(root, second);
        owner.set_root(Some(root));
        owner.flush();
        assert_eq!(owner.take_diagnostics(), [finding(2), finding(3)]);
        assert_eq!(owner.take_diagnostics(), [], "taken once");

        owner.flush();
        assert_eq!(owner.take_diagnostics(), [], "an idle flush queues nothing");

        owner.tree_mut().replace_node(second, selected_button(3));
        owner.flush();
        owner.tree_mut().replace_node(second, selected_button(3));
        owner.flush();
        assert_eq!(
            owner.take_diagnostics(),
            [finding(3), finding(3)],
            "the queued finding stays, and the newer change is its own report"
        );
    }

    /// Each custom action runs its own handler. A request whose id is past the
    /// node's list, or names a place that now holds another action than the
    /// one last published there, is refused rather than run.
    #[test]
    fn custom_actions_run_their_own_handler_until_stale() {
        let ran = Rc::new(std::cell::RefCell::new(Vec::new()));
        let handler = |name: &'static str| -> crate::SemanticsActionHandler {
            let ran = Rc::clone(&ran);
            SemanticsActionHandler::new(move |_| ran.borrow_mut().push(name))
        };
        let mut owner = SemanticsOwner::new(Rc::new(|_: &crate::TreeUpdate| {}));
        let render = RenderId::new(3);
        let mut node = SemanticsNode::new().with_source_render_id(render);
        let archive = node
            .config_mut()
            .add_custom_action("Archive", handler("archive"));
        let pin = node.config_mut().add_custom_action("Pin", handler("pin"));
        let root = owner.insert(node);
        owner.set_root(Some(root));
        owner.flush();
        let target = AccessibilityNodeId::from(render);
        let request = |id| SemanticsActionRequest::new(target, ActionCall::custom_action(id));
        let refused = Some(SemanticsActionError::UnsupportedAction {
            node_id: target,
            action: SemanticsAction::CustomAction,
        });

        for id in [pin, archive] {
            owner
                .resolve_action(request(id))
                .expect("a published custom action resolves")
                .run_alone()
                .expect("the call gives no arguments");
        }
        assert_eq!(
            *ran.borrow(),
            ["pin", "archive"],
            "each id runs its own handler"
        );
        assert_eq!(
            owner
                .resolve_action(request(crate::CustomActionId::at(2)))
                .err(),
            refused,
            "an id past the list names nothing"
        );

        // The list changes order before the platform hears of it: the first
        // place now holds Pin, so a request for the Archive it was shown there
        // is stale.
        let mut reordered = SemanticsNode::new().with_source_render_id(render);
        reordered
            .config_mut()
            .add_custom_action("Pin", handler("pin"));
        reordered
            .config_mut()
            .add_custom_action("Archive", handler("archive"));
        owner.tree_mut().replace_node(root, reordered);
        assert_eq!(
            owner.resolve_action(request(archive)).err(),
            refused,
            "a place that now holds another action is stale"
        );
        owner.flush();
        owner
            .resolve_action(request(archive))
            .expect("after publication the id names what the platform shows")
            .run_alone()
            .expect("the call gives no arguments");
        assert_eq!(ran.borrow().last(), Some(&"pin"));

        // Two actions with one label are told apart by identity, not text:
        // swapping them before the platform hears of it leaves the label at
        // each place unchanged, and the request is still stale.
        let mut twins = SemanticsNode::new().with_source_render_id(render);
        twins
            .config_mut()
            .add_custom_action("Delete", handler("first"));
        twins
            .config_mut()
            .add_custom_action("Delete", handler("second"));
        let swapped = {
            let mut node = SemanticsNode::new().with_source_render_id(render);
            let config = twins.config();
            for id in [crate::CustomActionId::at(1), crate::CustomActionId::at(0)] {
                let declared = config.custom_action(id).expect("declared");
                node.config_mut()
                    .add_custom_action(declared.label, declared.handler.clone());
            }
            node
        };
        owner.tree_mut().replace_node(root, twins);
        owner.flush();
        owner.tree_mut().replace_node(root, swapped);
        assert_eq!(
            owner.resolve_action(request(archive)).err(),
            refused,
            "a same-labelled action from another handler is not the one published"
        );

        // A blocked node offers no custom action, so the delivered update
        // published none: unblocking it before the next flush does not make a
        // request for an id the platform never showed resolve.
        let mut blocked = SemanticsNode::new().with_source_render_id(render);
        blocked
            .config_mut()
            .add_custom_action("Archive", handler("archive"));
        blocked.config_mut().set_blocks_user_actions(true);
        let unblocked = {
            let mut node = blocked.clone();
            node.config_mut().set_blocks_user_actions(false);
            node
        };
        owner.tree_mut().replace_node(root, blocked);
        owner.flush();
        owner.tree_mut().replace_node(root, unblocked);
        assert_eq!(
            owner.resolve_action(request(archive)).err(),
            refused,
            "an action the last update did not offer is not run"
        );
    }

    #[test]
    fn publish_incremental_retains_removed_ids_across_callback_panic() {
        let should_panic = Rc::new(std::cell::Cell::new(false));
        let flag = Rc::clone(&should_panic);
        let mut owner = SemanticsOwner::new(Rc::new(move |_: &crate::TreeUpdate| {
            assert!(!flag.get(), "injected semantics callback panic");
        }));
        let root_render = RenderId::new(1);
        let removed_render = RenderId::new(2);
        let sibling_render = RenderId::new(3);

        let root_node = SemanticsNode::new().with_source_render_id(root_render);
        let root = owner.insert(root_node);
        owner.set_root(Some(root));

        let mut doomed = SemanticsNode::new().with_source_render_id(removed_render);
        doomed
            .config_mut()
            .add_custom_action("Archive", SemanticsActionHandler::new(|_| {}));
        let doomed_sid = owner.insert(doomed);
        owner.add_child(root, doomed_sid);

        let mut sibling = SemanticsNode::new().with_source_render_id(sibling_render);
        sibling.config_mut().set_label("s1");
        let sibling_sid = owner.insert(sibling);
        owner.add_child(root, sibling_sid);

        owner.flush();

        // Replace `doomed_sid` in place with an unbound node (`accessibility_id() == None`, zero
        // children so `unchecked_edges` remains false and `root` stays clean), recording
        // `removed_render` in `removed_stable`, and mutate `sibling_sid` so `publish_incremental`
        // enters callback delivery without escalating to `publish_full`.
        owner
            .tree_mut()
            .replace_node(doomed_sid, SemanticsNode::new());
        let mut updated_sibling = SemanticsNode::new().with_source_render_id(sibling_render);
        updated_sibling.config_mut().set_label("s2");
        owner.tree_mut().replace_node(sibling_sid, updated_sibling);

        should_panic.set(true);
        let caught = flui_foundation::panic::catch(|| {
            owner.flush();
        });
        assert!(caught.is_err(), "panicking callback must unwind flush");

        // Disarm the panic and retry `flush()`. The mirror (`published`) must prune the removed
        // node's stable identity even though the first incremental attempt panicked before commit.
        should_panic.set(false);
        owner.flush();

        let doomed_ak = accesskit::NodeId(AccessibilityNodeId::from(removed_render).as_u64());
        let mirror = owner.published_state.as_ref().expect("published state");
        assert!(
            !mirror.nodes.contains_key(&doomed_ak),
            "retry after callback panic must still prune removed accessibility IDs from the mirror"
        );
    }

    #[test]
    fn set_device_pixel_ratio_rejects_subnormal_values() {
        let mut owner = SemanticsOwner::new(std::rc::Rc::new(|_| {}));
        owner.set_device_pixel_ratio(2.0);
        owner.set_device_pixel_ratio(f64::MIN_POSITIVE / 2.0);
        owner.set_device_pixel_ratio(1e-310);
        owner.set_device_pixel_ratio(f64::MAX);
        assert_eq!(owner.device_pixel_ratio(), 2.0);
    }

    #[test]
    fn set_callback_synchronizes_revision_and_clears_pending_flush() {
        let mut owner = SemanticsOwner::new(std::rc::Rc::new(|_| {}));
        owner.enable();
        let root_render = flui_foundation::RenderId::new(1);
        let root = owner
            .tree_mut()
            .insert(SemanticsNode::new().with_source_render_id(root_render));
        owner.tree_mut().set_root(Some(root));

        let deliveries = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let deliveries_cb = std::rc::Rc::clone(&deliveries);
        let rev_before = owner.revision;
        owner.set_callback(std::rc::Rc::new(move |_| {
            deliveries_cb.set(deliveries_cb.get() + 1);
        }));
        assert_eq!(deliveries.get(), 1);
        assert!(owner.revision > rev_before);
        assert!(!owner.needs_flush());
        owner.flush();
        assert_eq!(
            deliveries.get(),
            1,
            "flush immediately after set_callback must not emit a redundant full update"
        );
    }

    #[test]
    fn publish_incremental_skips_unattached_dirty_nodes() {
        let mut owner = SemanticsOwner::new(std::rc::Rc::new(|_| {}));
        owner.enable();
        let root_render = flui_foundation::RenderId::new(1);
        let orphan_render = flui_foundation::RenderId::new(2);
        let root = owner
            .tree_mut()
            .insert(SemanticsNode::new().with_source_render_id(root_render));
        owner.tree_mut().set_root(Some(root));

        let full_updates = std::rc::Rc::new(std::cell::Cell::new(0usize));
        let full_cb = std::rc::Rc::clone(&full_updates);
        owner.set_callback(std::rc::Rc::new(move |update| {
            if update.tree.is_some() {
                full_cb.set(full_cb.get() + 1);
            }
        }));
        assert_eq!(full_updates.get(), 1);

        // Insert an unattached node and dirty it without attaching to root.
        let orphan = owner
            .tree_mut()
            .insert(SemanticsNode::new().with_source_render_id(orphan_render));
        owner.mark_dirty(orphan);
        owner.flush();
        assert_eq!(
            full_updates.get(),
            1,
            "unattached dirty node must not trigger a spurious full publish"
        );
    }
}
