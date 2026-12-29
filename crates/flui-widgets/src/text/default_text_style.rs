//! [`DefaultTextStyle`] — the ambient text style descendant [`Text`](crate::Text) runs merge
//! with their own.
//!
//! # Consumption contract
//!
//! The ambient style merges **under** the run's own style, and `text_align`,
//! `max_lines` and `overflow` fall back to the ambient values when the run sets none.
//!
//! # Not implemented
//!
//! * Soft wrap: `Text::wrap` is the run's own. Text width basis and text height behavior: `Text` has
//!   no counterpart properties yet; they join when it grows them.
//! * A `merge` wrapper that layers a partial style over the enclosing scope's —
//!   a convenience over a plain `depend_on` read; add it when a caller exists.
//! * An inheritance opt-out: the properties of a `TextStyle` are all optional and unset
//!   ones always inherit via `merge`, so a run that wants no inheritance
//!   sets every property it cares about.

use flui_foundation::CreationSite;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAlign, TextOverflow, TextStyle};
use flui_painting::{LiveValue, PaintValue};
use flui_view::impl_inherited_view;
use flui_view::prelude::*;

/// The text style to apply to descendant [`Text`](crate::Text) runs that do not
/// set their own.
///
/// A run's own [`style`](crate::Text::style) is merged **over** this one, field
/// by field; [`text_align`](Self::text_align), [`max_lines`](Self::max_lines) and [`overflow`](Self::overflow)
/// apply only when the run sets none. Without an enclosing `DefaultTextStyle`,
/// `Text` behaves as if this were empty.
///
/// # Examples
///
/// ```rust
/// # use flui_widgets::prelude::*;
/// # use flui_painting::typography::TextStyle;
/// let _ = DefaultTextStyle::new(
///     TextStyle::default().with_font_size(20.0),
///     Text::new("inherits twenty-point type"),
/// );
/// ```
#[derive(Clone)]
pub struct DefaultTextStyle {
    ambient: AmbientText,
    child: BoxedView,
    site: CreationSite,
}

/// What a descendant [`Text`](crate::Text) falls back to where it sets nothing.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AmbientText {
    pub(crate) style: TextStyle,
    /// The colour of the runs that name no fill, read at paint; `style` then names none.
    pub(crate) live_color: Option<LiveValue<Color>>,
    pub(crate) text_align: Option<TextAlign>,
    pub(crate) max_lines: Option<u32>,
    pub(crate) overflow: Option<TextOverflow>,
}

impl DefaultTextStyle {
    /// Provide `style` to every descendant `Text` under `child`.
    #[track_caller]
    pub fn new(style: TextStyle, child: impl IntoView) -> Self {
        Self {
            ambient: AmbientText {
                style,
                ..AmbientText::default()
            },
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// The colour of descendant runs that name no fill, in place of the style's own.
    ///
    /// A live value is read from its source at each paint: a run repaints when the source tells
    /// of a change, and nothing builds for it (ADR-0423 §4). The style then names no fill, so a
    /// reader of [`data`](InheritedView::data) finds none there. A span that names a fill keeps
    /// it, and a `DefaultTextStyle` inside this one replaces the colour with its own.
    #[must_use]
    pub fn live_color(mut self, color: impl Into<PaintValue<Color>>) -> Self {
        let style = std::mem::take(&mut self.ambient.style);
        (self.ambient.style, self.ambient.live_color) = match color.into() {
            PaintValue::Fixed(color) => (style.with_color(color), None),
            PaintValue::Live(live) => (style.with_fill(None), Some(live)),
        };
        self
    }

    /// The alignment for descendant runs that set none.
    #[must_use]
    pub fn text_align(mut self, text_align: TextAlign) -> Self {
        self.ambient.text_align = Some(text_align);
        self
    }

    /// The line cap for descendant runs that set none.
    #[must_use]
    pub fn max_lines(mut self, max_lines: u32) -> Self {
        self.ambient.max_lines = Some(max_lines);
        self
    }

    /// What descendant runs that set none do with what their box cannot show.
    ///
    /// A `DefaultTextStyle` inside this one that names no overflow unsets it, as it does the
    /// alignment and the line limit: a Material `ListTile` or `Card` below is such a point.
    #[must_use]
    pub fn overflow(mut self, overflow: TextOverflow) -> Self {
        self.ambient.overflow = Some(overflow);
        self
    }

    /// What a descendant `Text` reads.
    pub(crate) fn ambient(&self) -> AmbientText {
        self.ambient.clone()
    }
}

impl std::fmt::Debug for DefaultTextStyle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DefaultTextStyle")
            .field("ambient", &self.ambient)
            .finish_non_exhaustive()
    }
}

impl InheritedView for DefaultTextStyle {
    type Data = TextStyle;

    fn data(&self) -> &Self::Data {
        &self.ambient.style
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        // Notify when any property `Text` consumes changed.
        self.ambient != old.ambient
    }
}

impl_inherited_view!(DefaultTextStyle, site = site);
