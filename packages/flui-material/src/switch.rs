//! [`Switch`] — a binary on/off M3 selection control.
//!
//! # Composition: same InkWell-sharing shape as `Checkbox`
//!
//! [`SwitchState`] owns one [`PaintedControl`], whose states it shares with the
//! [`InkWell`] it builds — `InkWell` manages
//! `Hovered`/`Focused`/`Pressed`/`Disabled`, `Switch` manages `Selected`
//! (`Switch` has no tristate `null` to special-case, unlike `Checkbox`).
//!
//! # Painting: track pill + thumb circle, both real `Canvas` shapes
//!
//! `SwitchPainter` draws the 52×32dp track as a stadium-shaped fill +
//! optional 2dp outline ([`Canvas::draw_rrect`](flui_sdk::painting::Canvas::draw_rrect)/[`Canvas::draw_drrect`](flui_sdk::painting::Canvas::draw_drrect),
//! the same shape math `CheckboxPainter`'s box border already established)
//! and the thumb as a filled circle ([`Canvas::draw_circle`](flui_sdk::painting::Canvas::draw_circle)) at the
//! animated position.
//!
//! **Named deferral**: the M3 thumb radius follows the position from
//! unselected (`inactiveThumbRadius = 8.0`) to selected
//! (`activeThumbRadius = 12.0`), but the ADDITIONAL press-grow
//! (`pressedThumbRadius = 14.0`) is skipped: it needs its own reaction
//! motion driven by `Pressed`, which this switch does not animate (the
//! press feedback comes from [`InkWell`]) — so `Pressed` does not affect
//! radius here.

use std::any::Any;
use std::rc::Rc;

use flui_sdk::animation::{AnimatedValue, AnimatedValueView, Animation, MotionSpec};
use flui_sdk::foundation::{CreationSite, TextDirection};
use flui_sdk::foundation::{Listenable, ListenerCallback, ListenerObserver, Subscription};
use flui_sdk::geometry::{Point, RRect, Rect, Size};
use flui_sdk::painting::paint::Paint;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::semantics::{SemanticsRole, Toggled};
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::handler::value_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::Description;
use flui_sdk::widgets::{
    CustomPaint, Directionality, MotionBuilder, WidgetState, WidgetStateProperty, WidgetStates,
};

use crate::color_scheme::ColorScheme;
use crate::ink_well::{FocusIndicator, InkWell};
use crate::painted_control::{ControlSource, PaintedControl, PaintedStyle};
use crate::ripple::StateLayerAlpha;
use crate::shape::MaterialShape;
use crate::state_color::resolve_state_color;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The track's width (M3: `52.0`).
pub(crate) const SWITCH_TRACK_WIDTH: f64 = 52.0;

/// The track's height (M3: `32.0`).
pub(crate) const SWITCH_TRACK_HEIGHT: f64 = 32.0;

/// The M3 default horizontal padding added to the track to form the tap
/// target, each side: `EdgeInsets.symmetric(horizontal: 4)`.
const TAP_TARGET_HORIZONTAL_PADDING: f64 = 4.0;

/// The tap target's width: the track plus the M3 default horizontal
/// padding on both sides.
pub(crate) const SWITCH_TAP_TARGET_WIDTH: f64 =
    SWITCH_TRACK_WIDTH + TAP_TARGET_HORIZONTAL_PADDING * 2.0;

/// The tap target's height: the minimum interactive dimension, `48.0`
/// (`40.0 + 8.0`) — the `MaterialTapTargetSize.padded` branch this crate
/// always takes (no override yet, matching [`crate::Checkbox`]'s own
/// deferral).
pub(crate) const SWITCH_TAP_TARGET_HEIGHT: f64 = 48.0;

/// The thumb radius when selected (or thumb-iconed, which this crate doesn't
/// paint): `24.0 / 2`.
const ACTIVE_THUMB_RADIUS: f64 = 12.0;

/// The thumb radius when unselected: `16.0 / 2`.
const INACTIVE_THUMB_RADIUS: f64 = 8.0;

/// The track border's stroke width, `2.0`.
const TRACK_OUTLINE_WIDTH: f64 = 2.0;

