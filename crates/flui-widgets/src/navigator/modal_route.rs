//! [`ModalRoute`] — a [`TransitionRoute`] that covers the screen with a barrier
//! and a page.
//!
//! Ported under ADR-0020. **Private:** no `PageRoute`, no `PopupRoute`, no public API.
//!
//! # What this layer provides
//!
//! Three things arrive with this layer, and only these three are claimed:
//!
//! 1. **`maintain_state`**, written onto the route's overlay entry. Now real,
//!    because `Overlay` honours it. A covered modal with `maintain_state == false`
//!    is *unmounted*; its subtree state is destroyed and rebuilt fresh when it is
//!    uncovered.
//! 2. **`offstage`**. The page keeps its real geometry but is not painted,
//!    hit-tested or announced — [`Offstage`] over the fixed `RenderOffstage`.
//! 3. **`changed_internal_state`**, which rebuilds *this route's* overlay entry and
//!    republishes `maintain_state`. It does **not** rebuild the navigator.
//!
//! ADR-0021 added the fourth: **`offstage` swaps the animation proxies** to
//! fixed normalized end / fixed normalized start, so an offstage route's builders lay it out
//! at its *final* position. That is what lets `HeroController` read a flight's
//! destination one frame early.
//!
//! # One overlay entry, not two
//!
//! FLUI's navigator keys **one** entry per route (see `overlay_route.rs`), so this
//! route builds a `Stack[barrier, page]` into a single entry rather than separate
//! barrier and page entries. The three properties the overlay reads live on that
//! one entry: `opaque`, `maintain_state` and `mark_needs_build()`.
//!
//! The barrier sits below the page either way, so paint and hit-test order are
//! unchanged. Two costs, both recorded: a rebuild for the barrier alone builds
//! the route's scope and transitions again (its page is kept, see
//! [`ModalScopeState`]), and a covered `maintain_state` route keeps its barrier
//! subtree mounted (the barrier is stateless).
//!
//! # Current limits
//!
//! * **Per-route `FocusScope` — landed (ADR-0026).** The page is wrapped in
//!   `FocusScope::with_external_node` and the current route's scope is installed
//!   through the enclosing scope's first-focus history chain. Only the current
//!   route's scope admits focus (the navigator enables the new top first, then
//!   disables the others), a navigator's first route takes no focus until the
//!   first Tab, and the scope answers `BackIntent` (pop) and, for a dismissible
//!   barrier, `DismissIntent` (`route_keys.rs`). Still absent:
//!   `traversalEdgeBehavior` (no node-layer flag) and a `requestFocus = false`
//!   opt-out.
//! * **Routes beneath are hidden from semantics.** A non-opaque modal route (a
//!   popup) is [`NavigatorRoute::is_modal`], so its overlay entry hides every
//!   entry below it from assistive technology while it is onstage
//!   (`OnstagePlan::semantics_blocked`). An opaque one leaves both pages
//!   reachable through its transition and then covers the one beneath.
//! * **A dismissible barrier is a button where the screen reader dismisses
//!   through it.** Under the Android, iOS and macOS conventions
//!   (`PlatformConvention`), as Flutter 3.50.1's `ModalBarrier` publishes
//!   it, the dismissible barrier of a route that is not opaque publishes one
//!   node: a button named by the localized
//!   `WidgetsLocalizations::modal_barrier_dismiss_label` ("Dismiss"), or by
//!   `menu_dismiss_label` for a menu, whose click is the barrier's tap and pops the route with no
//!   value. The page carries a reading rank and the barrier none, so a
//!   screen reader reaches the page first and the barrier last. FLUI's
//!   semantics has no dismiss action, so the click is the node's one action
//!   (`docs/gaps.md`, "Accessibility bridge fidelity"). Under other
//!   conventions a screen-reader user closes the route with Escape
//!   (`DismissIntent`), and the barrier publishes nothing; nor does one that
//!   is not dismissible, or one an opaque page covers.
//! * **A barrier that is not dismissible answers a tap with the system's alert**
//!   (`refused_tap`), unless an opaque page covers it.
//! * **A dismissible barrier pops only its own route.** Its tap, and so its
//!   node's click, pops through the route's `PageHandle`, which refuses while
//!   another route is on top (a page pushed over a popup, still entering) and
//!   once the route has popped. From the pop on, while the route leaves, the
//!   barrier publishes no node (`TransitionHandle::is_active`, the edge
//!   Flutter 3.50.1's barrier reads as `animation.isForwardOrCompleted`),
//!   where Flutter's `IgnorePointer` keeps the node with its label and drops
//!   only its pointer actions. It still absorbs pointers until the route is
//!   removed, as every barrier does here, where Flutter's `IgnorePointer`
//!   lets them through to the route below.
//! * **No `filter` / `BackdropFilter`, and no cached modal scope.**

// `ModalRoute` is private; `PageRoute` / `PopupRoute` are its production
// consumers and do not surface every knob. `ModalHandle::set_offstage` in
// particular has no public caller until `Hero` drives it.

use std::any::Any;
use std::cell::Cell;
#[expect(
    clippy::disallowed_types,
    reason = "keys are hero tags, supplied by the application"
)]
use std::collections::HashMap;
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use std::cell::OnceCell;

use flui_animation::{Animation, Curve, ProxyAnimation, curves};
use flui_foundation::{ChangeNotifier, Listenable};
use flui_painting::styling::Color;
use flui_view::prelude::*;
use flui_view::{AnimatedView, BoxedView, ViewExt, impl_animated_view};
use std::cell::RefCell;

use super::anchored_page::{AnchoredPage, PageAnchor};
use super::back_gesture::BackGestureDetector;
use super::binding::{HookLookup, RouteBindingSlot, TransitionGroup};
use super::hero::{HeroHandle, HeroRegistry, HeroScope, HeroTag};
use super::local_history::{LocalHistoryHandle, LocalHistoryRegistry, LocalHistoryScope};
use super::navigator::NavigatorHandle;
use super::overlay_route::{
    NavigatorRoute, RouteAnimation, RouteContentBuilder, RoutePageBuilder, RouteTransitionsBuilder,
};
use super::page_handle::{PageHandle, PageScope};
use super::page_transitions::{AdoptedTransition, transitions_of};
use super::pop_scope::{PopEntryRegistry, PopEntryScope, PopOutcome};
use super::refused_tap::RefusedTap;
use super::route::{PushCompletion, Route, RouteId, RouteSettings};
use super::route_keys::RouteKeys;
use super::subtree::{RouteSubtreeAnchor, RouteSubtreeCell};
use super::transition_route::{
    TransitionHandle, TransitionRoute, unit_end_animation, unit_start_animation,
};
use flui_interaction::focus::{FocusScopeNode, TraversalEdgeBehavior};

use flui_objects::StackFit;
use flui_platform::TargetPlatform;
use flui_semantics::SemanticsRole;
use flui_view::environment::PlatformConvention;

use crate::localization::{
    BoxedWidgetsLocalizations, DefaultWidgetsLocalizations, WidgetsLocalizations,
};
use crate::{
    AbsorbPointer, AnimatedBuilder, ColoredBox, FocusScope, GestureDetector, Offstage, Semantics,
    SizedBox, Stack, TapRegionScope,
};

/// Places the focus as a popup over the page closes; `false` leaves it to the
/// route.
type RegainFocus = Rc<dyn Fn() -> bool>;

/// Wraps or replaces a route's barrier: given the route's primary animation
/// and the barrier the route built (its colour, its dismissal and its
/// semantics), returns the barrier to show.
pub(crate) type RouteBarrierBuilder =
    Rc<dyn Fn(&dyn BuildContext, &RouteAnimation, BoxedView) -> BoxedView>;

/// The string of the [`WidgetsLocalizations`] that names a dismissible
/// barrier's semantics node. One byte, so it packs beside the route's flags:
/// the perf scenarios' baselines hold the route's size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BarrierName {
    /// `modal_barrier_dismiss_label` ("Dismiss"), Flutter 3.50.1's
    /// `DialogRoute` default.
    Dismiss,
    /// `menu_dismiss_label` ("Dismiss menu"), Flutter 3.50.1's `showMenu`.
    DismissMenu,
}

impl BarrierName {
    fn text(self, localizations: &dyn WidgetsLocalizations) -> &'static str {
        match self {
            Self::Dismiss => localizations.modal_barrier_dismiss_label(),
            Self::DismissMenu => localizations.menu_dismiss_label(),
        }
    }
}

/// The curve the barrier's colour fades in along (Flutter's
/// `ModalRoute.barrierCurve` default, `Curves.ease`).
const BARRIER_CURVE: flui_animation::Cubic = curves::EASE;

