//! The fallback order of a host-fed collection, and the one door that rewrites it.

use std::sync::atomic::{AtomicU64, Ordering};

use super::FontCollection;
use crate::text_layout::fallback_chain::{FallbackChain, install_into, resolve};
use crate::text_layout::system_fallback::SystemFallback;

/// The one writer of what the host and FLUI's tables put in a host-fed collection's fallback order (the
/// faces an application registers are added by its registration, ADR-0505), which its
/// [`HostFontFeed`](super::HostFontFeed) hands on when it has run: the rescan entry point
/// (ADR-0271 §4).
///
/// Not `Clone`, and its install takes `&mut self`: one collection has one
/// feed and so one of these, so two installs never interleave their
/// per-script writes. An install and a registration may, and share a lock no text takes. `Send`:
/// the platform layer keeps it on the thread it asks the host from.
#[derive(Debug)]
pub struct FallbackOrder {
    fonts: FontCollection,
    /// The locale of the order installed last.
    locale: String,
}

impl FallbackOrder {
    /// The order of `fonts`, whose lists are for `locale`.
    pub(super) fn new(fonts: FontCollection, locale: String) -> Self {
        Self { fonts, locale }
    }

    /// The collection whose order this writes.
    #[must_use]
    pub fn fonts(&self) -> &FontCollection {
        &self.fonts
    }

    /// The locale the installed order is for: the host's when the feed ran,
    /// then that of the last answer [`set_system_fallback`] installed in
    /// full. An install that unwound leaves the locale before it, so asking
    /// again for its locale is not skipped as already done.
    ///
    /// [`set_system_fallback`]: Self::set_system_fallback
    #[must_use]
    pub fn locale(&self) -> &str {
        &self.locale
    }

    /// Installs `system`, the host's own fallback answer for its locale,
    /// ahead of FLUI's tables for that locale, replacing the fallback order
    /// the collection had. The platform layer calls it, off the owner
    /// thread, when the app's locale changes or the host's fonts do.
    ///
    /// The faces it names resolve against the faces the collection holds
    /// now; a face it does not hold is left out. The collection's
    /// [`generation`](FontCollection::generation) rises by one once every
    /// list is written, and not at all when no list changed, so a paragraph
    /// measured while the lists were being written measures again at its
    /// pipeline's next frame, and one measured at the new generation saw the
    /// whole new order. If it unwinds part way, the generation still rises,
    /// so the lists already written are not left unannounced.
    ///
    /// Returns whether the order changed.
    pub fn set_system_fallback(&mut self, system: &SystemFallback) -> bool {
        /// Raises the generation when dropped while `announce` is set.
        struct Announce<'a> {
            generation: &'a AtomicU64,
            announce: bool,
        }

        impl Drop for Announce<'_> {
            fn drop(&mut self) {
                if self.announce {
                    self.generation.fetch_add(1, Ordering::AcqRel);
                }
            }
        }

        let inner = &self.fonts.0;
        let mut announce = Announce {
            generation: &inner.generation,
            announce: true,
        };
        let mut collection = inner.collection.clone();
        let order = resolve(system, &mut collection);
        let chain = FallbackChain::platform(&system.locale);
        let changed = install_into(&chain, &order, &mut collection, &inner.registered);
        let changed = inner.host_han.set(chain.own_han()) || changed;
        announce.announce = changed;
        drop(announce);
        self.locale.clone_from(&system.locale);
        changed
    }
}