// Compile-time geometry invariants — not runtime tests (every side is
// `const`): the track must fit inside the tap target on both axes, and the
// selected thumb must not overflow the track's rounded ends.
const _: () = assert!(SWITCH_TRACK_WIDTH < SWITCH_TAP_TARGET_WIDTH);
const _: () = assert!(SWITCH_TRACK_HEIGHT < SWITCH_TAP_TARGET_HEIGHT);
const _: () = assert!(ACTIVE_THUMB_RADIUS <= SWITCH_TRACK_HEIGHT / 2.0);

/// A value-change callback: the next boolean value. `Rc`-based (owner-local,
/// per ADR-0027) — matches [`InkWell`]'s own callback shape.
type SwitchChangeCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>, bool)>;

/// A Material Design binary (on/off) switch.
///
/// ```rust
/// use flui_material::Switch;
///
/// let _off = Switch::new(false).on_changed(|_ctx, _next| { /* ... */ });
/// let _disabled = Switch::new(true);
/// ```
///
/// A change of `value` animates the thumb and track over the switch's motion,
/// [`MotionSpec::default`] unless a [`MotionBuilder`] method replaces it:
///
/// ```rust
/// use flui_material::Switch;
/// use flui_sdk::widgets::MotionBuilder;
/// use std::time::Duration;
///
/// let _slow = Switch::new(true).duration(Duration::from_millis(400));
/// ```
///
/// # Toggle motion: one animated position drives the whole paint
///
/// [`SwitchState`] owns one [`AnimatedValue<f64>`] — the switch's position,
/// `0.0` off and `1.0` on — bound to the ambient [`VsyncScope`] and
/// retargeted whenever [`Switch::new`]'s value changes. The painter samples
/// it at paint time (its repaint listenable), so a toggle repaints without
/// rebuilding: the thumb centre slides between the track's inner ends, the
/// thumb radius grows from 8 to 12, and the track fill, track outline and
/// thumb colours each interpolate between their resolved off and on
/// colours. Because every quantity follows the one position, a toggle that
/// interrupts a running one continues from the shown frame with no jump.
/// Under [`Directionality`] right-to-left the thumb's travel is mirrored:
/// on sits at the start (left) end. Reduced motion
/// (`MotionOverride::Reduce`) is the clock's: the new value shows on the
/// first frame.
///
/// The motion is [`MotionSpec::default`] — 200 ms eased in and out, the
/// Material 3 toggle duration — and the [`MotionBuilder`] methods replace it.
///
/// No radial-splash reaction painting (substituted by [`InkWell`]'s bounded
/// state layer and ripple, see [`Checkbox`](crate::Checkbox)'s docs). Also **no
/// drag-to-toggle**: a full Material switch flips its value on a horizontal
/// swipe, not just a tap; [`InkWell`] has no horizontal-drag hook (only
/// `on_tap`), so this switch is tap-only, matching [`crate::Checkbox`]'s own
/// tap-only precedent.
///
/// # Overlay shape: the whole tap target, not a per-thumb circle
///
/// The M3 radial reaction is a free
/// (unclipped) circle **centered on the thumb's current position**, sized
/// by `splashRadius` (`20.0`). `InkWell`'s ink (see
/// [`Checkbox`](crate::Checkbox)'s docs) is clipped to its own shape, not to a
/// circle around the thumb. This port shapes that ink
/// as [`MaterialShape::Stadium`] over the FULL tap target (the same
/// substitution `Checkbox` makes, sized to the whole control rather than
/// the thumb) — a named, position-independent approximation of the
/// thumb-following splash.
///
/// # Deferred (named, not silently dropped)
///
/// - **Reaction/hover/focus-fade animation, drag-to-toggle, thumb
///   press-grow** — see above. A hover, focus or press colour change snaps;
///   only the on/off toggle animates.
/// - **`Switch.adaptive`** (`CupertinoSwitch` platform switch) — no
///   `TargetPlatform` support.
/// - **Thumb icons** (`Switch.thumbIcon`) — no icon painted on the thumb.
/// - **`mouse_cursor`, `splash_radius`, `material_tap_target_size`,
///   `padding`, `track_outline_width` overrides** — this crate always uses the M3
///   defaults (tap target `60×48`dp = the 52×32dp track plus the M3
///   default `EdgeInsets.symmetric(horizontal: 4)`, `track_outline_width =
///   2.0`).
/// - **Widget-level `track_color`/`inactive_thumb_color`/
///   `inactive_track_color`/thumb images overrides** — only
///   [`Switch::active_thumb_color`] (Flutter's `activeThumbColor`) ships
///   at the widget tier; the theme tier ([`crate::SwitchThemeData`]) and the
///   M3 default tier are both fully state-resolved.
/// - **`focus_node`/`autofocus`** — same crate-wide `InkWell` gap
///   [`crate::Checkbox`] already names.
#[derive(Clone, StatefulView)]
pub struct Switch {
    value: bool,
    on_changed: Option<SwitchChangeCallback>,
    active_thumb_color: Option<Color>,
    motion: MotionSpec,
    identifier: Option<std::sync::Arc<str>>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for Switch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Switch")
            .field("value", &self.value)
            .field("is_interactive", &self.is_interactive())
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

impl MotionBuilder for Switch {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl Switch {
    /// Creates a switch at `value`, no change handler (disabled), no
    /// overrides.
    #[must_use]
    #[track_caller]
    pub fn new(value: bool) -> Self {
        Self {
            value,
            on_changed: None,
            active_thumb_color: None,
            motion: MotionSpec::default(),
            identifier: None,
            site: CreationSite::here(),
        }
    }

