//! A catalog as its type states it (ADR-0550 §2, §4, §5, §7): the trait
//! `catalog!` implements, what the macro read, and the packs a build links or
//! an application binds.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;

use super::tables::{ArgKind, PackTables};

/// A message catalog: implemented only by the type `catalog!` writes.
pub trait Catalog: 'static {
    /// What the macro read and the packs the build linked.
    #[doc(hidden)]
    const DEF: &'static CatalogDef;
}

/// A locale file of a catalog, as the macro read it, linked or not.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct LocaleDef {
    pub tag: &'static str,
    pub pending: usize,
}

/// What `catalog!` read: the catalog's messages, its locale files and the
/// packs the build linked.
pub struct CatalogDef {
    name: &'static str,
    source: &'static str,
    type_id: TypeId,
    content: u64,
    shape: &'static [&'static [ArgKind]],
    locales: &'static [LocaleDef],
    linked: &'static [&'static PackTables],
}

impl fmt::Debug for CatalogDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogDef")
            .field("name", &self.name)
            .field("messages", &self.shape.len())
            .finish_non_exhaustive()
    }
}

/// A catalog's identity: its type, and a hash of the content its macro read
/// (ADR-0550 §5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CatalogKey {
    type_id: TypeId,
    content: u64,
}

impl CatalogDef {
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(
        name: &'static str,
        source: &'static str,
        type_id: TypeId,
        content: u64,
        shape: &'static [&'static [ArgKind]],
        locales: &'static [LocaleDef],
        linked: &'static [&'static PackTables],
    ) -> Self {
        Self {
            name,
            source,
            type_id,
            content,
            shape,
            locales,
            linked,
        }
    }

    /// The catalog's name, as its type is named.
    #[must_use]
    pub fn name(&self) -> &'static str {
        self.name
    }

    /// The number of messages.
    #[must_use]
    pub fn messages(&self) -> usize {
        self.shape.len()
    }

    /// Every locale the macro read, linked or not.
    pub fn locales(&self) -> impl Iterator<Item = CatalogLocale> + '_ {
        self.locales.iter().map(|locale| CatalogLocale {
            tag: locale.tag,
            pending: locale.pending,
            linked: self
                .linked
                .iter()
                .find(|pack| pack.tag == locale.tag)
                .map(|pack| PackSize::of(pack)),
        })
    }

    /// The catalog's key.
    #[must_use]
    pub fn key(&self) -> CatalogKey {
        CatalogKey {
            type_id: self.type_id,
            content: self.content,
        }
    }

    pub(crate) fn linked(&self) -> &'static [&'static PackTables] {
        self.linked
    }

    pub(crate) fn locale_defs(&self) -> &'static [LocaleDef] {
        self.locales
    }

    /// The pack every message falls back to.
    pub(crate) fn source(&self) -> &'static PackTables {
        self.linked
            .iter()
            .copied()
            .find(|pack| pack.tag == self.source)
            .expect("BUG: the source's pack is linked whatever the build declares")
    }
}

/// A locale of a catalog: its tag, its pending messages, and its pack's
/// size where the build linked it.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct CatalogLocale {
    /// The locale, as its file is named.
    pub tag: &'static str,
    /// The messages its file lists under `pending` (ADR-0550 §3).
    pub pending: usize,
    /// `None`: the build left this pack out (ADR-0550 §4).
    pub linked: Option<PackSize>,
}

/// What a linked pack holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PackSize {
    /// The bytes of its text.
    pub text_bytes: usize,
    /// Its program words.
    pub program_words: usize,
    /// The whole pack: its tables and what they point at.
    pub bytes: usize,
    /// The length of the file the macro read.
    pub file_bytes: usize,
}

impl PackSize {
    fn of(pack: &PackTables) -> Self {
        let text_bytes = pack.text.len();
        let program_words = pack.program.len();
        let bytes = std::mem::size_of::<PackTables>()
            + text_bytes
            + std::mem::size_of_val(pack.entries)
            + std::mem::size_of_val(pack.program)
            + pack.tag.len()
            + pack.plural_locale.len()
            + pack.inherits.map_or(0, str::len);
        Self {
            text_bytes,
            program_words,
            bytes,
            file_bytes: pack.file_bytes,
        }
    }
}

/// The tables of one locale of the catalog `C`: a `const` that `pack!`
/// writes, to bind with [`bound`](Self::bound).
pub struct Pack<C: Catalog> {
    tables: &'static PackTables,
    file: u64,
    catalog: PhantomData<fn() -> C>,
}

impl<C: Catalog> Clone for Pack<C> {
    fn clone(&self) -> Self {
        Self {
            tables: self.tables,
            file: self.file,
            catalog: PhantomData,
        }
    }
}

impl<C: Catalog> fmt::Debug for Pack<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pack")
            .field("catalog", &C::DEF.name)
            .field("locale", &self.tables.tag)
            .finish_non_exhaustive()
    }
}

impl<C: Catalog> Pack<C> {
    #[doc(hidden)]
    #[must_use]
    pub const fn __new(tables: &'static PackTables, file: u64) -> Self {
        Self {
            tables,
            file,
            catalog: PhantomData,
        }
    }

    /// The locale this pack is of.
    #[must_use]
    pub fn locale(&self) -> &str {
        self.tables.tag
    }

    /// This pack with its catalog erased, for `message_packs`.
    #[must_use]
    pub fn bound(&self) -> BoundPack {
        BoundPack {
            catalog: C::DEF.key(),
            tables: self.tables,
            file: self.file,
        }
    }
}

/// A pack an application binds, its catalog erased (ADR-0550 §7). Compared
/// by its key: the catalog's key, the locale and the hash of its file.
#[derive(Clone, Copy)]
pub struct BoundPack {
    catalog: CatalogKey,
    tables: &'static PackTables,
    file: u64,
}

impl PartialEq for BoundPack {
    fn eq(&self, other: &Self) -> bool {
        self.catalog == other.catalog
            && self.tables.tag == other.tables.tag
            && self.file == other.file
    }
}

impl fmt::Debug for BoundPack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BoundPack")
            .field("locale", &self.tables.tag)
            .finish_non_exhaustive()
    }
}

impl BoundPack {
    /// The locale this pack is of.
    #[must_use]
    pub fn locale(&self) -> &'static str {
        self.tables.tag
    }

    pub(crate) fn catalog(&self) -> CatalogKey {
        self.catalog
    }

    pub(crate) fn tables(&self) -> &'static PackTables {
        self.tables
    }
}
