//! The feed that adds the host's faces to a collection off the owner thread (ADR-0416 §7).

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::host_faces::{Registration, feed_host_faces};
use super::{FallbackOrder, FontCollection, FontCollectionInner, HostFaceCache};
use crate::text_layout::host::{HostFaces, HostFonts};
use crate::text_layout::system_fallback::{SystemFallback, ask_contained};

/// What a feed asks the platform with: the host's locale in, its answer out.
type AskSystemFallback = Box<dyn FnOnce(&str) -> SystemFallback + Send>;

/// The host's faces, still to be added to a collection built by
/// [`FontCollection::with_host_feed`].
///
/// `Send`: built on the owner thread and run on another. Dropping it unrun
/// leaves the collection with the faces it had.
#[must_use = "the host's faces reach the collection only when the feed runs"]
pub struct HostFontFeed {
    /// The collection the feed was built with, whose order it installs when
    /// its faces are fed already.
    fonts: FontCollection,
    /// Where the faces it delivers are kept, and the collection it feeds:
    /// [`HostFaceCache::collection`] may have replaced the one it was built
    /// with before it lands.
    cache: HostFaceCache,
    /// Whether the host's faces are in the collection already, so only the
    /// host's fallback answer is left to install.
    faces_fed: bool,
    /// Asks the platform which faces fall back, given the host's locale.
    ask: Option<AskSystemFallback>,
    /// The host the feed reads instead of scanning; set by
    /// `testing::feed_with_host`.
    #[cfg(any(test, feature = "testing"))]
    host: Option<HostFonts>,
}

impl HostFontFeed {
    /// Scans the host's fonts and adds them to the collection, then raises
    /// its generation by one if that changed the collection.
    ///
    /// Blocking, and meant for a thread other than the owner's: the scan
    /// takes a few milliseconds and the feed, which reads every font file
    /// the scan found, tens. Each file is added on its own, so a UI runtime
    /// shaping meanwhile waits at most for one file's registration, and may
    /// see some of the host's faces before the feed ends; the generation
    /// rises once, at the end, however many sources were added, and not at
    /// all when the feed added no source, bound no generic and left every
    /// fallback list as it was. A source that panics or holds no family on
    /// a trial read is skipped before the collection sees it; the trial
    /// guards a file that panics on every read, not one replaced between
    /// the trial and the registration, which reads it again. If the feed
    /// itself unwinds, the generation still rises, so the faces already
    /// added are not left unannounced.
    ///
    /// With [`HostFontFeed::with_system_fallback`] the platform is asked
    /// first, and its answer goes ahead of FLUI's tables in the order the
    /// feed installs (ADR-0271). Returns the collection's one
    /// [`FallbackOrder`], which installs a later answer, such as one for a
    /// new locale.
    #[expect(
        clippy::must_use_candidate,
        reason = "run for its effect on the collection; the order is for a caller that installs a later answer"
    )]
    pub fn run(self) -> FallbackOrder {
        if self.faces_fed {
            let locale = sys_locale::get_locale().unwrap_or_else(|| "en-US".to_owned());
            let mut order = FallbackOrder::new(self.fonts, locale.clone());
            if let Some(ask) = self.ask {
                let answer = ask_contained(ask, &locale);
                // Kept first, so an install that panics does not lose it.
                #[cfg(not(feature = "bundled-fonts"))]
                self.cache.answered(answer.clone());
                order.set_system_fallback(&answer);
            }
            return order;
        }
        let scan = |ask: Option<AskSystemFallback>| match ask {
            Some(ask) => HostFonts::scan_with(ask),
            None => HostFonts::scan(),
        };
        #[cfg(any(test, feature = "testing"))]
        let host = match (self.host, self.ask) {
            (Some(host), Some(ask)) => {
                let system = ask_contained(ask, host.locale());
                host.with_system_fallback(system)
            }
            (Some(host), None) => host,
            (None, ask) => scan(ask),
        };
        #[cfg(not(any(test, feature = "testing")))]
        let host = scan(self.ask);
        let locale = host.locale().to_owned();
        let faces = Arc::new(host.faces());
        drop(host);
        let fonts = self.cache.deliver(Arc::clone(&faces), locale.clone());
        fonts.feed_shared(&faces);
        FallbackOrder::new(fonts, locale)
    }

    /// Where the faces this feed delivers are kept, for a later collection
    /// built from them ([`HostFaceCache::collection`]).
    #[must_use]
    pub fn cache(&self) -> HostFaceCache {
        self.cache.clone()
    }

    /// This feed, asking `ask` which faces the host falls back to before it
    /// installs the fallback order: `ask` is called once, on the thread the
    /// feed runs on, with the host's locale. The platform layer passes its
    /// query here (ADR-0271 §3).
    pub fn with_system_fallback(
        mut self,
        ask: impl FnOnce(&str) -> SystemFallback + Send + 'static,
    ) -> Self {
        self.ask = Some(Box::new(ask));
        self
    }

    /// The feed, reading `host` instead of scanning.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn with_host(mut self, host: HostFonts) -> Self {
        self.host = Some(host);
        self
    }
}

