//! Semantics proxy render objects.
//!
//! Semantics annotations, merging and exclusion. Layout, paint, and
//! hit-testing are transparent single-child proxy behavior; only the
//! semantics hooks differ.

use flui_foundation::geometry::{Axis, AxisDirection};
use flui_foundation::inspect::Inspect;
use flui_foundation::{ChangeNotifier, Subscription};
use flui_rendering::{
    RenderUpdateImpact,
    layout::{Hooks, Render, RenderConfig, Source, Through, Watched},
    pipeline::LocalRenderInvalidationHandle,
    view::{ScrollPosition, ViewportOffset},
};
use flui_semantics::arguments::ArgumentForms;
use flui_semantics::{CustomActionId, NumericRange, SemanticsAction};
use smallvec::SmallVec;
use std::borrow::Cow;
use std::rc::Rc;
use std::sync::Arc;

use flui_interaction::pointer::LocalPayloadTarget;
use flui_semantics::{AssistiveFocusHandler, SemanticsActionHandler, SemanticsConfiguration};

/// A custom action a widget offers only while its gate holds.
///
/// The render object evaluates the gate each time its semantics are
/// described, so an action whose enablement changes with no rebuild appears
/// and disappears when the sources registered with
/// [`RenderSemanticsAnnotations::with_refresh_sources`] notify.
#[derive(Clone)]
pub struct GatedCustomAction {
    label: String,
    handler: SemanticsActionHandler,
    enabled: Option<Rc<dyn Fn() -> bool>>,
}

impl GatedCustomAction {
    /// An action offered while `enabled` returns `true`, or always when
    /// there is no gate.
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        handler: SemanticsActionHandler,
        enabled: Option<Rc<dyn Fn() -> bool>>,
    ) -> Self {
        Self {
            label: label.into(),
            handler,
            enabled,
        }
    }

    fn is_offered(&self) -> bool {
        self.enabled.as_ref().is_none_or(|enabled| enabled())
    }
}

impl std::fmt::Debug for GatedCustomAction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GatedCustomAction")
            .field("label", &self.label)
            .field("gated", &self.enabled.is_some())
            .finish_non_exhaustive()
    }
}

/// Where a semantics node's owner-local action handlers live.
/// A widget whose action handlers are owner-local closures keeps them in the
/// owner's interaction lane under `target`, and offers each action ([`RoutedActions`])
/// through one shared `handler` that resolves `target`
/// when the action is invoked. The render object stores the pair so a rebuild
/// can replace the lane payload under the same ticket and reuse the same
/// `handler`, which keeps what the node declares comparing equal.
#[derive(Clone)]
pub struct SemanticsActionRoute {
    target: LocalPayloadTarget,
    handler: SemanticsActionHandler,
    assistive_focus: Option<AssistiveFocusHandler>,
}

impl SemanticsActionRoute {
    /// Pair a lane ticket with the handler that resolves it.
    #[must_use]
    pub fn new(target: LocalPayloadTarget, handler: SemanticsActionHandler) -> Self {
        Self {
            target,
            handler,
            assistive_focus: None,
        }
    }

    /// This route with the handler that tells the ticket's table where the
    /// assistive technology's cursor is.
    #[must_use]
    pub fn with_assistive_focus(mut self, handler: AssistiveFocusHandler) -> Self {
        self.assistive_focus = Some(handler);
        self
    }

    /// The owner-lane ticket of the action table.
    #[must_use]
    pub fn target(&self) -> LocalPayloadTarget {
        self.target.clone()
    }

    /// The handler every routed action is advertised with.
    #[must_use]
    pub fn handler(&self) -> &SemanticsActionHandler {
        &self.handler
    }

    /// The handler a node that asks to hear the assistive technology's
    /// cursor is advertised with, if the route has one.
    #[must_use]
    pub fn assistive_focus_handler(&self) -> Option<&AssistiveFocusHandler> {
        self.assistive_focus.as_ref()
    }
}

impl std::fmt::Debug for SemanticsActionRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticsActionRoute")
            .field("target", &self.target)
            .finish_non_exhaustive()
    }
}

/// The actions a node offers through the owner's lane: all of them reach their handlers by one
/// route, so another build of the same actions compares equal whatever closures it brought.
#[derive(Clone, Debug)]
pub struct RoutedActions {
    route: SemanticsActionRoute,
    /// Each once, in the order of the enum: the order a build registers them in declares nothing.
    actions: SmallVec<[SemanticsAction; 4]>,
    /// What a click takes, none for most.
    click_arguments: ArgumentForms,
    /// Whether the node is told where the assistive technology's cursor is.
    hears_assistive_focus: bool,
}