/// The reading rank of the page of a route whose barrier may publish a node: the page is read
/// before the barrier, which the `Stack` holds first to paint it below.
const MODAL_SCOPE_RANK: i32 = -1;

/// Whether a dismissible barrier publishes its semantics node under
/// `platform`'s conventions: on Android, iOS and macOS, as Flutter 3.50.1's
/// `ModalBarrier` does. Elsewhere a screen-reader user closes a modal with
/// Escape, which the route answers as `DismissIntent` (`route_keys.rs`), and
/// a whole-window button behind the dialog would only be one more stop.
fn platform_dismisses_through_barrier(platform: TargetPlatform) -> bool {
    matches!(
        platform,
        TargetPlatform::Android | TargetPlatform::iOS | TargetPlatform::MacOS
    )
}

/// Whether a barrier still answers for its route, with a semantics node or an
/// alert: the route has not popped ([`TransitionHandle::is_active`]). A tap that
/// dismisses needs no such check: it pops through the route's own
/// [`PageHandle`], which refuses a route that has popped.
fn barrier_is_live(transition: Option<&TransitionHandle>) -> bool {
    transition.is_some_and(TransitionHandle::is_active)
}

/// The default transitions builder: a jump cut.
pub(crate) fn default_transitions_builder() -> RouteTransitionsBuilder {
    Rc::new(|_ctx, _animation, _secondary, child| child)
}

/// The mutable half a `ModalRoute` shares with its content builder and its
/// binding. The builder is an `Rc<dyn Fn>` installed in the overlay entry and
/// outlives every borrow of the route, so nothing it reads can live on `self`.
struct ModalInner {
    /// Whether the route is forced offstage.
    offstage: Cell<bool>,
    /// Whether a covered route keeps its subtree mounted.
    maintain_state: Cell<bool>,
    /// Whether a tap on the barrier pops the route.
    ///
    /// Fixed after construction. A cell here only because `ModalInner` is `Rc`-shared
    /// with the content builder from the moment the route is constructed, so a
    /// `.barrier_dismissible(true)` builder cannot reach it through `&mut`.
    barrier_dismissible: Cell<bool>,
    /// Whether this route opts into the edge-swipe-back gesture substrate
    /// (`back_gesture.rs`). Default `false` — see `PageRoute::back_gesture`'s
    /// doc for why. Set only before the route is pushed, exactly like
    /// `maintain_state`/`barrier_dismissible`: toggling it mid-life is not a
    /// supported path, so the detector wrapper's presence in the built tree
    /// never flips (`ModalScopeState::build` reads it once per build, but the
    /// value itself never changes after construction).
    back_gesture_enabled: Cell<bool>,
    /// The barrier colour. Transparent, the default, means an invisible
    /// barrier that still absorbs pointers.
    ///
    /// A colour and not an `Option`: the barrier paints nothing for a
    /// transparent one either way, and the option's tag would cost every route
    /// a word (the perf scenarios' baselines hold this struct's size).
    barrier_color: Cell<Color>,
    /// The string that names a dismissible barrier's semantics node, read
    /// where the barrier is built so a route reads no localizations before
    /// then. Set only before the route is pushed, as `barrier_dismissible`.
    barrier_name: Cell<BarrierName>,
    /// Wraps the barrier the route builds, when the application gave one.
    /// Boxed so the unset slot costs one word: the perf scenarios' baselines
    /// hold this struct's size. Taken out in `Drop` with the other values the
    /// application owns.
    barrier_builder: Cell<Option<Box<RouteBarrierBuilder>>>,
    /// Where the page hangs from; `None` for a page that places itself.
    anchor: RefCell<Option<Rc<PageAnchor>>>,
    /// Whether an anchored page stays in the overlay ([`PopupRoute::inside_window`](super::PopupRoute::inside_window)).
    inside_window: Cell<bool>,

    /// Builds the page.
    page: super::lifecycle::Terminal<RoutePageBuilder>,
    /// Builds the transitions, defaulting to a jump cut. A cell because the
    /// content closure captures `inner` at construction, before a
    /// `.transitions(…)` builder can run.
    transitions: super::lifecycle::Terminal<RefCell<RouteTransitionsBuilder>>,
    /// Set once, immediately after the `TransitionRoute` is constructed. The
    /// content builder is `Rc`-captured *before* that route exists, so the two
    /// cannot be wired the other way round.
    ///
    /// It carries both animations the page and transitions builders read, and the
    /// [`RouteBindingSlot`] `changed_internal_state` writes through.
    transition: OnceCell<TransitionHandle>,

    /// One notifier the modal scope subscribes to, fed by *both* animations.
    ///
    /// `flui_foundation::Listenable` has no `merge`, so a relay stands in, and it
    /// has the property `AnimatedView` needs: the same
    /// object every time `listenable()` is called, even though the `ModalScope`
    /// view is rebuilt on every overlay-entry build.
    relay: super::lifecycle::Terminal<Rc<ChangeNotifier>>,
    /// The relay's subscriptions to the two animations, opened in `install` and
    /// closed in `dispose`. `Listenable` has no `Drop`-based unsubscribe.
    relay_subscriptions: RefCell<Vec<flui_foundation::Subscription>>,

    /// The primary animation proxy.
    ///
    /// **This — not the controller — is what the page and transitions builders
    /// see.** Its parent is the `TransitionRoute` controller normally, and an
    /// fixed normalized end animation while the route is [`offstage`](Self::offstage).
    /// That swap is the entire reason an offstage route lays out at its
    /// *final* geometry rather than wherever its entrance transition happens to be:
    /// `HeroController` measures the destination one frame before the flight.
    primary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
    /// The secondary animation proxy.
    ///
    /// Parent is the `TransitionRoute` secondary train, or an fixed normalized start
    /// animation while offstage — an offstage route must not be pushed aside by
    /// whatever sits above it either.
    secondary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,

    /// The route's page subtree, owned from construction and filled while the
    /// page is mounted. ADR-0021, seam 4.
    subtree: RouteSubtreeCell,

    /// Every `Hero` mounted in this route's page, by tag. FLUI's heroes register
    /// themselves into this one, so no element walk and no downcast is ever
    /// needed. ADR-0021
    heroes: super::lifecycle::Terminal<HeroRegistry>,

    /// Every `PopScope` mounted in this route's page. Consulted by
    /// [`Route::vetoes_pop`] and notified from [`Route::on_pop_invoked`].
    pop_entries: super::lifecycle::Terminal<PopEntryRegistry>,

    /// This route's local-history stack. While non-empty, a pop removes the most recent
    /// entry instead of the route (ADR-0025).
    local_history: super::lifecycle::Terminal<LocalHistoryRegistry>,

    /// The per-route focus scope. The page is wrapped in a `FocusScope::with_external_node`
    /// over this, and the route lifecycle promotes it through native
    /// first-focus history while the route is current.
    focus_scope: super::lifecycle::Terminal<Rc<FocusScopeNode>>,

    /// Whether the route has been the top route before. Its first entry is a
    /// provisional focus (an `autofocus` control may replace it); a return to
    /// it restores the focus the user left, which is final.
    entered: Cell<bool>,

    /// For a page that shows what is on the page around the navigator
    /// ([`PageRoute::showing_host`](super::PageRoute::showing_host)): where
    /// the focus goes when a popup over it closes.
    host: OnceCell<RegainFocus>,

    /// Ambient [`InheritedTheme`](crate::InheritedTheme) overrides captured
    /// from the context that opened a popup, replayed above the route's scope.
    captured_themes: OnceCell<Box<super::inherited_theme::CapturedThemes>>,
}

impl Drop for ModalInner {
    fn drop(&mut self) {
        let page = self.page.withdraw();
        let transitions = self.transitions.withdraw();
        let transition = super::lifecycle::Terminal::new(self.transition.take());
        let relay = self.relay.withdraw();
        let subscriptions =
            super::lifecycle::RetiredValues(std::mem::take(self.relay_subscriptions.get_mut()));
        let primary = self.primary.withdraw();
        let secondary = self.secondary.withdraw();
        let heroes = self.heroes.withdraw();
        let pop_entries = self.pop_entries.withdraw();
        let local_history = self.local_history.withdraw();
        let focus_scope = self.focus_scope.withdraw();
        let barrier_builder = super::lifecycle::Terminal::new(self.barrier_builder.take());
        drop((
            barrier_builder,
            page,
            transitions,
            transition,
            relay,
            subscriptions,
            primary,
            secondary,
            heroes,
            pop_entries,
            local_history,
            focus_scope,
        ));
    }
}

