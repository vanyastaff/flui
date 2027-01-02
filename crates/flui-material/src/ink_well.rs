//! [`InkWell`] — an M3 interactive surface: a state layer that tracks
//! hover/focus/drag and a ripple for each press, painted under the child or over it.

use std::cell::RefCell;
use std::rc::Rc;

use std::time::Duration;

use flui_sdk::animation::{
    Animation, AnimationController, AnimationStatus, DrivenController, MotionPolicy,
};
use flui_sdk::foundation::{CreationSite, Listenable, Subscription};
use flui_sdk::geometry::Point;
use flui_sdk::interaction::FocusNode;
use flui_sdk::interaction::{ButtonChange, PointerDispatch, PointerEvent};
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::HitTestBehavior;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::handler::event_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::{
    ActionBinding, ActionBindings, ControlCursor, ControlTap, Description, InteractiveNode,
    PaintOrder, Pressable,
};
use flui_sdk::widgets::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_sdk::widgets::{
    Action, ActionOutcome, ActivateIntent, BoundPress, ButtonActivateIntent, MotionScope,
    PressFeedback, PressHold, SizedBox, WidgetState, WidgetStateProperty, WidgetStatesController,
};

use crate::ripple::{Alarm, Indication, IndicationPainter, IndicationStyle, RippleScope};
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// A user tap handler. `Rc`-based (owner-local, per ADR-0027) — matches
/// `GestureDetector::on_tap`'s callback shape.
type TapCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>;

/// How an [`InkWell`] shows that it has visible keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusIndicator {
    /// A [`FocusRing`](flui_sdk::widgets::FocusRing) in the inherited style around the well: buttons,
    /// tabs, list rows and every other control without one of its own.
    Ring,
    /// The control draws its own: the M3 halo of a checkbox, switch or radio,
    /// which reads the well's `FocusVisible` state.
    Halo,
}

/// How long the pressed state lingers after a tap — see [`InkWell`]'s docs's
/// "Press-state timing" section for why this crate applies it
/// uniformly rather than only on synthetic activation.
const PRESS_DEACTIVATION_DELAY: Duration = Duration::from_millis(100);

/// The parts few wells set, behind one pointer so the view of every other
/// well stays small: the control it stands for, and the presses beyond the
/// tap.
#[derive(Clone, Default)]
struct SeldomParts {
    /// The node the control around the well is to assistive technology,
    /// carried by the well's own interactive node in place of a `Semantics`
    /// wrapper (ADR-0322 §1).
    description: Option<Description>,
    double_tap: Option<TapCallback>,
    long_press: Option<TapCallback>,
    secondary_tap: Option<TapCallback>,
}

impl SeldomParts {
    /// Which presses beyond the tap are set.
    fn presses(&self) -> PressSet {
        PressSet {
            tap: false,
            double_tap: self.double_tap.is_some(),
            long_press: self.long_press.is_some(),
            secondary_tap: self.secondary_tap.is_some(),
        }
    }
}

/// The presses a well has a handler for. A change of set rebuilds its tap,
/// whose press group mounts a recognizer for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PressSet {
    tap: bool,
    double_tap: bool,
    long_press: bool,
    secondary_tap: bool,
}

impl PressSet {
    fn any(self) -> bool {
        self.primary() || self.secondary_tap
    }

    /// Whether a press of the primary button has a handler: Flutter's
    /// `_primaryButtonEnabled`. Only then does the well take a primary press
    /// and show its wave.
    fn primary(self) -> bool {
        self.tap || self.double_tap || self.long_press
    }
}

