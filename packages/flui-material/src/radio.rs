//! [`Radio`] — a mutually-exclusive-group M3 selection control.
//!
//! # Composition: same InkWell-sharing shape as `Checkbox`/`Switch`
//!
//! [`RadioState`] owns one [`WidgetStatesController`] shared with the
//! [`InkWell`] it builds — `InkWell` manages
//! `Hovered`/`Focused`/`Pressed`/`Disabled`, `Radio` manages `Selected`
//! (`value == group_value`, recomputed on every `did_update_view`).
//!
//! # Painting: concentric circles, no dedicated `Circle` decoration needed
//!
//! `flui-painting`'s [`Canvas::draw_circle`](flui_sdk::painting::Canvas::draw_circle) draws both rings directly — the
//! painting-reality-check this control's own module doc calls for resolves
//! favorably without any nested-`DecoratedBox` workaround. `RadioPainter`
//! draws the `8.0`dp outer ring as a **centered stroke**
//! ([`Canvas::draw_circle`](flui_sdk::painting::Canvas::draw_circle) with a [`Paint::stroke`]) rather than
//! [`crate::Checkbox`]'s fill+`drrect`-border approach: Flutter's own
//! default `activeSide`/`inactiveSide` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/radio.dart:749-764`) already use
//! `BorderSide.strokeAlignCenter`, which a centered stroke paint is a direct
//! port of (Checkbox's border is inside-aligned instead, hence the
//! `drrect`). The inner dot ([`Canvas::draw_circle`](flui_sdk::painting::Canvas::draw_circle), filled) paints only
//! when selected — Flutter's own `!position.isDismissed` guard
//! (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/radio.dart:870`) collapses to exactly that under this crate's non-animated
//! `position ∈ {0.0, 1.0}`. Both rings share ONE resolved color (
//! Flutter's `activeColor`/`inactiveColor` are themselves just `fillColor`
//! resolved against the selected/unselected state, and — unlike Checkbox's
//! independent `checkColor` — there is no second, separately-themeable
//! color for the dot). The background circle
//! (`_RadioDefaultsM3.backgroundColor`) is fixed `Colors.transparent` with
//! no override surface in this crate, so it is not painted at all rather than
//! drawn as a no-op transparent fill.

use std::any::Any;
use std::rc::Rc;

use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::geometry::{Point, Size};
use flui_sdk::painting::paint::Paint;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::semantics::{SemanticsRole, Toggled};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::Description;
use flui_sdk::widgets::{
    CustomPaint, Semantics, WidgetState, WidgetStateProperty, WidgetStates, WidgetStatesController,
};

use crate::color_scheme::ColorScheme;
use crate::control_names::ControlNames;
use crate::ink_well::{FocusIndicator, InkWell};
use crate::ripple::StateLayerAlpha;
use crate::shape::MaterialShape;
use crate::state_color::resolve_state_color;
use crate::theme::Theme;

/// The outer ring's radius, `8.0`.
const OUTER_RADIUS: f64 = 8.0;

/// The inner (selected) dot's radius, `4.5`.
const INNER_RADIUS: f64 = 4.5;

/// The outer ring's centered stroke width: `BorderSide(width: 2.0,
/// strokeAlign: BorderSide.strokeAlignCenter)`.
const RING_STROKE_WIDTH: f64 = 2.0;

/// The M3 tap-target side length (`48.0`, the minimum interactive
/// dimension), the `MaterialTapTargetSize.padded` branch this crate always
/// takes — same deferral
/// [`crate::Checkbox`]/[`crate::Switch`] already make.
pub(crate) const RADIO_TAP_TARGET_SIZE: f64 = 48.0;

const _: () = assert!(OUTER_RADIUS * 2.0 < RADIO_TAP_TARGET_SIZE);
const _: () = assert!(INNER_RADIUS < OUTER_RADIUS);

/// A value-change callback: the newly-selected value. `Rc`-based
/// (owner-local, per ADR-0027) — matches [`InkWell`]'s own callback shape.
type RadioChangeCallback<T> = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>, T)>;