impl ModalInner {
    /// The barrier's colour, faded in along the route's primary animation
    /// through [`BARRIER_CURVE`]: transparent before the route enters, `color`
    /// once it has, and back out as it leaves (Flutter's `ModalRoute`
    /// barrier). Only this fill rebuilds on a tick.
    ///
    /// Under an opaque route that has entered, the page covers the barrier, so
    /// it paints nothing: Flutter's overlay skips the barrier entry beneath an
    /// opaque page entry, and this route keeps both in one entry.
    fn barrier_fill(&self, color: Color) -> BoxedView {
        let animation = Rc::clone(&*self.primary);
        let listenable: Rc<dyn Listenable> = Rc::clone(&*self.primary) as Rc<dyn Listenable>;
        let transition = self.transition.get().cloned();
        AnimatedBuilder::new(listenable, move || {
            let value = animation.value().clamp(0.0, 1.0);
            let covered =
                value >= 1.0 && transition.as_ref().is_some_and(TransitionHandle::is_opaque);
            let progress = BARRIER_CURVE.transform(value);
            let faded = color.with_opacity(f64::from(color.opacity()) * progress);
            if covered || faded.is_transparent() {
                SizedBox::expand().boxed()
            } else {
                ColoredBox::new(faded).boxed()
            }
        })
        .boxed()
    }

    /// Build the modal barrier from the primitives FLUI has.
    ///
    /// `!offstage` gates the barrier — an offstage route must not eat pointers.
    ///
    /// The [`AbsorbPointer`] is what makes the barrier a barrier: it is hit within
    /// its own bounds whether or not it has a child, so a *colourless* barrier
    /// still stops the pointer reaching the routes beneath. Giving it a
    /// `ColoredBox` child instead would have blocked pointers too — that box is
    /// itself hit-testable — but only when `barrier_color` is set, which is not the
    /// contract. (Found by red-check: with `absorbing(false)` and a colour, every
    /// test stayed green.)
    fn build_barrier(&self, ctx: &dyn BuildContext, page: Option<PageHandle>) -> BoxedView {
        if self.offstage.get() {
            return AbsorbPointer::new().absorbing(false).boxed();
        }
        let barrier = self.default_barrier(ctx, page);
        // The builder is cloned out of its cell before it runs, so a builder
        // that panics leaves it in place for the next build.
        let held = self.barrier_builder.take();
        let builder = held.as_deref().cloned();
        self.barrier_builder.set(held);
        match builder {
            Some(builder) => {
                let animation: RouteAnimation = Rc::clone(&*self.primary) as RouteAnimation;
                builder(ctx, &animation, barrier)
            }
            None => barrier,
        }
    }

    /// The barrier the route builds from its colour and dismissal: what a
    /// [`barrier_builder`](ModalRoute::barrier_builder) receives.
    fn default_barrier(&self, ctx: &dyn BuildContext, page: Option<PageHandle>) -> BoxedView {
        let dismissible = self.barrier_dismissible.get();
        let mut barrier = AbsorbPointer::new().absorbing(true);
        let color = self.barrier_color.get();
        if !color.is_transparent() {
            barrier = barrier.child(self.barrier_fill(color));
        }

        if !dismissible {
            let barrier = barrier.boxed();
            if !self.barrier_answers_a_tap() {
                return barrier;
            }
            return RefusedTap {
                is_live: barrier_is_live(self.transition.get()),
                barrier,
            }
            .boxed();
        }

        // The tap pops this route through its own `PageHandle`, which refuses while another
        // route is on top (a page pushed over the popup, still entering) and once this route
        // has popped (it is no longer present, and the route below is current), so a tap or a
        // click on a leaving or covered barrier pops nothing. The node publishes only until
        // the route pops, the edge Flutter 3.50.1's barrier reads as
        // `animation.isForwardOrCompleted`: `ModalRoute::did_pop` rebuilds the entry, so this
        // build sees the pop. The detector publishes its tap as a click, which the barrier's
        // node takes as its own action, so assistive technology dismisses through this same
        // callback.
        let live = barrier_is_live(self.transition.get());
        let detector = GestureDetector::new()
            .on_tap(move |_ctx| {
                if let Some(page) = &page {
                    page.maybe_pop();
                }
            })
            .child(barrier);
        self.barrier_semantics(ctx, live).child(detector).boxed()
    }

    /// Whether a tap reaches this route's barrier and does something: it
    /// dismisses the route, or is refused with the system's alert. An opaque
    /// page covers a barrier that only refuses.
    fn barrier_answers_a_tap(&self) -> bool {
        self.barrier_dismissible.get()
            || !self
                .transition
                .get()
                .is_some_and(TransitionHandle::is_opaque)
    }

    /// Whether this route's barrier can publish a semantics node: it is
    /// dismissible and the route is not opaque. Fixed for the route's life, so
    /// the [`MODAL_SCOPE_RANK`] wrapper this decides never comes or goes
    /// under a mounted page.
    ///
    /// An opaque route's page covers its barrier: Flutter's overlay stops
    /// building the barrier entry beneath an opaque page entry once it has
    /// entered, and this route keeps both in one entry.
    fn barrier_may_publish(&self) -> bool {
        self.barrier_dismissible.get()
            && !self
                .transition
                .get()
                .is_some_and(TransitionHandle::is_opaque)
    }

    /// Whether this route's barrier publishes its node under the platform
    /// conventions at `ctx`.
    fn barrier_publishes(&self, ctx: &dyn BuildContext) -> bool {
        self.barrier_may_publish()
            && platform_dismisses_through_barrier(PlatformConvention::of(ctx))
    }

    /// `scope` ordered before the barrier's node: for a route whose barrier may
    /// publish one, wrapped in a semantics annotation that adds no node and
    /// carries [`MODAL_SCOPE_RANK`], so the page reads before the barrier.
    fn ordered_scope(self: &Rc<Self>) -> BoxedView {
        let scope = self.build_scope();
        if !self.barrier_may_publish() {
            return scope;
        }
        Semantics::new()
            .reading_rank(MODAL_SCOPE_RANK)
            .child(scope)
            .boxed()
    }

    /// The semantics over a dismissible barrier's gesture detector: while the
    /// barrier is `live` and on the platforms whose screen readers dismiss
    /// through it, one node, a button named by
    /// [`barrier_label_at`](Self::barrier_label_at) whose click is the
    /// detector's tap; otherwise an annotation that adds nothing, kept so the
    /// detector's place in the tree does not depend on the platform or the pop.
    ///
    /// The page has a lower reading rank and is read first
    /// ([`ordered_scope`](Self::ordered_scope)).
    fn barrier_semantics(&self, ctx: &dyn BuildContext, live: bool) -> Semantics {
        if !live || !self.barrier_publishes(ctx) {
            return Semantics::new();
        }
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label(self.barrier_label_at(ctx))
            // Escape does the same without the focus, which stays in the page (`route_keys.rs`).
            .keyboard_shortcut("Escape")
    }

    /// The route's barrier string of the [`WidgetsLocalizations`] at `ctx`
    /// ("Dismiss" unless a menu set another).
    fn barrier_label_at(&self, ctx: &dyn BuildContext) -> Rc<str> {
        let name = self.barrier_name.get();
        Rc::from(BoxedWidgetsLocalizations::maybe_of(ctx).map_or_else(
            || name.text(&DefaultWidgetsLocalizations),
            |boxed| name.text(&**boxed),
        ))
    }

    /// Build the modal scope, without `Semantics` or a primary scroll controller.
    ///
    /// The `Offstage` wraps the whole scope — so an offstage route's transitions
    /// still run, its page still lays out at real size, and nothing of it paints.
    /// Inside it, `FocusScope::with_external_node` over
    /// [`focus_scope`](Self::focus_scope): heroes, text fields and `Focus`
    /// widgets in the page attach under the route's own scope. Tab stays within a
    /// dialog or a menu and goes on from a page to what is around its navigator
    /// (ADR-0026).
    fn build_scope(self: &Rc<Self>) -> BoxedView {
        let scope = match self.transition.get() {
            Some(transition) => ModalScope {
                shows_host: self.host.get().is_some(),
                page: super::lifecycle::Terminal::new(Rc::clone(&self.page)),
                transitions: super::lifecycle::Terminal::new(Rc::clone(
                    &self.transitions.borrow_mut(),
                )),
                transition: super::lifecycle::Terminal::new(transition.clone()),
                primary: super::lifecycle::Terminal::new(Rc::clone(&self.primary)),
                secondary: super::lifecycle::Terminal::new(Rc::clone(&self.secondary)),
                relay: super::lifecycle::Terminal::new(Rc::clone(&self.relay)),
                subtree: self.subtree.clone(),
                heroes: super::lifecycle::Terminal::new(self.heroes.clone()),
                pop_entries: super::lifecycle::Terminal::new(self.pop_entries.clone()),
                local_history: super::lifecycle::Terminal::new(self.local_history_handle()),
                back_gesture_enabled: self.back_gesture_enabled.get(),
                anchor: self.anchor.borrow().clone(),
                inside_window: self.inside_window.get(),
                page_generation: transition
                    .binding()
                    .map_or(0, |binding| binding.page_generation()),
            }
            .boxed(),
            // Unreachable in a pushed route: `install()` seeds the `OnceCell`
            // before the overlay ever builds this entry.
            None => SizedBox::shrink().boxed(),
        };

        Offstage::new()
            .offstage(self.offstage.get())
            .child(RouteKeys {
                dismissible: self.barrier_dismissible.get(),
                scope: FocusScope::with_external_node(Rc::clone(&self.focus_scope), scope).boxed(),
            })
            .boxed()
    }

