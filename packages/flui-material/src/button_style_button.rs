//! [`ButtonStyleButtonCore`] — the composition machinery shared by every M3
//! button (`ElevatedButton`, `FilledButton`, `OutlinedButton`, `TextButton`).
//!
//! # Structure
//!
//! Rust has no implementation inheritance, so there is no abstract button base
//! class: each concrete button (`elevated_button.rs` etc.)
//! is a thin [`StatelessView`] that reads
//! the ambient [`Theme`](crate::Theme), names its own `default_style` table
//! with that theme ([`DefaultStyle`], which the core's state computes once
//! per theme), reads its own `ThemeData` component-theme slot (`elevated_button_theme`
//! and friends), and hands all three to this module's [`ButtonStyleButtonCore`]
//! — the `StatefulView` that owns the interactive-state machinery and the
//! actual composition. **Named reduction**: there is no standalone
//! per-button theme widget (so a subtree cannot override just that button's
//! style without touching the whole `ThemeData`); FLUI has no per-widget
//! inherited-theme wrappers yet, so every concrete button reads only its
//! `ThemeData` slot via `Theme::of` — see each concrete button's own module
//! docs for the simplified chain this collapses to.
//!
//! # The resolve-then-coalesce cascade
//!
//! For each property, the widget's own style wins, then the theme's, then the
//! button's default: each tier is resolved against the current states and the
//! first that yields a value is used. [`resolve_property`] does this: three
//! tiers, each independently resolved against the *current* [`WidgetStates`]
//! and coalesced with `Option::or_else`.
//!
//! `theme_style` is threaded in via [`ButtonStyleButtonCore::theme_style`] —
//! each concrete button passes its own `ThemeData` component-theme slot's
//! `style` (when configured) at the same `Theme::of` read it already
//! performs to name `default_style`. A button whose slot is unset passes
//! nothing, so `theme_style` stays `None` and the cascade falls straight
//! through to `default_style`.
//!
//! # Composition
//!
//! The widget tree is trimmed to the properties [`crate::ButtonStyle`]
//! actually carries (see that module's docs for the omitted slots this
//! composition therefore also skips — `visual_density`/`tap_target_size` drop
//! the tap-target padding wrapper, `alignment` drops the `Align` wrapper, and
//! there is no tooltip layer). What ships, outermost to innermost:
//!
//! ```text
//! ConstrainedBox(min/fixed/max size)
//!   Material(color, elevation, shape)
//!     InkWell(overlay_color, shared states controller, enabled = on_pressed.is_some(),
//!             description: button, identifier, toggled: selected when a toggle)
//!       Padding(padding)
//!         DefaultTextStyle(text_style with foreground_color folded into its `color`)
//!           child
//! ```
//!
//! Flutter wraps all of this in `Semantics(container: true, button: true,
//! enabled: …)`. Here the well's own interactive node carries that
//! description, so the button is one semantics node with the same role,
//! enabled state, toggle state and actions, and no `Semantics` element of
//! its own (ADR-0322 §1). The role is always the button's: every concrete
//! button this core composes for is semantically a button.
//!
//! # Own `WidgetStatesController`, shared with the inner `InkWell`
//!
//! Every resolved property (background/foreground/elevation/…) depends on
//! the *current* interactive state, which only changes through
//! hover/press/focus events the inner `InkWell` observes. So this type owns
//! its own [`WidgetStatesController`] — created once in `create_state`,
//! seeded with `Disabled` from `on_pressed.is_some()` before its listener
//! attaches, and handed to the inner `InkWell` via
//! [`InkWell::states_controller`] — mirroring
//! `crate::ink_well::InkWellState`'s own `create_state`/`did_update_view`
//! ordering precisely (see that module's docs for why the sync-before-listen
//! order is load-bearing). Both this state and the inner `InkWell` state end
//! up listening on the *same* controller and syncing the *same* `Disabled`
//! bit from the *same* `enabled` predicate — redundant but harmless (each
//! sync is idempotent). A toggle button's `Selected` bit is synced the same
//! way, by this state alone: the `InkWell` never touches it.
//!
//! [`overlay_color`](crate::ButtonStyle::overlay_color) is the one property
//! NOT baked to a single value here: it is handed to `InkWell` as a live
//! [`WidgetStateProperty`] (closing over the widget/default styles) so
//! `InkWell`'s own internal rebuilds (e.g. its press-deactivation timer,
//! which fires independently of this type's rebuild — see `ink_well.rs`)
//! keep resolving it fresh.