/// A Material Design radio button for selecting one value out of a
/// mutually-exclusive group. See [`Radio`]'s "API shape" section for
/// why this ships the direct `value`/`group_value`/`on_changed` triple
/// rather than an ambient `RadioGroup` registry.
///
/// ```rust
/// use flui_material::Radio;
///
/// #[derive(Clone, PartialEq)]
/// enum Season {
///     Spring,
///     Summer,
/// }
///
/// let _selected = Radio::new(Season::Spring, Some(Season::Spring)).on_changed(|_ctx, _next| { /* ... */ });
/// let _unselected = Radio::new(Season::Summer, Some(Season::Spring));
/// ```
///
/// # API shape: the direct `value`/`group_value`/`on_changed` triple, not a
/// `RadioGroup` ancestor
///
/// `Radio<T>` takes the direct triple (`value`/`group_value`/`on_changed`),
/// matching Checkbox's/Switch's own self-contained (no ambient-registry)
/// shape. An ancestor `RadioGroup` that centralizes group value + change
/// routing for every `Radio<T>` beneath it is a separate, larger feature
/// (an `InheritedModel`-shaped group registry this crate has no precedent
/// for yet), not a narrowing of this type's own scope.
///
/// # Generics: `Radio<T>` ships as written, not a monomorphic fallback
///
/// `#[derive(StatefulView)]` (`flui-macros`) forwards the struct's generics
/// through `syn::Generics::split_for_impl` into the generated `impl View`
/// block, so a generic `Radio<T>` mounts through the same `StatefulView`
/// machinery as every non-generic control in this crate — no fight with the
/// view macros materialized. [`RadioState`] itself stays a single
/// non-generic type (it holds no `T`-typed data — `value`/`group_value` live
/// on the view, re-read fresh each `build`), implementing
/// `ViewState<Radio<T>>` once per `T` via a generic `impl` block; this
/// avoids a `PhantomData<T>` marker field entirely. Required bounds: `T:
/// PartialEq + Clone + 'static` (equality for `selected = value ==
/// group_value`, `Clone` to hand an owned value to
/// [`Radio::on_changed`] and to satisfy `#[derive(Clone)]`/`StatefulView`'s
/// own `Clone + 'static` supertrait bound).
///
/// # Scope: static states, no toggle/reaction animation
///
/// Same shape as [`crate::Checkbox`]'s scope: no `positionController`
/// interpolation (the inner dot snaps straight from absent to
/// `_kInnerRadius`, no `reactionController` radial-splash painting
/// (substituted by [`InkWell`]'s bounded state layer and ripple, shaped as
/// [`MaterialShape::Stadium`] over the tap target — the same named
/// approximation of Flutter's `splashRadius`-sized free circle
/// [`crate::Checkbox`]/[`crate::Switch`] already document). Tap-only, no
/// keyboard-arrow group navigation.
///
/// # Deferred (named, not silently dropped)
///
/// - **Toggle/reaction/hover/focus-fade animation, `RadioGroup` ancestor
///   routing** — see above.
/// - **`toggleable`** (tap-to-deselect on an already-selected radio) — this crate's
///   tap handler is a plain no-op on an already-selected radio, matching
///   Flutter's default (`toggleable: false`); no toggle-off path.
/// - **`Radio.adaptive`** (`CupertinoRadio` platform switch) — no
///   `TargetPlatform` support.
/// - **`mouse_cursor`, `splash_radius`, `material_tap_target_size`,
///   `visual_density`, `side`, `inner_radius`, `background_color`
///   overrides** — this crate always uses the M3 defaults (`kMinInteractiveDimension`
///   = 48dp tap target, ring stroke width `2.0`, inner radius `4.5`,
///   background always transparent).
/// - **Widget-level `fill_color`/`overlay_color` `WidgetStateProperty`
///   overrides** — only [`Radio::active_color`] (Flutter's plain-`Color`
///   override) ships at the widget tier; the theme tier
///   ([`crate::RadioThemeData`]) and the M3 default tier are both fully
///   state-resolved.
/// - **`focus_node`/`autofocus`** — same crate-wide `InkWell` gap
///   [`crate::Checkbox`]/[`crate::Switch`] already name.
/// - **Platform-conditional `selected`/`hint` accessibility fields** —
///   Flutter emits these on some platforms only, and FLUI's semantics surface
///   is platform-independent, so neither is wired.
#[derive(Clone, StatefulView)]
pub struct Radio<T>
where
    T: PartialEq + Clone + 'static,
{
    value: T,
    group_value: Option<T>,
    on_changed: Option<RadioChangeCallback<T>>,
    active_color: Option<Color>,
    names: Option<Box<ControlNames>>,
}

