//! [`TickerMode`] — pause a subtree's animations without unmounting it.
//!
//! A `TickerMode` mutes every animation controller below it and ANDs its own
//! `enabled` with the ancestor's — a nested enabled `TickerMode` cannot
//! re-enable a disabled ancestor.
//!
//! # How it works
//!
//! FLUI's animated widgets register their
//! `AnimationController` with the ambient [`AnimationRegistry`] a
//! [`AnimationRegistryScope`] hands down. So a `TickerMode` owns a
//! **nested registry**: it attaches a child [`AnimationRegistry`] to the ambient one and
//! provides that child to its subtree, then mutes it while disabled.
//!
//! The AND falls out structurally: a muted registry ticks neither its own
//! controllers nor its children's, so a `TickerMode(true)` nested inside a
//! `TickerMode(false)` never receives the frame it would forward. An inherited
//! effective permission separately lets descendants choose their representation;
//! it does not participate in frame delivery.
//!
//! **The clock keeps running while muted.** A disabled subtree delivers no
//! ticks, and when it
//! is re-enabled its animations catch up to the presentation's virtual time.
//! Muting does not freeze that timeline; pausing the presentation motion clock
//! does.
//!
//! Indicators observe the configured mode during build to retain visible static
//! loading feedback while disabled. This observation does not acquire a registry
//! or control its clock.
//!
//! A manually sampled controller outside the ambient registry is driven by
//! its caller. Without an ambient clock, descendants receive a detached scope:
//! finite runs settle immediately and repeats park until bound.

use flui_animation::{AnimationRegistration, AnimationRegistry};
use flui_foundation::CreationSite;
use flui_view::element::ElementKind;
use flui_view::prelude::*;
use flui_view::{InheritedView, impl_inherited_view};

use flui_view::environment::AnimationRegistryScope;

/// Pauses (or resumes) every animation in its subtree.
///
/// While `enabled` is `false`, descendant animation controllers receive no
/// ticks. **The clock keeps running** — this is a mute button, not a pause
/// button: a re-enabled subtree catches up to the presentation's virtual time,
/// not where it stopped.
/// Nesting composes as an AND — a `TickerMode` inside a disabled one cannot
/// re-enable its subtree.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// let _ = TickerMode::new(Text::new("offscreen")).enabled(false);
/// ```
#[derive(Clone)]
pub struct TickerMode {
    child: BoxedView,
    enabled: bool,
    site: CreationSite,
}

impl TickerMode {
    /// Depend on the configured animation permission of enclosing ticker modes.
    ///
    /// Nested permissions compose as an AND; without a mode this returns true.
    /// This is composition data for choosing a static representation. Binding,
    /// motion policy, clock playback and direct registry muting independently
    /// determine whether time actually advances.
    #[must_use]
    pub fn is_enabled(ctx: &dyn BuildContext) -> bool {
        ctx.depend_on::<TickerModeScope, _>(|scope| scope.enabled)
            .unwrap_or(true)
    }

    /// A ticker scope around `child`. `enabled` defaults to `true`,
    /// so a bare `TickerMode` changes nothing.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            child: BoxedView::new(child.into_view()),
            enabled: true,
            site: CreationSite::here(),
        }
    }

    /// Whether this mode permits delivery to its subtree.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl std::fmt::Debug for TickerMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TickerMode")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl View for TickerMode {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for TickerMode {
    type State = TickerModeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let registry = AnimationRegistry::new();
        registry.set_muted(!self.enabled);
        TickerModeState {
            registry,
            parent: None,
        }
    }
}

/// The state behind [`TickerMode`]: the subtree's nested [`AnimationRegistry`].
/// `pub` because `StatefulView::State` requires it; re-exported with the rest of
/// the crate's widget states.
pub struct TickerModeState {
    registry: AnimationRegistry,
    /// The ambient registry this one is nested under, and the id it holds
    /// there. `None` when no `AnimationRegistryScope` is above or admission was refused —
    /// then `build` supplies a detached scope with missing-clock settlement.
    parent: Option<(AnimationRegistry, AnimationRegistration)>,
}

impl std::fmt::Debug for TickerModeState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TickerModeState")
            .field("muted", &self.registry.is_muted())
            .finish_non_exhaustive()
    }
}

impl TickerModeState {
    /// Re-derive the ambient registry and move this one under it. Idempotent:
    /// re-nesting under the same parent is a no-op.
    fn renest(&mut self, ctx: &dyn LifecycleContext) {
        let ambient = AnimationRegistryScope::maybe_of(ctx);
        let unchanged = self
            .parent
            .as_ref()
            .zip(ambient.as_ref())
            .is_some_and(|((held, _), ambient)| held.is_same(ambient));
        if unchanged {
            return;
        }
        self.unnest();
        let Some(parent) = ambient else {
            return;
        };
        match parent.attach_child(&self.registry) {
            Ok(id) => self.parent = Some((parent, id)),
            Err(error) => tracing::warn!(%error, "ticker mode has no parent clock"),
        }
    }

    fn unnest(&mut self) {
        if let Some((parent, id)) = self.parent.take() {
            parent.detach_child(&id);
        }
    }
}

impl ViewState<TickerMode> for TickerModeState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.renest(ctx);
    }

    /// The ambient registry changed (an ancestor swapped its `AnimationRegistry`, or this
    /// subtree moved): move the nesting with it. Without this the registry-tree
    /// edge, fixed at mount, would outlive the widget-tree relationship it
    /// mirrors — ticked, or starved, by the wrong ancestor forever.
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.renest(ctx);
    }

    /// Re-applies the mute flag; the AND with ancestors is already performed
    /// by the nesting.
    fn did_update_view(&mut self, _old: &TickerMode, new_view: &TickerMode) {
        self.registry.set_muted(!new_view.enabled);
    }

    /// Un-nest: a registry left attached to a live parent would keep ticking a
    /// dead subtree's controllers.
    fn dispose(&mut self) {
        self.unnest();
    }

    /// The subtree sees **this** registry as its ambient `AnimationRegistry`, so every
    /// controller a descendant registers lands here and is muted with it.
    ///
    /// Without an ambient clock, provide an explicitly detached scope rather
    /// than an undriven child registry. Finite runs then settle immediately and
    /// repeats park under the missing-clock contract.
    fn build(&self, view: &TickerMode, ctx: &dyn BuildContext) -> impl IntoView {
        let enabled = TickerMode::is_enabled(ctx) && view.enabled;
        let child = if self.parent.is_none() {
            AnimationRegistryScope::detached(view.child.clone())
        } else {
            AnimationRegistryScope::new(self.registry.clone(), view.child.clone())
        };
        // Keep the wrapper's identity through toggles and missing-clock changes:
        // a permission change updates retained descendants instead of remounting.
        TickerModeScope {
            enabled,
            child: child.into_view().boxed(),
        }
    }
}

/// A derived observation of widget configuration, separate from clock authority.
#[derive(Clone)]
struct TickerModeScope {
    enabled: bool,
    child: BoxedView,
}

impl std::fmt::Debug for TickerModeScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TickerModeScope")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl InheritedView for TickerModeScope {
    type Data = bool;

    fn data(&self) -> &Self::Data {
        &self.enabled
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.enabled != old.enabled
    }
}

impl_inherited_view!(TickerModeScope);
