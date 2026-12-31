//! [`RawButton`] — a pressable area whose callback writes signals through the
//! [`EventContext`] it receives (ADR-0086).

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_interaction::pointer::HitTestBehavior;
use flui_semantics::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_view::prelude::*;

use super::actions::{
    Action, ActionOutcome, ActivateIntent, ActivationPressIntent, ButtonActivateIntent, Intent,
};
use super::focus_host::FocusConfig;
use super::gesture_detector::{PressCallbacks, PressShape, PressSource};
use super::node::{ActionBinding, ActionBindings, Description, InteractiveNode, NodePress};
use super::press::{BoundPress, Press, Pressable};
use crate::widget_state::WidgetStatesController;

/// A theme-free button: its child, a tap target over it, keyboard focus and
/// activation, and the semantics of a button.
///
/// The press callback receives `&mut EventContext<'_>`, the write capability of
/// ADR-0086, so it writes a signal directly:
///
/// ```no_run
/// # use flui_view::{BoxedView, IntoView, ViewExt};
/// # use flui_widgets::prelude::*;
/// # use flui_view::Signal;
/// # use flui_widgets::RawButton;
/// # fn example(count: Signal<i32>) {
/// # let _ = {
/// RawButton::new(Text::new("Increment")).on_pressed(move |ctx| count.update(ctx, |n| *n += 1))
/// # };
/// # }
/// ```
///
/// The callback may return `()` or the `Result` of a write; a refused write
/// is logged on the `flui.signals` target, not dropped silently.
///
/// Pressing it is a primary-button tap anywhere over the child (the tap
/// target is opaque); the keyboard's activation while it has focus — Enter,
/// or Space on its release ([`ActivateIntent`], [`ButtonActivateIntent`]);
/// or the platform's activate action on its semantics node (VoiceOver's
/// VO-Space, `AXPress`, UI Automation's `Invoke`). While focus is visible a
/// [`FocusRing`](super::FocusRing) marks it, in the inherited
/// [`DefaultFocusRingStyle`](super::focus_ring::DefaultFocusRingStyle).
///
/// Without [`on_pressed`](Self::on_pressed) or [`performs`](Self::performs) the button is disabled: it takes no
/// focus, its node says so and offers no action, a tap does nothing, and an
/// activation key reaching it keeps bubbling.
///
/// It is a design-agnostic press primitive with no Material styling and no
/// pressed or hovered look; see `ARCHITECTURE.md`, "`RawButton` is a widgets-layer button".
#[derive(Clone, StatelessView)]
pub struct RawButton {
    press: Option<Press>,
    identifier: Option<std::sync::Arc<str>>,
    states: Option<WidgetStatesController>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for RawButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawButton")
            .field("press", &self.press)
            .finish_non_exhaustive()
    }
}

impl RawButton {
    /// A button showing `child`, disabled until it has an
    /// [`on_pressed`](Self::on_pressed) callback or an intent it [`performs`](Self::performs).
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            press: None,
            identifier: None,
            states: None,
            child: child.into_view().boxed(),
            site: CreationSite::here(),
        }
    }

    /// Call `callback` when the button is pressed, with the dispatch's
    /// `&mut EventContext<'_>`.
    #[must_use]
    #[track_caller]
    pub fn on_pressed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.press = Some(Press::calls(callback));
        self
    }

    /// Perform `intent` when the button is pressed, through the action the [`Actions`](crate::Actions) above it
    /// bind to it, in place of a callback.
    ///
    /// The button is enabled while that action is, and follows it: no condition has to be written beside the
    /// button. An intent no action above is bound to leaves the button disabled. An agent that presses it may set
    /// the fields the intent opens (`#[argument]` of [`Intent`](macro@crate::Intent)).
    #[must_use]
    pub fn performs<I: Intent>(mut self, intent: I) -> Self {
        self.press = Some(Press::performs(intent));
        self
    }

    /// Name the button's node for tests and automation (ADR-0240); see
    /// [`Semantics::identifier`](crate::Semantics::identifier). Never announced.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    /// Write the button's interaction states to `controller`: `Hovered`
    /// while a pointer is inside it, `Pressed`
    /// while a contact is down on it, `Focused` while it holds focus,
    /// `FocusVisible` while that focus is shown, and `Disabled` while it has no press
    /// to run. A design system draws its pressed and
    /// focused looks from the controller; the button clears what it wrote
    /// when it unmounts or is given another one.
    #[must_use]
    pub fn states_controller(mut self, controller: WidgetStatesController) -> Self {
        self.states = Some(controller);
        self
    }
}