use std::rc::Rc;

use flui_sdk::foundation::{Listenable, Subscription};
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::semantics::{SemanticsRole, Toggled};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    ConstrainedBox, DefaultTextStyle, Padding, WidgetState, WidgetStateProperty, WidgetStates,
    WidgetStatesController,
};

use crate::button_style::ButtonStyle;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::theme_data::ThemeData;
use flui_sdk::widgets::__private::node::Description;

pub(crate) use crate::event_callback::PressCallback;

/// Resolves one [`ButtonStyle`] property through the widget → theme →
/// default cascade — see the module docs.
///
/// `default` is `Option`, not a bare reference, because a concrete button's
/// default table may leave some slots unset (`fixed_size` and `side`, in
/// every default table).
pub(crate) fn resolve_property<T: Clone + Default>(
    states: &WidgetStates,
    widget: Option<&WidgetStateProperty<Option<T>>>,
    theme: Option<&WidgetStateProperty<Option<T>>>,
    default: Option<&WidgetStateProperty<Option<T>>>,
) -> Option<T> {
    widget
        .and_then(|property| property.resolve(states))
        .or_else(|| theme.and_then(|property| property.resolve(states)))
        .or_else(|| default.and_then(|property| property.resolve(states)))
}

/// Resolves every field of one [`ButtonStyle`] against `styles` for
/// `states`, tier-by-tier — the per-property expansion of
/// [`resolve_property`] used by both [`ButtonStyleButtonCoreState::build`]
/// and [`overlay_color_property`].
macro_rules! resolve_field {
    ($states:expr, $widget:expr, $theme:expr, $default:expr, $field:ident) => {
        resolve_property(
            $states,
            $widget.and_then(|s: &ButtonStyle| s.$field.as_ref()),
            $theme.and_then(|s: &ButtonStyle| s.$field.as_ref()),
            $default.and_then(|s: &ButtonStyle| s.$field.as_ref()),
        )
    };
}

/// A concrete button's default style, as the table that computes it from a
/// theme (its port of the button's `_*DefaultsM3` class) and the theme it reads. The core's
/// state computes the style once and again only when the theme or the table
/// changes, so a rebuild under the same theme allocates no style.
#[derive(Clone)]
pub(crate) struct DefaultStyle {
    theme: Rc<ThemeData>,
    table: fn(&ThemeData) -> ButtonStyle,
}

impl DefaultStyle {
    /// `table` computed against `theme`.
    pub(crate) fn new(theme: Rc<ThemeData>, table: fn(&ThemeData) -> ButtonStyle) -> Self {
        Self { theme, table }
    }

    /// Whether `other` computes the same style: the same theme, compared by
    /// its `Rc`, and the same table. A table compared unequal only costs a
    /// recomputation.
    fn same_source(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.theme, &other.theme) && std::ptr::fn_addr_eq(self.table, other.table)
    }

    fn compute(&self) -> Rc<ButtonStyle> {
        Rc::new((self.table)(&self.theme))
    }
}

/// The shared machinery every M3 button composes through: resolves its
/// [`ButtonStyle`] (widget-level `style`, falling through to
/// `default_style`) against the current interactive states, then wires
/// [`Material`] + [`InkWell`] + padding + size constraints + the resolved
/// text style around `child` — see the module docs.
#[derive(Clone, StatefulView)]
pub(crate) struct ButtonStyleButtonCore {
    on_pressed: Option<PressCallback>,
    style: Option<Rc<ButtonStyle>>,
    theme_style: Option<Rc<ButtonStyle>>,
    default_style: DefaultStyle,
    identifier: Option<std::sync::Arc<str>>,
    selected: Option<bool>,
    child: BoxedView,
}

