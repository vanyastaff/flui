//! Typed navigation link widget [`RouteLink`] that prevents open-redirect bugs
//! at compile time by accepting only concrete `R: Routable` route values
//! (`Dioxus#4134`).

use std::fmt;
use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_platform::input::keyboard::NamedKey;
use flui_semantics::SemanticsRole;
use flui_view::element::ElementKind;
use flui_view::handler::{Handler, RefCallback, ref_callback};
use flui_view::prelude::*;
use flui_view::{BoxedView, EventContext, EventOutcome};

use crate::navigator::lifecycle::Terminal;
use crate::{
    Action, ActionOutcome, Actions, ActivateIntent, ActivateLinkIntent, ActivationPressIntent,
    Focus, GestureDetector, Semantics, Shortcuts, SingleActivator,
};

use super::handle::RouterError;
use super::routable::Routable;
use super::router::Router;

/// How a [`RouteLink`] navigates when activated.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LinkMode {
    /// Push the target route onto the stack (`RouterHandle::push`).
    #[default]
    Push,
    /// Replace the top route (`RouterHandle::replace`).
    Replace,
    /// Reconcile the stack to the target route's `to_path` (`RouterHandle::go`).
    Go,
}

/// A typed navigation link that activates a [`Router<R>`] with a concrete `R`
/// value on tap, semantic click, or keyboard Enter/Select, exposing link
/// semantics (`SemanticsRole::Link` + `Semantics::url`).
///
/// Because `to` is typed as `R: Routable` rather than an arbitrary URL string,
/// untrusted strings cannot redirect to external origins (`Dioxus#4134`).
pub struct RouteLink<R: Routable> {
    to: Terminal<R>,
    trail_handler: Terminal<Rc<Handler<R>>>,
    child: BoxedView,
    mode: LinkMode,
    on_refused: Option<RefCallback<RouterError>>,
    site: CreationSite,
}

impl<R: Routable> Drop for RouteLink<R> {
    fn drop(&mut self) {
        let to = self.to.withdraw();
        let trail_handler = self.trail_handler.withdraw();
        let on_refused = Terminal::new(self.on_refused.take());
        drop((to, trail_handler, on_refused));
    }
}

impl<R: Routable> Clone for RouteLink<R> {
    fn clone(&self) -> Self {
        Self {
            to: Terminal::new((*self.to).clone()),
            trail_handler: Terminal::new(Rc::clone(&self.trail_handler)),
            child: self.child.clone(),
            mode: self.mode,
            on_refused: self.on_refused.clone(),
            site: self.site,
        }
    }
}

