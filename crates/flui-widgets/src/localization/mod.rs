//! Ambient direction, the locale of a subtree and its messages:
//! [`Directionality`], [`Localizations`] and the message catalogs of
//! ADR-0550.

mod directionality;
mod locale_resolution;
mod localizations;
pub(crate) mod messages;
mod widgets_messages;

pub use directionality::Directionality;
pub(crate) use directionality::axis_direction_from_axis_reverse_and_directionality;
pub(crate) use directionality::{resolve_alignment, resolve_horizontal_axis_direction};
pub use locale_resolution::basic_locale_list_resolution;
pub use localizations::{
    BoxedLocalizationsDelegate, Localizations, LocalizationsDelegate, LocalizationsState,
};
pub use messages::{
    Arguments, BoundPack, Catalog, CatalogDef, CatalogKey, CatalogLocale, Integer, LocalizedLabel,
    Message, MessageText, Messages, Pack, PackSize,
};
pub use widgets_messages::WidgetsMessages;