impl<T: PartialEq + Clone + std::fmt::Debug + 'static> std::fmt::Debug for Radio<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Radio")
            .field("value", &self.value)
            .field("group_value", &self.group_value)
            .field("is_interactive", &self.is_interactive())
            .finish_non_exhaustive()
    }
}

impl<T: PartialEq + Clone + 'static> Radio<T> {
    /// Creates a radio for `value` in a group currently at `group_value` —
    /// selected when the two compare equal. No change handler (disabled),
    /// no overrides.
    #[must_use]
    pub fn new(value: T, group_value: Option<T>) -> Self {
        Self {
            value,
            group_value,
            on_changed: None,
            active_color: None,
            names: None,
        }
    }

    /// Sets the change handler. Presence of a handler is what makes this
    /// radio interactive — `None` (the default) renders disabled and
    /// swallows taps. Fires with a clone of [`Self::new`]'s `value` when
    /// tapped while NOT already selected; a no-op tap on an already-selected
    /// radio (see [`Radio`]'s `toggleable` deferral).
    #[must_use]
    pub fn on_changed<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>, T) -> R + 'static,
    ) -> Self {
        self.on_changed = Some(crate::event_callback::value_callback(callback));
        self
    }

    /// Overrides the ring/dot color used when this radio is selected (and
    /// enabled).
    #[must_use]
    pub fn active_color(mut self, color: Color) -> Self {
        self.active_color = Some(color);
        self
    }

    /// Sets the accessible label announced by assistive technology, on the radio's own node.
    ///
    /// The radio forms its node on its well, so a `Semantics` label around it forms a node of
    /// its own and leaves the radio unnamed, where Flutter 3.50.1's `Radio` (a `Semantics`
    /// that is no container) takes the label of a `Semantics` around it; and a
    /// `MergeSemantics` that names it drops its [`identifier`](Self::identifier), which names
    /// only the node the radio forms (ADR-0240). This label merges into the radio's node as
    /// `Checkbox::semantic_label` does.
    #[must_use]
    pub fn semantic_label(mut self, label: impl Into<String>) -> Self {
        ControlNames::of(&mut self.names).label = Some(label.into());
        self
    }

    /// Names the radio's node for tests and automation (ADR-0240): exported
    /// as UI Automation's `AutomationId`, never announced. It names the node
    /// the radio's semantics form; see `Semantics::identifier`.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        ControlNames::of(&mut self.names).identifier = Some(identifier.into());
        self
    }

    /// Whether this radio responds to taps (`on_changed` is set).
    fn is_interactive(&self) -> bool {
        self.on_changed.is_some()
    }

    /// Whether `value` matches the group's current value.
    fn is_selected(&self) -> bool {
        self.group_value.as_ref() == Some(&self.value)
    }
}

/// Persistent state behind every `Radio<T>` — owns the
/// [`WidgetStatesController`] shared with the [`InkWell`] this view builds.
/// Deliberately non-generic: it holds no `T`-typed data (`value`/
/// `group_value` live on the view, re-read fresh each `build`) — see the
/// [`Radio`]'s "Generics" section for why this avoids a `PhantomData<T>`
/// marker. See [`crate::checkbox::CheckboxState`]'s doc comment for why
/// `Selected` lives here while `Hovered`/`Focused`/`Pressed`/`Disabled` are
/// `InkWell`'s to manage.
pub struct RadioState {
    states: WidgetStatesController,
    /// Rebuilds the radio on every change of `states`; detaches when the
    /// state drops.
    _states_listener: Subscription,
}

