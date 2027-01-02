//! [`IconButton`] — a small M3 button wrapping a single icon child, riding
//! the same `ButtonStyleButtonCore` machinery the text-label button family
//! uses.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::Alignment;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    BoundPress, IconThemeData, Intent, Press, SymbolEffect, WidgetState, WidgetStateProperty,
    WidgetStates,
};
use flui_sdk::{
    geometry::{EdgeInsets, Size},
    painting::{styling::Color, typography::TextStyle},
};

use crate::ThemeData;
use crate::button_style::ButtonStyle;
use crate::button_style_button::{ButtonStyleButtonCore, DefaultStyle};
use crate::elevated_button::pressed_hovered_overlay;
use crate::shape::MaterialShape;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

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
/// - `shadow_color`: transparent. A style that raises the button names one.
/// - `padding` — `EdgeInsets::all(8.0)`.
/// - `minimum_size` — `Size(40.0, 40.0)`.
/// - `maximum_size` — `Size::INFINITY`.
/// - `shape` — [`MaterialShape::Stadium`] (a circle at the 40×40 minimum
///   size, since `Stadium`'s radius is `shortest_side / 2.0`).
/// - `fixed_size`/`side` — unset, matching Flutter's own "// No default
///   fixedSize" comment and null `side` getter.
///
/// # Icon color and size
///
/// Flutter folds `iconSize` and `iconColor` into `ButtonStyle` and merges them
/// into the `IconTheme` around the child. [`ButtonStyle`] has neither slot: the
/// core gives every icon in a button the resolved `foreground_color`, read at
/// paint, so a foreground that varies by `Hovered`, `Pressed` or `Selected`
/// repaints the icon whichever tier names it (ADR-0423 §4). This type adds the
/// size, always the M3 default (`24.0`); an `IconButton::icon_size` is a
/// natural, additive follow-up.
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
///   `mouse_cursor`, `focus_node`/`autofocus`, `on_hover`/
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
    tooltip: Option<Rc<str>>,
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
            tooltip: None,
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

    /// Words that show beside the button while the user is on it, as a [`Tooltip`] does. They name
    /// the button where its icon has no label.
    ///
    /// ```rust
    /// use flui_material::IconButton;
    /// use flui_sdk::widgets::{Icon, IconData};
    ///
    /// let _delete = IconButton::new(Icon::new(IconData::new(0xE872)))
    ///     .tooltip("Delete")
    ///     .on_pressed(|_ctx| {});
    /// ```
    #[must_use]
    pub fn tooltip(mut self, message: impl Into<Rc<str>>) -> Self {
        self.tooltip = Some(message.into());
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
        // Middle cascade tier — see `crate::elevated_button`'s identical
        // "simplified from `ElevatedButtonTheme.of`" note.
        let (palette, theme_style) = Theme::of_fields(ctx, |fields| {
            let colors = fields.get(ThemeData::FIELD_COLOR_SCHEME);
            (
                [
                    colors.on_surface,
                    colors.primary,
                    colors.on_surface_variant,
                    Color::TRANSPARENT,
                ],
                fields
                    .get(ThemeData::FIELD_ICON_BUTTON_THEME)
                    .as_ref()
                    .and_then(|t| t.style.clone()),
            )
        });

        // The core gives the icon the button's foreground, read at paint; these
        // fields are the icon's own.
        let mut icons = IconThemeData::default().size(ICON_BUTTON_ICON_SIZE);
        let icon = match &self.selected_icon {
            Some(selected_icon) => {
                icons = icons.symbol_effect(SymbolEffect::replace());
                if self.is_selected() {
                    selected_icon.clone()
                } else {
                    self.icon.clone()
                }
            }
            None => self.icon.clone(),
        };
        let mut core =
            ButtonStyleButtonCore::new(DefaultStyle::new(palette, None, default_style), icon)
                .style(self.style.clone())
                .selected(self.selected)
                .icons(icons);
        if let Some(theme_style) = theme_style {
            core = core.theme_style(Rc::new(theme_style));
        }
        let button = core
            .press(press)
            .identifier(self.identifier.clone())
            .boxed();
        match &self.tooltip {
            Some(message) => Tooltip::new(Rc::clone(message), button).boxed(),
            None => button,
        }
    }
}

/// The default table's `foreground_color` for `states`, which both
/// the table and its tests read.
fn default_foreground(
    on_surface: Color,
    primary: Color,
    on_surface_variant: Color,
    states: &WidgetStates,
) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        on_surface.with_opacity(0.38)
    } else if states.contains_state(WidgetState::Selected) {
        primary
    } else {
        on_surface_variant
    }
}

/// Field-by-field port of `_IconButtonDefaultsM3`, standard variant
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/icon_button.dart:1055`), narrowed to the slots — see
/// [`IconButton`]'s docs.
fn default_style(
    [on_surface, primary, on_surface_variant, _]: [Color; 4],
    _label_large: Option<TextStyle>,
) -> ButtonStyle {
    ButtonStyle {
        background_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
        foreground_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(default_foreground(
                on_surface,
                primary,
                on_surface_variant,
                states,
            ))
        })),
        overlay_color: Some(WidgetStateProperty::resolve_with(move |states| {
            let base = if states.contains_state(WidgetState::Selected) {
                primary
            } else {
                on_surface_variant
            };
            pressed_hovered_overlay(states, base)
        })),
        elevation: Some(WidgetStateProperty::all(Some(0.0))),
        shadow_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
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