/// An M3 interactive surface over a child: a state layer and press ripples,
/// clipped to its shape — see [`InkWell`]'s docs.
///
/// # One type for `InkWell` and `InkResponse`
///
/// A contained, rectangular-highlight `InkWell` and a free-form
/// `InkResponse` only differ in ink clipping. FLUI ships one bounded type:
/// its ink is clipped to [`InkWell::shape`].
///
/// # Feedback owned by the well
///
/// The well owns its feedback, the way Compose's `Indication` does: there is
/// no ink-feature registry on an ancestor `Material`, so a ripple can never
/// paint outside the well that started it. The ripple module holds the state
/// layer, the waves and their timing. Colours resolve in this order:
///
/// - [`InkWell::overlay_color`] for the current
///   [`WidgetStates`](flui_sdk::widgets::WidgetStates), alpha included —
///   the component styles (buttons, checkbox, …) set it;
/// - otherwise the ambient [`RippleConfiguration`](crate::RippleConfiguration)
///   colour, else the [`Theme`]'s `on_surface`, at the
///   [`StateLayerAlpha`](crate::StateLayerAlpha) of the active state.
///
/// A [`RippleScope`] with no configuration turns both the
/// ripple and the state layer off. Under reduced motion the well paints the
/// state layer only, `Pressed` included, and no expanding wave.
///
/// # One node for its behaviours
///
/// The well mounts the catalogs' private interactive node (ADR-0322): one
/// element and one render object carry its tap, its focus node and ring, its
/// activation bindings and the interaction states, where a well used to nest
/// a `GestureDetector`, a `MouseRegion`, `Actions`, `Focus` and `FocusRing`.
/// The node runs the same recognizers, focus node and semantics those
/// wrappers do, so nothing a user or a tool observes changes. Flutter's
/// `InkWell` composes `Actions`, `Focus`, `MouseRegion` and
/// `GestureDetector` the same way; the collapse is FLUI's, inside the
/// catalog.
///
/// # `enabled` derivation (`isInteractive`)
///
/// Flutter's `enabled` is `true` when any of its press callbacks is set
/// (`isWidgetEnabled`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:1291-1303`).
/// This well takes [`InkWell::on_tap`], [`InkWell::on_double_tap`],
/// [`InkWell::on_long_press`] and [`InkWell::on_secondary_tap`], so its switch is
/// whether any of them is set, unless the
/// control around it sets one: a `ListTile` is enabled or not whatever its
/// handler. The switch is the node's (ADR-0322 §2, §3): while it is off
/// [`WidgetState::Disabled`] is set, and a well that describes a control
/// says in its semantics that it is disabled. The
/// well responds only while it is on and has a handler; otherwise no
/// recognizer joins an arena, hover stops updating [`WidgetState::Hovered`]
/// (Flutter: `handleMouseEnter` gates `handleHoverChange` on `enabled`), the
/// well cannot take focus, and the activation intents stay declared and
/// switched off, so an Enter reaching it stops there rather than activating
/// an enclosing control. An enabled well with no handler is not disabled.
/// A well is still hit where it is, as its opaque mouse region made it.
///
/// # Cursor
///
/// The well shows Flutter's default, `WidgetStateMouseCursor.adaptiveClickable`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:1380-1383`):
/// the pointing hand on the web while it can be pressed, and the arrow on
/// every other platform, over the cursor of what lies behind it; its child's
/// own cursor still shows over the child. A well that cannot be pressed
/// applies no cursor (ADR-0322 §2), where Flutter shows the arrow. It takes
/// no `mouse_cursor` of its own.
///
/// # Press-state timing
///
/// [`WidgetState::Pressed`] is the node's from the tap's down (ADR-0595) to its up or
/// cancel, as Flutter's `handleTapDown`/`handleTap` set and clear it. An
/// activation (a tap, a key, an assistive request) then holds it for
/// `_activationDuration` (100 ms, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:863`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:896`): Flutter
/// does so for a synthetic activation with no down/up pair, and this well
/// does so for every activation, so a quick tap under reduced motion, where
/// no wave shows it, still shows a pressed state. The well takes a hold on
/// `Pressed` from its controller (`WidgetStatesController::hold_pressed`,
/// which counts it beside the node's contact), runs `on_tap`, then starts the
/// timer that drops the hold: a one-shot
/// [`flui_sdk::animation::AnimationController`] on the ambient
/// [`flui_sdk::view::environment::AnimationRegistryScope`]. A controller handed over
/// under the hold gets a hold of its own. Standalone (no
/// `AnimationRegistryScope` above this `InkWell`) there is no clock to time it against,
/// so the hold ends at once.
///
/// The ripple itself follows the pointer contact rather than this timer: a
/// wave starts on the tap recognizer's down and fades out on the contact's
/// up or cancel, or at once when the recognizer gives the contact up (past
/// the slop, or lost the arena).
///
/// # `WidgetStatesController` integration
///
/// [`InkWell::states_controller`] accepts an external controller (shared
/// with a caller that also wants to read/drive the same state set); absent
/// one, the state owns a private [`WidgetStatesController`].
#[derive(Clone, StatefulView)]
pub struct InkWell {
    child: Option<BoxedView>,
    press: Option<BoundPress>,
    overlay_color: WidgetStateProperty<Option<Color>>,
    shape: MaterialShape,
    states_controller: Option<WidgetStatesController>,
    focus_node: Option<Rc<FocusNode>>,
    focus_indicator: FocusIndicator,
    ink: PaintOrder,
    /// What few wells set (the control they stand for, the presses beyond
    /// the tap), shared: a well that sets none pays one word for it.
    seldom: Option<Rc<SeldomParts>>,
    /// The well's switch, when the control around it sets one: a `ListTile`
    /// is enabled or not whatever its handler. `None` takes the switch from
    /// the handler, as Flutter's `isWidgetEnabled` does.
    enabled: Option<bool>,
    #[view(site)]
    site: CreationSite,
}

impl Default for InkWell {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl InkWell {
    /// An `InkWell` with no child, no tap handler (disabled), no overlay
    /// color configured (paints nothing extra), and the plain rectangle
    /// shape. Flutter's `InkWell.child` is nullable: a well without one
    /// sizes to its constraints' smallest box and still takes hits.
    #[track_caller]
    pub fn new() -> Self {
        Self {
            child: None,
            press: None,
            overlay_color: WidgetStateProperty::all(None),
            shape: MaterialShape::default(),
            states_controller: None,
            focus_node: None,
            focus_indicator: FocusIndicator::Ring,
            ink: PaintOrder::UnderChild,
            seldom: None,
            enabled: None,
            site: CreationSite::here(),
        }
    }

    /// Sets the child. The ink lies under it, unless [`ink_over_child`](Self::ink_over_child) says
    /// otherwise.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Some(BoxedView::new(child.into_view()));
        self
    }

    /// Draws the ink over the child, for a child that paints its whole box: a photo, a filled
    /// card. Under such a child nothing of the ink is seen.
    ///
    /// The ink covers all the child holds: text over a photo is tinted with it, and so is a control
    /// inside the child. The focus ring stays over the ink. It takes the place of Flutter's `Ink`
    /// and `Ink.image`, which move a decoration into the `Material` below for a well to draw over.
    ///
    /// ```
    /// use flui_material::InkWell;
    /// use flui_sdk::painting::styling::Color;
    /// use flui_sdk::widgets::{ColoredBox, SizedBox};
    ///
    /// let photo = ColoredBox::new(Color::BLUE).child(SizedBox::new(120.0, 80.0));
    /// let opens = InkWell::new().ink_over_child().child(photo).on_tap(|_ctx| {});
    /// ```
    #[must_use]
    pub fn ink_over_child(mut self) -> Self {
        self.ink = PaintOrder::OverChild;
        self
    }