impl RoutedActions {
    /// `actions`, each through the handler of `route`.
    #[must_use]
    pub fn new(
        route: SemanticsActionRoute,
        actions: impl IntoIterator<Item = SemanticsAction>,
    ) -> Self {
        let mut actions: SmallVec<_> = actions.into_iter().collect();
        actions.sort_unstable_by_key(|&action| action as u8);
        actions.dedup();
        Self {
            route,
            actions,
            click_arguments: ArgumentForms::default(),
            hears_assistive_focus: false,
        }
    }

    /// What a click among the actions takes.
    #[must_use]
    pub fn with_click_arguments(mut self, arguments: ArgumentForms) -> Self {
        self.click_arguments = arguments;
        self
    }

    /// Whether the node is told where the assistive technology's cursor is, through the handler
    /// the route has for it.
    #[must_use]
    pub const fn hearing_assistive_focus(mut self, hears: bool) -> Self {
        self.hears_assistive_focus = hears;
        self
    }

    fn assistive_focus_handler(&self) -> Option<&AssistiveFocusHandler> {
        self.route
            .assistive_focus_handler()
            .filter(|_| self.hears_assistive_focus)
    }

    /// The actions of `routed`, where a node with them declares anything beyond its configuration.
    fn declaring(routed: Option<&Self>) -> Option<&Self> {
        routed.filter(|it| !it.actions.is_empty() || it.assistive_focus_handler().is_some())
    }

    fn declare(&self, configuration: &mut SemanticsConfiguration) {
        for &action in &self.actions {
            let mut handler = self.route.handler().clone();
            if action == SemanticsAction::Click {
                handler = handler.offering(self.click_arguments.clone());
            }
            configuration.add_action(action, handler);
        }
        if let Some(handler) = self.assistive_focus_handler() {
            configuration.add_assistive_focus_handler(Rc::clone(handler));
        }
    }

    /// What other routed actions mark: the semantics where the node then declares something else.
    /// Another ticket under the same handler is read by no phase.
    fn change_ref(shown: Option<&Self>, next: Option<&Self>) -> RenderUpdateImpact {
        let unchanged = match (Self::declaring(shown), Self::declaring(next)) {
            (None, None) => true,
            (Some(old), Some(new)) => {
                old.route.handler().is(new.route.handler())
                    && old.actions == new.actions
                    && old.click_arguments == new.click_arguments
                    && match (old.assistive_focus_handler(), new.assistive_focus_handler()) {
                        (None, None) => true,
                        (Some(old), Some(new)) => Rc::ptr_eq(old, new),
                        _ => false,
                    }
            }
            _ => false,
        };
        if unchanged {
            RenderUpdateImpact::NONE
        } else {
            RenderUpdateImpact::SEMANTICS
        }
    }
}

/// The custom actions a node offers beyond its configuration's own, each named by its place after
/// the `base` that configuration declares.
#[derive(Debug, Clone, Default)]
struct CustomActions {
    base: usize,
    actions: Vec<GatedCustomAction>,
}

impl CustomActions {
    /// What another list marks: the semantics where the offer differs, by the list itself or by a
    /// gate that answers otherwise.
    fn change(shown: &Self, next: &Self) -> RenderUpdateImpact {
        let unchanged = shown.base == next.base
            && shown.actions.len() == next.actions.len()
            && shown.actions.iter().zip(&next.actions).all(|(old, new)| {
                old.label == new.label
                    && old.handler.is(&new.handler)
                    && old.is_offered() == new.is_offered()
            });
        if unchanged {
            RenderUpdateImpact::NONE
        } else {
            RenderUpdateImpact::SEMANTICS
        }
    }

    fn describe(&self, semantics: &mut SemanticsConfiguration) {
        for (index, action) in self.actions.iter().enumerate() {
            if action.is_offered() {
                semantics.add_custom_action_as(
                    CustomActionId::at(self.base + index),
                    action.label.as_str(),
                    action.handler.clone(),
                );
            }
        }
    }
}

/// Where a scroll view whose offset counts items stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrolledItem {
    /// The item it stands on.
    item: usize,
    /// How many items it has, at least one.
    count: usize,
    /// Whether the first item follows the last one, so that the offset is no position in the
    /// content.
    loops: bool,
}

