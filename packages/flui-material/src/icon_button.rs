//! [`IconButton`] — a small M3 button wrapping a single icon child, riding
//! the same `ButtonStyleButtonCore` machinery the text-label button family
//! uses.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::Alignment;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    BoundPress, IconTheme, IconThemeData, Intent, Press, SymbolEffect, WidgetState,
    WidgetStateProperty, WidgetStates,
};
use flui_sdk::{
    geometry::{EdgeInsets, Size},
    painting::styling::Color,
};

use crate::ThemeData;
use crate::button_style::ButtonStyle;
use crate::button_style_button::{ButtonStyleButtonCore, DefaultStyle, resolve_property};
use crate::color_scheme::ColorScheme;
use crate::elevated_button::pressed_hovered_overlay;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// The standard variant's icon side length.
pub(crate) const ICON_BUTTON_ICON_SIZE: f64 = 24.0;

/// A small M3 button wrapping a single icon child. Use for a single, low-emphasis action (an app bar action, a
/// list-item trailing control, …) — see
/// <https://m3.material.io/components/icon-buttons/overview>.
///
/// ```rust
/// use flui_material::IconButton;
/// use flui_sdk::widgets::{Icon, IconData};
///
/// let _button = IconButton::new(Icon::new(IconData::new(0xE87D))).on_pressed(|_ctx| {});
/// ```
///
/// # Scope
///
/// Standard variant only. `IconButton` rides the same button-style machinery
/// as `ElevatedButton`/`FilledButton`/`OutlinedButton`/`TextButton`, unlike
/// [`crate::floating_action_button::FloatingActionButton`] (which composes
/// `Material`+`InkWell` directly). This type is therefore a thin
/// [`StatelessView`] over `ButtonStyleButtonCore`, with the same shape as
/// `elevated_button.rs`.
///
/// # `default_style`: standard variant
///
/// The M3 standard icon-button defaults, narrowed to the
/// [`ButtonStyle`] slots (see [`ButtonStyle`]'s docs for the omitted-slot list
/// every button in this crate shares):
///
/// - `background_color` — always `Colors.transparent`.
/// - `foreground_color` — `disabled` → `onSurface@38%`, `selected` →
///   `primary`, otherwise `onSurfaceVariant`.
/// - `overlay_color` — the pressed(10%)/hovered(8%) ramp (focus is the focus
///   ring) over `primary` when selected and `onSurfaceVariant` otherwise —
///   exactly `crate::elevated_button::pressed_hovered_overlay`'s shape, so
///   this reuses that helper rather than duplicating the chain. Flutter's
///   unconditional `Colors.transparent`
///   fallback (vs. this crate's `None`, which leaves the `InkWell` at rest
///   when no interaction state is active) is a paint-equivalent
///   substitution: a transparent fill and no fill layer are visually
///   identical, and the rest of this button family already makes the same
///   substitution.
/// - `elevation` — always `0.0`.
/// - `padding` — `EdgeInsets::all(8.0)`.
/// - `minimum_size` — `Size(40.0, 40.0)`.
/// - `maximum_size` — `Size::INFINITY`.
/// - `shape` — [`MaterialShape::Stadium`] (a circle at the 40×40 minimum
///   size, since `Stadium`'s radius is `shortest_side / 2.0`).
/// - `fixed_size`/`side` — unset, matching Flutter's own "// No default
///   fixedSize" comment and null `side` getter.
///
/// # Icon color and size: threaded through `IconTheme`, not `ButtonStyle`
///
/// Flutter's M3 path folds `iconSize` into `ButtonStyle.iconSize` (a
/// slot [`ButtonStyle`] does not carry — a named crate-wide omission, see
/// [`ButtonStyle`]'s docs) and `foregroundColor` into `ButtonStyle.iconColor`
/// (ditto), then `IconTheme.merge`s `iconColor ?? resolvedForegroundColor`
/// around the child (`button_style_button.dart`'s `_ButtonStyleState.build`).
/// Neither slot exists yet, so this type wraps `icon` in an [`IconTheme`]
/// *before* handing it to `ButtonStyleButtonCore` — the same technique
/// [`crate::app_bar::AppBar`] already uses to color its own icon/title
/// content.
///
/// **Not an approximation of the resolved color — a real coalesce.** A
/// naive port would hardcode `default_style`'s own foreground table here,
/// silently dropping a caller's `.style(ButtonStyle { foreground_color: ...
/// })` override (it would still reach `ButtonStyleButtonCore`'s
/// `DefaultTextStyle`, but an `Icon` child reads `IconTheme`, not
/// `DefaultTextStyle` — so the override would visibly do nothing to the
/// icon). Instead, `build` resolves `self.style`'s `foreground_color`
/// against `default_style`'s own, through the identical widget-then-default
/// coalesce `crate::button_style_button::resolve_property` performs inside
/// `ButtonStyleButtonCore` — both tiers are already in hand at `build` time,
/// so no extra plumbing is needed to get the SAME answer
/// `ButtonStyleButtonCore` gives its `DefaultTextStyle` to read at paint, just also fed
/// into the icon's `IconTheme`.
///
/// The coalesce is resolved against a states set built from `disabled` and
/// `selected` only (never a live, hover/press/focus-tracking one): standard
/// `IconButton`'s `foreground_color` — whether the caller's override or the
/// default table — depends only on `disabled`/`selected`, both of which come
/// from the view, so that static snapshot is sufficient here.
/// A caller whose override varies `foreground_color` by `Pressed`/`Hovered`/
/// `Focused` would see that live variation reach `ButtonStyleButtonCore`'s
/// `DefaultTextStyle` (for a `Text` child) but NOT this icon's `IconTheme`,
/// which only re-resolves on `IconButton`'s own rebuilds — a named
/// divergence, not silently dropped. `icon_size` is always the M3 default
/// (`24.0`); no per-call override exists yet (`IconButton::icon_size` is a
/// natural, additive follow-up).
///
/// **This divergence extends verbatim to the theme tier
/// (`icon_button_theme`).** `theme_style`'s `foreground_color` is folded
/// into the SAME `resolve_property` call as `self.style`'s, against the
/// SAME static `disabled`-only snapshot — so a
/// `Theme.icon_button_theme.style.foreground_color` that varies by
/// `Pressed`/`Hovered`/`Focused` behaves identically to a state-varying
/// widget-level override: the live variation reaches
/// `ButtonStyleButtonCore`'s own `DefaultTextStyle`/`InkWell` (which DO hold
/// a live, hover/press/focus-tracking `WidgetStatesController` — see
/// `crate::button_style_button`'s docs) but this icon's `IconTheme` only
/// ever sees the `disabled`/`selected` snapshot, never a live
/// `Pressed`/`Hovered`/`Focused` re-resolution. Fixing this for real means
/// sharing `ButtonStyleButtonCoreState`'s own `WidgetStatesController` with
/// this icon color resolution — that controller is private to
/// `button_style_button.rs` and created inside `ButtonStyleButtonCore`'s
/// `create_state`, one layer below where `IconButton::build` runs, so there
/// is no live states seam to read from at this call site today. A named
/// divergence, not silently dropped, same as the widget-tier case above.
///
/// # Toggle
///
/// [`IconButton::selected`] makes the button a toggle: `Selected` joins the
/// states every property resolves against, and the node reports
/// [`Toggled`](flui_sdk::semantics::Toggled). [`IconButton::selected_icon`]
/// names the icon shown while selected; the swap runs through the ambient
/// [`SymbolEffect::replace`], so two glyph `Icon`s cross-fade and only the
/// new label is heard. Two icons of different view types swap at once, and
/// an effect the caller put on the icon itself wins over the ambient one.
///
/// # Deferred, and named
///
/// - **`filled`/`filled_tonal`/`outlined` variants** — each is a distinct
///   `_TokenDefaultsM3` table (`_FilledIconButtonDefaultsM3` and friends),
///   with its own selected and unselected toggle colors; only the standard
///   (transparent) variant ships, so its table is the only one with a
///   `selected` branch.
/// - **`icon_size` override**, `visual_density`, `alignment`, `splash_radius`,
///   `mouse_cursor`, `focus_node`/`autofocus`, `tooltip`, `on_hover`/
///   `on_long_press`, `states_controller` (external) — no override surface
///   yet, matching every other button in this crate.
#[derive(Clone, StatelessView)]
pub struct IconButton {
    press: Option<Press>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    selected: Option<bool>,
    icon: BoxedView,
    selected_icon: Option<BoxedView>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for IconButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IconButton")
            .field("press", &self.press)
            .field("selected", &self.selected)
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl IconButton {
    /// An `IconButton` around `icon` with no press handler (disabled) and no
    /// style override.
    #[must_use]
    #[track_caller]
    pub fn new(icon: impl IntoView) -> Self {
        Self {
            press: None,
            style: None,
            identifier: None,
            selected: None,
            icon: BoxedView::new(icon.into_view()),
            selected_icon: None,
            site: CreationSite::here(),
        }
    }

    /// Sets the press handler. A button with neither a handler nor an intent it
    /// [`performs`](Self::performs) is disabled.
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

    /// Sets what the button does when it is pressed: the press of a button this one stands in for.
    #[must_use]
    pub(crate) fn press(mut self, press: Press) -> Self {
        self.press = Some(press);
        self
    }

    /// Overrides the default style, per property — see
    /// `crate::button_style_button`'s resolve-then-coalesce docs.
    #[must_use]
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = Some(Rc::new(style));
        self
    }