    /// Sets the tap handler. A handler for any press is what makes this
    /// `InkWell` interactive — see [`InkWell`]'s docs's `enabled`
    /// section.
    #[must_use]
    #[track_caller]
    pub fn on_tap<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.press = Some(BoundPress::from(event_callback(callback)));
        self
    }

    /// Sets what the well does when it is pressed, as [`Press::host`](flui_sdk::widgets::Press::host) gives it
    /// to the control the well stands for. `None` leaves the well with no tap handler.
    #[must_use]
    pub(crate) fn press(mut self, press: Option<BoundPress>) -> Self {
        self.press = press;
        self
    }

    /// Sets the state-resolved feedback color, alpha included. Where it
    /// resolves to `None`, the ambient ripple configuration's color applies
    /// — see [`InkWell`]'s docs.
    #[must_use]
    pub fn overlay_color(mut self, overlay_color: WidgetStateProperty<Option<Color>>) -> Self {
        self.overlay_color = overlay_color;
        self
    }

    /// Sets the shape the state layer and ripple are clipped to. Defaults to
    /// a plain rectangle.
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.shape = shape;
        self
    }

    /// Shares an external [`WidgetStatesController`] instead of the private
    /// one this widget otherwise owns.
    #[must_use]
    pub fn states_controller(mut self, controller: WidgetStatesController) -> Self {
        self.states_controller = Some(controller);
        self
    }

    /// Drives an external [`FocusNode`] instead of a widget-owned one.
    /// Exposed primarily so a caller
    /// (or a test) can request focus on this `InkWell` from outside the
    /// widget tree via [`FocusNode::request_focus`].
    #[must_use]
    pub fn focus_node(mut self, node: Rc<FocusNode>) -> Self {
        self.focus_node = Some(node);
        self
    }

    /// How the well shows visible focus; [`FocusIndicator::Ring`] unless a
    /// control draws its own.
    #[must_use]
    pub(crate) fn focus_indicator(mut self, indicator: FocusIndicator) -> Self {
        self.focus_indicator = indicator;
        self
    }

    /// Describes the control the well stands for to assistive technology on
    /// the well's own node: `ButtonStyleButton`'s button, which Flutter wraps
    /// around its `InkWell` as a `Semantics`. The node's switch sets
    /// `enabled`, and its tap and focus add their actions and flags.
    #[must_use]
    pub(crate) fn description(mut self, description: Description) -> Self {
        self.seldom_mut().description = Some(description);
        self
    }

    /// Sets the well's switch apart from its handler: an enabled well with
    /// no handler is not disabled, and still mounts no tap, takes no focus
    /// and tracks no pointer (ADR-0322 §2). Defaults to whether a press has a
    /// handler ([`InkWell::on_tap`] and the presses beside it).
    #[must_use]
    pub(crate) fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
        self
    }

    /// The well's switch, the one value both its seed of
    /// [`WidgetState::Disabled`] and its node's switch read — see the module
    /// doc's `enabled` section.
    fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(self.has_handler())
    }

    /// Whether the well responds to interaction: enabled and given a handler.
    fn is_interactive(&self) -> bool {
        self.is_enabled() && self.has_handler()
    }

    /// Whether any press of the well has a handler: Flutter's
    /// `isWidgetEnabled` over the presses this well takes.
    fn has_handler(&self) -> bool {
        self.presses().any()
    }

    /// The presses the well has a handler for.
    fn presses(&self) -> PressSet {
        PressSet {
            tap: self.press.is_some(),
            ..self
                .seldom
                .as_deref()
                .map_or_else(PressSet::default, SeldomParts::presses)
        }
    }

    /// The seldom parts to write, allocated on the first one a well sets.
    fn seldom_mut(&mut self) -> &mut SeldomParts {
        Rc::make_mut(self.seldom.get_or_insert_with(Rc::default))
    }

    /// Sets the handler of a double tap. A well with one waits for the
    /// double-tap timeout before a lone tap fires, as Flutter's does.
    #[must_use]
    #[track_caller]
    pub fn on_double_tap<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.seldom_mut().double_tap = Some(event_callback(callback));
        self
    }

    /// Sets the handler of a long press, which assistive technology is
    /// offered as *show context menu*.
    #[must_use]
    #[track_caller]
    pub fn on_long_press<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.seldom_mut().long_press = Some(event_callback(callback));
        self
    }

    /// Sets the handler of a tap of the secondary button.
    #[must_use]
    #[track_caller]
    pub fn on_secondary_tap<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.seldom_mut().secondary_tap = Some(event_callback(callback));
        self
    }
}

impl std::fmt::Debug for InkWell {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InkWell")
            .field("press", &self.press)
            .field("enabled", &self.enabled)
            .field("overlay_color", &self.overlay_color)
            .field("shape", &self.shape)
            .finish_non_exhaustive()
    }
}

/// An activation's hold on [`WidgetState::Pressed`] and the
/// [`PRESS_DEACTIVATION_DELAY`] timer that ends it (ADR-0322 §3): live from
/// the activation until the timer settles, the next activation restarts it,
/// or the well is unmounted.
#[derive(Default)]
struct Activation {
    timer: Option<DrivenController>,
    hold: Option<PressHold>,
}

/// A well's handlers as a build gave them: the tap, and the seldom parts
/// that hold the other presses.
#[derive(Default)]
struct Handlers {
    press: Option<BoundPress>,
    seldom: Option<Rc<SeldomParts>>,
}

