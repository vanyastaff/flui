//! The strings a widget of this package builds into what it shows or names, read from the
//! ambient [`WidgetsLocalizations`].
//!
//! A widget reads them where it builds the part that shows them, so a widget without that
//! part depends on no localizations. Without a `Localizations` above the widget, the strings
//! are [`DefaultWidgetsLocalizations`]' English ones.

use flui_sdk::view::BuildContext;
use flui_sdk::widgets::{
    BoxedWidgetsLocalizations, DefaultWidgetsLocalizations, WidgetsLocalizations,
};

/// `read` applied to the [`WidgetsLocalizations`] above `ctx`, registering the dependency,
/// or to [`DefaultWidgetsLocalizations`] when none is above it.
pub(crate) fn ambient_strings<T>(
    ctx: &dyn BuildContext,
    read: impl FnOnce(&dyn WidgetsLocalizations) -> T,
) -> T {
    match BoxedWidgetsLocalizations::maybe_of(ctx) {
        Some(localizations) => read(&**localizations),
        None => read(&DefaultWidgetsLocalizations),
    }
}
