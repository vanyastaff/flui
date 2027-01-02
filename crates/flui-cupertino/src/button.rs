//! The iOS-style button and its press fade.
//!
//! Implementation notes: the press fade's controller is made at the first
//! press that fades, and each leg starts the next through its
//! `AnimationRunFuture` (ADR-0064); the button's behaviours, focus,
//! activation bindings and semantics are one interactive node (ADR-0322 §1).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_sdk::animation::Animatable;
use flui_sdk::foundation::CreationSite;

use flui_sdk::animation::{
    Animation, AnimationController, AnimationRegistry, CurvedAnimation, DrivenController, Tween,
    curves,
};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration, Color};
use flui_sdk::platform::Brightness;
use flui_sdk::rendering::objects::SurfaceOutline;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::RebuildHandle;
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{BoxedView, StatefulView, ViewState};
use flui_sdk::widgets::__private::node::{
    ActionBinding, ActionBindings, ControlCursor, ControlTap, Description, InteractiveNode,
    Pressable,
};
use flui_sdk::widgets::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_sdk::widgets::prelude::BoxConstraints;
use flui_sdk::widgets::{
    Action, ActionOutcome, ActivateIntent, Align, BoundPress, ButtonActivateIntent, ConstrainedBox,
    DecoratedBox, DefaultTextStyle, FadeTransition, Intent, Padding, Press,
};

use crate::colors::{CupertinoColor, CupertinoColors};
use crate::{CupertinoTheme, ResolvedCupertinoTheme};
use flui_sdk::view::handler::event_callback;

/// A user tap/long-press handler. `Rc`-based (owner-local, per ADR-0027) —
/// matches the callback shape of the node's `ControlTap::on_tap`.
type ButtonCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>)>;

/// The press-in fade's duration.
pub(crate) const FADE_OUT_DURATION: Duration = Duration::from_millis(120);

/// The release fade's duration.
pub(crate) const FADE_IN_DURATION: Duration = Duration::from_millis(180);

/// The tinted background's opacity under a light theme.
const K_TINTED_OPACITY_LIGHT: f64 = 0.12;
/// The tinted background's opacity under a dark theme.
const K_TINTED_OPACITY_DARK: f64 = 0.26;

/// The size of a [`CupertinoButton`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum CupertinoButtonSize {
    /// A smaller button with round sides and [`crate::CupertinoTextThemeData::action_small_text_style`].
    Small,
    /// A medium-sized button with round sides and regular-sized text.
    Medium,
    /// A classic large button with rounded edges and regular-sized text.
    #[default]
    Large,
}

/// The padding for each button size.
fn size_padding(size: CupertinoButtonSize) -> EdgeInsets {
    match size {
        CupertinoButtonSize::Small => EdgeInsets::symmetric(6.0, 12.0),
        CupertinoButtonSize::Medium => EdgeInsets::symmetric(10.0, 15.0),
        CupertinoButtonSize::Large => EdgeInsets::symmetric(16.0, 20.0),
    }
}

/// The border radius for each button size.
fn size_border_radius(size: CupertinoButtonSize) -> BorderRadius {
    match size {
        CupertinoButtonSize::Small | CupertinoButtonSize::Medium => BorderRadius::circular(40.0),
        CupertinoButtonSize::Large => BorderRadius::circular(12.0),
    }
}

/// The minimum dimension for each button size — the fallback `build()` uses
/// only when [`CupertinoButton::minimum_size`] is unset. A further 44.0
/// minimum-interactive-dimension fallback would be unreachable (this covers
/// every [`CupertinoButtonSize`] variant), so it is omitted —
/// `minimum_size` passes an explicit value (including `0.0`, which genuinely
/// removes the floor) straight through unmodified.
fn size_min_dimension(size: CupertinoButtonSize) -> f64 {
    match size {
        CupertinoButtonSize::Small => 28.0,
        CupertinoButtonSize::Medium => 32.0,
        CupertinoButtonSize::Large => 44.0,
    }
}

