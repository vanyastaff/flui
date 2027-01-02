//! [`FilledButton`] — a filled M3 button that does not elevate on press, plus
//! its `tonal` variant.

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
use crate::elevated_button::pressed_hovered_overlay;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// Which of the two `_TokenDefaultsM3` tables a [`FilledButton`] resolves
/// against — see `default_style`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FilledButtonVariant {
    /// `_FilledButtonDefaultsM3`: `primary`/`onPrimary` fill.
    Filled,
    /// `_FilledTonalButtonDefaultsM3`: `secondaryContainer`/
    /// `onSecondaryContainer` fill.
    Tonal,
}

impl FilledButtonVariant {
    const fn palette(self, colors: &ColorScheme) -> [Color; 4] {
        let (background, foreground) = match self {
            Self::Filled => (colors.primary, colors.on_primary),
            Self::Tonal => (colors.secondary_container, colors.on_secondary_container),
        };
        [colors.on_surface, background, foreground, colors.shadow]
    }
}

/// A filled Material 3 button that does not elevate on press. Use for
/// important, final actions — see
/// <https://m3.material.io/components/buttons/overview>. Construct the
/// secondary "filled tonal" variant with [`FilledButton::tonal`].
///
/// ```rust
/// use flui_material::FilledButton;
/// use flui_sdk::widgets::Text;
///
/// let _filled = FilledButton::new(Text::new("Confirm")).on_pressed(|_ctx| {});
/// let _tonal = FilledButton::tonal(Text::new("Confirm")).on_pressed(|_ctx| {});
/// ```
///
/// # Defaults and scope
///
/// `default_style` holds the M3 filled and filled-tonal defaults, narrowed to
/// the slots [`ButtonStyle`] carries — see [`ButtonStyle`]'s docs. Populated:
/// `text_style`, `background_color`, `foreground_color`, `overlay_color`,
/// `elevation`, `shadow_color`, `padding`, `minimum_size`, `maximum_size`, `shape`. Neither
/// variant sets a default `side` or `fixed_size`, so neither field is
/// populated here.
#[derive(Clone, StatelessView)]
pub struct FilledButton {
    press: Option<Press>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    variant: FilledButtonVariant,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for FilledButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilledButton")
            .field("press", &self.press)
            .field("style", &self.style)
            .field("variant", &self.variant)
            .finish_non_exhaustive()
    }
}

