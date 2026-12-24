//! [`TextButton`] — an M3 button with no outline or fill, the lowest-emphasis
//! member of the button family.

use std::rc::Rc;
use std::sync::Arc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::Alignment;
use flui_sdk::view::handler::{EventCallback, event_callback};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{WidgetState, WidgetStateProperty};
use flui_sdk::{
    geometry::{EdgeInsets, Size},
    painting::styling::Color,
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
/// `overlay_color`, `elevation` (constant `0.0`), `padding`, `minimum_size`,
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
    on_pressed: Option<EventCallback>,
    style: Option<Rc<ButtonStyle>>,
    identifier: Option<Arc<str>>,
    child: BoxedView,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for TextButton {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextButton")
            .field("enabled", &self.on_pressed.is_some())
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
            on_pressed: None,
            style: None,
            identifier: None,
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Sets the press handler. Presence of a handler is what makes this
    /// button enabled.
    #[must_use]
    #[track_caller]
    pub fn on_pressed<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.on_pressed = Some(event_callback(callback));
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
        let theme = Theme::of(ctx);
        let mut core = ButtonStyleButtonCore::new(
            DefaultStyle::new(Rc::clone(&theme), default_style),
            self.child.clone(),
        )
        .style(self.style.clone());
        // Middle cascade tier — see `crate::elevated_button`'s identical
        // "simplified from `ElevatedButtonTheme.of`" note.
        if let Some(theme_style) = theme
            .text_button_theme
            .as_ref()
            .and_then(|t| t.style.clone())
        {
            core = core.theme_style(Rc::new(theme_style));
        }
        if let Some(on_pressed) = self.on_pressed.clone() {
            core = core.on_pressed(on_pressed);
        }
        core.identifier(self.identifier.clone())
    }
}

/// Verbatim, field-by-field port of `_TextButtonDefaultsM3`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_button.dart:494`), narrowed to the slots — see
/// [`TextButton`]'s docs.
fn default_style(theme: &ThemeData) -> ButtonStyle {
    let colors = theme.color_scheme;

    ButtonStyle {
        text_style: Some(WidgetStateProperty::all(
            theme.text_theme.label_large.clone(),
        )),
        background_color: Some(WidgetStateProperty::all(Some(Color::TRANSPARENT))),
        foreground_color: Some(WidgetStateProperty::resolve_with(move |states| {
            Some(if states.contains_state(WidgetState::Disabled) {
                colors.on_surface.with_opacity(0.38)
            } else {
                colors.primary
            })
        })),
        overlay_color: Some(WidgetStateProperty::resolve_with(move |states| {
            pressed_hovered_overlay(states, colors.primary)
        })),
        elevation: Some(WidgetStateProperty::all(Some(0.0))),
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