impl ButtonStyleButtonCore {
    /// `child` wrapped with no press handler (disabled) and no style
    /// override; `default_style` is the concrete button's own
    /// `_TokenDefaultsM3` table against the ambient theme, computed by the
    /// core's state.
    pub(crate) fn new(default_style: DefaultStyle, child: BoxedView) -> Self {
        Self {
            on_pressed: None,
            style: None,
            theme_style: None,
            default_style,
            identifier: None,
            selected: None,
            child,
        }
    }

    /// Sets the press handler. Its presence is what makes this button
    /// [`enabled`](Self::is_interactive) (a long-press handler is not part of
    /// this crate).
    #[must_use]
    pub(crate) fn on_pressed(mut self, callback: PressCallback) -> Self {
        self.on_pressed = Some(callback);
        self
    }

    /// Sets the widget-level style override — the highest-precedence tier
    /// in the resolve cascade.
    #[must_use]
    pub(crate) fn style(mut self, style: Option<Rc<ButtonStyle>>) -> Self {
        self.style = style;
        self
    }

    /// Sets the theme-level style — the middle tier in the resolve cascade,
    /// between [`style`](Self::style) (widget-explicit, highest precedence)
    /// and `default_style` (lowest). The caller passes its own `ThemeData`
    /// component-theme slot's `style` here; leaving this unset (the default
    /// from [`new`](Self::new)) means the cascade skips straight from
    /// `style` to `default_style`, exactly as it did before this tier
    /// existed.
    #[must_use]
    pub(crate) fn theme_style(mut self, style: Rc<ButtonStyle>) -> Self {
        self.theme_style = Some(style);
        self
    }

    /// Sets the identifier the button's node carries (ADR-0240).
    #[must_use]
    pub(crate) fn identifier(mut self, identifier: Option<std::sync::Arc<str>>) -> Self {
        self.identifier = identifier;
        self
    }

    /// Makes the button a toggle: `Some(selected)` keeps
    /// [`WidgetState::Selected`] in the states every property resolves
    /// against and reports [`Toggled`] on the node; `None` is a plain button.
    #[must_use]
    pub(crate) fn selected(mut self, selected: Option<bool>) -> Self {
        self.selected = selected;
        self
    }

    fn is_interactive(&self) -> bool {
        self.on_pressed.is_some()
    }

    fn is_selected(&self) -> bool {
        self.selected == Some(true)
    }
}

impl std::fmt::Debug for ButtonStyleButtonCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ButtonStyleButtonCore")
            .field("enabled", &self.is_interactive())
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

/// Persistent state behind [`ButtonStyleButtonCore`] — see
/// `crate::ink_well::InkWellState`, whose `create_state`/`did_update_view`
/// ordering this mirrors exactly (see the module docs).
pub(crate) struct ButtonStyleButtonCoreState {
    states: WidgetStatesController,
    /// Rebuilds the button on every change of `states`; detaches when the
    /// state drops.
    _states_listener: Subscription,
    /// The view's [`DefaultStyle`] computed, refreshed when the view names
    /// another theme or table.
    default_style: Rc<ButtonStyle>,
}

impl StatefulView for ButtonStyleButtonCore {
    type State = ButtonStyleButtonCoreState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // Seeded BEFORE listening (ADR-0322 §3): this build reads `Disabled`
        // above the node, which writes the same value during it.
        let mut initial = WidgetStates::NONE;
        if !self.is_interactive() {
            initial = initial.with_state(WidgetState::Disabled);
        }
        if self.is_selected() {
            initial = initial.with_state(WidgetState::Selected);
        }
        let states = WidgetStatesController::new(initial);
        let rebuild = ctx.rebuild_handle();
        let states_listener = states.listen(std::rc::Rc::new(move || {
            rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
        }));
        ButtonStyleButtonCoreState {
            states,
            _states_listener: states_listener,
            default_style: self.default_style.compute(),
        }
    }
}

impl ViewState<ButtonStyleButtonCore> for ButtonStyleButtonCoreState {
    fn did_update_view(
        &mut self,
        old_view: &ButtonStyleButtonCore,
        new_view: &ButtonStyleButtonCore,
    ) {
        if new_view.is_interactive() != old_view.is_interactive() {
            self.states
                .update(WidgetState::Disabled, !new_view.is_interactive());
        }
        if !new_view.default_style.same_source(&old_view.default_style) {
            self.default_style = new_view.default_style.compute();
        }
        if new_view.is_selected() != old_view.is_selected() {
            self.states
                .update(WidgetState::Selected, new_view.is_selected());
        }
    }

