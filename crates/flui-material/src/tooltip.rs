//! [`Tooltip`]: the plain tooltip of Material 3 over [`RawTooltip`].

use std::rc::Rc;
use std::time::Duration;

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::{BorderRadius, BorderRadiusExt, BoxDecoration};
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Container, RawTooltip, Text};

use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The container's shape, `md.comp.plain-tooltip.container.shape`.
const RADIUS: f64 = 4.0;
/// The most a tip takes across, after which its words wrap: Material 3's plain tooltip.
const MAX_WIDTH: f64 = 200.0;
/// The least it takes down: a line of `body_small` and the padding.
const MIN_HEIGHT: f64 = 24.0;

/// A short text that names or explains `child` while the user is on it: the pointer rests on it,
/// the keyboard brings the focus to it, or a finger holds it.
///
/// When it shows and goes, and what assistive technology is told, is [`RawTooltip`]'s. This one
/// draws the plain tooltip of Material 3: the theme's `inverse_surface` with `body_small` in
/// `on_inverse_surface`, 200 px across at most. Flutter's `Tooltip` keeps the greys of Material 2 and has no
/// width of its own (flutter/flutter@3.50.4 `packages/flutter/lib/src/material/tooltip.dart:484`).
///
/// ```rust
/// use flui_material::{Card, Tooltip};
///
/// let _card = Tooltip::new("Synced a minute ago", Card::new());
/// ```
///
/// An [`IconButton`](crate::IconButton) takes its own with
/// [`IconButton::tooltip`](crate::IconButton::tooltip).
#[derive(Clone, StatelessView)]
pub struct Tooltip {
    message: Rc<str>,
    child: BoxedView,
    hover_delay: Option<Duration>,
    #[view(site)]
    site: CreationSite,
}

impl std::fmt::Debug for Tooltip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tooltip")
            .field("message", &self.message)
            .finish_non_exhaustive()
    }
}

impl Tooltip {
    /// `message` beside `child`. An empty one shows nothing.
    #[must_use]
    #[track_caller]
    pub fn new(message: impl Into<Rc<str>>, child: impl IntoView) -> Self {
        Self {
            message: message.into(),
            child: child.into_view().boxed(),
            hover_delay: None,
            site: CreationSite::here(),
        }
    }

    /// How long the pointer rests on the child before the tip shows; see
    /// [`RawTooltip::hover_delay`].
    #[must_use]
    pub fn hover_delay(mut self, delay: Duration) -> Self {
        self.hover_delay = Some(delay);
        self
    }
}

impl StatelessView for Tooltip {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // The theme around the view: the overlay, where the tip stands, may have another.
        let theme = Theme::of(ctx);
        let tip = RawTooltip::new(Rc::clone(&self.message), self.child.clone())
            .look(move |message, _ctx| plain(message, &theme));
        match self.hover_delay {
            Some(delay) => tip.hover_delay(delay),
            None => tip,
        }
    }
}

/// The container and the words of a plain tooltip.
fn plain(message: &str, theme: &ThemeData) -> Container {
    let colors = &theme.color_scheme;
    let style = theme.text_theme.body_small.clone().unwrap_or_default();
    Container::new()
        .constraints(BoxConstraints::new(
            0.0,
            MAX_WIDTH,
            MIN_HEIGHT,
            f64::INFINITY,
        ))
        .decoration(
            BoxDecoration::with_color(colors.inverse_surface)
                .set_border_radius(Some(BorderRadius::circular(RADIUS))),
        )
        .padding(EdgeInsets::symmetric(4.0, 8.0))
        .child(Text::new(message).style(style.with_color(colors.on_inverse_surface)))
}