impl std::fmt::Debug for RadioState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RadioState")
            .field("states", &self.states)
            .finish_non_exhaustive()
    }
}

impl<T: PartialEq + Clone + 'static> StatefulView for Radio<T> {
    type State = RadioState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let initial = if self.is_selected() {
            WidgetStates::from(WidgetState::Selected)
        } else {
            WidgetStates::NONE
        };
        // `Disabled` is seeded from the switch the well is given: the well's
        // node writes the same value, and this build reads it first
        // (ADR-0322 §3).
        let initial = if self.is_interactive() {
            initial
        } else {
            initial.with_state(WidgetState::Disabled)
        };
        let states = WidgetStatesController::new(initial);
        // Fired from the listener, never from `build` (ADR-0018).
        let rebuild = ctx.rebuild_handle();
        let states_listener = states.listen(std::rc::Rc::new(move || {
            rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
        }));
        RadioState {
            states,
            _states_listener: states_listener,
        }
    }
}

impl<T: PartialEq + Clone + 'static> ViewState<Radio<T>> for RadioState {
    fn did_update_view(&mut self, old_view: &Radio<T>, new_view: &Radio<T>) {
        // Seeded before this build reads it, from the switch the well is
        // given; the well's node writes the same value (ADR-0322 §3).
        if old_view.is_interactive() != new_view.is_interactive() {
            self.states
                .update(WidgetState::Disabled, !new_view.is_interactive());
        }
        let was_selected = old_view.is_selected();
        let is_selected = new_view.is_selected();
        if was_selected != is_selected {
            self.states.update(WidgetState::Selected, is_selected);
        }
    }

    fn build(&self, view: &Radio<T>, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let radio_theme = theme.radio_theme.clone();
        let colors = theme.color_scheme;

        let states = self.states.value();

        let ring_color = resolve_radio_ring_color(
            view.active_color,
            radio_theme.as_ref().and_then(|t| t.fill_color.as_ref()),
            &colors,
            states,
        );

        let theme_overlay = radio_theme.as_ref().and_then(|t| t.overlay_color.clone());
        let overlay_color = WidgetStateProperty::resolve_with(move |live_states: &WidgetStates| {
            resolve_state_color(theme_overlay.as_ref(), live_states)
                .or_else(|| radio_default_overlay_color(&colors, *live_states))
        });

        let selected = view.is_selected();
        let painter = RadioPainter {
            ring_color,
            selected,
        };

        let interactive = view.is_interactive();
        let next_value = view.value.clone();
        let on_changed = view.on_changed.clone();
        let dot = CustomPaint::new()
            .size(Size::new(RADIO_TAP_TARGET_SIZE, RADIO_TAP_TARGET_SIZE))
            .painter(painter);
        // The label merges into the well's node as a child `Text`'s would,
        // so only a labelled radio pays for the element that carries it.
        let child = match ControlNames::label(view.names.as_deref()) {
            Some(label) => Semantics::new().label(label).child(dot).boxed(),
            None => dot.boxed(),
        };
        let mut ink_well = InkWell::new()
            .child(child)
            .shape(MaterialShape::Stadium)
            .overlay_color(overlay_color)
            .states_controller(self.states.clone())
            .enabled(interactive)
            .focus_indicator(FocusIndicator::Halo)
            // Flutter's `Semantics(checked: …, inMutuallyExclusiveGroup: true,
            // enabled: …)` around the radio: the well's node is that one node,
            // enabled while the well has its tap.
            .description(
                Description::new(SemanticsRole::RadioButton)
                    .identifier(ControlNames::identifier(view.names.as_deref()))
                    .toggled(Toggled::from_bool(selected)),
            );
        if interactive {
            ink_well = ink_well.on_tap(move |ctx| {
                if selected {
                    return;
                }
                if let Some(handler) = &on_changed {
                    handler(ctx, next_value.clone());
                }
            });
        }

        ink_well
    }
}

