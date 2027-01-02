//! Images of the application's code, which the element tree adopts (ADR-0394 §1, §2).
//!
//! `flui run` builds the application's library as a `cdylib` against the development dylib and
//! writes a [`BuildManifest`](crate::BuildManifest) naming the staged file and the version it gave
//! the build. [`ImageReloadHook`] maps each image the manifest names and keeps it mapped until
//! the process exits (ADR-0111): an element, a closure or a vtable of an earlier image may still
//! run its code. For each image it knows the address ranges of its code and the adopter table
//! the image's entry hands it, which it lends a UI runtime's build owner as the
//! [`ImageCode`] of that image's version.

mod code_range;
mod hook;

use std::ops::Range;
use std::path::Path;
use std::rc::Rc;

use flui_sdk::view::dev_reload::{
    Adopter, AdopterEntry, AdopterTable, CodeAddress, CodeVersion, ImageCode,
};

pub use hook::ImageReloadHook;

use crate::{DynLib, LoadError};

/// The symbol of an image's entry, which runs the application's `#[flui::main]` function for the
/// loader: `extern "Rust" fn()`.
pub const ENTRY_SYMBOL: &str = "flui_image_entry";

/// The symbol that hands the loader an image's adopter table:
/// `extern "Rust" fn() -> &'static [AdopterEntry]`.
pub const ADOPTERS_SYMBOL: &str = "flui_image_adopters";

type EntryFn = extern "Rust" fn();
type AdoptersFn = extern "Rust" fn() -> &'static [AdopterEntry];

/// One image the hook mapped, which stays mapped until the process exits.
///
/// The hook shares it with the [`ImageCode`] it lends.
struct MappedImage {
    version: CodeVersion,
    code: Vec<Range<usize>>,
    entry: EntryFn,
    adopters: AdopterTable,
}

impl MappedImage {
    /// Map the image at `path`, built as `version`. The library is never closed: what it built
    /// may run its code until the process exits (ADR-0111).
    fn map(path: &Path, version: CodeVersion) -> Result<Self, LoadError> {
        let lib = DynLib::open(path)?;
        let missing = |symbol: &str| LoadError::MissingSymbol {
            path: path.to_path_buf(),
            symbol: symbol.to_owned(),
        };
        // SAFETY: `#[flui::main]` exports both symbols with these signatures in an image `flui
        // run` built against this process's development dylib with this compiler; `symbol`
        // answers `None` for a missing or null one. The library is never closed, so both stay
        // callable.
        #[expect(unsafe_code, reason = "the image's two exported functions")]
        let (entry, adopters) = unsafe {
            let entry = lib
                .symbol(ENTRY_SYMBOL)
                .ok_or_else(|| missing(ENTRY_SYMBOL))?;
            let adopters = lib
                .symbol(ADOPTERS_SYMBOL)
                .ok_or_else(|| missing(ADOPTERS_SYMBOL))?;
            (
                std::mem::transmute::<*mut std::ffi::c_void, EntryFn>(entry),
                std::mem::transmute::<*mut std::ffi::c_void, AdoptersFn>(adopters),
            )
        };
        #[expect(unsafe_code, reason = "reads the ranges of the image `lib` holds open")]
        // SAFETY: `entry` is in the image `lib` holds open, which stays mapped until `lib` is
        // forgotten below or dropped on the error path, both after this returns.
        let code = unsafe { code_range::code_ranges(entry as usize) }.ok_or_else(|| {
            LoadError::Unmapped {
                path: path.to_path_buf(),
            }
        })?;
        #[expect(
            clippy::mem_forget,
            reason = "ADR-0111: an image stays mapped until the process exits, since an element, \
                      a closure or a vtable it made may still run its code"
        )]
        std::mem::forget(lib);
        // Read once the library can no longer close: the table's names and adopters are its
        // code, and a panic in it must not unmap what it unwinds through.
        let adopters = AdopterTable::new(adopters());
        Ok(Self {
            version,
            code,
            entry,
            adopters,
        })
    }

    fn holds(&self, code: CodeAddress) -> bool {
        self.code.iter().any(|range| range.contains(&code.get()))
    }
}

/// The code of one mapped image, as a build owner keeps it (ADR-0394 §2), with the sorted executable
/// ranges of all images mapped strictly before it. An address of an image mapped after it is in none
/// of them, so it reads as current: its code is newer than this image's, and adopting it here would
/// take it back.
struct LentImage {
    image: Rc<MappedImage>,
    prior_code: Box<[Range<usize>]>,
}

impl LentImage {
    fn holds_prior(&self, address: usize) -> bool {
        let idx = self
            .prior_code
            .partition_point(|range| range.start <= address);
        idx > 0 && address < self.prior_code[idx - 1].end
    }
}

impl ImageCode for LentImage {
    fn is_current(&self, code: CodeAddress) -> bool {
        // An address in no image is the development dylib's, whose code no reload replaces.
        self.image.holds(code) || !self.holds_prior(code.get())
    }

    fn adopter(&self, view: &'static str) -> Option<Adopter> {
        self.image.adopters.adopter(view)
    }
}