/// The background-fill style, exposed only through the three constructors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ButtonFillStyle {
    /// No background, primary-color foreground. [`CupertinoButton::new`].
    Plain,
    /// Translucent primary-color background. [`CupertinoButton::tinted`].
    Tinted,
    /// Solid primary-color background, contrasting foreground.
    /// [`CupertinoButton::filled`].
    Filled,
}

#[derive(Clone, Default)]
struct ButtonOverrides {
    padding: Option<EdgeInsets>,
    color: Option<CupertinoColor>,
    foreground_color: Option<CupertinoColor>,
    disabled_color: Option<CupertinoColor>,
    minimum_size: Option<(f64, f64)>,
    border_radius: Option<BorderRadius>,
    on_long_press: Option<ButtonCallback>,
    identifier: Option<std::sync::Arc<str>>,
}

const _: () = assert!(size_of::<CupertinoButton>() <= 176);

/// An iOS-style button: plain ([`CupertinoButton::new`]), tinted
/// ([`CupertinoButton::tinted`]) or filled ([`CupertinoButton::filled`]).
///
/// [`CupertinoButtonSize`] selects padding, border radius and minimum
/// geometry; the theme and brightness determine the foreground and the fill.
/// A button with a tap or long-press handler, or an intent its action can perform, is enabled;
/// without one it paints its disabled colors and announces itself as a
/// disabled button.
///
/// # Focus and activation
///
/// An enabled button takes keyboard focus and draws the inherited focus ring
/// while that focus is shown. Enter, Space or Select on the focused button
/// (an `ActivateIntent` or a `ButtonActivateIntent`) presses it, as Flutter's
/// `FocusableActionDetector` with its `ActivateIntent` action does
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/button.dart:455`).
/// A disabled button does not take focus, and an activation intent stops at
/// it.
///
/// # Press fade
///
/// The fade follows the press, as Flutter's `_handleTapDown`,
/// `_handleTapUp`, `_handleTapCancel` and `_animate` do
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/button.dart:372`).
/// When the tap recognizer shows the press, the button animates toward
/// [`pressed_opacity`](Self::pressed_opacity) over 120 ms
/// (`curves::EASE_IN_OUT_CUBIC_EMPHASIZED`); when the contact lifts or the
/// tap is cancelled, it animates back to full opacity over 180 ms
/// (`curves::EASE_OUT_CUBIC`). A leg that is running is never cut short: the
/// press that ends before its fade-out completes fades back in once it has.
/// The handler runs on the recognized tap, after the release has begun.
///
/// A key activation or an assistive-technology click has no contact: it
/// calls the handler and leaves the opacity as it is, as Flutter's
/// `_handleTap` does
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/button.dart:419`).
///
/// A contact that moves past the tap slop cancels the tap, so the button
/// fades back in and does not call the handler. Flutter's recognizer keeps
/// such a tap (`postAcceptSlopTolerance: null`) and fades out again when
/// the contact returns over the button; here the press ends at the slop.
///
/// # Not implemented
///
/// - No `autofocus`, `focus_node` or focus-change callback: the catalog's
///   interactive node takes none from a package.
/// - The focus ring is the inherited ring style, under a `CupertinoApp`
///   Flutter's focus colour derived from the primary colour, not Flutter's
///   `RoundedSuperellipseBorder` outline in a colour derived from the fill,
///   and its band lies inside the button's box, square-cornered, where
///   Flutter strokes it outside the rounded shape.
/// - A button with only a long-press handler shows no press fade: a tap
///   family of its own would offer assistive technology a click that does
///   nothing.
/// - It takes no `mouse_cursor`: it shows Flutter's default, the pointing hand
///   on the web while it can be pressed and the cursor beneath it otherwise.
/// - It does not wrap its child in an `IconTheme` sized from the text style.
///
/// Flutter reference: `flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/button.dart`.
#[derive(Clone, StatefulView)]
pub struct CupertinoButton {
    child: BoxedView,
    style: ButtonFillStyle,
    size_style: CupertinoButtonSize,
    pressed_opacity: Option<f64>,
    alignment: Alignment,
    press: Option<Press>,
    overrides: Option<Rc<ButtonOverrides>>,
    #[view(site)]
    site: CreationSite,
}

impl CupertinoButton {
    /// Builds a `CupertinoButton` with `fill_style`'s default settings —
    /// shared by all three public constructors.
    #[track_caller]
    fn with_style(child: impl IntoView, style: ButtonFillStyle) -> Self {
        Self {
            child: child.into_view().boxed(),
            style,
            size_style: CupertinoButtonSize::default(),
            pressed_opacity: Some(0.4),
            alignment: Alignment::CENTER,
            press: None,
            overrides: None,
            site: CreationSite::here(),
        }
    }

    fn overrides_mut(&mut self) -> &mut ButtonOverrides {
        Rc::make_mut(self.overrides.get_or_insert_with(Rc::default))
    }

    fn default_disabled_color(&self) -> CupertinoColor {
        CupertinoColor::Dynamic(match self.style {
            ButtonFillStyle::Plain => CupertinoColors::QUATERNARY_SYSTEM_FILL,
            ButtonFillStyle::Tinted | ButtonFillStyle::Filled => {
                CupertinoColors::TERTIARY_SYSTEM_FILL
            }
        })
    }

    /// A plain button: no background, primary-color text.
    #[must_use]
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self::with_style(child, ButtonFillStyle::Plain)
    }

    /// A button with a translucent background derived from
    /// [`crate::CupertinoThemeData::primary_color`].
    #[must_use]
    #[track_caller]
    pub fn tinted(child: impl IntoView) -> Self {
        Self::with_style(child, ButtonFillStyle::Tinted)
    }

    /// A button with a solid, opaque background.
    #[must_use]
    #[track_caller]
    pub fn filled(child: impl IntoView) -> Self {
        Self::with_style(child, ButtonFillStyle::Filled)
    }

    /// Sets [`CupertinoButtonSize`] (default [`CupertinoButtonSize::Large`]).
    #[must_use]
    pub fn size_style(mut self, size_style: CupertinoButtonSize) -> Self {
        self.size_style = size_style;
        self
    }

    /// Overrides the padding inside the button's bounds. Defaults to
    /// `size_padding` for [`Self::size_style`].
    #[must_use]
    pub fn padding(mut self, padding: EdgeInsets) -> Self {
        self.overrides_mut().padding = Some(padding);
        self
    }

    /// Sets the background color. `None` (the default for
    /// [`CupertinoButton::new`]) paints no background at all for the plain
    /// style; [`CupertinoButton::tinted`]/[`CupertinoButton::filled`] fall
    /// back to the theme's primary color.
    #[must_use]
    pub fn color(mut self, color: impl Into<CupertinoColor>) -> Self {
        self.overrides_mut().color = Some(color.into());
        self
    }

    /// Sets the text/icon color. Defaults to the theme's primary color
    /// (contrasting color for [`CupertinoButton::filled`]) when enabled, and
    /// [`CupertinoColors::TERTIARY_LABEL`] when disabled.
    #[must_use]
    pub fn foreground_color(mut self, color: impl Into<CupertinoColor>) -> Self {
        self.overrides_mut().foreground_color = Some(color.into());
        self
    }

    /// Overrides the background color used while disabled. Ignored unless a
    /// background color is otherwise painted.
    #[must_use]
    pub fn disabled_color(mut self, color: impl Into<CupertinoColor>) -> Self {
        self.overrides_mut().disabled_color = Some(color.into());
        self
    }

    /// Overrides the minimum `(width, height)` of the button. Defaults to
    /// `size_min_dimension` on both axes for [`Self::size_style`].
    #[must_use]
    pub fn minimum_size(mut self, width: f64, height: f64) -> Self {
        self.overrides_mut().minimum_size = Some((width, height));
        self
    }

    /// Sets the opacity the button fades to while pressed (default `0.4`).
    /// `None` disables the fade animation entirely.
    #[must_use]
    pub fn pressed_opacity(mut self, pressed_opacity: Option<f64>) -> Self {
        self.pressed_opacity = pressed_opacity;
        self
    }

    /// Overrides the corner radius. Defaults to `size_border_radius` for
    /// [`Self::size_style`].
    #[must_use]
    pub fn border_radius(mut self, border_radius: BorderRadius) -> Self {
        self.overrides_mut().border_radius = Some(border_radius);
        self
    }

    /// Sets how the button's child is aligned within it (default
    /// [`Alignment::CENTER`]).
    #[must_use]
    pub fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }

    /// Names the button's node for tests and automation (ADR-0240): exported
    /// as UI Automation's `AutomationId`, never announced. It names the node
    /// the button's semantics form or join (ADR-0407); see `Semantics::identifier`.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        self.overrides_mut().identifier = Some(identifier.into());
        self
    }

    /// Sets the tap handler. A button with neither a tap nor a long-press handler, nor an intent it
    /// [`performs`](Self::performs), is disabled.
    #[must_use]
    #[track_caller]
    pub fn on_pressed<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.press = Some(Press::calls(callback));
        self
    }

    /// Performs `intent` when the button is pressed, through the action the
    /// [`Actions`](flui_sdk::widgets::Actions) above it bind to it, in place of a handler. The button is
    /// enabled while that action is, and an agent that presses it may set the fields the intent opens: see
    /// [`RawButton::performs`](flui_sdk::widgets::RawButton::performs).
    #[must_use]
    pub fn performs<I: Intent>(mut self, intent: I) -> Self {
        self.press = Some(Press::performs(intent));
        self
    }

    /// Sets the long-press handler — wired straight to
    /// the long press of the button's node, with no fade
    /// animation tied to it (long press is a wholly separate recognizer from
    /// the tap-driven fade).
    #[must_use]
    #[track_caller]
    pub fn on_long_press<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.overrides_mut().on_long_press = Some(event_callback(callback));
        self
    }
}

impl std::fmt::Debug for CupertinoButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CupertinoButton")
            .field("style", &self.style)
            .field("size_style", &self.size_style)
            .field("press", &self.press)
            .field(
                "long_press",
                &self
                    .overrides
                    .as_ref()
                    .is_some_and(|overrides| overrides.on_long_press.is_some()),
            )
            .finish_non_exhaustive()
    }
}

/// Resolves the background fill: the authored colour, or the theme's primary
/// colour for a tinted or filled button without one.
///
/// A plain or filled button paints that colour as it resolved, its alpha
/// included, so a dynamic colour keeps the alpha of the variant the ambient
/// brightness and contrast pick: `CupertinoColors::SEPARATOR` paints alpha 73
/// under a light theme and 153 under a dark one. A tinted button replaces
/// the alpha with its fixed light or dark opacity. Flutter multiplies a
/// plain or filled fill by the unresolved colour's opacity, the light
/// variant's (`flutter/flutter@3.50.1 packages/flutter/lib/src/cupertino/button.dart:480`),
/// which paints a dark-mode fill with the light alpha; the resolved colour
/// is what the author's dynamic colour asks for.
fn resolve_background_color(
    view: &CupertinoButton,
    ctx: &dyn BuildContext,
    theme: &ResolvedCupertinoTheme,
) -> Option<Color> {
    let authored_color = view
        .overrides
        .as_ref()
        .and_then(|overrides| overrides.color);
    let base = match authored_color {
        Some(color) => Some(color.resolve(ctx)),
        None => match view.style {
            ButtonFillStyle::Plain => None,
            ButtonFillStyle::Tinted | ButtonFillStyle::Filled => Some(theme.primary_color),
        },
    };

    base.map(|base_color| match view.style {
        ButtonFillStyle::Tinted => {
            let opacity = if theme.brightness == Brightness::Light {
                K_TINTED_OPACITY_LIGHT
            } else {
                K_TINTED_OPACITY_DARK
            };
            base_color.with_opacity(opacity)
        }
        ButtonFillStyle::Plain | ButtonFillStyle::Filled => base_color,
    })
}

/// Resolves the foreground (text/icon) color.
fn resolve_foreground_color(
    view: &CupertinoButton,
    ctx: &dyn BuildContext,
    theme: &ResolvedCupertinoTheme,
    enabled: bool,
) -> Color {
    if let Some(color) = view
        .overrides
        .as_ref()
        .and_then(|overrides| overrides.foreground_color)
    {
        return color.resolve(ctx);
    }
    match (view.style, enabled) {
        (ButtonFillStyle::Filled, true) => theme.primary_contrasting_color,
        (_, true) => theme.primary_color,
        // Flutter 3.50.4 keeps a filled button's contrasting colour here, which is white on a
        // light grey fill; UIKit greys the title of each style.
        (_, false) => CupertinoColors::TERTIARY_LABEL.resolve_from(ctx),
    }
}

/// What the button's state, its tap and its activation bindings share: the
/// current handler and the press fade.
///
/// The fade's controller is made at the first press that fades: a button
/// nobody presses holds no animation and no frame registration. Nothing
/// here refers back to the tap or the bindings, so the strong references
/// they hold form no cycle; a running leg's continuation holds this core
/// weakly.
struct ButtonCore {
    /// What a tap does, refreshed every build, so an activation runs the
    /// current one.
    press: RefCell<Option<BoundPress>>,
    /// Whether the button fades at all ([`CupertinoButton::pressed_opacity`]
    /// is set), refreshed every build.
    fades: Cell<bool>,
    /// Whether a press holds the button down: the end the fade runs toward,
    /// Flutter's `_buttonHeldDown`.
    held: Cell<bool>,
    controller: RefCell<Option<DrivenController>>,
    /// The ambient clock that a controller made later is driven by: read as
    /// the state is created and again at each dependency change. `None`
    /// while no [`AnimationRegistryScope`] is above the button: a controller made then
    /// holds no registry seat until a scope arrives.
    animation_registry: RefCell<Option<AnimationRegistry>>,
    /// Rebuilds the button once its controller exists, so the fade
    /// transition reads it (ADR-0018: scheduled from a press, never from
    /// `build`).
    rebuild: RebuildHandle,
    /// This core, for a running leg's continuation.
    this: Weak<Self>,
}

impl ButtonCore {
    /// The controller, made on the ambient clock if there is none yet. The
    /// slot's borrow ends before the caller drives it.
    fn controller(&self) -> AnimationController {
        let mut slot = self.controller.borrow_mut();
        if let Some(owner) = slot.as_ref() {
            return owner.controller().clone();
        }
        let owner = AnimationController::builder(Duration::from_millis(200))
            .debug_label("CupertinoButton.press")
            .build_on(self.animation_registry.borrow().as_ref());
        let controller = owner.controller().clone();
        *slot = Some(owner);
        drop(slot);
        self.rebuild
            .schedule(flui_sdk::view::RebuildReason::StateChange);
        controller
    }

    /// The controller's handle, if one was made.
    fn current(&self) -> Option<AnimationController> {
        self.controller
            .borrow()
            .as_ref()
            .map(|owner| owner.controller().clone())
    }

    /// Moves the press to `held`, as Flutter's tap handlers set
    /// `_buttonHeldDown`, and starts the fade toward it. A move that leaves
    /// the side unchanged starts nothing.
    fn hold(&self, held: bool) {
        if self.held.replace(held) == held || !self.fades.get() {
            return;
        }
        self.animate();
    }

    /// Starts the leg toward the held side unless a leg is running, as
    /// Flutter's `_animate` does: a running leg is never cut short, and the
    /// one that completes starts the next if the side changed meanwhile, so
    /// a press that lifts during its fade-out fades back in after it.
    ///
    /// A leg that ends cancelled (its controller disposed) starts nothing,
    /// so a retired fade never runs again.
    fn animate(&self) {
        let controller = self.controller();
        if controller.is_animating() {
            return;
        }
        let held = self.held.get();
        let run = if held {
            controller.animate_to_curved(
                1.0,
                Some(FADE_OUT_DURATION),
                curves::EASE_IN_OUT_CUBIC_EMPHASIZED,
            )
        } else {
            controller.animate_to_curved(0.0, Some(FADE_IN_DURATION), curves::EASE_OUT_CUBIC)
        };
        match run {
            Ok(run) => {
                let this = Weak::clone(&self.this);
                run.when_complete_or_cancel(move |outcome| {
                    if outcome.is_ok()
                        && let Some(core) = this.upgrade()
                        && core.held.get() != held
                    {
                        core.animate();
                    }
                });
            }
            Err(error) => tracing::debug!(?error, "CupertinoButton press fade failed to start"),
        }
    }

    /// The press: what the recognized tap, a key activation and an
    /// assistive-technology click run, as Flutter's `_handleTap`. It calls
    /// the handler and changes no fade: a contact's own down and up drive
    /// that, and an activation without one shows none. The handler runs with
    /// no borrow held, after the tap's up has committed the release, so a
    /// handler that panics leaves the next press able to fade.
    fn activate(&self, ctx: &mut flui_sdk::view::EventContext<'_>) -> ActionOutcome {
        // Cloned out, so the slot is free while the press runs.
        let press = self.press.borrow().clone();
        press.map_or(ActionOutcome::NotPerformed, |press| press.press(ctx))
    }
}

impl Pressable for ButtonCore {
    fn press(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        let press = self.press.borrow().clone();
        press.press(ctx, given)
    }

    fn arguments(&self) -> ArgumentForms {
        self.press.borrow().arguments()
    }
}

impl Action<ActivateIntent> for ButtonCore {
    fn invoke(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        _intent: &ActivateIntent,
    ) -> ActionOutcome {
        self.activate(ctx)
    }
}

impl Action<ButtonActivateIntent> for ButtonCore {
    fn invoke(
        &self,
        ctx: &mut flui_sdk::view::EventContext<'_>,
        _intent: &ButtonActivateIntent,
    ) -> ActionOutcome {
        self.activate(ctx)
    }
}

/// Persistent state behind [`CupertinoButton`]; see [`StatefulView`] and
/// [`ViewState`].
#[derive(Clone)]
pub struct CupertinoButtonState {
    core: Rc<ButtonCore>,
    /// The activation intents bound to `core`, made once, so the node keeps
    /// the chain it layered them in across builds.
    bindings: ActionBindings,
    /// Shared idle opacity animation (`1.0`), avoiding a heap allocation per idle build.
    full_opacity: Rc<dyn Animation<f64>>,
    /// Pre-built tap bindings for buttons with an active press handler.
    tap_with_press: ControlTap,
}

impl std::fmt::Debug for CupertinoButtonState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CupertinoButtonState")
            .field("has_controller", &self.core.controller.borrow().is_some())
            .field("held", &self.core.held.get())
            .finish_non_exhaustive()
    }
}

impl StatefulView for CupertinoButton {
    type State = CupertinoButtonState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let rebuild = ctx.rebuild_handle();
        let animation_registry = AnimationRegistryScope::maybe_of(ctx);
        let core = Rc::new_cyclic(|this| ButtonCore {
            press: RefCell::new(None),
            fades: Cell::new(false),
            held: Cell::new(false),
            controller: RefCell::new(None),
            animation_registry: RefCell::new(animation_registry),
            rebuild,
            this: Weak::clone(this),
        });
        let bindings = ActionBindings::new([
            ActionBinding::shared::<ActivateIntent, ButtonCore>(&core),
            ActionBinding::shared::<ButtonActivateIntent, ButtonCore>(&core),
        ]);
        let (down, up, cancel) = (Rc::clone(&core), Rc::clone(&core), Rc::clone(&core));
        let tap_with_press = ControlTap::new()
            .on_tap_down(move |_ctx, _details| down.hold(true))
            .on_tap_up(move |_ctx, _details| up.hold(false))
            .on_tap_cancel(move |_ctx, _details| cancel.hold(false))
            .on_press(Rc::clone(&core) as Rc<dyn Pressable>);
        let full_opacity: Rc<dyn Animation<f64>> =
            Rc::new(flui_sdk::animation::ConstantAnimation::new(1.0));
        CupertinoButtonState {
            core,
            bindings,
            full_opacity,
            tap_with_press,
        }
    }
}

impl ViewState<CupertinoButton> for CupertinoButtonState {
    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        let animation_registry = AnimationRegistryScope::maybe_of(ctx);
        if let Some(controller) = self.core.controller.borrow_mut().as_mut()
            && let Err(error) = controller.rebind(animation_registry.as_ref())
        {
            tracing::error!(%error, "CupertinoButton lost its frame registry");
        }
        *self.core.animation_registry.borrow_mut() = animation_registry;
    }

    fn build(&self, view: &CupertinoButton, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host_with(
            view.press.as_ref(),
            view,
            self,
            ctx,
            CupertinoButton::surface,
        )
    }

    fn dispose(&mut self) {
        // Dropping the owner cancels a running leg, whose continuation then
        // starts nothing.
        let controller = self.core.controller.borrow_mut().take();
        drop(controller);
    }
}

impl CupertinoButton {
    /// The button with the press it was bound to: `None` where it has none, and while its action is off.
    fn surface(
        &self,
        state: &CupertinoButtonState,
        press: Option<BoundPress>,
        ctx: &dyn BuildContext,
    ) -> BoxedView {
        let overrides = self.overrides.as_deref();
        let on_long_press = overrides.and_then(|overrides| overrides.on_long_press.as_ref());
        let enabled = press.is_some() || on_long_press.is_some();
        let theme = CupertinoTheme::of(ctx);

        let background_color = resolve_background_color(self, ctx, &theme);
        let foreground_color = resolve_foreground_color(self, ctx, &theme, enabled);

        let text_style = if self.size_style == CupertinoButtonSize::Small {
            &theme.text_theme.action_small_text_style
        } else {
            &theme.text_theme.action_text_style
        };
        let text_style = text_style.clone().with_color(foreground_color);

        let fill_color = match background_color {
            Some(_) if !enabled => {
                let disabled_color = overrides
                    .and_then(|overrides| overrides.disabled_color)
                    .unwrap_or_else(|| self.default_disabled_color());
                Some(disabled_color.resolve(ctx))
            }
            other => other,
        };
        let corners = overrides
            .and_then(|overrides| overrides.border_radius)
            .unwrap_or_else(|| size_border_radius(self.size_style));
        let decoration = BoxDecoration::<f64>::new()
            .set_color(fill_color)
            .set_border_radius(Some(corners));

        // An explicit `minimum_size` (including `(0.0, 0.0)`, which
        // genuinely removes the floor) passes straight through unmodified —
        // see `size_min_dimension`'s doc for why no other fallback runs on
        // top of a caller-supplied value.
        let (min_width, min_height) = overrides
            .and_then(|overrides| overrides.minimum_size)
            .unwrap_or_else(|| {
                (
                    size_min_dimension(self.size_style),
                    size_min_dimension(self.size_style),
                )
            });
        let constraints = BoxConstraints::new(min_width, f64::INFINITY, min_height, f64::INFINITY);

        let padding = overrides
            .and_then(|overrides| overrides.padding)
            .unwrap_or_else(|| size_padding(self.size_style));

        let content = Align::new(self.alignment)
            .width_factor(1.0)
            .height_factor(1.0)
            .child(DefaultTextStyle::new(text_style, self.child.clone()));

        let decorated = DecoratedBox::new(decoration).child(Padding::new(padding).child(content));

        let can_fade = press.is_some() && self.pressed_opacity.is_some();
        if !can_fade {
            // The fade of a press goes with the press: one that comes later starts at full opacity.
            state.core.held.set(false);
            state.core.fades.set(false);
            let retired = state.core.controller.borrow_mut().take();
            drop(retired);
        }
        let opacity: std::rc::Rc<dyn Animation<f64>> =
            match can_fade.then(|| state.core.current()).flatten() {
                Some(controller) => {
                    let pressed_opacity = self.pressed_opacity.unwrap_or(1.0);
                    let curved = std::rc::Rc::new(CurvedAnimation::new(
                        Rc::new(controller) as std::rc::Rc<dyn Animation<f64>>,
                        curves::DECELERATE,
                    ));
                    std::rc::Rc::new(
                        Tween::new(1.0, pressed_opacity)
                            .animate(curved as std::rc::Rc<dyn Animation<f64>>),
                    )
                }
                None => Rc::clone(&state.full_opacity),
            };

        // The replaced handler is dropped after the slot's borrow ends: its
        // `Drop` is the author's.
        let replaced = state.core.press.replace(press.clone());
        state.core.fades.set(can_fade);
        drop(replaced);

        let identifier = overrides.and_then(|overrides| overrides.identifier.clone());
        let description = Description::new(SemanticsRole::Button).identifier(identifier);
        let faded =
            ConstrainedBox::new(constraints).child(FadeTransition::new(opacity).child(decorated));

        let mut node = InteractiveNode::new(faded)
            .enabled(enabled)
            .semantics(description)
            .focusable("CupertinoButton")
            .cursor(ControlCursor::CLICKABLE_ON_THE_WEB)
            .focus_ring(SurfaceOutline::Rounded(corners))
            .bindings(&state.bindings);
        if enabled {
            // The fade follows the press the tap recognizer shows (Flutter's
            // `_handleTapDown`/`_handleTapUp`/`_handleTapCancel`); only a
            // button with a tap handler has the tap family, so a
            // long-press-only button offers assistive technology no click.
            let mut tap = if press.is_some() {
                state.tap_with_press.clone()
            } else {
                ControlTap::new()
            };
            if let Some(on_long_press) = on_long_press.cloned() {
                tap = tap.on_long_press(move |ctx| on_long_press(ctx));
            }
            node = node.tap(tap);
        }
        node.boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flui_objects::{RenderAnimatedOpacity, RenderConstrainedBox};
    use flui_protocol::wire::Role;
    use flui_rendering::layout::Mounted;
    use flui_sdk::widgets::Text;
    use flui_testing::fixture::Constrain;
    use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
    use std::time::Duration;

    #[test]
    fn unconstrained_layout_and_disabling_while_held_release_press_fade() {
        // 1. Unconstrained parent must see `max_width == INFINITY` (`has_bounded_width() == false`),
        //    not `f64::MAX`!
        let mut unconstrained = Tester::mount_in(
            Constrain::new(BoxConstraints::new(0.0, f64::INFINITY, 0.0, f64::INFINITY))
                .child(CupertinoButton::filled(Text::new("Wide")).on_pressed(|_| {})),
            TestWindow::new(WindowSpec::new(200, 100)),
        );
        let additional = unconstrained
            .frame()
            .read::<Mounted<RenderConstrainedBox>, _>(&find::role(Role::Button), |node| {
                node.configuration().additional_constraints()
            })
            .expect("button constrained box");
        assert!(
            !additional.has_bounded_width() && !additional.has_bounded_height(),
            "CupertinoButton ConstrainedBox must leave max_width/max_height unbounded (INFINITY), got {additional:?}"
        );
        unconstrained.finish();

        // 2. Holding a button down and rebuilding it disabled must release the held press fade!
        let mut t = Tester::mount_in(
            CupertinoButton::filled(Text::new("Pay")).on_pressed(|_| {}),
            TestWindow::new(WindowSpec::new(120, 60)),
        );
        let finger = HeldPointer::touch();
        let center = t.rect(&find::role(Role::Button)).center();
        finger.press(&mut t, center);
        t.pump_for(Duration::from_millis(200));
        let pressed_alpha = t
            .frame()
            .read::<Mounted<RenderAnimatedOpacity>, _>(&find::role(Role::Button), |fade| {
                fade.configuration().opacity()
            })
            .expect("button fade");
        assert!(
            pressed_alpha < 0.9,
            "press fade must reduce opacity while held"
        );

        // Disable while still held, lift finger, then re-enable: because the build without a press cleared
        // `held` and retired the pressed `DrivenController`, re-enabling starts at full opacity `1.0`
        // instead of resuming the stale pressed controller at `0.4`!
        t.replace_root(CupertinoButton::filled(Text::new("Pay")));
        finger.release(&mut t);
        t.replace_root(CupertinoButton::filled(Text::new("Pay")).on_pressed(|_| {}));
        let reenabled_alpha = t
            .frame()
            .read::<Mounted<RenderAnimatedOpacity>, _>(&find::role(Role::Button), |fade| {
                fade.configuration().opacity()
            })
            .expect("button fade");
        assert!(
            (reenabled_alpha - 1.0).abs() < 1e-6,
            "re-enabling CupertinoButton after disabling while held must start at full opacity (1.0), got {reenabled_alpha}"
        );
        t.finish();
    }
}