    /// Names the button's node for tests and automation (ADR-0240): exported as
    /// UI Automation's `AutomationId`, never announced.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<Arc<str>>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    /// Makes this a toggle button, selected or not: a selected one takes the
    /// `primary` color, and the node reports `Toggled`. A button never given
    /// this is not a toggle and reports no `Toggled`. The press handler flips
    /// the value; the button keeps none of its own.
    ///
    /// ```rust
    /// use flui_material::IconButton;
    /// use flui_sdk::widgets::{Icon, IconData};
    ///
    /// let favorite = true;
    /// let _button = IconButton::new(Icon::new(IconData::new(0xE87E)))
    ///     .selected_icon(Icon::new(IconData::new(0xE87D)))
    ///     .selected(favorite)
    ///     .on_pressed(|_ctx| {});
    /// ```
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// The icon shown while [`selected`](Self::selected); the swap cross-fades
    /// through [`SymbolEffect::replace`] — see [`IconButton`]'s docs.
    #[must_use]
    pub fn selected_icon(mut self, icon: impl IntoView) -> Self {
        self.selected_icon = Some(BoxedView::new(icon.into_view()));
        self
    }

    fn is_selected(&self) -> bool {
        self.selected == Some(true)
    }
}

impl StatelessView for IconButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::styled)
    }
}