impl FilledButton {
    /// A filled `FilledButton` around `child` with no press handler
    /// (disabled) and no style override.
    #[track_caller]
    pub fn new(child: impl IntoView) -> Self {
        Self {
            press: None,
            style: None,
            identifier: None,
            variant: FilledButtonVariant::Filled,
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The "filled tonal" variant: `secondaryContainer`/`onSecondaryContainer`
    /// in place of `primary`/`onPrimary`.
    #[track_caller]
    pub fn tonal(child: impl IntoView) -> Self {
        Self {
            variant: FilledButtonVariant::Tonal,
            ..Self::new(child)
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
    /// falling through to the default).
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

impl StatelessView for FilledButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::styled)
    }
}

impl FilledButton {
    /// The button in its resolved style, enabled where it has a press to run.
    fn styled(&self, press: Option<BoundPress>, ctx: &dyn BuildContext) -> BoxedView {
        let variant = self.variant;
        let (palette, label_large, theme_style) = Theme::of_fields(ctx, |fields| {
            (
                variant.palette(fields.get(ThemeData::FIELD_COLOR_SCHEME)),
                fields.get(ThemeData::FIELD_TEXT_THEME).label_large.clone(),
                fields
                    .get(ThemeData::FIELD_FILLED_BUTTON_THEME)
                    .as_ref()
                    .and_then(|t| t.style.clone()),
            )
        });
        let mut core = ButtonStyleButtonCore::new(
            DefaultStyle::new(palette, label_large, default_style),
            self.child.clone(),
        )
        .style(self.style.clone());
        // Middle cascade tier — see `crate::elevated_button`'s identical
        // "simplified from `ElevatedButtonTheme.of`" note; the `tonal`
        // variant shares the same `filled_button_theme` slot as the plain
        // variant, matching Flutter (one `FilledButtonThemeData` for
        // both `FilledButton` constructors).
        if let Some(theme_style) = theme_style {
            core = core.theme_style(Rc::new(theme_style));
        }
        core.press(press)
            .identifier(self.identifier.clone())
            .boxed()
    }
}

/// Verbatim, field-by-field port of `_FilledButtonDefaultsM3`
/// (`variant: Filled`) / `_FilledTonalButtonDefaultsM3` (`variant: Tonal`)
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/filled_button.dart:532` and `:673`), narrowed to the slots —
/// see [`FilledButton`]'s docs.
fn default_style(
    [on_surface, background, foreground, shadow]: [Color; 4],
    label_large: Option<TextStyle>,
) -> ButtonStyle {
    ButtonStyle {
        text_style: Some(WidgetStateProperty::all(label_large)),
        background_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                on_surface.with_opacity(0.12)
            } else {
                background
            })
        })),
        foreground_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                on_surface.with_opacity(0.38)
            } else {
                foreground
            })
        })),
        overlay_color: Some(WidgetStateProperty::resolve_with(move |states| {
            pressed_hovered_overlay(states, foreground)
        })),
        // Flutter's order matters: `disabled` and `pressed` are checked BEFORE
        // `hovered`, so a state set containing both `Pressed` and `Hovered`
        // (an ordinary mouse press on an already-hovered button) resolves
        // the pressed value (0.0), never the hover value (1.0). Early
        // returns (not an `if`/`else if` chain — clippy rightly flags
        // adjacent identical `0.0` bodies there) still preserve
        // Flutter's exact branch order: `disabled` → `pressed` → `hovered` →
        // `focused` → the unconditional fallback (`_FilledButtonDefaultsM3.elevation`'s chain,
        // `flutter/flutter@3.50.1 packages/flutter/lib/src/material/filled_button.dart:589`; same
        // table shape as `_FilledTonalButtonDefaultsM3.elevation`). A
        // collapsed `!disabled && hovered` condition already dropped this
        // exact check once.
        elevation: Some(WidgetStateProperty::resolve_with(move |states| {
            if states.contains_state(WidgetState::Disabled) {
                return Some(0.0);
            }
            if states.contains_state(WidgetState::Pressed) {
                return Some(0.0);
            }
            if states.contains_state(WidgetState::Hovered) {
                return Some(1.0);
            }
            // Focused, and Flutter's unconditional fallback, both
            // resolve to 0.0.
            Some(0.0)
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

/// `24px` horizontal, `0px` vertical — same 1x-tier padding as
/// [`crate::elevated_button`] (both Flutter tables call the identical
/// `_scaledPadding` shape with `padding1x = 24.0`). See [`ElevatedButton`](crate::ElevatedButton)'s docs
/// for the `MediaQuery` text-scaler deferral this narrows to the 1x tier.
fn scaled_padding_1x() -> EdgeInsets {
    EdgeInsets::symmetric(0.0, 24.0)
}

#[cfg(test)]
mod tests {
    use flui_sdk::widgets::{WidgetState, WidgetStates};

    use super::*;

    fn resolve<T: Clone + Default>(
        property: Option<&WidgetStateProperty<Option<T>>>,
        states: &WidgetStates,
    ) -> Option<T> {
        property.and_then(|p| p.resolve(states))
    }

    /// A disabled-but-hovered state must not resolve the hover elevation —
    /// `disabled` is checked first in Flutter's own conditional chain.
    #[test]
    fn filled_elevation_disabled_wins_over_hovered() {
        let theme = ThemeData::light();
        let style = default_style(
            FilledButtonVariant::Filled.palette(&theme.color_scheme),
            theme.text_theme.label_large,
        );
        let disabled_and_hovered =
            WidgetStates::from(WidgetState::Disabled).with_state(WidgetState::Hovered);
        assert_eq!(
            resolve(style.elevation.as_ref(), &disabled_and_hovered),
            Some(0.0)
        );
    }
}