/// What the well's state, its tap, its key bindings and its deactivation
/// timer share, in one allocation: the current handlers, the activation and
/// the indication. The tap and the bindings are made once per state and read
/// this at event time, so a rebuild allocates none of them.
///
/// Nothing this holds refers back to the tap or the bindings, so the
/// strong references they hold form no cycle; the timer's listener holds it
/// weakly.
struct Core {
    /// The handlers the last `build()` gave: refreshed every build, so an
    /// activation or a press always calls the *current* one.
    handlers: RefCell<Handlers>,
    /// The last activation: its hold on `Pressed` and the timer that ends
    /// it.
    activation: RefCell<Activation>,
    /// The state layer and ripple, shared with the painter.
    indication: Rc<Indication>,
    /// What the platform answers a press with.
    feedback: RefCell<PressFeedback>,
    /// This core, for the deactivation timer's listener.
    this: std::rc::Weak<Self>,
}

impl Core {
    /// Cancels and disposes any in-flight press-deactivation timer.
    /// Idempotent (a no-op when nothing is pending). The slot borrow ends
    /// before the timer is dropped.
    fn cancel_pending_deactivation(&self) {
        let taken = self.activation.borrow_mut().timer.take();
        drop(taken);
    }

    /// Ends the activation's hold on `Pressed`, if one is live. The slot
    /// borrow ends before the controller's listeners run.
    fn release_press_hold(&self) {
        let taken = self.activation.borrow_mut().hold.take();
        drop(taken);
    }

    /// What the last build gave the well to do when it is pressed: cloned out, so the slot is free while it
    /// runs. A well that is off or has none cannot be operated, and its node delivers no activation; an
    /// activation that arrives anyway finds none here and shows no press.
    fn current_press(&self) -> Option<BoundPress> {
        self.handlers.borrow().press.clone()
    }

    /// One activation for a tap and for the keyboard: Flutter's
    /// `activateOnIntent` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:882-899`) is both what its
    /// `ActivateIntent`/`ButtonActivateIntent` actions run and what the tap
    /// runs.
    fn activate(
        &self,
        press: &BoundPress,
        ctx: &mut flui_sdk::view::EventContext<'_>,
    ) -> ActionOutcome {
        // Flutter order (`activateOnIntent`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:882-899`):
        // `WidgetState.pressed` is set FIRST, THEN `widget.onTap?.call()`
        // fires, and only after that does the hold start. A handler that
        // reads the states set (e.g. to resolve its own overlay) observes
        // `Pressed`.
        let hold = self.indication.states().hold_pressed();
        self.feedback().tap();
        let outcome = press.press(ctx);
        self.cancel_pending_deactivation();
        // The new hold is taken before the old one goes, so `Pressed` stays
        // set across a second activation.
        let outgoing = self.activation.borrow_mut().hold.replace(hold);
        drop(outgoing);
        self.begin_press_deactivation();
        outcome
    }

    /// Starts the [`PRESS_DEACTIVATION_DELAY`] timer that ends the
    /// activation's hold on [`WidgetState::Pressed`] — see [`InkWell`]'s docs's
    /// "Press-state timing" section.
    ///
    /// The activation's timer must already be empty (the caller cancels any
    /// previous timer first): this only ever installs, never cancels.
    fn begin_press_deactivation(&self) {
        let Some(animation_registry) = self.indication.animation_registry() else {
            // No ambient AnimationRegistryScope: no clock to time the delay against. The
            // simplest available degrade is immediate deactivation —
            // documented in [`InkWell`]'s docs, the same shape `GestureDetector`
            // already uses for its own deadline-driven gestures without a
            // binding.
            self.release_press_hold();
            return;
        };

        let owner = AnimationController::builder(PRESS_DEACTIVATION_DELAY)
            .debug_label("InkWell.press")
            .behavior(flui_sdk::animation::AnimationBehavior::Preserve)
            .build_on(Some(&animation_registry));
        let controller = owner.controller().clone();

        // Completion changes the pressed state, which the states listener
        // takes to the state layer. The next press withdraws and disposes
        // the pending timer through `cancel_pending_deactivation`.
        let core = std::rc::Weak::clone(&self.this);
        // This callback lives until its owned timer is canceled or retired.
        controller
            .listen_status(Rc::new(move |status| {
                if status == AnimationStatus::ForwardSettled
                    && let Some(core) = core.upgrade()
                {
                    core.release_press_hold();
                }
            }))
            .forget();

        if let Err(error) = controller.forward_from(0.0) {
            tracing::debug!(?error, "InkWell press-deactivation timer failed to start");
            self.release_press_hold();
            return;
        }

        let outgoing = self.activation.borrow_mut().timer.replace(owner);
        drop(outgoing);
    }

    /// What the well answers a press with, cloned out so the slot is free while
    /// it plays.
    fn feedback(&self) -> PressFeedback {
        self.feedback.borrow().clone()
    }

    /// The current handler of a press beyond the tap, which `slot` picks:
    /// cloned out, so the slot is free while the handler runs. `None` for a
    /// well built without it since the press group was made.
    fn seldom_handler(
        &self,
        slot: impl Fn(&SeldomParts) -> &Option<TapCallback>,
    ) -> Option<TapCallback> {
        let handlers = self.handlers.borrow();
        handlers
            .seldom
            .as_deref()
            .and_then(|parts| slot(parts).clone())
    }

    /// Run the current [`seldom_handler`](Self::seldom_handler), if any.
    fn run_seldom(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        slot: impl Fn(&SeldomParts) -> &Option<TapCallback>,
    ) {
        if let Some(handler) = self.seldom_handler(slot) {
            handler(ctx);
        }
    }

    /// What a key activation runs: a wave from the centre, released at
    /// once, then the activation. A disabled well's node keeps these
    /// bindings declared and switched off, so the intent stops at the well.
    fn activate_by_key(&self, ctx: &mut flui_sdk::view::EventContext<'_>) -> ActionOutcome {
        let Some(press) = self.current_press() else {
            return ActionOutcome::NotPerformed;
        };
        // A key activation has no contact: its wave grows from the centre
        // and is released at once.
        self.indication.press(None, None);
        self.indication.release(None);
        self.activate(&press, ctx)
    }
}