impl fmt::Debug for HostFontFeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostFontFeed")
            .field("fonts", &self.fonts)
            .field("faces_fed", &self.faces_fed)
            .field("asks", &self.ask.is_some())
            .finish_non_exhaustive()
    }
}

impl FontCollection {
    /// [`FontCollection::new`]'s collection, and the feed that adds the
    /// host's faces to it.
    ///
    /// The collection holds the bundled faces at once, so a first frame
    /// renders before the host is scanned. [`HostFontFeed::run`], on a thread
    /// other than the owner's, scans the host and adds what
    /// [`FontCollection::with_host_fonts`] would: every face whose families
    /// the collection does not hold when the feed starts or that adds a
    /// SemiBold or heavier weight to the bundled Roboto, except a face of an
    /// icon family FLUI embeds, the generics it leaves unbound, and the host's
    /// fallback order. If that changed the collection it then raises
    /// [`Self::generation`] by one, so text laid out before measures again at
    /// each pipeline's next frame, as after a registration; a feed that added
    /// nothing leaves it alone.
    ///
    /// Without `bundled-fonts` the collection would start with no face, and
    /// a first frame would draw no text at all; this then feeds the host's
    /// faces before it returns, and the returned feed only installs the
    /// host's own fallback answer, when it is given one
    /// ([`HostFontFeed::with_system_fallback`]).
    pub fn with_host_feed() -> (Self, HostFontFeed) {
        #[cfg(feature = "bundled-fonts")]
        let (fonts, cache) = {
            let fonts = Self::new();
            let cache = HostFaceCache::waiting(fonts.clone());
            (fonts, cache)
        };
        #[cfg(not(feature = "bundled-fonts"))]
        let (fonts, cache) = {
            let host = HostFonts::scan();
            let locale = host.locale().to_owned();
            let faces = Arc::new(host.faces());
            let fonts = Self(Arc::new(FontCollectionInner::build(
                Some(&faces),
                Registration::Direct,
            )));
            (fonts, HostFaceCache::delivered(faces, locale))
        };
        let feed = HostFontFeed {
            faces_fed: cfg!(not(feature = "bundled-fonts")),
            fonts: fonts.clone(),
            cache,
            ask: None,
            #[cfg(any(test, feature = "testing"))]
            host: None,
        };
        (fonts, feed)
    }

    /// Adds `host`'s faces to this shared collection, one source per
    /// registration, and raises the generation once if the feed changed the
    /// collection. A feed that unwinds raises it too: what it added before
    /// the panic is not left unannounced.
    pub(super) fn feed_shared(&self, host: &HostFaces) {
        /// Announces the feed when it ends, unless it ended having changed
        /// nothing.
        struct Landed<'a> {
            inner: &'a FontCollectionInner,
            /// Whether to raise the generation; stays set while the feed
            /// runs, so an unwind announces.
            announce: bool,
        }

        impl Drop for Landed<'_> {
            fn drop(&mut self) {
                #[cfg(any(test, feature = "testing"))]
                self.inner.host_fed.store(true, Ordering::Release);
                if self.announce {
                    self.inner.generation.fetch_add(1, Ordering::AcqRel);
                }
            }
        }

        let mut landed = Landed {
            inner: &self.0,
            announce: true,
        };
        let mut collection = self.0.collection.clone();
        let fed = feed_host_faces(
            &mut collection,
            host,
            Registration::TrialRead,
            &self.0.registered,
        );
        landed.announce = self.0.host_han.set(host.chain.own_han()) || fed;
    }
}
