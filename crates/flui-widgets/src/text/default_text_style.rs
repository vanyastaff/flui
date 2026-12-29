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
//! * Soft wrap and hyphens: `Text::wrap` and `Text::hyphens` are the run's own. Text width basis and text height behavior: `Text` has
//!   no counterpart properties yet; they join when it grows them.
//! * An inheritance opt-out: the properties of a `TextStyle` are all optional and unset
//!   ones always inherit via `merge`, so a run that wants no inheritance
//!   sets every property it cares about.

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_painting::PaintValue;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAlign, TextOverflow, TextStyle};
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
    /// The colour of a run whose style names no fill, read at paint.
    pub(crate) live_color: Option<Rc<PaintValue<Color>>>,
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

    /// Provide the enclosing scope's style with `style` merged over it, and that scope's alignment, line
    /// cap and overflow, to every descendant `Text` under `child`: what `style` leaves unset stays as it
    /// is above, as Flutter's `DefaultTextStyle.merge` does
    /// (`flutter/flutter@3.50.1 packages/flutter/lib/src/widgets/text.dart:111`).
    ///
    /// It reads the scope in the build it is called in, which runs again when that scope changes.
    #[track_caller]
    pub fn merge(ctx: &dyn BuildContext, style: &TextStyle, child: impl IntoView) -> Self {
        let mut ambient = ctx.depend_on::<Self, _>(Self::ambient).unwrap_or_default();
        if style.fill().is_some() {
            ambient.live_color = None;
        }
        ambient.style = ambient.style.merge(style);
        Self {
            ambient,
            child: BoxedView::new(child.into_view()),
            site: CreationSite::here(),
        }
    }

    /// Draw descendant runs in `color`, read at each paint, so a change of its source repaints them
    /// and builds and shapes nothing (ADR-0423 §4).
    ///
    /// It takes the place of the fill of this style. A run or a span that names a fill keeps it, and
    /// a `DefaultTextStyle` inside this one takes the place of the colour as it does of the style.
    #[must_use]
    pub fn live_color(mut self, color: PaintValue<Color>) -> Self {
        self.ambient.style = self.ambient.style.with_fill(None);
        self.ambient.live_color = Some(Rc::new(color));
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
