//! Semantics proxy render objects.
//!
//! Semantics annotations, merging and exclusion. Layout, paint, and
//! hit-testing are transparent single-child proxy behavior; only the
//! semantics hooks differ.

use flui_foundation::geometry::{Axis, AxisDirection};
use flui_foundation::{ChangeNotifier, Single};
use flui_rendering::{
    pipeline::LocalRenderInvalidationHandle,
    view::{ScrollPosition, ViewportOffset},
};
use flui_semantics::{CustomActionId, NumericRange, SemanticsAction};
use std::rc::Rc;

struct ScrollSubscription {
    position: ScrollPosition,
    listener: std::rc::Rc<dyn Fn()>,
}
impl std::fmt::Debug for ScrollSubscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScrollSubscription")
            .field("position", &self.position)
            .finish_non_exhaustive()
    }
}
impl Drop for ScrollSubscription {
    fn drop(&mut self) {
        self.position.remove_listener(&self.listener);
    }
}

use flui_interaction::pointer::LocalPayloadTarget;
use flui_rendering::{parent_data::BoxParentData, traits::RenderBox};
use flui_semantics::{AssistiveFocusCallback, SemanticsActionCallback, SemanticsConfiguration};

/// A custom action a widget offers only while its gate holds.
///
/// The render object evaluates the gate each time its semantics are
/// described, so an action whose enablement changes with no rebuild appears
/// and disappears when the sources registered with
/// [`RenderSemanticsAnnotations::set_refresh_sources`] notify.
#[derive(Clone)]
pub struct GatedCustomAction {
    label: String,
    handler: SemanticsActionCallback,
    enabled: Option<Rc<dyn Fn() -> bool>>,
}