impl<R: Routable> fmt::Debug for RouteLink<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RouteLink")
            .field("to", &self.to.to_path().as_str())
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl<R: Routable> RouteLink<R> {
    /// Create a typed link that pushes `to` onto the nearest ancestor
    /// [`Router<R>`] when activated.
    #[must_use]
    #[track_caller]
    pub fn new(to: R, child: impl IntoView) -> Self {
        let trail_handler = Rc::new(Handler::new(to.clone()));
        Self {
            to: Terminal::new(to),
            trail_handler: Terminal::new(trail_handler),
            child: child.into_view().boxed(),
            mode: LinkMode::Push,
            on_refused: None,
            site: CreationSite::here(),
        }
    }

    /// Set how this link edits the router stack when activated.
    #[must_use]
    pub const fn mode(mut self, mode: LinkMode) -> Self {
        self.mode = mode;
        self
    }

    /// Navigate with [`RouterHandle::go`](super::RouterHandle::go) instead of
    /// `push`.
    #[must_use]
    pub const fn go(mut self) -> Self {
        self.mode = LinkMode::Go;
        self
    }

    /// Navigate with [`RouterHandle::replace`](super::RouterHandle::replace)
    /// instead of `push`.
    #[must_use]
    pub const fn replace(mut self) -> Self {
        self.mode = LinkMode::Replace;
        self
    }

    /// Observe a refusal (such as `RouterError::Refused` or
    /// `RouterError::Blocked`) if the router refuses this link's navigation.
    /// Receives `&mut EventContext<'_>` so the callback may mutate signals.
    #[must_use]
    #[track_caller]
    pub fn on_refused<O: EventOutcome>(
        mut self,
        hook: impl Fn(&mut EventContext<'_>, &RouterError) -> O + 'static,
    ) -> Self {
        self.on_refused = Some(ref_callback(hook));
        self
    }

    /// Whether the nearest ancestor [`Router<R>`]'s current route equals
    /// `target`.
    ///
    /// Subscribes `ctx` to router stack edits so persistent navigation shells
    /// rebuild automatically when the active route changes.
    #[must_use]
    pub fn is_active(ctx: &dyn BuildContext, target: &R) -> bool {
        let Ok(router) = Router::<R>::of(ctx) else {
            return false;
        };
        router.watch(ctx);
        router.current().is_some_and(|current| current == *target)
    }
}

#[derive(Clone)]
struct ActivateRouteLink {
    activate: Rc<dyn Fn(&mut EventContext<'_>)>,
}

impl Action<ActivateLinkIntent> for ActivateRouteLink {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ActivateLinkIntent) -> ActionOutcome {
        (self.activate)(ctx);
        ActionOutcome::Performed
    }
}

impl<R: Routable> View for RouteLink<R> {
    flui_view::__adopt_element!(flui_view::element::StatelessElement<Self>);

    fn create_element(self: Rc<Self>) -> ElementKind {
        ElementKind::stateless(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// Declines button activation intents (`ActivateIntent`,
/// `ActivationPressIntent`) on a focused link so Space neither activates the
/// link nor bubbles to an enclosing control (matching `linked_text.rs`).
#[derive(Clone, Copy)]
struct DeclineActivation;

impl Action<ActivateIntent> for DeclineActivation {
    fn is_enabled(&self, _intent: &ActivateIntent) -> bool {
        false
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        ActionOutcome::NotPerformed
    }
}

impl Action<ActivationPressIntent> for DeclineActivation {
    fn is_enabled(&self, _intent: &ActivationPressIntent) -> bool {
        false
    }

    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        _intent: &ActivationPressIntent,
    ) -> ActionOutcome {
        ActionOutcome::NotPerformed
    }
}

impl<R: Routable> StatelessView for RouteLink<R> {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let router = Router::<R>::of(ctx).ok();
        let trail_handler = Rc::clone(&self.trail_handler);
        let mode = self.mode;
        let on_refused = self.on_refused.clone();
        let tap_label = self.to.to_path().to_string();

        let activate: Rc<dyn Fn(&mut EventContext<'_>)> =
            Rc::new(move |ctx: &mut EventContext<'_>| {
                let Some(router) = &router else {
                    return;
                };
                // Record the link's creation site under the application's route
                // type `R` in the development-agent trail (ADR-0496 §1-§2).
                let to = trail_handler.enter(ctx);
                let result = match mode {
                    LinkMode::Push => router.push(to.clone()),
                    LinkMode::Replace => router.replace(to.clone()),
                    LinkMode::Go => router.go(to.to_path().as_str()),
                };
                if let Err(err) = result
                    && let Some(hook) = &on_refused
                {
                    hook(ctx, &err);
                }
            });

        let tap_activate = Rc::clone(&activate);
        let click_activate = Rc::clone(&activate);
        let gesture = GestureDetector::new()
            .on_tap(move |ctx| tap_activate(ctx))
            .child(self.child.clone());

        let open = |key| SingleActivator::named(key).allow_repeats(false);
        let focusable = Actions::new(
            Shortcuts::new(Focus::new(gesture))
                .shortcut(open(NamedKey::Enter), ActivateLinkIntent)
                .shortcut(open(NamedKey::Select), ActivateLinkIntent),
        )
        .action::<ActivateLinkIntent>(ActivateRouteLink { activate })
        .action::<ActivateIntent>(DeclineActivation)
        .action::<ActivationPressIntent>(DeclineActivation);

        Semantics::new()
            .role(SemanticsRole::Link)
            .url(tap_label)
            .on_click(move |ctx| click_activate(ctx))
            .merging_descendants()
            .child(focusable)
    }
}
