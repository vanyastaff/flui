//! The adopters an image carries, one entry for each view type its derives and `impl_*_view!`
//! macros implement (ADR-0394 §2): what a loader reads to adopt an element by its type.
//!
//! Each derive and macro writes, under `cfg(flui_dev_reload)` (or this crate's `testing`
//! feature), one [`AdopterEntry`] in a link section of the image it is compiled into, and the
//! image's entry reads that section with `__adopter_table!` and hands it to its loader. The
//! section is the image's own: each image's table names only the code compiled into it, and its
//! names are [`core::any::type_name`] as that image states it, so the table needs no symbol per
//! view type and two types of one name in two functions do not collide at the link.
//!
//! A view type with generic parameters has an entry only for the instance a macro names
//! (`impl_render_view!(Frame<u8>)`); a derive on a generic type writes none, and its elements
//! are adopted by the view their parent hands them, or stay behind.
//!
//! The section is read on the hosts that load images (ADR-0394 §6): ELF on Linux, Mach-O on
//! macOS and iOS, PE on Windows. Elsewhere, the web included, nothing is written and the table
//! is empty. The entries and the section exist only under the cfg, so no other build carries
//! one; the table's types stay outside it, so that a loader's signatures name no cfg.

use std::collections::hash_map::Entry;
use std::fmt;

use rustc_hash::FxHashMap;

use super::Adopter;

/// One view type's adopter, as a derive or macro writes it into its image's table.
///
/// Its fields are `Option`s so that an all-zero entry, which a linker may pad a section with, is
/// an empty one; the reader writes one empty entry so that every image has the section.
#[derive(Clone, Copy)]
#[repr(C)]
#[doc(hidden)]
pub struct AdopterEntry {
    view: Option<fn() -> &'static str>,
    adopter: Option<Adopter>,
}

impl AdopterEntry {
    /// The entry that names nothing.
    pub const NONE: Self = Self {
        view: None,
        adopter: None,
    };

    /// The entry for the view type whose `type_name` `view` returns, adopted by `adopter`.
    #[must_use]
    pub const fn new(view: fn() -> &'static str, adopter: Adopter) -> Self {
        Self {
            view: Some(view),
            adopter: Some(adopter),
        }
    }

    /// The entries from `start` up to `stop`, the bounds a linker gives a section.
    ///
    /// # Safety
    ///
    /// `start` and `stop` bound one section of the image that calls this, which holds only
    /// `AdopterEntry` values (and zero padding) and lives as long as the image is mapped, which a
    /// loader keeps until the process exits (ADR-0111).
    #[must_use]
    #[expect(
        unsafe_code,
        reason = "a section's bounds are the linker's, which only the caller names"
    )]
    pub unsafe fn section(start: *const Self, stop: *const Self) -> &'static [Self] {
        let bytes = (stop as usize).saturating_sub(start as usize);
        // SAFETY: the caller's bounds enclose `bytes / size_of::<Self>()` initialized entries of
        // one section; a linker aligns each to its type. The slice spans statics the abstract
        // machine counts as separate allocations: the section is one range of the image's
        // memory, and this reads it as the linker laid it out (as `linkme` does).
        unsafe { std::slice::from_raw_parts(start, bytes / size_of::<Self>()) }
    }
}

impl fmt::Debug for AdopterEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdopterEntry")
            .field("view", &self.view.map(|view| view()))
            .finish_non_exhaustive()
    }
}

/// An image's adopters by view type name, read from its section once.
#[derive(Debug, Default)]
pub struct AdopterTable {
    #[cfg_attr(
        not(any(flui_dev_reload, feature = "testing")),
        expect(
            clippy::zero_sized_map_values,
            reason = "without the cfg no adopter exists, so a slot can only be ambiguous"
        )
    )]
    by_view: FxHashMap<&'static str, Slot>,
}

#[derive(Debug, Clone, Copy)]
enum Slot {
    One(Adopter),
    /// More than one entry states this name. `type_name` is not promised to be unique, so none
    /// of them is picked: each element of the name is refused, which raises a restart.
    Ambiguous,
}

impl AdopterTable {
    /// The table of `entries`, skipping the empty ones.
    #[must_use]
    pub fn new(entries: &[AdopterEntry]) -> Self {
        let mut table = Self::default();
        for entry in entries {
            let (Some(view), Some(adopter)) = (entry.view, entry.adopter) else {
                continue;
            };
            match table.by_view.entry(view()) {
                Entry::Vacant(slot) => {
                    slot.insert(Slot::One(adopter));
                }
                Entry::Occupied(mut slot) => {
                    slot.insert(Slot::Ambiguous);
                }
            }
        }
        table
    }

    /// The adopter for the view type named `view`: `None` when the image has no entry for it,
    /// and one that refuses every element when more than one entry names it.
    #[must_use]
    pub fn adopter(&self, view: &str) -> Option<Adopter> {
        match self.by_view.get(view)? {
            Slot::One(adopter) => Some(*adopter),
            Slot::Ambiguous => REFUSING,
        }
    }

    /// How many view types the table names.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_view.len()
    }

    /// Whether the table names no view type.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_view.is_empty()
    }
}

/// The adopter of an ambiguous name, which refuses every element.
#[cfg(any(flui_dev_reload, feature = "testing"))]
const REFUSING: Option<Adopter> = Some(Adopter::new(crate::reload::Adoption::Refused));

/// Without the cfg no entry is written, so no name is ambiguous and no element is adopted.
#[cfg(not(any(flui_dev_reload, feature = "testing")))]
const REFUSING: Option<Adopter> = None;