    /// Make this route's scope the traversal boundary and move the keyboard
    /// focus into it, so focus lands in the current route. The scope itself resolves its owning
    /// presentation and updates enclosing-scope history; there is no global
    /// active-scope override.
    fn activate_focus_scope(&self, take_focus: bool) {
        let first_entry = !self.entered.replace(true);
        if !take_focus {
            return;
        }
        if self.host.get().is_some_and(|regain| regain()) {
            return;
        }
        let _ = if first_entry {
            self.focus_scope.set_provisional_first_focus()
        } else {
            self.focus_scope.set_first_focus()
        };
    }

    /// The page-facing local-history capability: the registry plus this
    /// route's `changed_internal_state`, owed on the empty↔non-empty edges.
    fn local_history_handle(self: &Rc<Self>) -> LocalHistoryHandle {
        let inner = Rc::clone(self);
        LocalHistoryHandle::new(
            self.local_history.clone(),
            Rc::new(move || changed_internal_state(&inner)),
        )
    }

    /// Repoint both proxies at whatever [`offstage`](Self::offstage) currently
    /// implies — hoisted out of the `offstage` setter so `install()` can run it
    /// too.
    ///
    /// `install()` needs them because a route may be forced offstage before it is
    /// pushed: `ModalHandle` is minted from the *unpushed* route, and
    /// `changed_internal_state` returns early when there is no binding yet. Without
    /// this call the proxies would be seeded from the controller and never swapped.
    fn sync_animation_proxies(&self) {
        let offstage = self.offstage.get();
        let transition = self.transition.get();

        self.primary.set_parent(if offstage {
            unit_end_animation()
        } else {
            transition.map_or_else(unit_start_animation, TransitionHandle::primary_animation)
        });

        self.secondary.set_parent(if offstage {
            unit_start_animation()
        } else {
            transition.map_or_else(unit_start_animation, |transition| {
                transition.secondary_animation() as std::rc::Rc<dyn Animation<f64>>
            })
        });
    }

    /// Point the relay at both **proxies**. Called from `install()`.
    ///
    /// The proxies, not the controller: `ProxyAnimation::set_parent` moves the
    /// listeners with it *and* notifies them, so an offstage swap rebuilds the scope
    /// by itself. That is what carries the completed animation into the
    /// transitions within the same frame. (Nothing ticks an offstage route
    /// afterwards — its parent is a constant — which is fine: there is nothing
    /// left to animate.)
    fn open_relay(self: &Rc<Self>) {
        let animations: [RouteAnimation; 2] = [
            Rc::clone(&self.primary) as RouteAnimation,
            Rc::clone(&self.secondary) as RouteAnimation,
        ];
        let mut subscriptions = self.relay_subscriptions.borrow_mut();
        for animation in animations {
            let relay = Rc::clone(&self.relay);
            let subscription = animation.listen(std::rc::Rc::new(move || relay.notify_listeners()));
            subscriptions.push(subscription);
        }
    }

    /// Drop them again. Called from `dispose()`, **before** the controller is.
    fn close_relay(&self) {
        drop(
            self.relay_subscriptions
                .borrow_mut()
                .drain(..)
                .collect::<Vec<_>>(),
        );
    }
}

// ============================================================================
// ModalScope — the animation-driven half of the entry
// ============================================================================

/// The modal scope: rebuilds the route's transitions when either animation
/// ticks, around a page it builds once.
///
/// The page and the scopes around it are built into one [`BoxedView`] when the
/// scope first builds and again only when the navigator rebuilds its pages
/// (Flutter's `_ModalScopeState._page`, dropped on `changedExternalState`): a
/// new `ModalScope` from a push, a pop or an offstage change keeps it. A tick
/// offers the transitions that same view, so
/// the page's element finds it unchanged and builds nothing below it. A page
/// builder that reads an animation's value therefore reads it once: a page that
/// follows the animation does it with an [`AnimatedView`] of its own, as in
/// Flutter.
///
/// The builder runs in a `RoutePage` element below the route's subtree anchor,
/// hero, pop-entry and local-history scopes, so its `ctx` finds them, and the
/// dependencies the page registers rebuild the page alone.
///
/// An [`AnimatedView`] — the framework subscribes to
/// [`listenable`](AnimatedView::listenable) on mount and unsubscribes on unmount.
/// `AnimatedBuilder` could not be used: its builder takes no `BuildContext`, and
/// the page builder needs one.
struct ModalScope {
    /// Whether the page is part of the one around the navigator, and so has
    /// no heroes, `PopScope`s or local history of its own.
    shows_host: bool,
    page: super::lifecycle::Terminal<RoutePageBuilder>,
    transitions: super::lifecycle::Terminal<RouteTransitionsBuilder>,
    transition: super::lifecycle::Terminal<TransitionHandle>,
    /// The route's animation — the **proxy**, so an offstage route's builders see
    /// an fixed normalized end animation.
    primary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
    /// The route's secondary animation proxy.
    secondary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
    relay: super::lifecycle::Terminal<Rc<ChangeNotifier>>,
    subtree: RouteSubtreeCell,
    heroes: super::lifecycle::Terminal<HeroRegistry>,
    /// The route's `PopScope` registry, provided to the page as an ambient.
    pop_entries: super::lifecycle::Terminal<PopEntryRegistry>,
    /// The route's local-history handle, provided to the page as an ambient
    /// (ADR-0025).
    local_history: super::lifecycle::Terminal<LocalHistoryHandle>,
    /// Whether this route opted into `back_gesture.rs`'s edge-swipe-back
    /// detector — a per-route, construction-time flag (`ModalRoute::back_gesture`),
    /// never toggled mid-life.
    back_gesture_enabled: bool,
    anchor: Option<Rc<PageAnchor>>,
    inside_window: bool,
    /// The navigator's page generation when this view was made: the scope
    /// builds its page again only for a view of another generation.
    page_generation: u64,
}

impl Clone for ModalScope {
    fn clone(&self) -> Self {
        Self {
            shows_host: self.shows_host,
            page: super::lifecycle::Terminal::new(self.page.clone()),
            transitions: super::lifecycle::Terminal::new(self.transitions.clone()),
            transition: super::lifecycle::Terminal::new(self.transition.clone()),
            primary: super::lifecycle::Terminal::new(self.primary.clone()),
            secondary: super::lifecycle::Terminal::new(self.secondary.clone()),
            relay: super::lifecycle::Terminal::new(self.relay.clone()),
            heroes: super::lifecycle::Terminal::new(self.heroes.clone()),
            pop_entries: super::lifecycle::Terminal::new(self.pop_entries.clone()),
            local_history: super::lifecycle::Terminal::new(self.local_history.clone()),
            subtree: self.subtree.clone(),
            back_gesture_enabled: self.back_gesture_enabled,
            anchor: self.anchor.clone(),
            inside_window: self.inside_window,
            page_generation: self.page_generation,
        }
    }
}

impl Drop for ModalScope {
    fn drop(&mut self) {
        let page = self.page.withdraw();
        let transitions = self.transitions.withdraw();
        let transition = self.transition.withdraw();
        let primary = self.primary.withdraw();
        let secondary = self.secondary.withdraw();
        let relay = self.relay.withdraw();
        let heroes = self.heroes.withdraw();
        let pop_entries = self.pop_entries.withdraw();
        let local_history = self.local_history.withdraw();
        drop((
            page,
            transitions,
            transition,
            primary,
            secondary,
            relay,
            heroes,
            pop_entries,
            local_history,
        ));
    }
}

impl_animated_view!(ModalScope);

impl AnimatedView for ModalScope {
    fn listenable(&self) -> std::rc::Rc<dyn Listenable> {
        Rc::clone(&self.relay) as std::rc::Rc<dyn Listenable>
    }
}