impl GatedCustomAction {
    /// An action offered while `enabled` returns `true`, or always when
    /// there is no gate.
    #[must_use]
    pub fn new(
        label: impl Into<String>,
        handler: SemanticsActionCallback,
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
/// owner's interaction lane under `target`, and advertises each action in the
/// configuration through one shared `handler` that resolves `target`
/// when the action is invoked. The render object stores the pair so a rebuild
/// can replace the lane payload under the same ticket and reuse the same
/// `handler`, which keeps the configuration comparing equal.
#[derive(Clone)]
pub struct SemanticsActionRoute {
    target: LocalPayloadTarget,
    handler: SemanticsActionCallback,
    assistive_focus: Option<AssistiveFocusCallback>,
}

impl SemanticsActionRoute {
    /// Pair a lane ticket with the handler that resolves it.
    #[must_use]
    pub fn new(target: LocalPayloadTarget, handler: SemanticsActionCallback) -> Self {
        Self {
            target,
            handler,
            assistive_focus: None,
        }
    }

    /// This route with the handler that tells the ticket's table where the
    /// assistive technology's cursor is.
    #[must_use]
    pub fn with_assistive_focus(mut self, handler: AssistiveFocusCallback) -> Self {
        self.assistive_focus = Some(handler);
        self
    }

    /// The owner-lane ticket of the action table.
    #[must_use]
    pub fn target(&self) -> LocalPayloadTarget {
        self.target
    }

    /// The handler every routed action is advertised with.
    #[must_use]
    pub fn handler(&self) -> &SemanticsActionCallback {
        &self.handler
    }

    /// The handler a node that asks to hear the assistive technology's
    /// cursor is advertised with, if the route has one.
    #[must_use]
    pub fn assistive_focus_handler(&self) -> Option<&AssistiveFocusCallback> {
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

/// A render object that annotates its subtree with semantics properties.
#[derive(Debug, Clone)]
pub struct RenderSemanticsAnnotations {
    configuration: SemanticsConfiguration,
    container: bool,
    explicit_child_nodes: bool,
    exclude_semantics: bool,
    block_user_actions: bool,
    has_child: bool,
    action_route: Option<SemanticsActionRoute>,
    scroll: Option<(ScrollPosition, AxisDirection)>,
    scroll_subscription: Option<Rc<ScrollSubscription>>,
    invalidation: Option<LocalRenderInvalidationHandle>,
    /// Custom actions added after the configuration's own, each handler
    /// named by its place in `custom_base + index`.
    custom_actions: Vec<GatedCustomAction>,
    custom_base: usize,
    refresh_sources: Vec<ChangeNotifier>,
    /// One per source: shared with the object's clones, detaching when the
    /// last of them drops.
    refresh_subscriptions: Vec<Rc<flui_foundation::Subscription>>,
}

impl RenderSemanticsAnnotations {
    /// Creates a semantics-annotations render object from a ready
    /// configuration.
    pub fn from_configuration(configuration: SemanticsConfiguration) -> Self {
        Self {
            configuration,
            container: false,
            explicit_child_nodes: false,
            exclude_semantics: false,
            block_user_actions: false,
            has_child: false,
            action_route: None,
            scroll: None,
            scroll_subscription: None,
            invalidation: None,
            custom_actions: Vec::new(),
            custom_base: 0,
            refresh_sources: Vec::new(),
            refresh_subscriptions: Vec::new(),
        }
    }

    /// Replaces the custom actions this node offers beyond its
    /// configuration's own, named by their place after the
    /// `custom_base` the configuration declares, and reports semantics when
    /// the offer changed: a different list, or a gate that now answers
    /// differently.
    pub fn set_custom_actions(
        &mut self,
        custom_base: usize,
        actions: Vec<GatedCustomAction>,
    ) -> flui_rendering::RenderUpdateImpact {
        let unchanged = self.custom_base == custom_base
            && self.custom_actions.len() == actions.len()
            && self.custom_actions.iter().zip(&actions).all(|(old, new)| {
                old.label == new.label
                    && std::rc::Rc::ptr_eq(&old.handler, &new.handler)
                    && old.is_offered() == new.is_offered()
            });
        self.custom_base = custom_base;
        self.custom_actions = actions;
        if unchanged {
            flui_rendering::RenderUpdateImpact::NONE
        } else {
            flui_rendering::RenderUpdateImpact::SEMANTICS
        }
    }

    /// Re-describes this node's semantics, with no rebuild, whenever one of
    /// `sources` notifies: how a gate that changes while the tree stays put
    /// reaches the platform.
    pub fn set_refresh_sources(&mut self, sources: Vec<ChangeNotifier>) {
        self.refresh_subscriptions.clear();
        self.refresh_sources = sources;
        self.subscribe_refresh();
    }

    fn subscribe_refresh(&mut self) {
        let Some(handle) = &self.invalidation else {
            return;
        };
        self.refresh_subscriptions = self
            .refresh_sources
            .iter()
            .map(|notifier| {
                let handle = handle.clone();
                Rc::new(notifier.listen(Rc::new(move || {
                    let _ = handle.mark_needs_semantics();
                })))
            })
            .collect();
    }

    /// Publishes the live viewport range and only the directions that can move.
    /// Position notifications invalidate semantics without rebuilding the viewport.
    pub fn set_scroll_source(
        &mut self,
        source: Option<(ScrollPosition, AxisDirection)>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self
            .scroll
            .as_ref()
            .zip(source.as_ref())
            .is_some_and(|(old, new)| old.0.ptr_eq(&new.0) && old.1 == new.1)
            || self.scroll.is_none() && source.is_none()
        {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.scroll_subscription = None;
        self.scroll = source;
        self.subscribe_scroll();
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    fn subscribe_scroll(&mut self) {
        if let (Some((position, _)), Some(handle)) = (&self.scroll, &self.invalidation) {
            let handle = handle.clone();
            let listener: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
                let _ = handle.mark_needs_semantics();
            });
            position.add_listener(std::rc::Rc::clone(&listener));
            self.scroll_subscription = Some(Rc::new(ScrollSubscription {
                position: position.clone(),
                listener,
            }));
        }
    }

    /// The owner-lane route of this node's action handlers, if its widget
    /// registered any. Data only: layout, paint, hit-testing and semantics
    /// assembly never read it.
    #[must_use]
    pub fn action_route(&self) -> Option<&SemanticsActionRoute> {
        self.action_route.as_ref()
    }

    /// Replace the owner-lane route, returning the previous one.
    pub fn set_action_route(
        &mut self,
        route: Option<SemanticsActionRoute>,
    ) -> Option<SemanticsActionRoute> {
        std::mem::replace(&mut self.action_route, route)
    }

    /// Returns the semantic properties configuration.
    pub fn configuration(&self) -> &SemanticsConfiguration {
        &self.configuration
    }

    /// Replaces the semantic properties configuration and reports semantics when changed.
    pub fn set_configuration(
        &mut self,
        configuration: SemanticsConfiguration,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.configuration == configuration {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.configuration = configuration;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Returns whether this object introduces a semantics boundary.
    #[inline]
    pub fn container(&self) -> bool {
        self.container
    }

    /// Sets whether this object introduces a semantics boundary.
    pub fn set_container(&mut self, container: bool) -> flui_rendering::RenderUpdateImpact {
        if self.container == container {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.container = container;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Chainable form of [`Self::set_container`].
    #[must_use]
    pub fn with_container(mut self, container: bool) -> Self {
        self.container = container;
        self
    }

    /// Returns whether descendants must create explicit semantics nodes.
    #[inline]
    pub fn explicit_child_nodes(&self) -> bool {
        self.explicit_child_nodes
    }

    /// Sets whether descendants must create explicit semantics nodes.
    pub fn set_explicit_child_nodes(
        &mut self,
        explicit_child_nodes: bool,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.explicit_child_nodes == explicit_child_nodes {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.explicit_child_nodes = explicit_child_nodes;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Chainable form of [`Self::set_explicit_child_nodes`].
    #[must_use]
    pub fn with_explicit_child_nodes(mut self, explicit_child_nodes: bool) -> Self {
        self.explicit_child_nodes = explicit_child_nodes;
        self
    }

    /// Returns whether descendant semantics are ignored.
    #[inline]
    pub fn exclude_semantics(&self) -> bool {
        self.exclude_semantics
    }

    /// Sets whether descendant semantics are ignored.
    pub fn set_exclude_semantics(
        &mut self,
        exclude_semantics: bool,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.exclude_semantics == exclude_semantics {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.exclude_semantics = exclude_semantics;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Chainable form of [`Self::set_exclude_semantics`].
    #[must_use]
    pub fn with_exclude_semantics(mut self, exclude_semantics: bool) -> Self {
        self.exclude_semantics = exclude_semantics;
        self
    }

    /// Returns whether user-action semantics are blocked for descendants.
    #[inline]
    pub fn block_user_actions(&self) -> bool {
        self.block_user_actions
    }

    /// Sets whether user-action semantics are blocked for descendants.
    pub fn set_block_user_actions(
        &mut self,
        block_user_actions: bool,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.block_user_actions == block_user_actions {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.block_user_actions = block_user_actions;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Chainable form of [`Self::set_block_user_actions`].
    #[must_use]
    pub fn with_block_user_actions(mut self, block_user_actions: bool) -> Self {
        self.block_user_actions = block_user_actions;
        self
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
        out.field("container", &self.container).default(&false);
        out.field("explicit_child_nodes", &self.explicit_child_nodes)
            .default(&false);
        out.field("exclude_semantics", &self.exclude_semantics)
            .default(&false);
        out.field("block_user_actions", &self.block_user_actions)
            .default(&false);
        out.field("has_semantics", &self.configuration.has_been_annotated())
            .default(&false);
        // The shape of a `GestureDetector`'s action-advertising helper node,
        // so a test asking for a control's own wrapper can leave it out.
        out.field("actions_only", &self.configuration.is_actions_only())
            .default(&false);
        // The shape of a `Focus` widget's focus-state node, left out the same
        // way.
        out.field(
            "focus_state_only",
            &self.configuration.is_focus_state_only(),
        )
        .default(&false);
        // What it annotates (a route's page wrapper's `scopes_route` and `names_route`
        // among it), so the `Configuration` seam sees an annotation the update left behind.
        flui_foundation::inspect::Inspect::inspect(&self.configuration, out);
        // The custom actions added after the configuration's own, by label: whether a gated
        // one is offered is its gate's answer, code this description does not run.
        let gated = self
            .custom_actions
            .iter()
            .map(|action| action.label.as_str())
            .collect::<Vec<&str>>();
        out.field("gated_custom_actions", &gated);
    }
}

impl RenderBox for RenderSemanticsAnnotations {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        *config = self.configuration.clone();
        for (index, action) in self.custom_actions.iter().enumerate() {
            if action.is_offered() {
                config.add_custom_action_as(
                    CustomActionId::at(self.custom_base + index),
                    action.label.as_str(),
                    std::rc::Rc::clone(&action.handler),
                );
            }
        }
        // A configuration that declares itself a boundary (a set, by its size
        // or its collection) stays one whatever the widget's `container`.
        config.set_semantics_boundary(self.container || self.configuration.is_semantics_boundary());
        config.set_explicit_child_nodes(
            self.explicit_child_nodes || self.configuration.has_explicit_child_nodes(),
        );
        config.set_blocks_user_actions(self.block_user_actions);
        if let Some((position, direction)) = &self.scroll {
            let min = position.min_scroll_extent();
            let max = position.max_scroll_extent();
            let pixels = position.pixels();
            config.set_scroll_position(pixels);
            config.set_scroll_axis_direction(*direction);
            config.set_scroll_extent_min(min);
            config.set_scroll_extent_max(max);
            if config.has_action(SemanticsAction::SetNumericValue)
                && let Ok(range) = NumericRange::try_new(
                    pixels.clamp(min, max),
                    min,
                    max,
                    (position.viewport_dimension() * 0.8).max(f64::MIN_POSITIVE),
                )
            {
                config.set_numeric_range(range);
            }
            let (decrease, increase) = match direction.axis() {
                Axis::Vertical => (SemanticsAction::ScrollUp, SemanticsAction::ScrollDown),
                Axis::Horizontal => (SemanticsAction::ScrollLeft, SemanticsAction::ScrollRight),
            };
            if pixels <= min {
                config.remove_action(SemanticsAction::Decrement);
                config.remove_action(if direction.is_reversed() {
                    increase
                } else {
                    decrease
                });
            }
            if pixels >= max {
                config.remove_action(SemanticsAction::Increment);
                config.remove_action(if direction.is_reversed() {
                    decrease
                } else {
                    increase
                });
            }
        }
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.scroll_subscription = None;
        self.invalidation = Some(handle);
        self.subscribe_scroll();
        self.subscribe_refresh();
    }
    fn detach(&mut self) {
        self.invalidation = None;
        self.scroll_subscription = None;
        self.refresh_subscriptions.clear();
    }

    fn excludes_semantics_subtree(&self) -> bool {
        self.exclude_semantics
    }
}

/// A render object that annotates its child's semantics node with an index
/// among its siblings.
///
/// The index is the "12" a screen reader announces in "item 12 of 100", and is
/// **zero-based**, as AccessKit's `position_in_set` is; the platform adapters
/// add one when they hand it to a screen reader.
#[derive(Debug, Clone)]
pub struct RenderIndexedSemantics {
    index: usize,
    has_child: bool,
}

impl RenderIndexedSemantics {
    /// Creates an indexed-semantics render object.
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self {
            index,
            has_child: false,
        }
    }

    /// The zero-based index this node reports.
    #[must_use]
    pub const fn index(&self) -> usize {
        self.index
    }

    /// Sets the index, reporting whether semantics must be republished.
    ///
    /// An unchanged index reports [`RenderUpdateImpact::NONE`](flui_rendering::RenderUpdateImpact::NONE). Index churn is the norm on
    /// a scrolling list (every item's wrapper is rebuilt as the band moves),
    /// so a setter that always marked would republish the whole subtree's
    /// semantics on every frame of a scroll.
    pub fn set_index(&mut self, index: usize) -> flui_rendering::RenderUpdateImpact {
        if self.index == index {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.index = index;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl flui_foundation::inspect::Inspect for RenderIndexedSemantics {
    fn kind(&self) -> &'static str {
        "RenderIndexedSemantics"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("index", &self.index);
    }
}

impl RenderBox for RenderIndexedSemantics {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_position_in_set(self.index);
    }
}

/// A render object that merges all descendant semantics into one node.
#[derive(Debug, Clone, Default)]
pub struct RenderMergeSemantics {
    has_child: bool,
    identifier: Option<std::sync::Arc<str>>,
}

impl RenderMergeSemantics {
    /// The merged node's stable identifier (ADR-0240), if any.
    #[inline]
    pub fn identifier(&self) -> Option<&str> {
        self.identifier.as_deref()
    }

    /// Names the merged node for tests and automation (ADR-0240). The merge is
    /// the boundary that forms the node, so the identifier of a control
    /// assembled from merged parts belongs here: a descendant's own identifier
    /// names the merged node only when this is unset, the first one merged
    /// winning (ADR-0407).
    pub fn set_identifier(
        &mut self,
        identifier: Option<std::sync::Arc<str>>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.identifier == identifier {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.identifier = identifier;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl RenderBox for RenderMergeSemantics {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_merging_semantics_of_descendants(true);
        if let Some(identifier) = &self.identifier {
            config.set_identifier(std::sync::Arc::clone(identifier));
        }
    }
}

impl flui_foundation::inspect::Inspect for RenderMergeSemantics {
    fn kind(&self) -> &'static str {
        "RenderMergeSemantics"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("identifier", &self.identifier)
            .default(&None::<std::sync::Arc<str>>);
    }
}

/// A render object that drops its descendant semantics while leaving layout,
/// paint, and hit testing unchanged.
#[derive(Debug, Clone)]
pub struct RenderExcludeSemantics {
    excluding: bool,
    has_child: bool,
}

impl RenderExcludeSemantics {
    /// Creates an exclude-semantics render object.
    pub const fn new(excluding: bool) -> Self {
        Self {
            excluding,
            has_child: false,
        }
    }

    /// Returns whether descendant semantics are excluded.
    #[inline]
    pub fn excluding(&self) -> bool {
        self.excluding
    }

    /// Sets whether descendant semantics are excluded.
    pub fn set_excluding(&mut self, excluding: bool) -> flui_rendering::RenderUpdateImpact {
        if self.excluding == excluding {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.excluding = excluding;
        flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl Default for RenderExcludeSemantics {
    fn default() -> Self {
        Self::new(true)
    }
}

impl flui_foundation::inspect::Inspect for RenderExcludeSemantics {
    fn kind(&self) -> &'static str {
        "RenderExcludeSemantics"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("excluding", &self.excluding).default(&false);
    }
}

impl RenderBox for RenderExcludeSemantics {
    type Arity = Single;
    type ParentData = BoxParentData;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    flui_rendering::forward_single_child_box_hit_test!();

    fn excludes_semantics_subtree(&self) -> bool {
        self.excluding
    }
}