    fn build(&self, view: &ButtonStyleButtonCore, _ctx: &dyn BuildContext) -> impl IntoView {
        let states = self.states.value();
        let widget_style = view.style.as_deref();
        let default_style = Some(&*self.default_style);
        // Set by the caller via `theme_style` when its `ThemeData`
        // component-theme slot is configured — see the module docs.
        let theme_style = view.theme_style.as_deref();

        let background_color = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            background_color
        )
        .unwrap_or(Color::TRANSPARENT);
        let foreground_color = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            foreground_color
        );
        let elevation =
            resolve_field!(&states, widget_style, theme_style, default_style, elevation)
                .unwrap_or(0.0);
        let padding = resolve_field!(&states, widget_style, theme_style, default_style, padding)
            .unwrap_or_default();
        let minimum_size = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            minimum_size
        )
        .unwrap_or(flui_sdk::geometry::Size::ZERO);
        let fixed_size = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            fixed_size
        );
        let maximum_size = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            maximum_size
        )
        .unwrap_or(flui_sdk::geometry::Size::INFINITY);
        // `side` is NOT resolved here: `Material`/`MaterialShape` has no
        // border-side painting path yet (see `ButtonStyle::side`'s doc
        // comment), so nothing in this composition would consume it. Each
        // button's `default_style` (and any widget-level override) still
        // carries the slot — `OutlinedButton`'s own tests exercise its
        // resolution directly — this composition step just has nothing to
        // do with the result yet.
        let shape = resolve_field!(&states, widget_style, theme_style, default_style, shape)
            .unwrap_or_default();
        let text_style = resolve_field!(
            &states,
            widget_style,
            theme_style,
            default_style,
            text_style
        );

        let text_style = fold_foreground_into_text_style(text_style, foreground_color);

        let constraints = effective_constraints(minimum_size, maximum_size, fixed_size);

        let overlay_color = overlay_color_property(widget_style, theme_style, &self.default_style);

        // Flutter's `Semantics(container: true, button: true, enabled: …)`
        // around the button is the well's own node here: one element and one
        // semantics node, with the role, the identifier and the toggle state
        // of this description, `enabled` from the node's switch, and the tap
        // and focus the node adds (ADR-0322 §1).
        let mut description =
            Description::container(SemanticsRole::Button).identifier(view.identifier.clone());
        if let Some(selected) = view.selected {
            description = description.toggled(Toggled::from_bool(selected));
        }
        let mut ink_well = InkWell::new()
            .child(
                Padding::new(padding).child(DefaultTextStyle::new(text_style, view.child.clone())),
            )
            .shape(shape)
            .overlay_color(overlay_color)
            .states_controller(self.states.clone())
            // The switch this button seeds `Disabled` from, given to the
            // well whose node writes it.
            .enabled(view.is_interactive())
            .description(description);
        if let Some(on_pressed) = view.on_pressed.clone() {
            ink_well = ink_well.on_tap(move |ctx| on_pressed(ctx));
        }

        ConstrainedBox::new(constraints).child(
            Material::new()
                .color(background_color)
                .elevation(elevation)
                .shape(shape)
                .child(ink_well),
        )
    }
}

/// Folds `foreground_color` into `text_style`'s own `color`.
/// `foreground_color` takes precedence over whatever color `text_style` already carries (see
/// [`ButtonStyle::foreground_color`](crate::ButtonStyle::foreground_color)'s
/// doc comment).
fn fold_foreground_into_text_style(
    text_style: Option<TextStyle>,
    foreground_color: Option<Color>,
) -> TextStyle {
    let text_style = text_style.unwrap_or_default();
    match foreground_color {
        Some(color) => text_style.with_color(color),
        None => text_style,
    }
}