/// Resolves [`Radio`]'s ring/inner-dot color through the widget -> theme ->
/// default cascade — extracted as its own pure function (not left inline
/// in `build`) specifically so the tier-precedence order is unit-testable
/// without mounting a widget tree. Same shape `crate::checkbox`'s own
/// `resolve_checkbox_fill_color` uses: `active_color` only substitutes
/// when [`WidgetState::Selected`] AND NOT [`WidgetState::Disabled`].
fn resolve_radio_ring_color(
    active_color: Option<Color>,
    theme_fill_color: Option<&WidgetStateProperty<Option<Color>>>,
    colors: &ColorScheme,
    states: WidgetStates,
) -> Color {
    let widget_active_override = (!states.contains_state(WidgetState::Disabled)
        && states.contains_state(WidgetState::Selected))
    .then_some(active_color)
    .flatten();

    widget_active_override
        .or_else(|| resolve_state_color(theme_fill_color, &states))
        .unwrap_or_else(|| radio_default_fill_color(colors, states))
}

/// `_RadioDefaultsM3.fillColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/radio.dart:943`).
fn radio_default_fill_color(colors: &ColorScheme, states: WidgetStates) -> Color {
    if states.contains_state(WidgetState::Selected) {
        return if states.contains_state(WidgetState::Disabled) {
            colors.on_surface.with_opacity(0.38)
        } else {
            colors.primary
        };
    }
    if states.contains_state(WidgetState::Disabled) {
        return colors.on_surface.with_opacity(0.38);
    }
    if states.contains_state(WidgetState::Pressed)
        || states.contains_state(WidgetState::Hovered)
        || states.contains_state(WidgetState::FocusVisible)
    {
        return colors.on_surface;
    }
    colors.on_surface_variant
}

/// `_RadioDefaultsM3.overlayColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/radio.dart:977`).
/// Returns `None` where Flutter returns `Colors.transparent`; every such
/// state set has no active interaction state, so the `InkWell` stays at rest.
fn radio_default_overlay_color(colors: &ColorScheme, states: WidgetStates) -> Option<Color> {
    if states.contains_state(WidgetState::Selected) {
        if states.contains_state(WidgetState::Pressed) {
            return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.pressed));
        }
        if states.contains_state(WidgetState::Hovered) {
            return Some(colors.primary.with_opacity(StateLayerAlpha::M3.hovered));
        }
        if states.contains_state(WidgetState::FocusVisible) {
            return Some(colors.primary.with_opacity(StateLayerAlpha::M3.focused));
        }
        return None;
    }
    if states.contains_state(WidgetState::Pressed) {
        return Some(colors.primary.with_opacity(StateLayerAlpha::M3.pressed));
    }
    if states.contains_state(WidgetState::Hovered) {
        return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.hovered));
    }
    if states.contains_state(WidgetState::FocusVisible) {
        return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.focused));
    }
    None
}

/// Paints the radio's concentric circles, always at the fully-settled shape
/// (see [`Radio`]'s docs' scope section), evaluated at
/// `position ∈ {0.0, 1.0}` throughout with no radial-reaction paint (the
/// overlay comes from [`InkWell`] instead).
#[derive(Debug, Clone, PartialEq)]
struct RadioPainter {
    ring_color: Color,
    selected: bool,
}

impl CustomPainter for RadioPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        let center = Point::new(size.width / 2.0, size.height / 2.0);

        canvas.draw_circle(
            center,
            OUTER_RADIUS,
            &Paint::stroke(self.ring_color, RING_STROKE_WIDTH),
        );

        if self.selected {
            canvas.draw_circle(center, INNER_RADIUS, &Paint::fill(self.ring_color));
        }
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old != self)
    }
}