impl ScrolledItem {
    /// Item `item` of `count`; `None` past the last one.
    #[must_use]
    pub fn try_new(item: usize, count: usize, loops: bool) -> Option<Self> {
        (item < count).then_some(Self { item, count, loops })
    }

    /// How many items there are, at least one.
    #[must_use]
    pub fn count(self) -> usize {
        self.count
    }

    /// The items as a range with a step of one.
    fn range(self) -> Option<NumericRange> {
        NumericRange::try_new(self.item as f64, 0.0, (self.count - 1) as f64, 1.0).ok()
    }
}

/// Names the item an offset stands on, for a scroll view whose offset counts items.
pub trait ScrollItems: std::fmt::Debug {
    /// The item at the scroll offset `offset`, in logical pixels; `None` without items.
    fn item_at(&self, offset: f64) -> Option<ScrolledItem>;
}

/// The items a described position counts. Another value is another description.
#[derive(Debug, Clone)]
struct DescribedItems(Rc<dyn ScrollItems>);

impl PartialEq for DescribedItems {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

/// The scroll position a node describes, and the direction its offset grows in.
#[derive(Debug, Clone)]
struct DescribedScroll {
    position: ScrollPosition,
    direction: AxisDirection,
}

impl Source for DescribedScroll {
    fn is_same(&self, other: &Self) -> bool {
        self.position.ptr_eq(&other.position) && self.direction == other.direction
    }

    /// Each change marks the semantics, whatever `impact` says: the position tells of one inside
    /// a layout too, where no other mark may be made.
    fn mark_on_change(
        &self,
        node: &LocalRenderInvalidationHandle,
        impact: RenderUpdateImpact,
    ) -> Subscription {
        debug_assert_eq!(impact, RenderUpdateImpact::SEMANTICS);
        self.position.invalidate_semantics_of(node.clone())
    }
}

/// Cold semantics properties (routed actions, gated custom actions, and
/// item-counted scroll descriptors) tucked behind one pointer so a plain
/// [`RenderSemanticsAnnotations`] wrapper stays at 64 bytes.
#[derive(Debug, Clone, Default)]
struct SemanticsExtras {
    routed_actions: Option<RoutedActions>,
    scroll_items: Option<DescribedItems>,
    custom_actions: CustomActions,
}

impl SemanticsExtras {
    fn is_empty(&self) -> bool {
        self.routed_actions.is_none()
            && self.scroll_items.is_none()
            && self.custom_actions.actions.is_empty()
            && self.custom_actions.base == 0
    }

    #[expect(clippy::ref_option, reason = "the derive lends the field as it is")]
    fn change(shown: &Option<Box<Self>>, next: &Option<Box<Self>>) -> RenderUpdateImpact {
        let empty = CustomActions::default();
        let shown_routed = shown.as_deref().and_then(|e| e.routed_actions.as_ref());
        let next_routed = next.as_deref().and_then(|e| e.routed_actions.as_ref());
        let shown_items = shown.as_deref().and_then(|e| e.scroll_items.as_ref());
        let next_items = next.as_deref().and_then(|e| e.scroll_items.as_ref());
        let shown_custom = shown.as_deref().map_or(&empty, |e| &e.custom_actions);
        let next_custom = next.as_deref().map_or(&empty, |e| &e.custom_actions);
        let mut impact = RoutedActions::change_ref(shown_routed, next_routed);
        impact |= CustomActions::change(shown_custom, next_custom);
        if shown_items != next_items {
            impact |= RenderUpdateImpact::SEMANTICS;
        }
        impact
    }
}

/// A render object that annotates its subtree with semantics properties.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderSemanticsAnnotations {
    /// Shared with the widget, which keeps its own while it is mounted.
    #[affects(semantics)]
    configuration: Rc<SemanticsConfiguration>,
    #[affects(semantics)]
    container: bool,
    #[affects(semantics)]
    explicit_child_nodes: bool,
    #[affects(semantics)]
    exclude_semantics: bool,
    #[affects(semantics)]
    block_user_actions: bool,
    #[affects(semantics)]
    silent_while_it_fits: bool,
    #[affects(semantics)]
    reading_rank: i32,
    #[affects(by = SemanticsExtras::change)]
    extras: Option<Box<SemanticsExtras>>,
    #[affects(semantics)]
    scroll: Option<Box<Watched<DescribedScroll>>>,
    #[affects(semantics)]
    refresh_sources: Vec<Watched<ChangeNotifier>>,
}