impl IconButton {
    /// The button in its resolved style, enabled where it has a press to run.
    fn styled(&self, press: Option<BoundPress>, ctx: &dyn BuildContext) -> BoxedView {
        let theme = Theme::of(ctx);
        // Middle cascade tier — see `crate::elevated_button`'s identical
        // "simplified from `ElevatedButtonTheme.of`" note.
        let theme_style = theme
            .icon_button_theme
            .as_ref()
            .and_then(|t| t.style.clone());

        // A static enabled-or-disabled snapshot — see [`IconButton`]'s
        // "Icon color and size" section for why that's sufficient for
        // `foreground_color` specifically, and where it stops being exact.
        let mut states = WidgetStates::NONE;
        if press.is_none() {
            states = states.with_state(WidgetState::Disabled);
        }
        if self.is_selected() {
            states = states.with_state(WidgetState::Selected);
        }

        // The SAME widget-then-theme-then-default coalesce
        // `ButtonStyleButtonCore` performs internally (`resolve_property`)
        // — computed here too so a caller's `.style(ButtonStyle {
        // foreground_color: .. })` override, OR a theme-configured
        // `icon_button_theme`, reaches the icon's `IconTheme`, not just
        // `DefaultTextStyle`. The default tier is the table's own
        // `foreground_color`, read without building the table.
        let icon_color = resolve_property(
            &states,
            self.style
                .as_ref()
                .and_then(|style| style.foreground_color.as_ref()),
            theme_style
                .as_ref()
                .and_then(|style| style.foreground_color.as_ref()),
            None,
        )
        .unwrap_or_else(|| default_foreground(&theme.color_scheme, &states));

        let mut icon_theme = IconThemeData::default()
            .color(icon_color)
            .size(ICON_BUTTON_ICON_SIZE);
        let icon = match &self.selected_icon {
            Some(selected_icon) => {
                icon_theme = icon_theme.symbol_effect(SymbolEffect::replace());
                if self.is_selected() {
                    selected_icon.clone()
                } else {
                    self.icon.clone()
                }
            }
            None => self.icon.clone(),
        };
        let themed_icon = IconTheme::new(icon_theme, icon);

        let mut core = ButtonStyleButtonCore::new(
            DefaultStyle::new(Rc::clone(&theme), default_style),
            themed_icon.boxed(),
        )
        .style(self.style.clone())
        .selected(self.selected);
        if let Some(theme_style) = theme_style {
            core = core.theme_style(Rc::new(theme_style));
        }
        core.press(press)
            .identifier(self.identifier.clone())
            .boxed()
    }
}

/// The default table's `foreground_color` for `states`: the one source both
/// the table and the icon colour [`IconButton::build`] resolves read, so the
/// build need not compute the whole table to colour its icon.
fn default_foreground(colors: &ColorScheme, states: &WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        colors.on_surface.with_opacity(0.38)
    } else if states.contains_state(WidgetState::Selected) {
        colors.primary
    } else {
        colors.on_surface_variant
    }
}

/// Field-by-field port of `_IconButtonDefaultsM3`, standard variant
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/icon_button.dart:1055`), narrowed to the slots — see
/// [`IconButton`]'s docs.
fn default_style(theme: &ThemeData) -> ButtonStyle {
    let colors = theme.color_scheme;

    ButtonStyle {
        background_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
        foreground_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(default_foreground(&colors, states))
        })),
        overlay_color: Some(WidgetStateProperty::resolve_with(move |states| {
            let base = if states.contains_state(WidgetState::Selected) {
                colors.primary
            } else {
                colors.on_surface_variant
            };
            pressed_hovered_overlay(states, base)
        })),
        elevation: Some(WidgetStateProperty::all(Some(0.0))),
        padding: Some(WidgetStateProperty::all(Some(EdgeInsets::all(8.0)))),
        minimum_size: Some(WidgetStateProperty::all(Some(Size::new(40.0, 40.0)))),
        fixed_size: None,
        alignment: Some(Alignment::CENTER.into()),
        maximum_size: Some(WidgetStateProperty::all(Some(Size::INFINITY))),
        side: None,
        shape: Some(WidgetStateProperty::all(Some(MaterialShape::Stadium))),
        ..ButtonStyle::default()
    }
}
