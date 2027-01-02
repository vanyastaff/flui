//! [`TextButton`] — an M3 button with no outline or fill, the lowest-emphasis
//! member of the button family.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::Alignment;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{BoundPress, Intent, Press, WidgetState, WidgetStateProperty};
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

/// A Material 3 button with no outline or fill. Use for the
/// lowest-emphasis actions, e.g. a dialog's dismissive action — see
/// <https://m3.material.io/components/buttons/overview>.
///
/// ```rust
/// use flui_material::TextButton;
/// use flui_sdk::widgets::Text;
///
/// let _button = TextButton::new(Text::new("Learn more")).on_pressed(|_ctx| {});
/// ```
///
/// # Defaults and scope
///
/// `default_style` holds the M3 text-button defaults, narrowed to the
/// slots [`ButtonStyle`] carries — see [`ButtonStyle`]'s docs. Populated:
/// `text_style`, `background_color` (constant transparent), `foreground_color`,
/// `overlay_color`, `elevation` (constant `0.0`), `shadow_color` (transparent), `padding`, `minimum_size`,
/// `maximum_size`, `shape`. The M3 defaults set no `side` or `fixed_size`, so
/// neither field is populated here.
///
/// `padding` is the one slot that differs in *shape*, not just color, from
/// its siblings: the M3 text button uses `12px`
/// horizontal / `8px` vertical at the M3 1x tier, versus `24px`/`0px` for
/// `ElevatedButton`/`FilledButton`/`OutlinedButton` — text buttons ship
/// tighter by design (no fill or outline to visually separate from
/// surrounding content).
#[derive(Clone, StatelessView)]
pub struct TextButton {
    press: Option<Press>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for TextButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextButton")
            .field("press", &self.press)
            .field("style", &self.style)
            .finish_non_exhaustive()
    }
}

impl TextButton {
    /// A `TextButton` around `child` with no press handler (disabled) and no
    /// style override.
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

impl StatelessView for TextButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        Press::host(self.press.as_ref(), self, ctx, Self::styled)
    }
}

impl TextButton {
    /// The button in its resolved style, enabled where it has a press to run.
    fn styled(&self, press: Option<BoundPress>, ctx: &dyn BuildContext) -> BoxedView {
        let (palette, label_large, theme_style) = Theme::of_fields(ctx, |fields| {
            let colors = fields.get(ThemeData::FIELD_COLOR_SCHEME);
            (
                [
                    colors.on_surface,
                    colors.primary,
                    Color::TRANSPARENT,
                    Color::TRANSPARENT,
                ],
                fields.get(ThemeData::FIELD_TEXT_THEME).label_large.clone(),
                fields
                    .get(ThemeData::FIELD_TEXT_BUTTON_THEME)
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

/// Verbatim, field-by-field port of `_TextButtonDefaultsM3`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_button.dart:494`), narrowed to the slots — see
/// [`TextButton`]'s docs.
fn default_style(
    [on_surface, primary, _, _]: [Color; 4],
    label_large: Option<TextStyle>,
) -> ButtonStyle {
    ButtonStyle {
        text_style: Some(WidgetStateProperty::all(label_large)),
        background_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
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
        side: None,
        shape: Some(WidgetStateProperty::all(Some(MaterialShape::Stadium))),
    }
}

/// `12px` horizontal, `8px` vertical — the M3 1x tier of `TextButton`'s own
/// `_scaledPadding` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_button.dart:437`), tighter than
/// the `24px`/`0px` its filled/outlined siblings use. See
/// `crate::elevated_button`'s docs for the shared `MediaQuery` text-scaler
/// deferral this narrows to the 1x tier.
fn scaled_padding_1x() -> EdgeInsets {
    EdgeInsets::symmetric(8.0, 12.0)
}