impl Pressable for Core {
    fn press(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        let Some(press) = self.current_press() else {
            return Ok(ActionOutcome::NotPerformed);
        };
        // Judged before the well shows a press.
        let press = press.with(given)?;
        Ok(self.activate(&press, ctx))
    }

    fn arguments(&self) -> ArgumentForms {
        let handlers = self.handlers.borrow();
        handlers
            .press
            .as_ref()
            .map_or_default(BoundPress::arguments)
    }
}

impl Action<ActivateIntent> for Core {
    fn invoke(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        _intent: &ActivateIntent,
    ) -> ActionOutcome {
        self.activate_by_key(ctx)
    }
}

impl Action<ButtonActivateIntent> for Core {
    fn invoke(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        _intent: &ButtonActivateIntent,
    ) -> ActionOutcome {
        self.activate_by_key(ctx)
    }
}

/// Persistent state behind [`InkWell`] — see [`StatefulView`]/[`ViewState`].
pub struct InkWellState {
    states: WidgetStatesController,
    /// The indication's listener on `states`, re-made on the controller
    /// `did_update_view` swaps in; inert once `dispose` has detached it.
    states_listener: Subscription,
    core: Rc<Core>,
    /// The activation intents bound to `core`, made once, so the node keeps
    /// the chain it layered them in across builds.
    bindings: ActionBindings,
    /// The tap and the wave it drives, made again only when the set of
    /// presses with a handler changes: it reads the handlers from `core` at
    /// event time. The node is handed it while the well is enabled and has a
    /// handler.
    tap: Rc<ControlTap>,
}

impl std::fmt::Debug for InkWellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InkWellState")
            .field("states", &self.states)
            .field(
                "has_pending_deactivation",
                &self.core.activation.borrow().timer.is_some(),
            )
            .finish_non_exhaustive()
    }
}

/// Listen to `states` for `indication`: every change moves the state layer,
/// which repaints through the painter's listenable. The well rebuilds only to
/// attach the painter, when the change makes an idle well visible
/// (ADR-0322 §3).
fn listen_to_states(states: &WidgetStatesController, indication: &Rc<Indication>) -> Subscription {
    let indication = Rc::downgrade(indication);
    states.listen(Rc::new(move || {
        if let Some(indication) = indication.upgrade() {
            indication.sync();
            indication.attach_when_active();
        }
    }))
}

impl InkWellState {
    /// Detach the listener on `states`, leaving an inert subscription.
    fn unlisten(&mut self) {
        std::mem::replace(&mut self.states_listener, Subscription::inert()).detach();
    }

    /// Read the ambient clock, ripple configuration, theme colour and motion
    /// policy, registering a dependency on each.
    fn read_ambient(&self, ctx: &dyn LifecycleContext) {
        let mut feedback = self.core.feedback();
        feedback.update(ctx);
        let displaced = self.core.feedback.replace(feedback);
        drop(displaced);
        let scope = MotionScope::of(ctx);
        let has_clock = scope.animation_registry().is_some();
        let indication = &self.core.indication;
        indication.bind(scope);
        let configuration = RippleScope::of(ctx);
        let content_color = Theme::color_scheme_of(ctx).map(|scheme| scheme.on_surface);
        let reduce_motion = MediaQuery::motion_of(ctx) == Some(MotionPolicy::Reduce);
        indication.update_style(|style| {
            style.configuration = configuration;
            style.content_color = content_color;
            style.reduce_motion = reduce_motion;
            style.has_clock = has_clock;
        });
    }
}

impl StatefulView for InkWell {
    type State = InkWellState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let states = self.states_controller.clone().unwrap_or_default();
        // The node writes `Disabled` (ADR-0322 §3) when it mounts, inside this
        // well's first build. Seeding the same value here, from the same
        // switch and before the listener exists, keeps that write from
        // notifying the well while it builds.
        states.update(WidgetState::Disabled, !self.is_enabled());
        // Fired later, by the indication when its painter attaches or
        // detaches, never from `build` (ADR-0018).
        let indication = Indication::new(
            states.clone(),
            IndicationStyle {
                overlay_color: self.overlay_color.clone(),
                configuration: None,
                content_color: None,
                reduce_motion: false,
                has_clock: false,
                focus_layer: self.focus_indicator == FocusIndicator::Halo,
            },
            ctx.rebuild_handle(),
            (ctx.async_driver().zip(ctx.timer())).map(|(driver, timer)| Alarm { driver, timer }),
        );
        let core = Rc::new_cyclic(|this| Core {
            handlers: RefCell::new(Handlers {
                press: self.press.clone(),
                seldom: self.seldom.clone(),
            }),
            activation: RefCell::default(),
            feedback: RefCell::new(PressFeedback::of(ctx)),
            indication,
            this: std::rc::Weak::clone(this),
        });
        let tap = Rc::new(press_feedback(&core, self.presses()));
        let bindings = ActionBindings::new([
            ActionBinding::shared::<ActivateIntent, Core>(&core),
            ActionBinding::shared::<ButtonActivateIntent, Core>(&core),
        ]);
        // From here on every real change of the states set (hover/focus/
        // press/disabled) moves the state layer.
        let states_listener = listen_to_states(&states, &core.indication);
        InkWellState {
            states,
            states_listener,
            core,
            bindings,
            tap,
        }
    }
}