    /// Sets the change handler. Presence of a handler is what makes this
    /// switch interactive — `None` (the default) renders disabled and
    /// swallows taps. On tap, fires with `!value`.
    #[must_use]
    #[track_caller]
    pub fn on_changed<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>, bool) -> R + 'static,
    ) -> Self {
        self.on_changed = Some(value_callback(callback));
        self
    }

    /// Overrides the thumb color used when this switch is on (and enabled).
    #[must_use]
    pub fn active_thumb_color(mut self, color: Color) -> Self {
        self.active_thumb_color = Some(color);
        self
    }

    /// Names the switch's node for tests and automation (ADR-0240): exported
    /// as UI Automation's `AutomationId`, never announced. It names the node
    /// the switch's semantics form or join (ADR-0407); see `Semantics::identifier`.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    /// Whether this switch responds to taps (`on_changed` is set).
    fn is_interactive(&self) -> bool {
        self.on_changed.is_some()
    }
}

/// Persistent state behind [`Switch`]: owns the states
/// shared with the [`InkWell`] this view builds. See [`crate::checkbox::CheckboxState`]'s
/// doc comment for why `Selected` lives here while
/// `Hovered`/`Focused`/`Pressed`/`Disabled` are `InkWell`'s to manage.
/// It also owns the animated toggle position (see [`Switch`]'s docs).
pub struct SwitchState {
    control: PaintedControl<SwitchStyle>,
    position: AnimatedValue<f64>,
    /// What the painter reads, made once.
    paint: Rc<SwitchPaint>,
}

/// What the switch's colours resolve from, as its last build read them.
struct SwitchStyle {
    active_thumb_color: Option<Color>,
    theme: Rc<ThemeData>,
}

impl PaintedStyle for SwitchStyle {
    type Painted = SwitchEnds;
    type Composed = ();

    const UNRESOLVED: SwitchEnds = SwitchEnds {
        off: SwitchColors::NONE,
        on: SwitchColors::NONE,
    };

    /// Both ends of the toggle, for the other states of `states`: the painter
    /// interpolates between them, so a toggle changes no colour here.
    fn resolve(&self, states: WidgetStates) -> (Self::Painted, ()) {
        let ends = SwitchEnds {
            off: self.resolve_end(states.without_state(WidgetState::Selected)),
            on: self.resolve_end(states.with_state(WidgetState::Selected)),
        };
        (ends, ())
    }
}

impl SwitchStyle {
    fn resolve_end(&self, states: WidgetStates) -> SwitchColors {
        let theme = self.theme.switch_theme.as_ref();
        let colors = &self.theme.color_scheme;
        SwitchColors {
            thumb: resolve_switch_thumb_color(
                self.active_thumb_color,
                theme.and_then(|theme| theme.thumb_color.as_ref()),
                colors,
                states,
            ),
            track: resolve_state_color(theme.and_then(|theme| theme.track_color.as_ref()), &states)
                .unwrap_or_else(|| switch_default_track_color(colors, states)),
            track_outline: resolve_state_color(
                theme.and_then(|theme| theme.track_outline_color.as_ref()),
                &states,
            )
            .unwrap_or_else(|| switch_default_track_outline_color(colors, states)),
        }
    }
}

