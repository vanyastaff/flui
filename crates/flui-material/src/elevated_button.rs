//! [`ElevatedButton`] — a filled M3 button whose `Material` elevates when
//! pressed.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::{EdgeInsets, Size};
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{BoundPress, Intent, Press, WidgetState, WidgetStateProperty};

use crate::ThemeData;
use crate::button_style::ButtonStyle;
use crate::button_style_button::{ButtonStyleButtonCore, DefaultStyle};
use crate::color_scheme::ColorScheme;
use crate::ripple::StateLayerAlpha;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// A filled Material 3 button whose `Material` elevates on press. Use for
/// important actions in flat, low-emphasis layouts — see
/// <https://m3.material.io/components/buttons/overview>.
///
/// ```rust
/// use flui_material::ElevatedButton;
/// use flui_sdk::widgets::Text;
///
/// let _button = ElevatedButton::new(Text::new("Save")).on_pressed(|_ctx| {});
/// ```
///
/// # Defaults and scope
///
/// `default_style` holds the M3 elevated-button defaults, narrowed to the
/// slots [`ButtonStyle`] carries — see [`ButtonStyle`]'s docs for the full
/// omitted-slot list. Populated fields: `text_style`, `background_color`, `foreground_color`,
/// `overlay_color`, `elevation`, `shadow_color`, `padding`, `minimum_size`, `maximum_size`,
/// `shape`. Deferred alongside every other button:
/// `icon_color`/`icon_size`, `mouse_cursor`,
/// `visual_density`/`tap_target_size`, `animation_duration`/`enable_feedback`/
/// `splash_factory`. The M3 elevated button sets no default `side` or
/// `fixed_size` either, so neither field is populated here.
#[derive(Clone, StatelessView)]
pub struct ElevatedButton {
    press: Option<Press>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for ElevatedButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ElevatedButton")
            .field("press", &self.press)
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl ElevatedButton {
    /// An `ElevatedButton` around `child` with no press handler (disabled)
    /// and no style override.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            press: None,
            style: None,
            identifier: None,
            child: BoxedView::new(child.into_view()),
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

    /// Overrides the default style, per property (unset properties keep
    /// falling through to the default) — see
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
}

impl StatelessView for ElevatedButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::styled)
    }
}

impl ElevatedButton {
    /// The button in its resolved style, enabled where it has a press to run.
    fn styled(&self, press: Option<BoundPress>, ctx: &dyn BuildContext) -> BoxedView {
        let (palette, label_large, theme_style) = Theme::of_fields(ctx, |fields| {
            (
                palette(fields.get(ThemeData::FIELD_COLOR_SCHEME)),
                fields.get(ThemeData::FIELD_TEXT_THEME).label_large.clone(),
                fields
                    .get(ThemeData::FIELD_ELEVATED_BUTTON_THEME)
                    .as_ref()
                    .and_then(|t| t.style.clone()),
            )
        });
        let mut core = ButtonStyleButtonCore::new(
            DefaultStyle::new(palette, label_large, default_style),
            self.child.clone(),
        )
        .style(self.style.clone());
        // Middle cascade tier: FLUI has no per-button `InheritedTheme`
        // wrapper yet, so this reads the button style off the ambient
        // `ThemeData`'s `elevated_button_theme` slot instead (see
        // `crate::button_style_button`'s module docs for this reduction,
        // shared by every button in this crate).
        if let Some(theme_style) = theme_style {
            core = core.theme_style(Rc::new(theme_style));
        }
        core.press(press)
            .identifier(self.identifier.clone())
            .boxed()
    }
}

pub(crate) const fn palette(colors: &ColorScheme) -> [Color; 4] {
    [
        colors.on_surface,
        colors.surface_container_low,
        colors.primary,
        colors.shadow,
    ]
}

/// Verbatim, field-by-field port of `_ElevatedButtonDefaultsM3`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/elevated_button.dart:514`), narrowed to the slots —
/// see [`ElevatedButton`]'s docs.
pub(crate) fn default_style(
    [on_surface, surface_container_low, primary, shadow]: [Color; 4],
    label_large: Option<TextStyle>,
) -> ButtonStyle {
    ButtonStyle {
        text_style: Some(WidgetStateProperty::all(label_large)),
        background_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                on_surface.with_opacity(0.12)
            } else {
                surface_container_low
            })
        })),
        foreground_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                on_surface.with_opacity(0.38)
            } else {
                primary
            })
        })),
        overlay_color: Some(WidgetStateProperty::resolve_with(move |states| {
            pressed_hovered_overlay(states, primary)
        })),
        elevation: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                0.0
            } else if states.contains_state(WidgetState::Pressed) {
                1.0
            } else if states.contains_state(WidgetState::Hovered) {
                3.0
            } else {
                // Focused, and Flutter's unconditional fallback, both
                // resolve to 1.0.
                1.0
            })
        })),
        shadow_color: Some(WidgetStateProperty::all(Some(shadow))),
        padding: Some(WidgetStateProperty::all(Some(scaled_padding_1x()))),
        minimum_size: Some(WidgetStateProperty::all(Some(Size::new(64.0, 40.0)))),
        fixed_size: None,
        alignment: Some(Alignment::CENTER.into()),
        maximum_size: Some(WidgetStateProperty::all(Some(Size::INFINITY))),
        side: None,
        shape: Some(WidgetStateProperty::all(Some(MaterialShape::Stadium))),
    }
}

/// `24px` horizontal, `0px` vertical — the `effectiveTextScale <= 1` tier of
/// `ButtonStyleButton.scaledPadding` (Flutter: `_scaledPadding`,
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/elevated_button.dart:457`, `useMaterial3` branch). FLUI has
/// no `MediaQuery` text-scaler consumer yet (named deferral, shared with
/// every button below), so only the 1x tier is ported; the 2x/3x lerp
/// tiers arrive alongside that consumer.
pub(crate) fn scaled_padding_1x() -> EdgeInsets {
    EdgeInsets::symmetric(0.0, 24.0)
}

/// The pressed(10%)/hovered(8%) overlay ramp every button's
/// `_TokenDefaultsM3.overlayColor` shares, differing only in `base_color`.
/// Flutter's order matters: pressed is checked FIRST, so a state set containing
/// both `Pressed` and `Hovered` resolves the pressed opacity, not hover's.
/// No focused tier: a focused button shows the focus ring alone, which a
/// pressed overlay could not be mistaken for (ADR-0079).
/// `None` (no interactive state active) leaves the `InkWell` at rest.
pub(crate) fn pressed_hovered_overlay(
    states: &flui_sdk::widgets::WidgetStates,
    base_color: Color,
) -> Option<Color> {
    if states.contains_state(WidgetState::Pressed) {
        Some(base_color.with_opacity(StateLayerAlpha::M3.pressed))
    } else if states.contains_state(WidgetState::Hovered) {
        Some(base_color.with_opacity(StateLayerAlpha::M3.hovered))
    } else {
        None
    }
}