const _: () = assert!(std::mem::size_of::<RenderSemanticsAnnotations>() <= 64);

impl RenderSemanticsAnnotations {
    /// Creates a semantics-annotations render object from a ready
    /// configuration.
    #[must_use]
    pub fn from_configuration(configuration: impl Into<Rc<SemanticsConfiguration>>) -> Self {
        Self {
            configuration: configuration.into(),
            container: false,
            explicit_child_nodes: false,
            exclude_semantics: false,
            block_user_actions: false,
            silent_while_it_fits: false,
            reading_rank: 0,
            extras: None,
            scroll: None,
            refresh_sources: Vec::new(),
        }
    }

    fn extras_mut(&mut self) -> &mut SemanticsExtras {
        self.extras.get_or_insert_with(Default::default)
    }

    fn prune_empty_extras(&mut self) {
        if self
            .extras
            .as_deref()
            .is_some_and(SemanticsExtras::is_empty)
        {
            self.extras = None;
        }
    }

    /// Offers `actions` beyond the configuration's own, named by their place
    /// after the `base` actions the configuration declares.
    #[must_use]
    pub fn with_custom_actions(mut self, base: usize, actions: Vec<GatedCustomAction>) -> Self {
        if base == 0 && actions.is_empty() {
            if let Some(extras) = self.extras.as_deref_mut() {
                extras.custom_actions = CustomActions::default();
            }
            self.prune_empty_extras();
        } else {
            self.extras_mut().custom_actions = CustomActions { base, actions };
        }
        self
    }

    /// Re-describes this node's semantics, with no rebuild, whenever one of
    /// `sources` notifies: how a gate that changes while the tree stays put
    /// reaches the platform.
    #[must_use]
    pub fn with_refresh_sources(
        mut self,
        sources: impl IntoIterator<Item = ChangeNotifier>,
    ) -> Self {
        self.refresh_sources = sources.into_iter().map(Watched::new).collect();
        self
    }

    /// Publishes the live viewport range and only the directions that can move.
    /// Position notifications invalidate semantics without rebuilding the viewport.
    #[must_use]
    pub fn with_scroll_source(mut self, source: Option<(ScrollPosition, AxisDirection)>) -> Self {
        self.scroll = source.map(|(position, direction)| {
            Box::new(Watched::new(DescribedScroll {
                position,
                direction,
            }))
        });
        self
    }

    /// Describes the position of the scroll source by the item it stands on: a numeric value is
    /// that item among the others, and where the items loop no offset, extent or end is published.
    #[must_use]
    pub fn with_scroll_items(mut self, items: Option<Rc<dyn ScrollItems>>) -> Self {
        if let Some(items) = items {
            self.extras_mut().scroll_items = Some(DescribedItems(items));
        } else {
            if let Some(extras) = self.extras.as_deref_mut() {
                extras.scroll_items = None;
            }
            self.prune_empty_extras();
        }
        self
    }

    /// Describes nothing while its scroll source has nowhere to go: content that fits its viewport is
    /// read as though no scroll view held it.
    #[must_use]
    pub const fn with_silence_while_it_fits(mut self, silent: bool) -> Self {
        self.silent_while_it_fits = silent;
        self
    }

    /// The owner-lane route of this node's action handlers, if its widget registered any.
    #[must_use]
    pub fn action_route(&self) -> Option<&SemanticsActionRoute> {
        self.extras
            .as_deref()
            .and_then(|e| e.routed_actions.as_ref())
            .map(|routed| &routed.route)
    }

    /// This object offering `actions` beyond the configuration's own.
    #[must_use]
    pub fn with_routed_actions(mut self, actions: Option<RoutedActions>) -> Self {
        if let Some(actions) = actions {
            self.extras_mut().routed_actions = Some(actions);
        } else {
            if let Some(extras) = self.extras.as_deref_mut() {
                extras.routed_actions = None;
            }
            self.prune_empty_extras();
        }
        self
    }