/// What the switch's painter reads at paint and repaints for: the toggle
/// position and the colours of its ends.
struct SwitchPaint {
    /// `0.0` off, `1.0` on.
    position: AnimatedValueView<f64>,
    colors: Rc<ControlSource<SwitchStyle>>,
}

impl std::fmt::Debug for SwitchPaint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwitchPaint")
            .field("position", &self.position.value())
            .field("colors", &self.colors.record())
            .finish()
    }
}

impl Listenable for SwitchPaint {
    fn listen(&self, listener: ListenerCallback) -> Subscription {
        Subscription::joined(
            self.position.listen(Rc::clone(&listener)),
            self.colors.listen(listener),
        )
    }

    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        Subscription::joined(
            self.position.listen_with_recovery(Rc::clone(&relay)),
            Listenable::listen_with_recovery(&*self.colors, relay),
        )
    }
}

impl std::fmt::Debug for SwitchState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SwitchState")
            .field("states", self.control.states())
            .field("position", &self.position.value())
            .finish_non_exhaustive()
    }
}

/// The toggle position for `value`: `1.0` on, `0.0` off.
fn switch_position(value: bool) -> f64 {
    if value { 1.0 } else { 0.0 }
}

impl StatefulView for Switch {
    type State = SwitchState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let position = AnimatedValue::builder(switch_position(self.value), self.motion.clone())
            .debug_label("Switch")
            .build_on(None)
            .expect("BUG: a switch position is 0 or 1, always finite");
        let control = PaintedControl::mount(self.value, self.is_interactive(), ctx);
        let paint = Rc::new(SwitchPaint {
            position: position.animation(),
            colors: Rc::clone(control.source()),
        });
        SwitchState {
            control,
            position,
            paint,
        }
    }
}

impl SwitchState {
    /// Follows the ambient frame clock.
    fn bind(&mut self, ctx: &dyn LifecycleContext) {
        if let Err(error) = self.position.rebind(VsyncScope::maybe_of(ctx).as_ref()) {
            tracing::error!(%error, "Switch lost its frame registry");
        }
    }
}

impl ViewState<Switch> for SwitchState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.bind(ctx);
    }

    fn did_update_view(&mut self, old_view: &Switch, new_view: &Switch) {
        self.control
            .update(new_view.value, new_view.is_interactive());
        let target = switch_position(new_view.value);
        if (old_view.value != new_view.value || old_view.motion != new_view.motion)
            && let Err(error) = self.position.retarget(target, new_view.motion.clone())
        {
            // The value still lands: a refused motion shows it at once.
            tracing::warn!(%error, "Switch motion refused; showing the new value");
            if let Err(error) = self.position.snap_to(target) {
                tracing::error!(%error, "Switch could not show its value");
            }
        }
    }

    fn build(&self, view: &Switch, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let overlay_theme = Rc::clone(&theme);
        self.control.compose(SwitchStyle {
            active_thumb_color: view.active_thumb_color,
            theme,
        });

        let overlay_color = WidgetStateProperty::resolve_with(move |live_states: &WidgetStates| {
            let theme = overlay_theme.switch_theme.as_ref();
            resolve_state_color(
                theme.and_then(|theme| theme.overlay_color.as_ref()),
                live_states,
            )
            .or_else(|| switch_default_overlay_color(&overlay_theme.color_scheme, *live_states))
        });

        let painter = SwitchPainter {
            paint: Rc::clone(&self.paint),
            rtl: Directionality::maybe_of(ctx) == Some(TextDirection::Rtl),
        };

        let interactive = view.is_interactive();
        let next_value = !view.value;
        let on_changed = view.on_changed.clone();
        let mut ink_well = InkWell::new()
            .child(
                CustomPaint::new()
                    .size(Size::new(SWITCH_TAP_TARGET_WIDTH, SWITCH_TAP_TARGET_HEIGHT))
                    .painter(painter),
            )
            .shape(MaterialShape::Stadium)
            .overlay_color(overlay_color)
            .states_controller(self.control.states().clone())
            .enabled(interactive)
            .focus_indicator(FocusIndicator::Halo)
            // Flutter's `Semantics(toggled: …, enabled: …)` around the switch:
            // the well's node is that one node, enabled while the well has its
            // tap. No container, so a `Semantics` label around the switch
            // names it (flutter/flutter@3.50.1
            // `packages/flutter/lib/src/material/switch.dart:1075`, ADR-0407).
            .description(
                Description::new(SemanticsRole::Switch)
                    .identifier(view.identifier.clone())
                    .toggled(Toggled::from_bool(view.value)),
            );
        if interactive {
            ink_well = ink_well.on_tap(move |ctx| {
                if let Some(handler) = &on_changed {
                    handler(ctx, next_value);
                }
            });
        }

        ink_well
    }

    fn dispose(&mut self) {
        self.position.dispose();
    }
}

