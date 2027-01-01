//! Message catalogs (ADR-0550): a localized string is a message of a typed
//! catalog `catalog!` compiles from MessageFormat 2 sources, resolved against
//! the `Localizations` above its reader.

mod catalog;
mod message;
mod numbers;
pub(crate) mod scope;
mod tables;
mod walk;

pub use catalog::{BoundPack, Catalog, CatalogDef, CatalogKey, CatalogLocale, Pack, PackSize};
pub use message::{Arguments, Integer, LocalizedLabel, Message, MessageText};
pub use scope::Messages;

/// What `catalog!` and `pack!` expand to: hidden, named by the macros alone.
#[doc(hidden)]
pub mod __catalog {
    pub use super::catalog::{Catalog, CatalogDef, LocaleDef, Pack};
    pub use super::message::{Integer, Message};
    pub use super::tables::{ArgKind, Entry, FORMAT, PackTables, linked, linked_len};
}