    /// The properties this node declares, its routed actions among them.
    #[must_use]
    pub fn configuration(&self) -> Cow<'_, SemanticsConfiguration> {
        let routed = self
            .extras
            .as_deref()
            .and_then(|e| e.routed_actions.as_ref());
        match RoutedActions::declaring(routed) {
            Some(routed) => {
                let mut configuration = SemanticsConfiguration::clone(&self.configuration);
                routed.declare(&mut configuration);
                Cow::Owned(configuration)
            }
            None => Cow::Borrowed(&*self.configuration),
        }
    }

    /// Whether this object introduces a semantics boundary.
    #[must_use]
    pub const fn with_container(mut self, container: bool) -> Self {
        self.container = container;
        self
    }

    /// Whether descendants must create explicit semantics nodes.
    #[must_use]
    pub const fn with_explicit_child_nodes(mut self, explicit_child_nodes: bool) -> Self {
        self.explicit_child_nodes = explicit_child_nodes;
        self
    }

    /// Whether descendant semantics are ignored.
    #[must_use]
    pub const fn with_exclude_semantics(mut self, exclude_semantics: bool) -> Self {
        self.exclude_semantics = exclude_semantics;
        self
    }

    /// Whether user-action semantics are blocked for descendants.
    #[must_use]
    pub const fn with_block_user_actions(mut self, block_user_actions: bool) -> Self {
        self.block_user_actions = block_user_actions;
        self
    }

    /// Where the subtree is read among its siblings: a lower rank first.
    #[must_use]
    pub const fn with_reading_rank(mut self, rank: i32) -> Self {
        self.reading_rank = rank;
        self
    }

    /// Whether descendant semantics are ignored.
    pub(crate) const fn excludes_semantics(&self) -> bool {
        self.exclude_semantics
    }

    pub(crate) fn describe(&self, semantics: &mut SemanticsConfiguration) {
        if self.silent_while_it_fits
            && let Some(scroll) = &self.scroll
        {
            let position = &scroll.source().position;
            if position.max_scroll_extent() <= position.min_scroll_extent() {
                return;
            }
        }
        semantics.clone_from(&self.configuration);
        if let Some(extras) = self.extras.as_deref() {
            if let Some(routed) = RoutedActions::declaring(extras.routed_actions.as_ref()) {
                routed.declare(semantics);
            }
            extras.custom_actions.describe(semantics);
        }
        // A configuration that declares itself a boundary (a set, by its size
        // or its collection) stays one whatever the widget's `container`.
        semantics
            .set_semantics_boundary(self.container || self.configuration.is_semantics_boundary());
        semantics.set_explicit_child_nodes(
            self.explicit_child_nodes || self.configuration.explicit_child_nodes(),
        );
        semantics.set_blocks_user_actions(self.block_user_actions);
        if let Some(scroll) = &self.scroll {
            let DescribedScroll {
                position,
                direction,
            } = scroll.source();
            let min = position.min_scroll_extent();
            let max = position.max_scroll_extent();
            let pixels = position.pixels();
            let counted = self
                .extras
                .as_deref()
                .and_then(|e| e.scroll_items.as_ref())
                .map(|items| items.0.item_at(pixels));
            let item = counted.flatten();
            semantics.set_scroll_axis_direction(*direction);
            let range = match counted {
                Some(item) => item.and_then(ScrolledItem::range),
                None => NumericRange::try_new(
                    pixels.clamp(min, max),
                    min,
                    max,
                    (position.viewport_dimension() * 0.8).max(f64::MIN_POSITIVE),
                )
                .ok(),
            };
            if counted == Some(None) {
                // No item to name, and none to go to.
                semantics.remove_action(SemanticsAction::SetNumericValue);
            }
            if semantics.has_action(SemanticsAction::SetNumericValue)
                && let Some(range) = range
            {
                semantics.set_numeric_range(range);
            }
            if item.is_some_and(|item| item.loops) {
                // The offset is a place on the run of turns: it has no end a user could reach and
                // names nothing a platform could go to.
                semantics.remove_action(SemanticsAction::SetScrollOffset);
                return;
            }
            semantics.set_scroll_position(pixels);
            semantics.set_scroll_extent_min(min);
            semantics.set_scroll_extent_max(max);
            let (decrease, increase) = match direction.axis() {
                Axis::Vertical => (SemanticsAction::ScrollUp, SemanticsAction::ScrollDown),
                Axis::Horizontal => (SemanticsAction::ScrollLeft, SemanticsAction::ScrollRight),
            };
            if pixels <= min {
                semantics.remove_action(SemanticsAction::Decrement);
                semantics.remove_action(if direction.is_reversed() {
                    increase
                } else {
                    decrease
                });
            }
            if pixels >= max {
                semantics.remove_action(SemanticsAction::Increment);
                semantics.remove_action(if direction.is_reversed() {
                    decrease
                } else {
                    increase
                });
            }
        }
    }
}