impl ViewState<InkWell> for InkWellState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.read_ambient(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.read_ambient(ctx);
        let pending = self.core.activation.borrow_mut().timer.take();
        if let Some(mut owner) = pending {
            if let Err(error) = owner.rebind(self.core.indication.animation_registry().as_ref()) {
                tracing::error!(%error, "InkWell lost its frame registry");
            }
            let displaced = {
                let slot = &mut self.core.activation.borrow_mut().timer;
                if slot.is_none() {
                    slot.replace(owner)
                } else {
                    Some(owner)
                }
            };
            drop(displaced);
        }
    }

    fn did_update_view(&mut self, old_view: &InkWell, new_view: &InkWell) {
        // A disabled well ends its activation: the hold goes with it, so
        // enabling the well again inside the delay shows no press.
        if !new_view.is_interactive() {
            self.core.cancel_pending_deactivation();
            self.core.release_press_hold();
        }
        // A new set of presses mounts a new press group, whose recognizers
        // the tap shapes; the same set keeps the tap and its group.
        let presses = new_view.presses();
        if presses != old_view.presses() {
            self.tap = Rc::new(press_feedback(&self.core, presses));
        }
        // Re-home the states controller when the caller swaps in a
        // genuinely different one. A rebuild that re-clones the SAME
        // external controller, or leaves both `None` (keeping the private
        // one this state already owns), is not a swap: `WidgetStatesController`
        // has no `PartialEq`, so identity is `is_same`, not value equality.
        let controller_changed = match (&old_view.states_controller, &new_view.states_controller) {
            (Some(old), Some(new)) => !old.is_same(new),
            (None, None) => false,
            _ => true,
        };

        if controller_changed {
            self.unlisten();

            self.states = new_view.states_controller.clone().unwrap_or_default();
            self.core.indication.set_states(self.states.clone());
            // A hold under way follows the activation to the new controller.
            if self.core.activation.borrow().hold.is_some() {
                let moved = self.states.hold_pressed();
                let outgoing = self.core.activation.borrow_mut().hold.replace(moved);
                drop(outgoing);
            }

            // Seeded before the listener, as in `create_state` (Flutter:
            // `initStatesController` runs again on a controller swap,
            // `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:943`): the node writes the same value to the
            // controller it is handed during this build.
            self.states
                .update(WidgetState::Disabled, !new_view.is_enabled());

            self.states_listener = listen_to_states(&self.states, &self.core.indication);
        } else if new_view.is_enabled() != old_view.is_enabled() {
            // The node writes the new `Disabled` during this build; seeded
            // here, that write notifies nobody mid-build.
            self.states
                .update(WidgetState::Disabled, !new_view.is_enabled());
        }

        // A new overlay color or controller retargets the state layer.
        let overlay_color = new_view.overlay_color.clone();
        let focus_layer = new_view.focus_indicator == FocusIndicator::Halo;
        self.core.indication.update_style(|style| {
            style.overlay_color = overlay_color;
            style.focus_layer = focus_layer;
        });
    }

    fn build(&self, view: &InkWell, _ctx: &dyn BuildContext) -> impl IntoView {
        let interactive = view.is_interactive();
        // The replaced handler is dropped after the slot's borrow ends: its
        // `Drop` is the author's.
        let replaced = self.core.handlers.replace(Handlers {
            press: view.press.clone(),
            seldom: view.seldom.clone(),
        });
        drop(replaced);

        // An idle well attaches no painter, so it records nothing; a state
        // change or a press that makes it visible rebuilds it with one.
        let indication = &self.core.indication;
        let active = indication.is_active();
        indication.set_painted(active);
        let child = (view.child.clone()).unwrap_or_else(|| SizedBox::shrink().boxed());

        // `_actionMap` around the focus node (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:851-854`,
        // `flutter/flutter@3.50.1 packages/flutter/lib/src/material/ink_well.dart:1388`): Enter, Space and Select on the focused well reach
        // these through the root shortcuts (ADR-0079). The actions run inside
        // the key event's dispatch and hand its `ctx` to the activation, the
        // same one a tap's recognizer opens.
        //
        // `Focused` follows the primary focus and `FocusVisible` the focus a
        // user can see (ADR-0079): a pointer press that focuses the well
        // leaves no ring, halo or overlay behind. The node writes both, with
        // `Hovered`, `Pressed` and `Disabled`, to the well's controller.
        // Its hit-test behaviour is the opaque mouse region's the well had:
        // hit over its whole box, enabled or not.
        let mut node = InteractiveNode::new(child)
            .behavior(HitTestBehavior::Opaque)
            .cursor(ControlCursor::ADAPTIVE_CLICKABLE)
            .enabled(view.is_enabled())
            .states(self.states.clone())
            .bindings(&self.bindings);
        node = match &view.focus_node {
            Some(focus_node) => node.focus_node(Rc::clone(focus_node)),
            None => node.focusable("InkWell"),
        };
        if let Some(description) = view
            .seldom
            .as_deref()
            .and_then(|parts| parts.description.as_ref())
        {
            node = node.semantics(description.clone());
        }
        if view.focus_indicator == FocusIndicator::Ring {
            node = node.focus_ring(view.shape.outline());
        }
        if active {
            let painter = IndicationPainter {
                indication: Rc::clone(indication),
                shape: view.shape,
            };
            node = node.drawing(Rc::new(painter), view.ink);
        }
        if interactive {
            node = node.tap(Rc::clone(&self.tap));
        }
        node
    }

    fn dispose(&mut self) {
        // Detached first: releasing the press hold below writes `states`,
        // and a disposed well's indication must not follow it.
        self.unlisten();
        self.core.cancel_pending_deactivation();
        self.core.release_press_hold();
        self.core.indication.dispose();
    }
}