impl StatefulView for ModalScope {
    type State = ModalScopeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ModalScopeState {
            page: None,
            page_generation: None,
        }
    }
}

/// The page the scope built for its route, offered unchanged to every build a
/// tick asks for and to every `ModalScope` the overlay entry hands it.
pub(crate) struct ModalScopeState {
    page: Option<BoxedView>,
    /// The page generation `page` was built for. The overlay entry hands the
    /// scope a new `ModalScope` whenever it rebuilds (a push, a pop, an
    /// offstage or local-history change, a new navigator configuration), and
    /// only the last moves the generation.
    page_generation: Option<u64>,
}

impl ViewState<ModalScope> for ModalScopeState {
    /// Builds the page and its scopes once per page generation: a later
    /// `ModalScope` of the same generation keeps the page, so a route covered
    /// by a push or uncovered by a pop rebuilds its transitions and not its
    /// page, as Flutter's `_ModalScopeState` keeps `_page` until the route's
    /// `changedExternalState`. The page's own element still rebuilds when
    /// something it depends on changes.
    ///
    /// The [`RouteSubtreeAnchor`] wraps **only** the page, inside the transitions.
    /// Anchoring outside the transitions would give `HeroController` the transition's coordinate
    /// space (mid-slide, mid-scale) instead of the page's. The `HeroScope` sits
    /// **inside** the subtree anchor, so the anchor stays the route's coordinate
    /// root and every hero is a descendant of it — which is what
    /// `transform_to(hero, route_subtree)` needs.
    fn apply_view(&mut self, view: &ModalScope, _ctx: &dyn BuildContext) {
        if self.page_generation == Some(view.page_generation) {
            return;
        }
        let page = RoutePage {
            page: super::lifecycle::Terminal::new(Rc::clone(&view.page)),
            primary: super::lifecycle::Terminal::new(Rc::clone(&view.primary)),
            secondary: super::lifecycle::Terminal::new(Rc::clone(&view.secondary)),
        };
        let scoped = if view.shows_host {
            page.boxed()
        } else {
            HeroScope::new(
                view.heroes.clone(),
                PopEntryScope::new(
                    view.pop_entries.clone(),
                    LocalHistoryScope::new(view.local_history.clone(), page),
                ),
            )
            .boxed()
        };
        let anchored = RouteSubtreeAnchor::new(view.subtree.clone(), scoped).boxed();
        self.page_generation = Some(view.page_generation);
        // The replaced page is dropped after the new one is in place: its
        // `Drop` may run captures the application owns.
        drop(self.page.replace(anchored));
    }

    /// Builds the transitions around the page.
    fn build(&self, view: &ModalScope, ctx: &dyn BuildContext) -> impl IntoView {
        view.transition.drain_pending_statuses();

        let primary: RouteAnimation = Rc::clone(&view.primary) as RouteAnimation;
        let secondary: RouteAnimation = Rc::clone(&view.secondary) as RouteAnimation;
        let anchored = self
            .page
            .clone()
            .expect("BUG: apply_view builds the page before the first build");
        // The wrapper's presence never depends on anything read here besides
        // `back_gesture_enabled` itself (a construction-time flag) — the page
        // subtree's identity does not flip across builds. `maybe_of`/`binding`/
        // `controller` are all `Some` for any route that reached this `build`
        // through the normal push → install → mount path; the `None` arm only
        // guards the same "unreachable in a pushed route" bootstrapping window
        // `build_scope`'s own `None` arm documents.
        let anchored = if view.back_gesture_enabled {
            match (
                NavigatorHandle::maybe_of(ctx),
                view.transition.binding(),
                view.transition.controller(),
            ) {
                (Some(navigator), Some(binding), Some(controller)) => {
                    let route = binding.route_id();
                    let enabled_navigator = navigator.clone();
                    BackGestureDetector::new(
                        navigator,
                        route,
                        controller,
                        Rc::new(move || enabled_navigator.pop_gesture_enabled(route)),
                        anchored,
                    )
                    .boxed()
                }
                _ => anchored,
            }
        } else {
            anchored
        };
        let page = (view.transitions)(ctx, &primary, &secondary, anchored);
        // The transition runs inside: on the popup's surface, where the page is on one.
        let Some(anchor) = &view.anchor else {
            return page;
        };
        let hung = AnchoredPage {
            anchor: anchor.clone(),
            inside_window: view.inside_window,
            page,
        };
        match &anchor.beside {
            Some(beside) => Stack::new([hung.boxed(), beside.clone()])
                .fit(StackFit::Expand)
                .boxed(),
            None => hung.boxed(),
        }
    }
}

/// The route's page, built by its page builder with this element's context.
///
/// [`ModalScopeState`] builds it once per page generation and offers the same
/// view on every tick and every rebuild of the overlay entry, so the builder
/// runs when this element first builds, when the navigator rebuilds its pages
/// (a new `Router` or `WidgetsApp` view) and when something the page depends on
/// changes, never because an animation ticked or a route was pushed or popped
/// (Flutter's `Builder` inside `_ModalScopeState._page`).
struct RoutePage {
    page: super::lifecycle::Terminal<RoutePageBuilder>,
    primary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
    secondary: super::lifecycle::Terminal<Rc<ProxyAnimation<f64>>>,
}

impl Clone for RoutePage {
    fn clone(&self) -> Self {
        Self {
            page: super::lifecycle::Terminal::new(self.page.clone()),
            primary: super::lifecycle::Terminal::new(self.primary.clone()),
            secondary: super::lifecycle::Terminal::new(self.secondary.clone()),
        }
    }
}

impl Drop for RoutePage {
    fn drop(&mut self) {
        let page = self.page.withdraw();
        let primary = self.primary.withdraw();
        let secondary = self.secondary.withdraw();
        drop((page, primary, secondary));
    }
}

impl View for RoutePage {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }
}

impl StatelessView for RoutePage {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let primary: RouteAnimation = Rc::clone(&self.primary) as RouteAnimation;
        let secondary: RouteAnimation = Rc::clone(&self.secondary) as RouteAnimation;
        (self.page)(ctx, &primary, &secondary)
    }
}

/// A route that covers the routes below it with a barrier and a page.
///
/// Private: not exported until its parity + sign-off gate.
pub struct ModalRoute<T> {
    transition: super::lifecycle::Terminal<TransitionRoute<T>>,
    inner: super::lifecycle::Terminal<Rc<ModalInner>>,
    explicit: ExplicitTransition,
}

/// What a route's author configured; an ambient [`PageTransitions`] hook fills
/// the rest when the route is installed (ADR-0221 D2).
///
/// [`PageTransitions`]: super::page_transitions::PageTransitions
#[derive(Debug, Clone, Copy, Default)]
struct ExplicitTransition {
    transitions: bool,
    duration: bool,
    reverse_duration: bool,
    back_gesture: bool,
    barrier_color: bool,
}

/// The page chrome a [`PageTransitionBuilder`] carries beside its transition:
/// whether the page pops on an edge swipe, and the barrier under it.
///
/// [`PageTransitionBuilder`]: super::page_transitions::PageTransitionBuilder
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PageChrome {
    pub(crate) back_gesture: bool,
    pub(crate) barrier_color: Option<Color>,
}

impl ExplicitTransition {
    /// Give `inner` the chrome a builder carries, except what the route set
    /// itself.
    fn adopt_chrome(self, inner: &ModalInner, chrome: PageChrome) {
        if !self.back_gesture {
            inner.back_gesture_enabled.set(chrome.back_gesture);
        }
        if !self.barrier_color {
            inner
                .barrier_color
                .set(chrome.barrier_color.unwrap_or(Color::TRANSPARENT));
        }
    }

    /// The durations an adopted hook sets: none for what the route set itself.
    /// An explicit entrance duration also stands for the exit unless the exit
    /// was set too, as it does without a hook.
    fn adopted_durations(
        self,
        adopted: &AdoptedTransition,
    ) -> (Option<Duration>, Option<Duration>) {
        let duration = (!self.duration).then_some(adopted.duration);
        let reverse =
            (!self.duration && !self.reverse_duration).then_some(adopted.reverse_duration);
        (duration, reverse)
    }
}

impl<T> Drop for ModalRoute<T> {
    fn drop(&mut self) {
        let transition = self.transition.withdraw();
        let inner = self.inner.withdraw();
        drop((transition, inner));
    }
}

