//! [`OutlinedButton`] — an M3 button with an outlined border and no fill.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::{EdgeInsets, Size};
use flui_sdk::painting::Alignment;
use flui_sdk::painting::styling::{BorderSide, BorderStyle, Color};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{BoundPress, Intent, Press, WidgetState, WidgetStateProperty};

use crate::ThemeData;
use crate::button_style::ButtonStyle;
use crate::button_style_button::{ButtonStyleButtonCore, DefaultStyle};
use crate::elevated_button::pressed_hovered_overlay;
use crate::shape::MaterialShape;
use crate::theme::Theme;

/// An outlined Material 3 button: no fill, a `primary`/`outline` stroke.
/// Use for medium-emphasis actions — see
/// <https://m3.material.io/components/buttons/overview>.
///
/// ```rust
/// use flui_material::OutlinedButton;
/// use flui_sdk::widgets::Text;
///
/// let _button = OutlinedButton::new(Text::new("Cancel")).on_pressed(|_ctx| {});
/// ```
///
/// # Defaults and scope
///
/// `default_style` holds the M3 outlined-button defaults, narrowed to the
/// slots [`ButtonStyle`] carries — see [`ButtonStyle`]'s docs. Populated:
/// `text_style`, `background_color` (constant transparent), `foreground_color`,
/// `overlay_color`, `elevation` (constant `0.0`), `shadow_color` (transparent), `padding`, `minimum_size`,
/// `maximum_size`, `side`, `shape`. The M3 defaults set no `fixed_size`, so
/// that field is left unset here.
///
/// `side` is this button's whole reason to exist: `onSurface` at 12 % while
/// disabled, `primary` while the keyboard's focus is on it, else `outline`,
/// one logical pixel wide.
#[derive(Clone, StatelessView)]
pub struct OutlinedButton {
    press: Option<Press>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for OutlinedButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutlinedButton")
            .field("press", &self.press)
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl OutlinedButton {
    /// An `OutlinedButton` around `child` with no press handler (disabled)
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

impl StatelessView for OutlinedButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::styled)
    }
}

impl OutlinedButton {
    /// The button in its resolved style, enabled where it has a press to run.
    fn styled(&self, press: Option<BoundPress>, ctx: &dyn BuildContext) -> BoxedView {
        let (palette, label_large, theme_style) = Theme::of_fields(ctx, |fields| {
            let colors = fields.get(ThemeData::FIELD_COLOR_SCHEME);
            (
                [
                    colors.on_surface,
                    colors.primary,
                    colors.outline,
                    Color::TRANSPARENT,
                ],
                fields.get(ThemeData::FIELD_TEXT_THEME).label_large.clone(),
                fields
                    .get(ThemeData::FIELD_OUTLINED_BUTTON_THEME)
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
        // "simplified from `ElevatedButtonTheme.of`" note.
        if let Some(theme_style) = theme_style {
            core = core.theme_style(Rc::new(theme_style));
        }
        core.press(press)
            .identifier(self.identifier.clone())
            .boxed()
    }
}

/// Verbatim, field-by-field port of `_OutlinedButtonDefaultsM3`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/outlined_button.dart:461`), narrowed to the slots —
/// see [`OutlinedButton`]'s docs.
fn default_style(
    [on_surface, primary, outline, _]: [Color; 4],
    label_large: Option<TextStyle>,
) -> ButtonStyle {
    ButtonStyle {
        text_style: Some(WidgetStateProperty::all(label_large)),
        background_color: Some(WidgetStateProperty::all(Some(
            flui_sdk::painting::styling::Color::TRANSPARENT,
        ))),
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
        elevation: Some(WidgetStateProperty::all(Some(0.0))),
        shadow_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
        padding: Some(WidgetStateProperty::all(Some(scaled_padding_1x()))),
        minimum_size: Some(WidgetStateProperty::all(Some(Size::new(64.0, 40.0)))),
        fixed_size: None,
        alignment: Some(Alignment::CENTER.into()),
        maximum_size: Some(WidgetStateProperty::all(Some(Size::INFINITY))),
        side: Some(WidgetStateProperty::resolve_with(move |states| {
            let color = if states.contains_state(WidgetState::Disabled) {
                on_surface.with_opacity(0.12)
            } else if states.contains_state(WidgetState::FocusVisible) {
                primary
            } else {
                outline
            };
            Some(BorderSide::new(color, 1.0, BorderStyle::Solid))
        })),
        shape: Some(WidgetStateProperty::all(Some(MaterialShape::Stadium))),
    }
}

/// `24px` horizontal, `0px` vertical — same 1x-tier padding as
/// [`crate::elevated_button`]. See [`ElevatedButton`](crate::ElevatedButton)'s docs for the `MediaQuery`
/// text-scaler deferral this narrows to the 1x tier.
fn scaled_padding_1x() -> EdgeInsets {
    EdgeInsets::symmetric(0.0, 24.0)
}