/// Builds the [`BoxConstraints`] the button's `ConstrainedBox` enforces from
/// its three resolved size slots, for the slots only (no `visual_density`
/// adjustment — see [`ButtonStyle`]'s docs).
///
/// `minimum`/`maximum` build the base envelope; `fixed`, if present, is
/// clamped INTO that already-built envelope before pinning `min == max` on each of its finite
/// axes — clamping first, not pinning `fixed` directly, is load-bearing: a
/// `fixed` smaller than `minimum` (or larger than `maximum`) would otherwise
/// invert `min > max` into a malformed [`BoxConstraints`] instead of
/// clamping to the envelope's edge.
fn effective_constraints(
    minimum: flui_sdk::geometry::Size,
    maximum: flui_sdk::geometry::Size,
    fixed: Option<flui_sdk::geometry::Size>,
) -> BoxConstraints {
    let mut constraints =
        BoxConstraints::new(minimum.width, maximum.width, minimum.height, maximum.height);
    let Some(fixed) = fixed else {
        return constraints;
    };

    let clamped = constraints.constrain(fixed);
    if fixed.width.is_finite() {
        constraints.min_width = clamped.width;
        constraints.max_width = clamped.width;
    }
    if fixed.height.is_finite() {
        constraints.min_height = clamped.height;
        constraints.max_height = clamped.height;
    }
    constraints
}

/// Builds the live [`WidgetStateProperty`] handed to the inner `InkWell` —
/// see the module docs on why `overlay_color` is not baked to a single
/// value like every other property. It resolves through all three cascade
/// tiers (widget/theme/default), as [`ButtonStyleButtonCoreState::build`]'s
/// own per-property resolution does, so a theme-configured `overlay_color`
/// reaches the live property too. It holds only the tiers' overlay
/// properties, and a single tier's is handed on as it is.
fn overlay_color_property(
    widget_style: Option<&ButtonStyle>,
    theme_style: Option<&ButtonStyle>,
    default_style: &ButtonStyle,
) -> WidgetStateProperty<Option<Color>> {
    let overlay = |style: Option<&ButtonStyle>| style.and_then(|style| style.overlay_color.clone());
    match (
        overlay(widget_style),
        overlay(theme_style),
        default_style.overlay_color.clone(),
    ) {
        (Some(only), None, None) | (None, Some(only), None) | (None, None, Some(only)) => only,
        (None, None, None) => WidgetStateProperty::all(None),
        (widget, theme, default) => {
            WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
                resolve_property(states, widget.as_ref(), theme.as_ref(), default.as_ref())
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_sdk::widgets::WidgetStates;

    use super::*;

    fn all_property<T: Clone>(value: T) -> WidgetStateProperty<Option<T>> {
        WidgetStateProperty::all(Some(value))
    }

    #[test]
    fn widget_tier_wins_when_all_three_are_set() {
        let widget = all_property(1_u32);
        let default = all_property(3_u32);
        let resolved = resolve_property(&WidgetStates::NONE, Some(&widget), None, Some(&default));
        assert_eq!(resolved, Some(1));
    }

    /// The live overlay resolves tier by tier for each state, whether one
    /// tier or several set it.
    #[test]
    fn the_overlay_property_resolves_through_the_tiers_that_set_it() {
        let hovered = WidgetStates::NONE.with_state(WidgetState::Hovered);
        let red = Color::rgb(255, 0, 0);
        let blue = Color::rgb(0, 0, 255);
        let only_hovered = WidgetStateProperty::resolve_with(move |states: &WidgetStates| {
            states.contains_state(WidgetState::Hovered).then_some(red)
        });
        let default = ButtonStyle {
            overlay_color: Some(all_property(blue)),
            ..ButtonStyle::default()
        };
        let widget = ButtonStyle {
            overlay_color: Some(only_hovered),
            ..ButtonStyle::default()
        };

        let alone = overlay_color_property(None, None, &default);
        assert_eq!(alone.resolve(&WidgetStates::NONE), Some(blue));

        let layered = overlay_color_property(Some(&widget), None, &default);
        assert_eq!(layered.resolve(&hovered), Some(red));
        assert_eq!(layered.resolve(&WidgetStates::NONE), Some(blue));

        let themed = overlay_color_property(None, Some(&widget), &ButtonStyle::default());
        assert_eq!(themed.resolve(&hovered), Some(red));
        assert_eq!(themed.resolve(&WidgetStates::NONE), None);
    }

    // ------------------------------------------------------------------
    // effective_constraints — min/max envelope + fixed-size clamping
    // ------------------------------------------------------------------
}