impl<T: 'static> ModalRoute<T> {
    /// A modal showing `page`, entering and leaving over `duration`, with a
    /// jump-cut transition.
    ///
    /// Defaults: `maintain_state = true`, `offstage = false`, no barrier colour,
    /// not dismissible, not opaque.
    pub fn new(duration: Duration, page: RoutePageBuilder) -> Self {
        let inner = Rc::new(ModalInner {
            offstage: Cell::new(false),
            maintain_state: Cell::new(true),
            barrier_dismissible: Cell::new(false),
            back_gesture_enabled: Cell::new(false),
            barrier_color: Cell::new(Color::TRANSPARENT),
            barrier_name: Cell::new(BarrierName::Dismiss),
            barrier_builder: Cell::new(None),
            anchor: RefCell::new(None),
            inside_window: Cell::new(false),
            page: super::lifecycle::Terminal::new(page),
            transitions: super::lifecycle::Terminal::new(RefCell::new(
                default_transitions_builder(),
            )),
            transition: OnceCell::new(),
            relay: super::lifecycle::Terminal::new(Rc::new(ChangeNotifier::new())),
            relay_subscriptions: RefCell::new(Vec::new()),
            // Both rest at an fixed normalized start animation until `install()` points
            // them at the controller — an unpushed route has no animation to proxy.
            primary: super::lifecycle::Terminal::new(Rc::new(ProxyAnimation::new(
                unit_start_animation(),
            ))),
            secondary: super::lifecycle::Terminal::new(Rc::new(ProxyAnimation::new(
                unit_start_animation(),
            ))),
            subtree: RouteSubtreeCell::new(),
            heroes: super::lifecycle::Terminal::new(HeroRegistry::new()),
            pop_entries: super::lifecycle::Terminal::new(PopEntryRegistry::new()),
            local_history: super::lifecycle::Terminal::new(LocalHistoryRegistry::new()),
            entered: Cell::new(false),
            host: OnceCell::new(),
            focus_scope: super::lifecycle::Terminal::new(FocusScopeNode::with_debug_label(
                "ModalRoute Focus Scope",
            )),
            captured_themes: OnceCell::new(),
        });

        let content = {
            let inner = Rc::clone(&inner);
            move |ctx: &dyn BuildContext| -> BoxedView {
                // The page and every builder of the route resolve
                // `PageHandle::of` to this route (ADR-0330 §3), and the barrier
                // pops through the same handle. `None` only in the window
                // before `install()` binds the route, the same window
                // `build_scope` guards.
                let route = inner
                    .transition
                    .get()
                    .and_then(TransitionHandle::binding)
                    .map(|binding| binding.route_id());
                let page = NavigatorHandle::maybe_of(ctx)
                    .zip(route)
                    .map(|(navigator, route)| PageHandle::new(&navigator, route));
                // Above this route's own scope, so the host page of a navigator
                // built in one: this page is current only while that one is, and
                // the dependency rebuilds the entry, and its `PageScope` with it,
                // when the host's answer changes.
                let host = PageHandle::of(ctx);
                // Barrier first: it paints below the page and is hit-tested after
                // it.
                let children = vec![
                    inner.build_barrier(ctx, page.clone()),
                    inner.ordered_scope(),
                ];
                // The barrier and the page inside one scope: a down anywhere on the entry
                // reaches no tap region the last frame painted beneath the route (ADR-0424 §5).
                let modal = TapRegionScope::new(Stack::new(children).fit(StackFit::Expand)).boxed();
                let scoped = match page {
                    Some(page) => {
                        let offered = if inner.host.get().is_some() {
                            host
                        } else {
                            Some(page.clone())
                        };
                        PageScope::new(page, offered, modal).boxed()
                    }
                    None => modal,
                };
                match inner.captured_themes.get() {
                    Some(themes) if !themes.is_empty() => themes.wrap(ctx, scoped),
                    _ => scoped,
                }
            }
        };

        let transition = TransitionRoute::new(duration, content);
        transition.set_status_wake(Rc::clone(&inner.relay));
        // The content closure captured `inner` before the route existed, so the
        // handle can only be wired in afterwards. `OnceCell` makes that a fact of
        // the type rather than a comment.
        let _ = inner.transition.set(transition.handle());

        Self {
            transition: super::lifecycle::Terminal::new(transition),
            inner: super::lifecycle::Terminal::new(inner),
            explicit: ExplicitTransition::default(),
        }
    }

    /// Let Tab go on past the last control of the route to what is around its
    /// navigator, as a page does. A dialog or a menu keeps it inside.
    pub(super) fn let_traversal_leave(&self) {
        let edge = TraversalEdgeBehavior::ParentScope;
        self.inner.focus_scope.set_traversal_edge_behavior(edge);
    }

    /// The page shows what is on the page around the navigator.
    pub(super) fn show_host(&self, regain: RegainFocus) {
        let _first = self.inner.host.set(regain);
    }

    /// The builders below mutate `inner` *before* the route is pushed, so no
    /// `changed_internal_state` is needed — the entry does not exist yet.
    pub(crate) fn named(mut self, name: impl Into<String>) -> Self {
        self.transition = super::lifecycle::Terminal::new(self.transition.take_value().named(name));
        self
    }

    /// Whether the route is opaque. `PageRoute` sets this; `PopupRoute` does not.
    #[must_use]
    pub fn opaque(mut self, opaque: bool) -> Self {
        self.transition =
            super::lifecycle::Terminal::new(self.transition.take_value().opaque(opaque));
        self
    }

    /// The transitions builder. An explicit builder is never replaced by an
    /// ambient hook.
    pub(crate) fn transitions(mut self, transitions: RouteTransitionsBuilder) -> Self {
        let _prev = std::mem::replace(&mut *self.inner.transitions.borrow_mut(), transitions);
        self.explicit.transitions = true;
        self
    }

    /// The forward transition duration. An explicit duration wins over an
    /// adopted hook's.
    pub(crate) fn duration(mut self, duration: Duration) -> Self {
        self.transition =
            super::lifecycle::Terminal::new(self.transition.take_value().duration(duration));
        self.explicit.duration = true;
        self
    }

    /// The reverse transition duration.
    pub(crate) fn reverse_duration(mut self, duration: Duration) -> Self {
        self.transition = super::lifecycle::Terminal::new(
            self.transition.take_value().reverse_duration(duration),
        );
        self.explicit.reverse_duration = true;
        self
    }

    /// The chrome a route-level transition builder carries. Unlike the
    /// explicit setters it marks nothing as set by the route's author, so an
    /// explicit `back_gesture` or `barrier_color` before or after it wins.
    pub(crate) fn chrome(self, chrome: PageChrome) -> Self {
        self.explicit.adopt_chrome(&self.inner, chrome);
        self
    }

    /// Adopt the navigator's ambient builder of this route's kind, once, before
    /// the controller is built from the durations (ADR-0221 D2). A route given
    /// `.transitions(…)` keeps it; an explicit duration keeps its own value;
    /// with no hook in scope the route keeps its jump cut.
    ///
    /// Returns the route's family when the navigator has not resolved its
    /// hooks yet (the route was pushed before the navigator mounted, or while
    /// it re-reads them): [`await_ambient_transition`](Self::await_ambient_transition)
    /// then finishes the adoption once the controller exists.
    fn adopt_ambient_transition(&mut self) -> Option<TransitionGroup> {
        if self.explicit.transitions {
            return None;
        }
        let slot = self.transition.binding_slot()?;
        let group = slot.group().unwrap_or_default();
        // This runs inside the history flush, under its borrow, so it calls no builder
        // method: the navigator read the durations when it took the hook.
        let binding = slot.get()?;
        let adopted = match binding.page_transition(group) {
            HookLookup::Unresolved => return Some(group),
            HookLookup::Resolved(adopted) => adopted?,
        };
        let (duration, reverse) = self.explicit.adopted_durations(&adopted);
        self.transition.adopt_durations(duration, reverse);
        self.explicit.adopt_chrome(&self.inner, adopted.chrome);
        let _prev = std::mem::replace(
            &mut *self.inner.transitions.borrow_mut(),
            transitions_of(adopted.builder),
        );
        None
    }

    /// Adopt the hook of `group`'s kind once the navigator resolves its hooks,
    /// for a route installed before there was one. The controller exists by
    /// now, so the durations reach its next run: a route pushed before its
    /// navigator mounted has no clock to play its entrance on, and its exit
    /// plays the hook's.
    fn await_ambient_transition(&self, group: TransitionGroup) {
        let Some(binding) = self
            .transition
            .binding_slot()
            .and_then(RouteBindingSlot::get)
        else {
            return;
        };
        let inner = Rc::downgrade(&*self.inner);
        let explicit = self.explicit;
        binding.await_page_transition(group, move |adopted| {
            let (Some(adopted), Some(inner)) = (adopted, inner.upgrade()) else {
                return;
            };
            let (duration, reverse) = explicit.adopted_durations(&adopted);
            explicit.adopt_chrome(&inner, adopted.chrome);
            if let Some(controller) = inner
                .transition
                .get()
                .and_then(TransitionHandle::controller)
            {
                if let Some(duration) = duration {
                    controller.set_duration(duration);
                }
                if let Some(reverse) = reverse {
                    controller.set_reverse_duration(reverse);
                }
            }
            let _prev = std::mem::replace(
                &mut *inner.transitions.borrow_mut(),
                transitions_of(adopted.builder),
            );
        });
    }

    /// The transition family — see [`TransitionGroup`].
    pub(crate) fn group(mut self, group: TransitionGroup) -> Self {
        self.transition =
            super::lifecycle::Terminal::new(self.transition.take_value().group(group));
        self
    }

    /// Whether the route below may coordinate its secondary animation with this one.
    pub(crate) fn can_transition_from(mut self, allow: bool) -> Self {
        self.transition = super::lifecycle::Terminal::new(
            self.transition.take_value().can_transition_from(allow),
        );
        self
    }

    /// The result a pop with no explicit result delivers.
    pub(crate) fn with_current_result(mut self, result: T) -> Self {
        self.transition = super::lifecycle::Terminal::new(
            self.transition.take_value().with_current_result(result),
        );
        self
    }

    /// Whether a covered route keeps its subtree mounted.
    #[must_use]
    pub fn maintain_state(self, maintain_state: bool) -> Self {
        self.inner.maintain_state.set(maintain_state);
        self
    }

    /// Whether a tap on the barrier pops the route.
    #[must_use]
    pub fn barrier_dismissible(self, dismissible: bool) -> Self {
        self.inner.barrier_dismissible.set(dismissible);
        self
    }

    /// Opt into the edge-swipe-back gesture substrate (`back_gesture.rs`).
    /// See `PageRoute::back_gesture`'s doc for the full contract.
    pub(crate) fn back_gesture(mut self, enabled: bool) -> Self {
        self.inner.back_gesture_enabled.set(enabled);
        self.explicit.back_gesture = true;
        self
    }

    /// The barrier colour.
    #[must_use]
    pub fn barrier_color(mut self, color: Color) -> Self {
        self.inner.barrier_color.set(color);
        self.explicit.barrier_color = true;
        self
    }

    /// Name a dismissible barrier by another string of the
    /// [`WidgetsLocalizations`] in scope where the barrier is built, in place
    /// of "Dismiss".
    #[must_use]
    pub(crate) fn barrier_name(self, name: BarrierName) -> Self {
        self.inner.barrier_name.set(name);
        self
    }

    /// Hang the page from `anchor`.
    #[must_use]
    pub(crate) fn anchored(self, anchor: PageAnchor) -> Self {
        self.inner.anchor.replace(Some(Rc::new(anchor)));
        self
    }

    /// Keep an anchored page in the overlay.
    #[must_use]
    pub(crate) fn inside_window(self) -> Self {
        self.inner.inside_window.set(true);
        self
    }

    /// Wrap or replace the barrier: `builder` gets the route's primary
    /// animation and the barrier the route built, which carries its colour,
    /// its dismissal and its semantics, and returns the barrier to show. It
    /// is not called while the route is offstage, whose barrier lets pointers
    /// through.
    #[must_use]
    pub(crate) fn barrier_builder(self, builder: RouteBarrierBuilder) -> Self {
        self.inner.barrier_builder.set(Some(Box::new(builder)));
        self
    }

    /// Wrap this route's content in captured [`InheritedTheme`](crate::InheritedTheme)
    /// overrides from the opening context.
    #[must_use]
    pub(crate) fn captured_themes(self, themes: super::inherited_theme::CapturedThemes) -> Self {
        if !themes.is_empty() {
            let _ = self.inner.captured_themes.set(Box::new(themes));
        }
        self
    }

    /// A cloneable view of this route's modal state, obtainable **before** the
    /// route is moved into `NavigatorHandle::push`.
    ///
    /// Production since ADR-0021: `HeroController` drives `set_offstage` through
    /// the copy this route publishes into the navigator's registry at `install()`.
    #[must_use]
    pub fn handle(&self) -> ModalHandle {
        ModalHandle {
            inner: Rc::clone(&self.inner),
        }
    }

    /// The transition handle, for driving the animation by hand.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn transition_handle(&self) -> super::transition_route::TransitionHandle {
        self.transition.handle()
    }
}