/// Resolves [`Switch`]'s thumb color through the widget -> theme -> default
/// cascade, then alpha-blends the result over `colors.surface` — extracted
/// as its own pure function (not left inline in `build`) specifically so
/// both the tier-precedence order AND the surface-blend fix are
/// unit-testable without mounting a widget tree. The cascade is
/// `switchTheme.thumbColor?.resolve ?? defaults.thumbColor.resolve`,
/// `active_thumb_color` substituting
/// only when [`WidgetState::Selected`] AND NOT [`WidgetState::Disabled`]
/// (same shape `crate::checkbox`'s own `resolve_checkbox_fill_color` uses
/// for its `activeColor` gate), composed with a
/// `Color.alphaBlend(thumbColor, surfaceColor)` — the blend keeps a translucent thumb (e.g. the
/// disabled+unselected `onSurface@38%` default tier) from letting the
/// track paint underneath it show through.
fn resolve_switch_thumb_color(
    active_thumb_color: Option<Color>,
    theme_thumb_color: Option<&WidgetStateProperty<Option<Color>>>,
    colors: &ColorScheme,
    states: WidgetStates,
) -> Color {
    let widget_active_override = (!states.contains_state(WidgetState::Disabled)
        && states.contains_state(WidgetState::Selected))
    .then_some(active_thumb_color)
    .flatten();

    let resolved = widget_active_override
        .or_else(|| resolve_state_color(theme_thumb_color, &states))
        .unwrap_or_else(|| switch_default_thumb_color(colors, states));

    resolved.blend_over(colors.surface)
}

/// `_SwitchDefaultsM3.thumbColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/switch.dart:2184`).
fn switch_default_thumb_color(colors: &ColorScheme, states: WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        return if states.contains_state(WidgetState::Selected) {
            colors.surface
        } else {
            colors.on_surface.with_opacity(0.38)
        };
    }
    if states.contains_state(WidgetState::Selected) {
        if states.contains_state(WidgetState::Pressed)
            || states.contains_state(WidgetState::Hovered)
            || states.contains_state(WidgetState::FocusVisible)
        {
            return colors.primary_container;
        }
        return colors.on_primary;
    }
    if states.contains_state(WidgetState::Pressed)
        || states.contains_state(WidgetState::Hovered)
        || states.contains_state(WidgetState::FocusVisible)
    {
        return colors.on_surface_variant;
    }
    colors.outline
}

/// `_SwitchDefaultsM3.trackColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/switch.dart:2218`).
fn switch_default_track_color(colors: &ColorScheme, states: WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        return if states.contains_state(WidgetState::Selected) {
            colors.on_surface.with_opacity(0.12)
        } else {
            colors.surface_container_highest.with_opacity(0.12)
        };
    }
    if states.contains_state(WidgetState::Selected) {
        return colors.primary;
    }
    colors.surface_container_highest
}

/// `_SwitchDefaultsM3.trackOutlineColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/switch.dart:2252`).
fn switch_default_track_outline_color(colors: &ColorScheme, states: WidgetStates) -> Color {
    if states.contains_state(WidgetState::Selected) {
        return Color::TRANSPARENT;
    }
    if states.contains_state(WidgetState::Disabled) {
        return colors.on_surface.with_opacity(0.12);
    }
    colors.outline
}