impl Default for RenderSemanticsAnnotations {
    fn default() -> Self {
        Self::from_configuration(SemanticsConfiguration::new())
    }
}

impl flui_foundation::inspect::Inspect for RenderSemanticsAnnotations {
    fn kind(&self) -> &'static str {
        "RenderSemanticsAnnotations"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        let configuration = self.configuration();
        out.field("container", &self.container).default(&false);
        out.field("explicit_child_nodes", &self.explicit_child_nodes)
            .default(&false);
        out.field("exclude_semantics", &self.exclude_semantics)
            .default(&false);
        out.field("block_user_actions", &self.block_user_actions)
            .default(&false);
        out.field("reading_rank", &self.reading_rank).default(&0);
        out.field("has_semantics", &configuration.has_been_annotated())
            .default(&false);
        // The shape of a `GestureDetector`'s action-advertising helper node,
        // so a test asking for a control's own wrapper can leave it out.
        out.field("actions_only", &configuration.is_actions_only())
            .default(&false);
        // The shape of a `Focus` widget's focus-state node, left out the same
        // way.
        out.field("focus_state_only", &configuration.is_focus_state_only())
            .default(&false);
        // What it annotates (a route's page wrapper's `scopes_route` and `names_route`
        // among it), so the `Configuration` seam sees an annotation the update left behind.
        flui_foundation::inspect::Inspect::inspect(&*configuration, out);
        // The custom actions added after the configuration's own, by label: whether a gated
        // one is offered is its gate's answer, code this description does not run.
        let gated = self
            .extras
            .as_deref()
            .map_or(&[][..], |e| e.custom_actions.actions.as_slice())
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<&str>>();
        out.field("gated_custom_actions", &gated);
    }
}

impl Render for RenderSemanticsAnnotations {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .semantics(Self::describe)
        .excludes_semantics(Self::excludes_semantics)
        .reading_rank(|node| node.reading_rank);
}

/// A render object that annotates its child's semantics node with an index
/// among its siblings.
///
/// The index is the "12" a screen reader announces in "item 12 of 100", and is
/// **zero-based**, as AccessKit's `position_in_set` is; the platform adapters
/// add one when they hand it to a screen reader.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderIndexedSemantics {
    // Compared, so an unchanged index marks nothing: every item's wrapper is rebuilt as the band
    // of a scrolling list moves.
    #[affects(semantics)]
    index: usize,
}

impl RenderIndexedSemantics {
    /// A child at the zero-based `index` among its siblings.
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self { index }
    }
}

impl Render for RenderIndexedSemantics {
    type Children = Through;

    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.semantics(|node, semantics| semantics.set_position_in_set(node.index));
}

/// A render object that merges all descendant semantics into one node.
#[derive(Debug, Default, RenderConfig, Inspect)]
pub struct RenderMergeSemantics {
    #[affects(semantics)]
    #[inspect(default)]
    identifier: Option<Arc<str>>,
}

impl RenderMergeSemantics {
    /// Names the merged node for tests and automation (ADR-0240). The merge is
    /// the boundary that forms the node, so the identifier of a control
    /// assembled from merged parts belongs here: a descendant's own identifier
    /// names the merged node only when this is unset, the first one merged
    /// winning (ADR-0407).
    #[must_use]
    pub fn with_identifier(mut self, identifier: Option<Arc<str>>) -> Self {
        self.identifier = identifier;
        self
    }
}

impl Render for RenderMergeSemantics {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.semantics(|node, semantics| {
        semantics.set_semantics_boundary(true);
        semantics.set_merging_semantics_of_descendants(true);
        if let Some(identifier) = &node.identifier {
            semantics.set_identifier(Arc::clone(identifier));
        }
    });
}

/// A render object that drops its descendant semantics while leaving layout,
/// paint, and hit testing unchanged.
#[derive(Debug, RenderConfig, Inspect)]
pub struct RenderExcludeSemantics {
    #[affects(semantics)]
    #[inspect(default)]
    excluding: bool,
}

impl RenderExcludeSemantics {
    /// A child whose semantics are dropped while `excluding`.
    #[must_use]
    pub const fn new(excluding: bool) -> Self {
        Self { excluding }
    }
}

impl Render for RenderExcludeSemantics {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.excludes_semantics(|node| node.excluding);
}