impl<T> fmt::Debug for ModalRoute<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModalRoute")
            .field("offstage", &self.inner.offstage.get())
            .field("maintain_state", &self.inner.maintain_state.get())
            .finish_non_exhaustive()
    }
}

/// An owned, `'static` capability to drive a pushed [`ModalRoute`]'s internal
/// state — the same pattern used elsewhere in the navigator: the route itself
/// lives behind `Box<dyn ErasedRoute>` inside the history's cell and cannot
/// be reached directly.
///
/// This is how a route is forced offstage. `HeroController` holds
/// one per route, looked up by [`RouteId`] through the navigator's registry.
#[derive(Clone)]
pub struct ModalHandle {
    inner: Rc<ModalInner>,
}

impl fmt::Debug for ModalHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ModalHandle")
            .field("offstage", &self.inner.offstage.get())
            .finish_non_exhaustive()
    }
}

impl ModalHandle {
    /// The `PopScope`s of this route's page.
    pub(super) fn scopes(&self) -> &PopEntryRegistry {
        &self.inner.pop_entries
    }

    /// Make this route's focus scope the active one and restore the focus it
    /// remembers. Called by the navigator from
    /// `apply`, **outside** the history borrow: this moves the primary focus, and
    /// the listeners that fire are user code.
    pub(crate) fn activate_focus_scope(&self, take_focus: bool) {
        self.inner.activate_focus_scope(take_focus);
    }

    /// Drop the first-focus intents of scopes inside this route (a nested
    /// navigator's route pushed while this one was covered), which the
    /// route's own [`activate_focus_scope`](Self::activate_focus_scope)
    /// supersedes. Called before the route becomes focusable again.
    pub(crate) fn supersede_inner_first_focus(&self) {
        self.inner.focus_scope.supersede_inner_first_focus();
    }

    /// Whether the keyboard focus may sit inside this route. Only the current
    /// route is focusable; turning it off for a route that holds the focus
    /// releases it, so the navigator enables the new top first.
    pub(crate) fn set_focusable(&self, focusable: bool) {
        self.inner
            .focus_scope
            .as_focus_node()
            .set_descendants_are_focusable(focusable);
    }

    /// Settle what local-history pops inside the flush owe: the emptied-edge
    /// `changed_internal_state` now, and each `on_remove` after the frame, on
    /// `post_frame` (ADR-0086 §6). A flush can run inside `build`, where a
    /// write the callback makes through its captured `WriterSource` is
    /// refused; after the frame it lands. The edge goes first because it is
    /// the flush's own consequence: the rebuild it requests joins the frame
    /// the pop happened in, while the callbacks wait for that frame to end.
    /// Called by `NavigatorShared::apply` with **no borrow held** (ADR-0025);
    /// each step is contained in `failure` on its own.
    pub(crate) fn drain_local_history(
        &self,
        post_frame: Option<&flui_scheduler::PostFrameHandle>,
        failure: &mut flui_foundation::panic::FirstPanic,
    ) {
        let (callbacks, emptied) = self.inner.local_history.take_owed();
        if emptied {
            failure.contain(|| changed_internal_state(&self.inner));
        }
        super::local_history::deliver_on_remove(post_frame, callbacks, failure);
    }

    /// Force the route offstage (or back), whole: the early return on an
    /// unchanged value, the animation-proxy swap (ADR-0021), and
    /// `changed_internal_state`.
    pub fn set_offstage(&self, offstage: bool) {
        if self.inner.offstage.replace(offstage) == offstage {
            return; // Unchanged.
        }
        // Offstage points the primary proxy at an fixed normalized end animation and the
        // secondary at an fixed normalized start one; back onstage restores the real
        // ones. This runs before `changed_internal_state`, so the rebuild it
        // schedules already sees the swapped animations.
        self.inner.sync_animation_proxies();
        changed_internal_state(&self.inner);
    }