/// The tap and the wave it drives. The wave follows the press the tap
/// recognizer shows: it starts at the down (at once when no rival holds the
/// contact, else after the press timeout or at the win; at the win alone while a
/// tap nearer the contact would take a release, ADR-0595) and ends with that
/// contact's up or cancel. A contact that was never shown as pressed started
/// no wave and ends none.
///
/// The raw ends of the contact end the wave too: the last held button's up,
/// the primary button's release under another held button, or the
/// pointer's cancel. They arrive before the recognizer sees the same event,
/// and only observe, so recognition is untouched.
///
/// Made when the state is created and again when the set of presses with a
/// handler changes: the tap reads the current handlers from `core`.
fn press_feedback(core: &Rc<Core>, presses: PressSet) -> ControlTap {
    let (on_up, on_button_up, on_cancel) = (Rc::clone(core), Rc::clone(core), Rc::clone(core));
    let mut feedback = ControlTap::new()
        // An `Up` is the last held button coming up, so it always ends the
        // press. A button released while another is still held arrives as a
        // `ButtonChange` (through a move): only the primary's ends the press
        // there.
        .on_pointer_up(move |_ctx, dispatch: PointerDispatch<'_>| {
            if let PointerEvent::Up(release) = dispatch.local {
                on_up.indication.release(Some(release.pointer.id.get()));
            }
        })
        .on_pointer_move(move |_ctx, dispatch: PointerDispatch<'_>| {
            if let PointerEvent::ButtonChange(ButtonChange::Released(release)) = dispatch.local
                && release.button().number().get() == 1
            {
                on_button_up
                    .indication
                    .release(Some(release.pointer.id.get()));
            }
        })
        .on_pointer_cancel(move |_ctx, dispatch: PointerDispatch<'_>| {
            if let PointerEvent::Cancel(cancel) = dispatch.local {
                on_cancel.indication.cancel(Some(cancel.pointer.id.get()));
            }
        });
    // The wave follows a primary press only while one of the primary presses
    // has a handler, as Flutter's `InkWell` wires its tap slots on
    // `_primaryButtonEnabled`: a well that takes only the secondary tap leaves
    // a primary press to the detectors around it.
    if presses.primary() {
        let (down, up, cancel) = (Rc::clone(core), Rc::clone(core), Rc::clone(core));
        feedback = feedback
            .on_tap_down(move |_ctx, details| {
                down.indication.press(
                    Some(Point::new(
                        details.local_position.dx,
                        details.local_position.dy,
                    )),
                    Some(details.pointer.get()),
                );
            })
            .on_tap_up(move |_ctx, details| {
                up.indication.release(Some(details.pointer.get()));
            })
            .on_tap_cancel(move |_ctx, details| {
                cancel.indication.cancel(Some(details.pointer.get()));
            });
    }
    // Each press is a slot of the group only while the well has its handler:
    // assistive technology is offered a click only for a tap handler, a
    // double tap delays every lone tap, and a long press offers a context
    // menu.
    if presses.tap {
        feedback = feedback.on_press(Rc::clone(core) as Rc<dyn Pressable>);
    }
    if presses.double_tap {
        let core = Rc::clone(core);
        feedback =
            feedback.on_double_tap(move |ctx| core.run_seldom(ctx, |parts| &parts.double_tap));
    }
    if presses.long_press {
        let core = Rc::clone(core);
        feedback = feedback.on_long_press(move |ctx| {
            if let Some(handler) = core.seldom_handler(|parts| &parts.long_press) {
                core.feedback().long_press();
                handler(ctx);
            }
        });
    }
    if presses.secondary_tap {
        let core = Rc::clone(core);
        feedback = feedback
            .on_secondary_tap(move |ctx| core.run_seldom(ctx, |parts| &parts.secondary_tap));
    }
    feedback
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use flui_objects::RenderInteractive;
    use flui_protocol::geometry::LogicalPoint;
    use flui_rendering::layout::Mounted;
    use flui_sdk::widgets::{Actions, Focus, SizedBox, Text};
    use flui_testing::fixture::SharedSignal;
    use flui_testing::scenario::gesture::{Gesture, Pointer};
    use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

    use super::*;

    /// A well whose switch and handler a test sets apart, as a `ListTile`
    /// does, over a focusable descendant labelled "Inside".
    #[derive(Clone, StatefulView)]
    struct SwitchedWell {
        enabled: SharedSignal<bool>,
        handler: SharedSignal<bool>,
        states: WidgetStatesController,
        inner: Rc<FocusNode>,
    }

    impl SwitchedWell {
        fn new(enabled: bool, handler: bool) -> Self {
            Self {
                enabled: SharedSignal::new(enabled),
                handler: SharedSignal::new(handler),
                states: WidgetStatesController::default(),
                inner: FocusNode::with_debug_label("inside-a-switched-well"),
            }
        }

        fn has(&self, state: WidgetState) -> bool {
            self.states.value().contains_state(state)
        }
    }

    struct SwitchedWellState {
        enabled: Signal<bool>,
        handler: Signal<bool>,
    }

    impl StatefulView for SwitchedWell {
        type State = SwitchedWellState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            SwitchedWellState {
                enabled: self.enabled.bind(ctx),
                handler: self.handler.bind(ctx),
            }
        }
    }

    impl ViewState<SwitchedWell> for SwitchedWellState {
        fn build(&self, view: &SwitchedWell, ctx: &dyn BuildContext) -> impl IntoView {
            let well = InkWell::new()
                .child(
                    Focus::new(SizedBox::new(80.0, 40.0).child(Text::new("Inside")))
                        .focus_node(Rc::clone(&view.inner)),
                )
                .states_controller(view.states.clone())
                .enabled(self.enabled.get(ctx));
            if self.handler.get(ctx) {
                well.on_tap(|_ctx| {})
            } else {
                well
            }
        }
    }

    /// `view` in an 80 by 40 window.
    fn mount(view: impl IntoView) -> Tester {
        Tester::mount_in(view, TestWindow::new(WindowSpec::new(80, 40)))
    }

    /// A mouse with no button down moves to the middle of the window.
    fn hover(t: &mut Tester) {
        t.perform(
            &Gesture::new()
                .pointer(Pointer::mouse(LogicalPoint::new(40.0, 20.0)))
                .build(),
        );
    }

    /// The well's switch, not its handler, writes `Disabled`: an enabled
    /// well without a handler is not disabled, and turning the switch with
    /// the handler kept brings the controller along, from the seed before
    /// the build as from the node within it.
    ///
    /// Red-check: take the switch from the handler alone (`is_enabled`
    /// ignoring `enabled`), and the well without a handler is disabled.
    /// ```diff
    /// src/ink_well.rs
    /// -        self.enabled.unwrap_or(self.has_handler())
    /// +        self.has_handler()
    /// ```
    #[test]
    fn the_switch_writes_disabled_whatever_the_handler() {
        for handler in [true, false] {
            let well = SwitchedWell::new(true, handler);
            let mut t = mount(well.clone());
            let disabled = || well.has(WidgetState::Disabled);
            assert!(!disabled(), "handler: {handler}: enabled is not disabled");
            well.enabled.set(false);
            t.pump();
            assert!(disabled(), "handler: {handler}: turned off");
            well.enabled.set(true);
            t.pump();
            assert!(!disabled(), "handler: {handler}: turned on again");
            t.finish();
        }
    }

    /// An enabled well without a handler is not operated: it mounts no
    /// mouse part and no pointer hovers it, as Flutter's `InkWell` without
    /// callbacks. A well with a handler asks for the arrow off the web
    /// (`adaptiveClickable`). The mouse part is the well's
    /// `RenderInteractive::mouse`.
    ///
    /// Red-check: give the node's mouse part to every enabled control (its
    /// press not asked for), and the well without a handler mounts one; drop
    /// the well's cursor, and the one with a handler defers.
    /// ```diff
    /// /crates/flui-widgets/src/interaction/node.rs
    /// -        let hover = view.states.as_ref().filter(|_| view.operable());
    /// +        let hover = view.states.as_ref().filter(|_| view.enabled);
    /// ```
    /// ```diff
    /// src/ink_well.rs
    /// -            .cursor(ControlCursor::ADAPTIVE_CLICKABLE)
    /// +
    /// ```
    #[test]
    fn an_enabled_well_without_a_handler_tracks_no_pointer() {
        use flui_interaction::events::{Cursor, CursorIcon};
        use flui_interaction::pointer::CursorRequest;

        for handler in [true, false] {
            let well = SwitchedWell::new(true, handler);
            let mut t = mount(well.clone());
            let cursor = t
                .frame()
                .read::<Mounted<RenderInteractive>, Option<CursorRequest>>(
                    &find::root(),
                    |object| {
                        object
                            .configuration()
                            .mouse()
                            .map(|mouse| mouse.cursor().clone())
                    },
                )
                .expect("the well's node is one interactive object");
            let expected =
                handler.then_some(CursorRequest::Show(Cursor::Icon(CursorIcon::Default)));
            assert_eq!(cursor, expected, "handler: {handler}: the mouse part");
            hover(&mut t);
            t.pump();
            assert_eq!(
                well.has(WidgetState::Hovered),
                handler,
                "handler: {handler}: hovered"
            );
            t.finish();
        }
    }

    /// A hovered well that loses its handler and stays enabled keeps no
    /// `Hovered` (no exit will come to clear it, its mouse part keeps no target) and
    /// is not disabled; Tab passes it, and an Enter from a focused descendant
    /// stops at it and presses nothing. Its activation declines without a
    /// handler, so this Enter does not tell switched-off bindings from live
    /// ones: the node's
    /// `switch_tests::an_enabled_node_without_a_press_binds_nothing_live`
    /// holds that row.
    ///
    /// Red-check: carry `Hovered` while the well is merely enabled
    /// (`write_states` gating on `enabled`), and the hover sticks.
    /// ```diff
    /// /crates/flui-widgets/src/interaction/node.rs
    /// -        if carried.contains(WidgetStates::HOVERED) && self.operable {
    /// +        if carried.contains(WidgetStates::HOVERED) && self.enabled {
    /// ```
    #[test]
    fn a_well_that_loses_its_handler_keeps_no_hover() {
        struct Outer(Rc<RefCell<u32>>);
        impl Action<ActivateIntent> for Outer {
            fn invoke(
                &self,
                _ctx: &mut flui_sdk::view::EventContext<'_>,
                _intent: &ActivateIntent,
            ) -> ActionOutcome {
                *self.0.borrow_mut() += 1;
                ActionOutcome::Performed
            }
        }

        let outer = Rc::new(RefCell::new(0_u32));
        let well = SwitchedWell::new(true, true);
        let mut t =
            mount(Actions::new(well.clone()).action::<ActivateIntent>(Outer(Rc::clone(&outer))));
        hover(&mut t);
        t.pump();
        assert!(well.has(WidgetState::Hovered), "a handled well hovers");

        well.handler.set(false);
        t.pump();
        assert!(
            !well.has(WidgetState::Hovered),
            "the hover ends with the handler"
        );
        assert!(
            !well.has(WidgetState::Disabled),
            "and the well is not disabled"
        );

        t.press_keys(&["Tab"]);
        t.pump();
        assert!(
            well.inner.has_primary_focus(),
            "Tab skips the well and reaches the focusable inside it"
        );
        t.press_keys(&["Enter"]);
        t.pump();
        assert_eq!(*outer.borrow(), 0, "the Enter stops at the well");
        assert!(!well.has(WidgetState::Pressed), "and presses nothing");
        t.finish();
    }
}