/// The button's answer to the activation intents: what its press does. A
/// disabled button's node keeps the bindings declared and switched off, so
/// the intent stops at the button instead of activating an enclosing
/// control.
#[derive(Clone)]
struct Activation(Option<BoundPress>);

impl Activation {
    fn run(&self, ctx: &mut EventContext<'_>) -> ActionOutcome {
        let press = self.0.as_ref();
        press.map_or(ActionOutcome::NotPerformed, |press| press.press(ctx))
    }
}

impl Action<ActivateIntent> for Activation {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        self.run(ctx)
    }
}

impl Action<ButtonActivateIntent> for Activation {
    fn invoke(&self, ctx: &mut EventContext<'_>, _intent: &ButtonActivateIntent) -> ActionOutcome {
        self.run(ctx)
    }
}

/// The button's tap is its press: the action the bindings share answers it
/// too, so the node's tap slot holds no second callback.
impl PressSource for Activation {
    fn callbacks(&self) -> PressCallbacks {
        let press = self.0.as_ref();
        PressCallbacks::tap(press.map(|press| Rc::clone(press.tap())))
    }

    fn shape(&self) -> PressShape {
        PressShape::TAP
    }

    fn click(
        &self,
        ctx: &mut EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        self.0.press(ctx, given)
    }

    fn click_arguments(&self) -> ArgumentForms {
        self.0.arguments()
    }
}

impl NodePress for Activation {}

/// Space's key-down on an enabled button: consumed, so the press and the
/// release that activates belong to the button. It changes nothing, since the
/// button has no pressed look.
impl Action<ActivationPressIntent> for Activation {
    fn invoke(
        &self,
        _ctx: &mut EventContext<'_>,
        _intent: &ActivationPressIntent,
    ) -> ActionOutcome {
        ActionOutcome::Performed
    }
}

impl StatelessView for RawButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::control)
    }
}

impl RawButton {
    /// One `InteractiveNode` carries the tap target, the focus node, the
    /// activation bindings, the semantics and the focus ring.
    fn control(&self, press: Option<BoundPress>, _ctx: &dyn BuildContext) -> BoxedView {
        let enabled = press.is_some();
        let press = Rc::new(Activation(press));
        // One node for assistive technology: the button.
        let description = Description::container(flui_semantics::SemanticsRole::Button)
            .identifier(self.identifier.clone());
        // The bindings are the node's own, so its focus node records them
        // and the root bindings resolve the activation here (ADR-0079).
        let mut node = InteractiveNode::new(self.child.clone())
            .behavior(HitTestBehavior::Opaque)
            .enabled(enabled)
            .focus(FocusConfig::labelled("RawButton"))
            .focus_ring(flui_objects::SurfaceOutline::RECTANGLE)
            .bindings(&ActionBindings::new([
                ActionBinding::shared::<ActivateIntent, Activation>(&press),
                ActionBinding::shared::<ButtonActivateIntent, Activation>(&press),
                ActionBinding::shared::<ActivationPressIntent, Activation>(&press),
            ]));
        // The node replaces its callbacks on every build, so a new closure
        // takes effect on the next press.
        if enabled {
            node = node.press(press);
        }
        if let Some(states) = self.states.clone() {
            node = node.states(states);
        }
        node.semantics(description).boxed()
    }
}