    /// Whether the route is forced offstage.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn offstage(&self) -> bool {
        self.inner.offstage.get()
    }

    /// What the route's builders currently see as the route animation — the
    /// proxy, so `1.0`/completed while offstage.
    pub(crate) fn primary_animation(&self) -> RouteAnimation {
        Rc::clone(&self.inner.primary) as RouteAnimation
    }
    /// The heroes mounted in this route's page, as a registry rather than an
    /// element walk.
    #[must_use]
    pub fn heroes(&self) -> HeroRegistry {
        self.inner.heroes.clone()
    }

    /// Every hero visible for a flight through this route: this route's own,
    /// plus — recursively — whatever each nested `Navigator` mounted inside it
    /// publishes for its own current top `PageRoute`.
    #[must_use]
    #[expect(
        clippy::disallowed_types,
        reason = "keys are hero tags, supplied by the application"
    )]
    pub fn all_heroes(&self) -> HashMap<HeroTag, HeroHandle> {
        self.inner.heroes.all_heroes()
    }

    /// Whether this route keeps its subtree built while covered. Read by
    /// `HeroController::maybe_start`'s gesture-pop sync fast path — a
    /// destination that does not maintain state may not be laid out yet, so
    /// only a `true` here can skip the offstage measurement dance.
    #[must_use]
    pub fn maintain_state(&self) -> bool {
        self.inner.maintain_state.get()
    }

    /// Set `maintain_state` and republish it through `changed_internal_state`.
    /// The value sits in a cell, which is what lets a test observe the republish.
    #[cfg(any(test, feature = "testing"))]
    pub fn set_maintain_state(&self, maintain_state: bool) {
        if self.inner.maintain_state.replace(maintain_state) == maintain_state {
            return;
        }
        changed_internal_state(&self.inner);
    }
}

/// Rebuilds this route's overlay entry and republishes `maintain_state`. No
/// scheduler-phase guard is needed: FLUI's `mark_needs_build` only inserts an id
/// into an inbox the next `build_scope` drains, so it is already safe from any
/// phase (`entry.rs` module docs).
///
/// **What `mark_entry_needs_build` actually rebuilds** is this route's *overlay
/// entry* — `Stack[barrier, Offstage[scope]]` — so a flipped `offstage` reaches the
/// `Offstage` wrapper and the barrier. It is **not** what propagates the animation
/// swap: `ProxyAnimation::set_parent` notifies the relay, and the `ModalScope`
/// rebuilds itself. Delete this call and an offstage route measures correctly while
/// still painting; delete the swap and it paints correctly while measuring wrong.
fn changed_internal_state(inner: &ModalInner) {
    let Some(binding) = inner.transition.get().and_then(TransitionHandle::binding) else {
        return;
    };
    binding.set_entry_maintain_state(inner.maintain_state.get());
    binding.mark_entry_needs_build();
}

// ============================================================================
// Route delegation
// ============================================================================

impl<T: 'static> ModalRoute<T> {
    /// This route's navigator capability, or `None` before it is pushed.
    fn binding(&self) -> Option<super::binding::RouteBinding> {
        self.inner
            .transition
            .get()
            .and_then(TransitionHandle::binding)
    }
}

impl<T: 'static> Route for ModalRoute<T> {
    type Output = T;

    fn settings(&self) -> &RouteSettings {
        self.transition.settings()
    }

    fn current_result(&mut self) -> Option<T> {
        self.transition.current_result()
    }

    fn finished_when_popped(&self) -> bool {
        self.transition.finished_when_popped()
    }

    /// Non-empty local history claims the pop.
    fn will_handle_pop_internally(&self) -> bool {
        !self.inner.local_history.is_empty() || self.transition.will_handle_pop_internally()
    }

    /// The transition route builds the controller. FLUI's entry is created by
    /// `push_bound` just before the flush, so the only thing left here is
    /// publishing `maintain_state` onto it.
    fn install(&mut self) {
        let unresolved = self.adopt_ambient_transition();
        self.transition.install();
        if let Some(group) = unresolved {
            self.await_ambient_transition(group);
        }
        // Order: the controller must exist before the proxies can point at it
        // (transition install, then the two proxies), and the relay subscribes to the proxies, so it goes last.
        self.inner.sync_animation_proxies();
        self.inner.open_relay();
        if let Some(binding) = self.binding() {
            if let Some(anchor) = self.inner.anchor.borrow_mut().as_mut() {
                Rc::make_mut(anchor).opened_by = binding.answered_press();
            }
            binding.set_entry_maintain_state(self.inner.maintain_state.get());
            // Registered before the page has ever been built, so the registry
            // knows the route exists; it resolves to `None` until the page mounts.
            binding.publish_subtree(self.inner.subtree.clone());
            // `HeroController` reaches the route's `offstage` through this, by id.
            binding.publish_modal(self.handle());
        }
    }

    /// A push (like an add) moves the focus into the route's scope.
    /// Focus activation is **not** done here: this runs inside the flush, under
    /// the history borrow, and moving the focus fires user listeners (a `Focus`
    /// widget's `on_focus_change` and its rebuild) that may call back into the
    /// navigator — a second borrow of a busy `RefCell`, which panics. The
    /// navigator activates the new top route's scope from `apply`, once the
    /// lock is released.
    fn did_push(&mut self) -> PushCompletion {
        self.transition.did_push()
    }

    fn did_add(&mut self) {
        self.transition.did_add();
    }

    fn did_replace(&mut self, previous: Option<RouteId>) {
        self.transition.did_replace(previous);
    }

    /// While local-history entries exist, pop the most recent one and answer `false` — the route stays and
    /// its future stays pending. The entry's `on_remove` (and the emptied-edge
    /// `changed_internal_state`) are **owed**, not fired: this runs under the
    /// history borrow, and `NavigatorShared::apply` delivers them outside it
    /// (ADR-0025).
    ///
    /// A route that pops marks its entry for a rebuild when its barrier is
    /// dismissible, so the barrier's node goes (`build_barrier`). Marking
    /// only queues the entry's id, so it runs no code of the application's
    /// under the borrow.
    fn did_pop(&mut self) -> bool {
        if self.inner.local_history.pop_last_deferred() {
            return false;
        }
        let popped = self.transition.did_pop();
        if popped
            && self.inner.barrier_answers_a_tap()
            && let Some(binding) = self.binding()
        {
            binding.mark_entry_needs_build();
        }
        popped
    }

    fn did_complete(&mut self, result: Option<&T>) {
        self.transition.did_complete(result);
    }

    /// The route above popped: this one is current again, and is re-focused.
    fn did_pop_next(&mut self, popped: RouteId) {
        self.transition.did_pop_next(popped);
    }

    fn did_change_next(&mut self, next: Option<RouteId>) {
        // Becoming topmost re-activates this route's scope whenever it becomes
        // current; a pop announces `did_change_next(None)` to the revealed route.
        self.transition.did_change_next(next);
    }

    fn did_change_previous(&mut self, previous: Option<RouteId>) {
        self.transition.did_change_previous(previous);
    }

    /// Whether any registered `PopScope` vetoes the pop.
    fn vetoes_pop(&self) -> bool {
        self.inner.pop_entries.any_vetoes()
    }

    fn predictive_back_controller(&self) -> Option<flui_animation::AnimationController> {
        self.transition.predictive_back_controller()
    }

    /// The route-level hook only. The page's `PopScope`s are **not** told from
    /// here: this runs under the history borrow, where a callback calling back
    /// into the navigator would panic on a second one. `maybe_pop::tell` runs
    /// them with nothing borrowed.
    fn on_pop_invoked(&mut self, outcome: PopOutcome, result: Option<&dyn Any>) {
        self.transition.on_pop_invoked(outcome, result);
    }

    /// Close the relay **before** `TransitionRoute::dispose` drops the controller:
    /// a live listener on a disposed controller is a use-after-free of the
    /// notifier list.
    ///
    /// The subtree registration goes with it. The page's own `dispose`/`detach`
    /// will empty the cell when the overlay entry is removed, but the *entry* must
    /// go now: a disposed route that a `HeroController` can still name is a route
    /// it can still measure.
    fn dispose(&mut self) {
        // Sever local history first: live entries drop un-fired and late adds
        // become inert (ADR-0025).
        self.inner.local_history.sever();
        if let Some(binding) = self.binding() {
            binding.withdraw_subtree();
            binding.withdraw_modal();
        }
        self.inner.close_relay();
        self.transition.dispose();
    }
}

impl<T: 'static> NavigatorRoute for ModalRoute<T> {
    fn content_builder(&self) -> RouteContentBuilder {
        self.transition.content_builder()
    }

    fn binding_slot(&self) -> Option<&RouteBindingSlot> {
        self.transition.binding_slot()
    }

    /// A route that leaves the routes beneath it visible — a popup — hides
    /// them from semantics. An opaque one covers them once its entrance
    /// completes, and until then both pages stay reachable, as they stay
    /// visible, through the transition.
    fn is_modal(&self) -> bool {
        !self.transition.is_opaque()
    }
}