/// `_SwitchDefaultsM3.overlayColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/switch.dart:2265`).
/// Returns `None` where Flutter returns `null`; every such state set has
/// no active interaction state, so the `InkWell` stays at rest.
fn switch_default_overlay_color(colors: &ColorScheme, states: WidgetStates) -> Option<Color> {
    if states.contains_state(WidgetState::Selected) {
        if states.contains_state(WidgetState::Pressed) {
            return Some(colors.primary.with_opacity(StateLayerAlpha::M3.pressed));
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
        return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.pressed));
    }
    if states.contains_state(WidgetState::Hovered) {
        return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.hovered));
    }
    if states.contains_state(WidgetState::FocusVisible) {
        return Some(colors.on_surface.with_opacity(StateLayerAlpha::M3.focused));
    }
    None
}

/// The colours of one end of the toggle, resolved for the live states with
/// `Selected` forced off or on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SwitchColors {
    thumb: Color,
    track: Color,
    track_outline: Color,
}

impl SwitchColors {
    const NONE: Self = Self {
        thumb: Color::TRANSPARENT,
        track: Color::TRANSPARENT,
        track_outline: Color::TRANSPARENT,
    };
}

/// The painted colours of both ends of the toggle.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SwitchEnds {
    off: SwitchColors,
    on: SwitchColors,
}

/// Paints the switch's track (fill + border) and thumb at the animated
/// toggle position, both read at paint with the colours, with no
/// radial-reaction paint (the overlay comes from [`InkWell`] instead: see
/// [`Switch`]'s "Overlay shape" section).
#[derive(Debug)]
struct SwitchPainter {
    paint: Rc<SwitchPaint>,
    /// The thumb travels from the right end (off) to the left end (on).
    rtl: bool,
}

impl CustomPainter for SwitchPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        let SwitchEnds { off, on } = self.paint.colors.record();
        // A spring may overshoot; the thumb stays on its track.
        let t = self.paint.position.value().clamp(0.0, 1.0);
        let track_color = Color::lerp(off.track, on.track, t);
        let track_outline_color = Color::lerp(off.track_outline, on.track_outline, t);
        let thumb_color = Color::lerp(off.thumb, on.thumb, t);
        let thumb_radius =
            INACTIVE_THUMB_RADIUS + (ACTIVE_THUMB_RADIUS - INACTIVE_THUMB_RADIUS) * t;

        let track_origin_x = (size.width - SWITCH_TRACK_WIDTH) / 2.0;
        let track_origin_y = (size.height - SWITCH_TRACK_HEIGHT) / 2.0;

        let track_rect = Rect::from_ltrb(
            track_origin_x,
            track_origin_y,
            track_origin_x + SWITCH_TRACK_WIDTH,
            track_origin_y + SWITCH_TRACK_HEIGHT,
        );
        let track_rrect = RRect::from_rect_circular(track_rect, SWITCH_TRACK_HEIGHT / 2.0);

        canvas.draw_rrect(track_rrect, &Paint::fill(track_color));

        if TRACK_OUTLINE_WIDTH > 0.0 {
            let inner_rrect = track_rrect.inflate(-TRACK_OUTLINE_WIDTH);
            canvas.draw_drrect(track_rrect, inner_rrect, &Paint::fill(track_outline_color));
        }

        // `trackInnerStart = trackHeight / 2.0`,
        // `trackInnerEnd = trackWidth - trackInnerStart` — the thumb's
        // center travels between these two track-local x-coordinates, from
        // the start end (off) to the far end (on); right-to-left mirrors it.
        let track_inner_start = SWITCH_TRACK_HEIGHT / 2.0;
        let track_inner_end = SWITCH_TRACK_WIDTH - track_inner_start;
        let visual = if self.rtl { 1.0 - t } else { t };
        let thumb_center_x =
            track_origin_x + track_inner_start + (track_inner_end - track_inner_start) * visual;
        let thumb_center_y = track_origin_y + SWITCH_TRACK_HEIGHT / 2.0;

        canvas.draw_circle(
            Point::new(thumb_center_x, thumb_center_y),
            thumb_radius,
            &Paint::fill(thumb_color),
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        // The position and the colours repaint through `repaint`; only the
        // direction comes from a rebuild.
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.rtl != self.rtl || !Rc::ptr_eq(&old.paint, &self.paint))
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::clone(&self.paint) as Rc<dyn Listenable>)
    }
}
