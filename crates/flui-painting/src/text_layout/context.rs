//! The Parley path's font collection and per-UI runtime text context
//! (ADR-0416 §2–§3).
//!
//! One [`FontCollection`] serves the app: every UI runtime builds its own
//! [`TextContext`] from it, and a face registered on the collection reaches
//! every context built from it, including ones built earlier. The collection
//! is add-only: there is no way to remove a face, so a glyph key that names a
//! face never outlives it (ADR-0416 §2).
//!
//! No FLUI lock guards either type. The collection is fontique's shared mode:
//! a registration writes under fontique's own mutex and bumps a version, and
//! each context re-reads the data on its next query after a bump, one atomic
//! load otherwise. A context is owner-thread state used through `&mut`.
//!
//! The app's collection is fed from the host: the faces one scan of the host
//! found, its generic families and FLUI's fallback lists for the host
//! (ADR-0416 §7). The app builds it with [`FontCollection::with_host_feed`],
//! which holds the bundled faces at once, and runs the returned
//! [`HostFontFeed`] off the owner thread; the host's faces then arrive as a
//! registration's do, through the collection's generation.
//! [`FontCollection::with_host_fonts`] feeds synchronously instead.
//! Measurement, paint and carets all read the one layout shaped on the
//! collection, so a face registered on it reaches all three together; the
//! scan is read once, to feed it, and never again.
//! [`FontCollection::new`] holds the faces the build embeds alone
//! (`crate::fonts`); without `bundled-fonts` it holds no text face, text
//! shapes with no face until one is registered, and the first registered
//! family that can set Latin text becomes every generic family
//! ([`FontCollection::register_font`]).

#[expect(
    clippy::disallowed_types,
    reason = "the host face cache's lock, off the text path (ADR-0416 §3)"
)]
use parking_lot::Mutex;
use std::borrow::Cow;
use std::fmt;
#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use flui_foundation::memory::MemoryPressureLevel;

use super::host::{HostData, HostFaces, HostFonts};
use super::system_fallback::{SystemFallback, ask_contained};
use crate::error::RegisterFontError;
use crate::parley_text::Unpainted;

/// The app's font collection: shared, add-only, passed explicitly.
///
/// A clone is the same collection ([`FontCollection::ptr_eq`]). Built once by
/// the composition root and handed to every UI runtime, which shapes through a
/// [`TextContext`] of its own.
#[derive(Clone)]
pub struct FontCollection(Arc<FontCollectionInner>);

struct FontCollectionInner {
    /// Bumped once per registration that added a face; a measurement
    /// cached against an older value is stale.
    generation: AtomicU64,
    /// fontique's collection in shared mode. It never scans the host itself:
    /// host faces come from a [`HostFonts`] scan.
    collection: parley::fontique::Collection,
    /// One source cache shared by every context built from the collection.
    source_cache: parley::fontique::SourceCache,
    /// One bit per [`EMBEDDED_ICON_FACES`] entry whose absence from this
    /// collection a shaping has reported.
    reported_icon_faces: AtomicU8,
    /// Whether a host feed has finished on the collection; read by tests
    /// through `testing::host_fed`.
    #[cfg(any(test, feature = "testing"))]
    host_fed: AtomicBool,
}

impl FontCollection {
    /// A new collection.
    ///
    /// With `bundled-fonts` it holds the embedded Roboto and binds the generic
    /// families (sans-serif, serif, monospace, cursive, fantasy, system-ui) to
    /// it, so text shapes the same on every host. Without `bundled-fonts` no
    /// text face is held: text measures with no face until one is registered,
    /// and the first registered family that can set Latin text then serves as
    /// every generic family ([`FontCollection::register_font`]). With
    /// `material-icons` or `cupertino-icons` it also holds that icon face
    /// (ADR-0397).
    #[must_use]
    pub fn new() -> Self {
        Self(Arc::new(FontCollectionInner::build(
            None,
            Registration::Direct,
        )))
    }

    /// A collection fed from the host: [`FontCollection::new`]'s faces, then
    /// every face `host` found whose families the collection does not
    /// already hold, or that adds a SemiBold or heavier weight to the bundled
    /// Roboto (ADR-0451), and that is not of an icon family FLUI embeds ("Material
    /// Icons", "CupertinoIcons", ADR-0397 §2), every generic family the
    /// collection leaves unbound bound to the family `host` picked for it
    /// (system-ui to sans-serif's), and `host`'s fallback lists past a
    /// style's family.
    ///
    /// With `bundled-fonts` the bundled Roboto keeps every generic and a
    /// host face joins it only at a SemiBold or heavier weight it lacks
    /// (ADR-0451), so text naming no family below SemiBold measures alike on
    /// every host; the
    /// host's faces serve its heavier weights and the families only it
    /// has and the fallback past them (ADR-0416 §7). The app's composition
    /// root builds one per app, before the first frame; it parses each font
    /// file the scan found, so it costs more than the scan itself. A file
    /// that cannot be read is skipped. The collection keeps no handle on
    /// `host`: a face registered on it later reaches the collection alone.
    #[must_use]
    pub fn with_host_fonts(host: &HostFonts) -> Self {
        Self(Arc::new(FontCollectionInner::build(
            Some(&host.faces()),
            Registration::Direct,
        )))
    }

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

    /// Whether `a` and `b` are the same collection.
    #[must_use]
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }

    /// How many registrations have added a face to this collection.
    ///
    /// Starts at zero and only grows. A measurement cached against an older
    /// value may shape differently now, so it is re-measured; a registration
    /// that found no face leaves the value alone. A pipeline compares it with
    /// the value it last saw to learn that text it laid out may measure
    /// differently now.
    #[must_use]
    pub fn generation(&self) -> u64 {
        self.0.generation.load(Ordering::Acquire)
    }

    /// What a measurement on this collection is taken against: the
    /// collection and its current generation.
    pub(crate) fn key(&self) -> FontsKey {
        FontsKey {
            collection: Arc::downgrade(&self.0),
            generation: self.generation(),
        }
    }

    /// How many handles hold this collection: every clone, including the one
    /// inside each [`TextContext`] built from it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn holders(&self) -> usize {
        Arc::strong_count(&self.0)
    }

    /// Whether the collection was fed from a host scan: built by
    /// [`FontCollection::with_host_fonts`], or a [`HostFontFeed`] on it
    /// finished.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn host_fed(&self) -> bool {
        self.0.host_fed.load(Ordering::Acquire)
    }

    /// Whether the collection holds a family named `family`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn holds(&self, family: &str) -> bool {
        self.0.collection.clone().family_id(family).is_some()
    }

    /// Adds every face in `font_bytes` to the collection.
    ///
    /// Visible to every [`TextContext`] built from this collection, including
    /// ones built before the call: each measures, paints and places carets
    /// with it from its next shape. This is the one registration door.
    /// [`Self::generation`] rises by one, which is how a
    /// pipeline learns that text it laid out may measure differently now.
    ///
    /// Registration goes through a local clone of fontique's collection,
    /// whose shared mode propagates the change; FLUI adds no lock. Faces are
    /// never removed.
    ///
    /// A generic family bound to nothing is bound to the first family the
    /// bytes hold that can set Latin text (a face of it maps the space and a
    /// basic Latin letter), so text that names no family (or a generic)
    /// measures in it rather than in no face. An icon font maps no space, so
    /// it binds nothing and a text face registered after it still takes the
    /// generics. Only a collection built without `bundled-fonts` and without
    /// a host feed has an unbound generic; a bound one is never moved. Two
    /// registrations racing on an unbound generic each bind a family they
    /// registered, and the later write stays.
    ///
    /// # Errors
    ///
    /// [`RegisterFontError`] if the collection finds no face in the bytes:
    /// nothing is added and the generation does not move.
    #[tracing::instrument(skip_all)]
    pub fn register_font(
        &self,
        font_bytes: impl Into<Cow<'static, [u8]>>,
    ) -> Result<(), RegisterFontError> {
        // Checked before fontique sees the bytes: its registration bumps the
        // shared version even when it finds no face, which would make every
        // context deep-copy the collection for nothing. The scratch
        // collection takes no shared lock and bumps no version; the shared
        // registration below reads the same bytes the same way. The bytes
        // are moved into the blob, never copied: a font is megabytes.
        let font_bytes: Cow<'static, [u8]> = font_bytes.into();
        let blob = parley::fontique::Blob::new(Arc::new(font_bytes));
        let font_bytes = blob.data();
        if ::skrifa::FontRef::from_index(font_bytes, 0).is_err() || !measures_a_family(&blob) {
            return Err(RegisterFontError);
        }
        let mut collection = self.0.collection.clone();
        let families = collection.register_fonts(blob.clone(), None);
        if families.is_empty() {
            return Err(RegisterFontError);
        }
        let text_family = families.iter().find_map(|(family, faces)| {
            faces
                .iter()
                .any(|face| sets_latin_text(font_bytes, face.index()))
                .then_some(*family)
        });
        if let Some(family) = text_family {
            bind_unbound_generics(&mut collection, family);
        }
        self.0.generation.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Whether [`Self::register_font`] would accept `font_bytes`: the
    /// collection finds a face in them. Changes nothing anywhere.
    ///
    /// For a caller that must answer for bytes before it has a collection
    /// to register them on, such as the app holding a registration made
    /// before its first window.
    ///
    /// # Errors
    ///
    /// [`RegisterFontError`] if the collection finds no face in the bytes.
    pub fn check_font(font_bytes: &[u8]) -> Result<(), RegisterFontError> {
        if ::skrifa::FontRef::from_index(font_bytes, 0).is_err()
            || !measures_a_family(&parley::fontique::Blob::new(Arc::new(font_bytes.to_vec())))
        {
            return Err(RegisterFontError);
        }
        Ok(())
    }
}

/// Whether the face at `index` in `font_bytes` can set Latin text: it maps
/// the space and at least one basic Latin letter. An icon font fails the
/// first (Material Icons maps lowercase letters for its ligatures, but no
/// space), so it never becomes a generic family.
fn sets_latin_text(font_bytes: &[u8], index: u32) -> bool {
    use skrifa::MetadataProvider;

    ::skrifa::FontRef::from_index(font_bytes, index).is_ok_and(|font| {
        let charmap = font.charmap();
        let maps = |ch: char| {
            charmap
                .map(ch)
                .is_some_and(|gid| gid != skrifa::GlyphId::NOTDEF)
        };
        maps(' ') && ('A'..='Z').chain('a'..='z').any(maps)
    })
}

/// Whether fontique finds a family in `blob`, asked of a scratch collection
/// that shares nothing.
fn measures_a_family(blob: &parley::fontique::Blob<u8>) -> bool {
    let mut scratch = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
        shared: false,
        system_fonts: false,
    });
    !scratch.register_fonts(blob.clone(), None).is_empty()
}

/// A collection and its generation, as a cached measurement records them.
///
/// Holds the collection weakly: the allocation outlives the key, so another
/// collection can never take its address and match a stale key, and the key
/// keeps no faces alive.
#[derive(Clone)]
pub(crate) struct FontsKey {
    collection: Weak<FontCollectionInner>,
    generation: u64,
}

impl FontsKey {
    /// Whether both keys name the same collection at the same generation.
    pub(crate) fn matches(&self, other: &Self) -> bool {
        self.generation == other.generation && Weak::ptr_eq(&self.collection, &other.collection)
    }
}

impl fmt::Debug for FontsKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontsKey")
            .field("collection", &self.collection.as_ptr())
            .field("generation", &self.generation)
            .finish()
    }
}

impl FontCollectionInner {
    /// Builds the collection unshared, so no step takes fontique's shared
    /// mutex, and shares it last: it starts at generation zero whatever it
    /// holds.
    fn build(host: Option<&HostFaces>, registration: Registration) -> Self {
        use parley::fontique::{Collection, CollectionOptions, SourceCache};

        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        #[cfg(any(
            feature = "bundled-fonts",
            feature = "material-icons",
            feature = "cupertino-icons"
        ))]
        register_embedded_faces(&mut collection);
        if let Some(host) = host {
            // A private build starts at generation zero whatever it holds,
            // so whether the feed changed anything does not matter here.
            let _changed = feed_host_faces(&mut collection, host, registration);
        }
        collection.make_shared();
        Self {
            generation: AtomicU64::new(0),
            collection,
            source_cache: SourceCache::new_shared(),
            reported_icon_faces: AtomicU8::new(0),
            #[cfg(any(test, feature = "testing"))]
            host_fed: AtomicBool::new(host.is_some()),
        }
    }
}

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
            let mut order = FallbackOrder {
                fonts: self.fonts,
                locale: locale.clone(),
            };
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
        let order = FallbackOrder { fonts, locale };
        order.fonts.feed_shared(&faces);
        order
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

/// The host's faces as a [`HostFontFeed`] delivered them, kept so that a
/// later collection is built from them without scanning the host again.
///
/// A development restart builds a fresh collection for the later
/// application (ADR-0393 §4): the collection is add-only, so a face the
/// earlier application registered would otherwise stay resolvable. The
/// host's faces do not change across a restart, so the fresh one takes the
/// faces the feed found rather than a new scan, and shows the host's
/// families from its first frame.
///
/// A clone is the same cache. `Send` and `Sync`: the feed fills it on its
/// own thread.
#[derive(Clone)]
#[expect(
    clippy::disallowed_types,
    reason = "off the text path (ADR-0416 §3): taken by the host feed once as it lands and by a development restart, never while measuring, shaping or painting"
)]
pub struct HostFaceCache(Arc<Mutex<CacheState>>);

enum CacheState {
    /// The feed has not landed: it feeds this collection when it does.
    #[cfg_attr(
        not(feature = "bundled-fonts"),
        expect(
            dead_code,
            reason = "without bundled faces the feed lands before `with_host_feed` returns"
        )
    )]
    Waiting(FontCollection),
    /// What the feed delivered, and the locale its fallback order is for.
    Delivered {
        faces: Arc<HostFaces>,
        locale: String,
        /// The host's own fallback answer, where the feed asked for it only
        /// after the faces were fed (without `bundled-fonts`, the faces are
        /// fed before `with_host_feed` returns): a fresh collection installs
        /// it as the feed did. `None` where `faces` carries it.
        answer: Option<SystemFallback>,
    },
}

impl HostFaceCache {
    #[expect(
        clippy::disallowed_types,
        reason = "the cache's own lock, off the text path (ADR-0416 §3)"
    )]
    fn holding(state: CacheState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }

    #[cfg(feature = "bundled-fonts")]
    fn waiting(fonts: FontCollection) -> Self {
        Self::holding(CacheState::Waiting(fonts))
    }

    #[cfg(not(feature = "bundled-fonts"))]
    fn delivered(faces: Arc<HostFaces>, locale: String) -> Self {
        Self::holding(CacheState::Delivered {
            faces,
            locale,
            answer: None,
        })
    }

    /// Keeps the host's fallback answer the feed installed after the faces.
    #[cfg(any(test, not(feature = "bundled-fonts")))]
    fn answered(&self, system: SystemFallback) {
        let mut state = self.0.lock();
        if let CacheState::Delivered { answer, .. } = &mut *state {
            *answer = Some(system);
        }
    }

    /// A fresh collection, and the fallback order that writes it.
    ///
    /// Once the feed has landed it holds [`FontCollection::new`]'s faces and
    /// then the host's faces, generics and fallback lists the feed delivered,
    /// as [`FontCollection::with_host_fonts`] adds them; the order returned
    /// is for the host's locale when the feed ran, and whoever served the
    /// earlier collection's order takes it on. That parses every font file
    /// the feed found again, without the scan.
    ///
    /// Before the feed has landed it is [`FontCollection::new`]'s
    /// collection, which the feed feeds instead of the collection it was
    /// built with: the order is then the one [`HostFontFeed::run`] returns,
    /// and `None` here.
    #[must_use]
    pub fn collection(&self) -> (FontCollection, Option<FallbackOrder>) {
        let delivered = {
            let mut state = self.0.lock();
            match &mut *state {
                CacheState::Waiting(target) => {
                    let fonts = FontCollection::new();
                    *target = fonts.clone();
                    return (fonts, None);
                }
                CacheState::Delivered {
                    faces,
                    locale,
                    answer,
                } => (Arc::clone(faces), locale.clone(), answer.clone()),
            }
        };
        let (faces, locale, answer) = delivered;
        let fonts = FontCollection(Arc::new(FontCollectionInner::build(
            Some(&faces),
            Registration::TrialRead,
        )));
        let mut order = FallbackOrder {
            fonts: fonts.clone(),
            locale,
        };
        if let Some(answer) = answer {
            // Before anyone reads the collection: the generation it raises
            // announces nothing.
            let _changed = order.set_system_fallback(&answer);
        }
        (fonts, Some(order))
    }

    /// Keeps what the feed delivered, and returns the collection it feeds.
    fn deliver(&self, faces: Arc<HostFaces>, locale: String) -> FontCollection {
        let mut state = self.0.lock();
        let delivered = CacheState::Delivered {
            faces,
            locale,
            answer: None,
        };
        match std::mem::replace(&mut *state, delivered) {
            CacheState::Waiting(target) => target,
            CacheState::Delivered { .. } => {
                unreachable!("BUG: a cache is delivered by the one feed it was built with")
            }
        }
    }
}

impl fmt::Debug for HostFaceCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let delivered = matches!(*self.0.lock(), CacheState::Delivered { .. });
        f.debug_struct("HostFaceCache")
            .field("delivered", &delivered)
            .finish()
    }
}

impl FontCollection {
    /// Adds `host`'s faces to this shared collection, one source per
    /// registration, and raises the generation once if the feed changed the
    /// collection. A feed that unwinds raises it too: what it added before
    /// the panic is not left unannounced.
    fn feed_shared(&self, host: &HostFaces) {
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
        landed.announce = feed_host_faces(&mut collection, host, Registration::TrialRead);
    }
}

/// The one writer of a host-fed collection's fallback order, which its
/// [`HostFontFeed`] hands on when it has run: the rescan entry point
/// (ADR-0271 §4).
///
/// Not `Clone`, and its install takes `&mut self`: one collection has one
/// feed and so one of these, so two installs never interleave their
/// per-script writes, with no lock on the text path (ADR-0416 §3). `Send`:
/// the platform layer keeps it on the thread it asks the host from.
#[derive(Debug)]
pub struct FallbackOrder {
    fonts: FontCollection,
    /// The locale of the order installed last.
    locale: String,
}

impl FallbackOrder {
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
        use super::fallback_chain::{FallbackChain, install_into, resolve};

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
        let changed = install_into(
            &FallbackChain::platform(&system.locale),
            &order,
            &mut collection,
        );
        announce.announce = changed;
        drop(announce);
        self.locale.clone_from(&system.locale);
        changed
    }
}

/// How [`feed_host_faces`] registers each source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Registration {
    /// Each source is registered directly.
    Direct,
    /// Each source is first read on a scratch collection, where a panic
    /// poisons nothing, and is skipped if that read panics or finds no
    /// family: on the shared collection, under fontique's lock, and on a
    /// restart's collection, built from sources a feed may have skipped.
    TrialRead,
}

/// Adds `host`'s faces, generics and fallback order to `collection`.
///
/// A source that names a family the collection holds when the feed starts,
/// and under [`Registration::TrialRead`] every source,
/// is read on a scratch collection and joins only when each of its faces
/// does: a face of the embedded Roboto joins at SemiBold or heavier with a
/// width, style and weight the bundle lacks (ADR-0451), and a face of a
/// family the application registered never joins. A source of an icon
/// family FLUI embeds
/// ([`EMBEDDED_ICON_FAMILIES`]) is left out
/// whether or not this build holds that face: an icon's glyph comes from the
/// face FLUI pins or from the application's `register_font`, never from a
/// copy the host happens to have (ADR-0397 §2).
/// Each source is registered on its own, so on a shared collection
/// fontique's lock is held for one file at a time. A generic the collection
/// already binds keeps its binding (with `bundled-fonts`, Roboto keeps every
/// one); an unbound generic binds to the host's family for it when the
/// collection then holds that family.
///
/// Returns whether the collection changed: a source was registered, a
/// generic bound, or a fallback list rewritten with a different order.
#[tracing::instrument(skip_all, fields(sources = host.sources.len()))]
#[expect(
    clippy::disallowed_types,
    reason = "keyed by names or paths that come from font files and font directories, so the table keeps SipHash's random seed against chosen collisions"
)]
fn feed_host_faces(
    collection: &mut parley::fontique::Collection,
    host: &HostFaces,
    registration: Registration,
) -> bool {
    use std::collections::HashMap;

    use parley::fontique::GenericFamily;

    use super::fallback_chain::{install_into, resolve};

    let mut held: HashMap<String, HeldFamily> = HashMap::new();
    let names: Vec<String> = collection.family_names().map(str::to_owned).collect();
    for name in names {
        let family = collection
            .family_by_name(&name)
            .map_or(HeldFamily::Closed, |family| HeldFamily::of(family.fonts()));
        held.insert(name.to_lowercase(), family);
    }
    for name in EMBEDDED_ICON_FAMILIES {
        held.insert(name.to_lowercase(), HeldFamily::Closed);
    }
    let mut fed = 0_usize;
    let mut bound = false;
    for source in &host.sources {
        let names_held = source
            .families
            .iter()
            .any(|family| held.contains_key(&family.to_lowercase()));
        // A trial read, and the read of a source the scan names under a held
        // family, gives the faces fontique itself finds: a face that names a
        // held family only there is judged too.
        let faces = if names_held || registration == Registration::TrialRead {
            match read_faces(&source.data) {
                Some(faces) if !faces.is_empty() => Some(faces),
                Some(_) => {
                    tracing::debug!(source = ?source.data, "a host font source holds no family; skipped");
                    continue;
                }
                None => continue,
            }
        } else {
            None
        };
        if let Some(faces) = &faces
            && !faces.iter().all(|face| face.joins(&held))
        {
            continue;
        }
        register_source(collection, &source.data);
        fed += 1;
        for face in faces.into_iter().flatten() {
            if let Some(HeldFamily::Embedded(attributes)) = held.get_mut(&face.family) {
                attributes.push(face.attributes);
            }
        }
    }

    for (generic, name) in [
        (GenericFamily::SansSerif, &host.sans_serif),
        (GenericFamily::SystemUi, &host.sans_serif),
        (GenericFamily::Serif, &host.serif),
        (GenericFamily::Monospace, &host.monospace),
        (GenericFamily::Cursive, &host.cursive),
        (GenericFamily::Fantasy, &host.fantasy),
    ] {
        if collection.generic_families(generic).next().is_some() {
            continue;
        }
        if let Some(id) = collection.family_id(name) {
            collection.set_generic_families(generic, std::iter::once(id));
            bound = true;
        }
    }
    let order = resolve(&host.system, collection);
    let reordered = install_into(&host.chain, &order, collection);
    // The span above records how long the feed took; no clock is read here,
    // since `std::time::Instant` panics on wasm32-unknown-unknown.
    tracing::debug!(
        sources = fed,
        "fed the host's faces into the font collection"
    );
    fed > 0 || bound || reordered
}

/// Registers one source's faces on `collection`. A file that cannot be read
/// adds nothing.
fn register_source(collection: &mut parley::fontique::Collection, data: &HostData) {
    use parley::fontique::Blob;

    match data {
        HostData::Path(path) => collection.load_fonts_from_paths([path.as_path()]),
        HostData::Blob(bytes) => {
            collection.register_fonts(Blob::new(Arc::clone(bytes)), None);
        }
    }
}

/// What a family the collection holds when a feed starts already serves, for
/// a host face of the same family to join it.
enum HeldFamily {
    /// Every face is a text face this build embeds (the bundled Roboto):
    /// a host face joins when it is SemiBold (600) or heavier and its width,
    /// style and weight (a variable face's default instance's) are none of
    /// these. A weight synthetic bold would otherwise draw takes the host's
    /// designed face, and text below SemiBold stays the bundle's on every host
    /// (ADR-0451).
    Embedded(Vec<parley::fontique::Attributes>),
    /// A family with a face the application registered, which keeps the
    /// faces it chose, or an icon family FLUI embeds: no host face joins. A
    /// family is judged when the feed starts: one the application registers
    /// after the feed landed joins the faces already fed.
    Closed,
}

impl HeldFamily {
    fn of(fonts: &[parley::fontique::FontInfo]) -> Self {
        let embedded = |font: &parley::fontique::FontInfo| is_embedded_text_face(font.source());
        if fonts.is_empty() || !fonts.iter().all(embedded) {
            return Self::Closed;
        }
        Self::Embedded(fonts.iter().map(attributes_of).collect())
    }
}

/// Whether `source` holds the bytes of a text face this build embeds,
/// compared by content: a `const`'s address is not one address.
fn is_embedded_text_face(source: &parley::fontique::SourceInfo) -> bool {
    #[cfg(feature = "bundled-fonts")]
    if let parley::fontique::SourceKind::Memory(blob) = source.kind() {
        return blob.data() == crate::fonts::ROBOTO_REGULAR;
    }
    let _ = source;
    false
}

/// One face a host source holds, as a scratch read found it.
struct HostFace {
    /// The face's family name, lowercased as the feed's table keys it.
    family: String,
    attributes: parley::fontique::Attributes,
}

impl HostFace {
    /// Whether this face may join `held`: its family is not held, or is a
    /// [`HeldFamily::Embedded`] it adds a SemiBold or heavier face to.
    #[expect(
        clippy::disallowed_types,
        reason = "the feed's table, keyed by family names that come from font files"
    )]
    fn joins(&self, held: &std::collections::HashMap<String, HeldFamily>) -> bool {
        match held.get(&self.family) {
            None => true,
            Some(HeldFamily::Closed) => false,
            Some(HeldFamily::Embedded(attributes)) => {
                self.attributes.weight.value() >= crate::glyphs::Synthesis::BOLD_THRESHOLD
                    && !attributes.contains(&self.attributes)
            }
        }
    }
}

fn attributes_of(font: &parley::fontique::FontInfo) -> parley::fontique::Attributes {
    parley::fontique::Attributes::new(font.width(), font.style(), font.weight())
}

/// The faces `data` holds, read on a scratch collection that shares nothing.
/// A read that panics answers `None`: under the shared collection's lock the
/// same panic would poison it, and every UI runtime would panic at its next
/// query.
fn read_faces(data: &HostData) -> Option<Vec<HostFace>> {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0287: a panicking font read answers no instead of poisoning the shared lock"
    )]
    let read = catch_unwind(AssertUnwindSafe(|| {
        let mut scratch = parley::fontique::Collection::new(parley::fontique::CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        register_source(&mut scratch, data);
        let names: Vec<String> = scratch.family_names().map(str::to_owned).collect();
        let mut faces = Vec::new();
        for name in names {
            let Some(family) = scratch.family_by_name(&name) else {
                continue;
            };
            faces.extend(family.fonts().iter().map(|font| HostFace {
                family: name.to_lowercase(),
                attributes: attributes_of(font),
            }));
        }
        faces
    }));
    if read.is_err() {
        tracing::warn!(source = ?data, "a host font source panicked when read; skipped");
    }
    read.ok()
}

/// Every generic family a style can name, `system-ui` included.
const GENERICS: [parley::fontique::GenericFamily; 6] = {
    use parley::fontique::GenericFamily;
    [
        GenericFamily::SansSerif,
        GenericFamily::Serif,
        GenericFamily::Monospace,
        GenericFamily::Cursive,
        GenericFamily::Fantasy,
        GenericFamily::SystemUi,
    ]
};

/// Binds `family` to every generic family of `collection` that is bound to
/// nothing.
fn bind_unbound_generics(
    collection: &mut parley::fontique::Collection,
    family: parley::fontique::FamilyId,
) {
    for generic in GENERICS {
        if collection.generic_families(generic).next().is_none() {
            collection.set_generic_families(generic, std::iter::once(family));
        }
    }
}

/// The families of the icon faces FLUI embeds under `material-icons` and
/// `cupertino-icons`. A host feed never supplies one (ADR-0397 §2), so without
/// its feature the family is the application's to register.
const EMBEDDED_ICON_FAMILIES: [&str; 2] = [EMBEDDED_ICON_FACES[0].0, EMBEDDED_ICON_FACES[1].0];

/// Each embedded icon family with the facade feature that brings its face
/// (ADR-0397 §3).
const EMBEDDED_ICON_FACES: [(&str, &str); 2] = [
    ("Material Icons", "material-icons"),
    ("CupertinoIcons", "cupertino-icons"),
];

impl FontCollection {
    /// Reports, once per collection and family, that a style names an icon
    /// family FLUI embeds under a feature this collection does not hold,
    /// naming the feature. `holds` says whether the collection has `family`;
    /// it is asked only until the family has been reported.
    ///
    /// Any other family is not this method's to judge: a collection does not
    /// know which faces an application registered by name.
    pub(crate) fn report_missing_icon_face(&self, family: &str, holds: impl FnOnce() -> bool) {
        let Some(index) = EMBEDDED_ICON_FACES
            .iter()
            .position(|(icon_family, _)| *icon_family == family)
        else {
            return;
        };
        let bit = 1_u8 << index;
        if self.0.reported_icon_faces.load(Ordering::Relaxed) & bit != 0 || holds() {
            return;
        }
        if self.0.reported_icon_faces.fetch_or(bit, Ordering::Relaxed) & bit == 0 {
            let feature = EMBEDDED_ICON_FACES[index].1;
            tracing::warn!(
                family,
                feature,
                "no face for the icon family {family:?} in this font collection: an icon no other family \
                 of its style has draws as .notdef; \
                 turn on the `{feature}` feature, or register the face with `register_font`"
            );
        }
    }
}

/// Registers the faces this build embeds (`crate::fonts`).
///
/// With `bundled-fonts` it also binds every generic family to Roboto and
/// makes Roboto every script's fallback: fontique has no last resort past a
/// style's families and its script's fallbacks, so without the fallback a
/// glyph the style's family lacks (a Cyrillic letter in an icon font) would
/// measure and paint as `.notdef`. A host feed replaces the fallbacks with
/// the host's order, which ends in Roboto too (`install_into`).
#[cfg(any(
    feature = "bundled-fonts",
    feature = "material-icons",
    feature = "cupertino-icons"
))]
fn register_embedded_faces(collection: &mut parley::fontique::Collection) {
    use parley::fontique::Blob;

    let mut register =
        |bytes: &'static [u8]| collection.register_fonts(Blob::new(Arc::new(bytes)), None);
    #[cfg(feature = "bundled-fonts")]
    let roboto: Vec<_> = register(crate::fonts::ROBOTO_REGULAR)
        .into_iter()
        .map(|(family, _)| family)
        .collect();
    #[cfg(feature = "material-icons")]
    register(crate::fonts::MATERIAL_ICONS_REGULAR);
    #[cfg(feature = "cupertino-icons")]
    register(crate::fonts::CUPERTINO_ICONS);
    #[cfg(feature = "bundled-fonts")]
    {
        use parley::fontique::FallbackKey;

        for generic in GENERICS {
            collection.set_generic_families(generic, roboto.iter().copied());
        }
        for script in super::fallback_chain::fontique_scripts() {
            collection.set_fallbacks(FallbackKey::new(script, None), roboto.iter().copied());
        }
    }
}

impl Default for FontCollection {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FontCollection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontCollection")
            .field("id", &Arc::as_ptr(&self.0))
            .finish_non_exhaustive()
    }
}

/// How many moderate trims a loaded font file may go unused before one drops it.
const TRIM_MAX_AGE: u64 = 4;

/// A measurement's resolved spans: each one's text and its style merged
/// over its ancestors', in order. They stay on the heap, one span too: a span is
/// a few hundred bytes, a measurement hands its spans on several times, and the
/// context keeps their room for the next one ([`TextContext::keep_spans`]).
pub(crate) type AuthoredSpans = Vec<(String, Option<crate::typography::TextStyle>)>;

/// The room of span text [`TextContext::keep_spans`] keeps between
/// measurements: a paragraph of a few lines fits.
pub(crate) const SPARE_SPAN_TEXT: usize = 4096;

/// The spans [`TextContext::keep_spans`] keeps room for after a longer text: what a
/// `Vec` takes for its first, so that a long paragraph of a few spans asks the heap for
/// their texts alone.
pub(crate) const SPARE_SPANS: usize = 4;

/// One UI runtime's text service: Parley's font and layout contexts over a clone
/// of the app's [`FontCollection`].
///
/// Owner-thread state, used through `&mut`. It is `Send`, so a UI runtime can be
/// built on one thread and run on another, and it holds no lock: two UI runtimes
/// shape at the same time without waiting on each other.
pub struct TextContext {
    pub(crate) fonts: FontCollection,
    /// How many measurements this context was lent for; read by tests
    /// through `testing::text_context_lends`.
    #[cfg(any(test, feature = "testing"))]
    lent: u64,
    pub(crate) font_ctx: parley::FontContext,
    pub(crate) layout_ctx: parley::LayoutContext<Unpainted>,
    /// The buffers a text is laid out in when its painter gives none: the painter keeps a copy
    /// that fits, and they stay for the next text.
    pub(crate) working_layout: parley::Layout<Unpainted>,
    /// The style properties of the paragraph being shaped, its root's and then
    /// each span's in order; empty between shapings, which keep its capacity.
    pub(crate) style_scratch: Vec<parley::StyleProperty<'static, Unpainted>>,
    /// Each span of the paragraph being shaped: its byte range and where its
    /// properties end in `style_scratch`; empty between shapings.
    pub(crate) span_scratch: Vec<(std::ops::Range<usize>, usize)>,
    /// The spans the last measurement resolved, given back with their styles
    /// dropped ([`Self::keep_spans`]): the next one copies its spans' texts into
    /// their room.
    spare_spans: AuthoredSpans,
    /// The room a paragraph of several spans has its text joined in before it
    /// is shared ([`Self::joined_text`]); empty between shapings.
    text_scratch: String,
    /// Paragraphs laid out before, by everything they were laid out from, at
    /// the collection's current generation (`parley_text::shape_cache`).
    pub(crate) shape_cache: crate::parley_text::ShapeCache,
    /// How many times this context has shaped spans, a paragraph its cache
    /// held not counted; read by tests through `testing::text_context_shapings`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) shaped: u64,
    /// How many times this context has broken text it had shaped into lines
    /// again; read by tests through `testing::text_context_rebreaks`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) rebroken: u64,
}

impl TextContext {
    /// A context over `fonts`: it sees every face registered on the
    /// collection, before or after this call.
    #[must_use]
    pub fn new(fonts: &FontCollection) -> Self {
        Self {
            fonts: fonts.clone(),
            #[cfg(any(test, feature = "testing"))]
            lent: 0,
            font_ctx: parley::FontContext {
                collection: fonts.0.collection.clone(),
                source_cache: fonts.0.source_cache.clone(),
            },
            layout_ctx: parley::LayoutContext::new(),
            working_layout: parley::Layout::default(),
            style_scratch: Vec::new(),
            span_scratch: Vec::new(),
            spare_spans: AuthoredSpans::new(),
            text_scratch: String::new(),
            shape_cache: crate::parley_text::ShapeCache::default(),
            #[cfg(any(test, feature = "testing"))]
            shaped: 0,
            #[cfg(any(test, feature = "testing"))]
            rebroken: 0,
        }
    }

    /// The spans the last measurement gave back, for the next one to resolve
    /// its spans into ([`Self::keep_spans`]); empty when none were kept.
    pub(crate) fn spare_spans(&mut self) -> AuthoredSpans {
        std::mem::take(&mut self.spare_spans)
    }

    /// Keep `spans`, a measurement's resolved spans, for the next measurement
    /// to copy its spans' texts into. Their styles are dropped now; their texts
    /// are kept while they hold no more than [`SPARE_SPAN_TEXT`] bytes of room
    /// between them, so one long paragraph's text does not stay held. Past that
    /// the room of [`SPARE_SPANS`] spans is kept.
    pub(crate) fn keep_spans(&mut self, mut spans: AuthoredSpans) {
        if spans.iter().map(|(text, _)| text.capacity()).sum::<usize>() > SPARE_SPAN_TEXT {
            spans.clear();
            spans.shrink_to(SPARE_SPANS);
        }
        for (text, style) in &mut spans {
            text.clear();
            *style = None;
        }
        self.spare_spans = spans;
    }

    /// `spans`' texts, one after another, in the one allocation the shaping
    /// and every paragraph painted from it share. A paragraph of several spans
    /// joins them in the context's room first, kept while it is no larger
    /// than [`SPARE_SPAN_TEXT`]; an empty text allocates nothing.
    pub(crate) fn joined_text(
        &mut self,
        spans: &[(String, Option<crate::typography::TextStyle>)],
    ) -> Arc<str> {
        let shared = |text: &str| {
            if text.is_empty() {
                Arc::default()
            } else {
                Arc::from(text)
            }
        };
        if let [(only, _)] = spans {
            return shared(only);
        }
        // The room is kept empty, so it holds only these spans.
        let mut joined = std::mem::take(&mut self.text_scratch);
        joined.extend(spans.iter().map(|(text, _)| text.as_str()));
        let text = shared(&joined);
        if joined.capacity() <= SPARE_SPAN_TEXT {
            joined.clear();
            self.text_scratch = joined;
        }
        text
    }

    /// The collection this context was built from.
    #[must_use]
    pub fn fonts(&self) -> &FontCollection {
        &self.fonts
    }

    /// Give back what shaping can rebuild: the layout scratch buffers, the
    /// laid-out paragraphs the context keeps, and the loaded font files
    /// nothing holds.
    ///
    /// [`Moderate`](MemoryPressureLevel::Moderate) drops the scratch buffers,
    /// the kept paragraphs and the font files not used for a while.
    /// [`Critical`](MemoryPressureLevel::Critical) drops every font file as
    /// well. A face a [`FontRegistry`](crate::glyphs::FontRegistry) holds keeps
    /// its data and its keys; a face nothing holds loads again, under a new
    /// blob id, on its next use.
    pub fn reclaim(&mut self, level: MemoryPressureLevel) {
        self.layout_ctx = parley::LayoutContext::new();
        self.working_layout = parley::Layout::default();
        self.style_scratch = Vec::new();
        self.span_scratch = Vec::new();
        self.spare_spans = AuthoredSpans::new();
        self.text_scratch = String::new();
        self.shape_cache.clear();
        match level {
            MemoryPressureLevel::Moderate => self.font_ctx.source_cache.prune(TRIM_MAX_AGE, false),
            _ => self.font_ctx.source_cache.prune(0, true),
        }
    }

    /// Lets go of the laid-out paragraphs nothing shows, past as many as the context keeps for a page
    /// that comes back. For the end of a frame's layout, and for when the painters of a tree go: until
    /// it is called the context may keep as many as it did in all the last time, since the texts of a
    /// page taken away are nobody's before those of the page shown in its place are taken back.
    pub fn trim(&mut self) {
        self.shape_cache.trim();
    }

    /// Records one measurement made through this context. Counted only in
    /// test builds, where it shows which context a layout measured on.
    #[inline]
    #[cfg_attr(
        not(any(test, feature = "testing")),
        expect(clippy::unused_self, reason = "only test builds count the loans")
    )]
    pub(crate) fn note_lent(&mut self) {
        #[cfg(any(test, feature = "testing"))]
        {
            self.lent += 1;
        }
    }

    /// How many measurements this context was lent for.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn lends(&self) -> u64 {
        self.lent
    }
}

impl fmt::Debug for TextContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextContext")
            .field("fonts", &self.fonts)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use parley::fontique::{FallbackKey, GenericFamily, Script};

    use super::super::fallback_chain::FallbackChain;
    use super::super::host::{HostData, HostFaces, HostSource};
    use super::{
        CacheState, FontCollection, FontCollectionInner, HeldFamily, HostFaceCache,
        MemoryPressureLevel, Registration, TextContext, read_faces,
    };
    use crate::parley_text::ParagraphSpec;
    use crate::typography::{TextOverflow, TextStyle};
    use flui_foundation::TextDirection;

    fn owned(texts: &[&str]) -> Vec<(String, Option<TextStyle>)> {
        texts
            .iter()
            .map(|text| ((*text).to_owned(), None))
            .collect()
    }

    /// A joined text is the spans' texts one after another; several spans
    /// are joined in the context's room, which is kept empty for the next
    /// shaping while it is small, and dropped past that and by a reclaim.
    #[test]
    fn a_context_joins_span_texts_in_room_it_keeps_while_small() {
        let mut ctx = TextContext::new(&FontCollection::new());
        assert_eq!(&*ctx.joined_text(&owned(&["Some words"])), "Some words");
        assert_eq!(
            ctx.text_scratch.capacity(),
            0,
            "one span is shared without the room"
        );
        assert_eq!(&*ctx.joined_text(&owned(&["Some ", "words"])), "Some words");
        assert_eq!(ctx.text_scratch, "");
        assert!(ctx.text_scratch.capacity() > 0, "the room is kept");
        let empty = ctx.joined_text(&[]);
        assert_eq!(&*empty, "");
        for spans in [owned(&[""]), owned(&["", ""])] {
            assert!(
                Arc::ptr_eq(&ctx.joined_text(&spans), &empty),
                "an empty text is the shared empty one, allocated by none"
            );
        }

        let limit = super::SPARE_SPAN_TEXT;
        let half = "a".repeat(limit / 2);
        ctx.joined_text(&owned(&[&half, &half]));
        assert!(
            ctx.text_scratch.capacity() >= limit / 2,
            "room up to the limit is kept"
        );
        let long = "a".repeat(limit);
        assert_eq!(ctx.joined_text(&owned(&[&long, "b"])).len(), limit + 1);
        assert_eq!(
            ctx.text_scratch.capacity(),
            0,
            "a long text's room is not kept"
        );

        ctx.joined_text(&owned(&["Some ", "words"]));
        ctx.reclaim(MemoryPressureLevel::Moderate);
        assert_eq!(ctx.text_scratch.capacity(), 0, "a reclaim drops the room");
    }

    const ROBOTO: &[u8] = include_bytes!("../../assets/fonts/Roboto-Regular.ttf");
    const PROBE_MONO: &[u8] = include_bytes!("../../assets/fonts/probe-mono-100.ttf");

    /// A collection holding no face and binding no generic: what
    /// `FontCollection::new` builds without `bundled-fonts`, which this
    /// crate's own tests always enable.
    fn unbundled() -> FontCollection {
        use parley::fontique::{Collection, CollectionOptions, SourceCache};

        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        collection.make_shared();
        FontCollection(Arc::new(FontCollectionInner {
            generation: std::sync::atomic::AtomicU64::new(0),
            collection,
            source_cache: SourceCache::new_shared(),
            reported_icon_faces: std::sync::atomic::AtomicU8::new(0),
            host_fed: std::sync::atomic::AtomicBool::new(false),
        }))
    }

    /// On a collection that starts with no face, text naming no family
    /// measures in the first registered family that can set Latin text: it
    /// measures nothing before the registration and four of the probe's
    /// one-em `A`s after it. An icon font registered first binds nothing, so
    /// Roboto registered after it still takes the generics and unstyled
    /// `home` measures in Roboto, not as the icon font's ligature. Fails if
    /// registration leaves the generics unbound, or binds them to whichever
    /// family came first.
    mod unbound_generics {
        use super::{
            FontCollection, PROBE_MONO, ParagraphSpec, ROBOTO, TextContext, TextDirection,
            TextStyle, unbundled,
        };

        const MATERIAL_ICONS: &[u8] =
            include_bytes!("../../assets/fonts/MaterialIcons-Regular.ttf");

        fn width(fonts: &FontCollection, text: &str) -> f64 {
            let spans: Vec<(String, Option<TextStyle>)> = vec![(text.to_owned(), None)];
            TextContext::new(fonts)
                .shape(&ParagraphSpec {
                    font_weight_adjustment: 0,
                    spans: &spans,
                    default_style: None,
                    font_size: 20.0,
                    max_width: None,
                    min_width: 0.0,
                    text_align: crate::typography::TextAlign::Start,
                    line_height: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    wrap: true,
                    overflow: crate::typography::TextOverflow::Visible,
                    max_height: None,
                })
                .expect("valid fixture shapes")
                .metrics()
                .width
        }

        fn a_registered_text_family_serves_the_generics() {
            let fonts = unbundled();
            assert!(
                width(&fonts, "AAAA").abs() < 1e-3,
                "no face measures nothing, got {}",
                width(&fonts, "AAAA")
            );

            fonts
                .register_font(PROBE_MONO)
                .expect("the probe face loads");
            assert!(
                (width(&fonts, "AAAA") - 80.0).abs() < 1e-3,
                "unstyled text measures in the probe, got {}",
                width(&fonts, "AAAA")
            );
        }

        fn an_icon_font_registered_first_leaves_the_generics_to_a_text_face() {
            let fonts = unbundled();
            fonts
                .register_font(MATERIAL_ICONS)
                .expect("the icon face loads");
            fonts.register_font(ROBOTO).expect("Roboto loads");
            let roboto_only = unbundled();
            roboto_only.register_font(ROBOTO).expect("Roboto loads");
            let (got, roboto) = (width(&fonts, "home"), width(&roboto_only, "home"));
            assert!(
                roboto > 1.0 && (got - roboto).abs() < 1e-3,
                "unstyled text measures in Roboto ({roboto}), not the icon font, got {got}"
            );
        }

        #[test]
        fn unbound_generics() {
            let cases: &[(&str, fn())] = &[
                (
                    "a_registered_text_family_serves_the_generics",
                    a_registered_text_family_serves_the_generics,
                ),
                (
                    "an_icon_font_registered_first_leaves_the_generics_to_a_text_face",
                    an_icon_font_registered_first_leaves_the_generics_to_a_text_face,
                ),
            ];
            let failed: Vec<&str> = cases
                .iter()
                .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
                .map(|(name, _)| *name)
                .collect();
            assert!(
                failed.is_empty(),
                "unbound_generics: failing cases: {failed:?}"
            );
        }
    }

    const PROBE_SANS: &[u8] = include_bytes!("../../assets/fonts/probe-sans-400.ttf");

    /// A font's bytes with the family names (name IDs 1 and 16) rewritten to
    /// `family` and, when given, the `OS/2` weight class set to `weight`.
    /// Checksums are left stale, which neither fontique nor skrifa checks.
    fn renamed(bytes: &[u8], family: &str, weight: Option<u16>) -> Vec<u8> {
        let mut out = bytes.to_vec();
        let be16 =
            |data: &[u8], at: usize| usize::from(u16::from_be_bytes([data[at], data[at + 1]]));
        let table = |data: &[u8], tag: &[u8; 4]| {
            (0..be16(data, 4))
                .map(|index| 12 + index * 16)
                .find(|&record| &data[record..record + 4] == tag)
                .map(|record| {
                    u32::from_be_bytes([
                        data[record + 8],
                        data[record + 9],
                        data[record + 10],
                        data[record + 11],
                    ]) as usize
                })
                .expect("the probe face has the table")
        };
        let name = table(&out, b"name");
        let storage = name + be16(&out, name + 4);
        for index in 0..be16(&out, name + 2) {
            let record = name + 6 + index * 12;
            if !matches!(be16(&out, record + 6), 1 | 16) {
                continue;
            }
            let encoded: Vec<u8> = if be16(&out, record) == 1 {
                family.bytes().collect()
            } else {
                family.encode_utf16().flat_map(u16::to_be_bytes).collect()
            };
            assert!(encoded.len() <= be16(&out, record + 8), "the new name fits");
            let at = storage + be16(&out, record + 10);
            out[at..at + encoded.len()].copy_from_slice(&encoded);
            let length = u16::try_from(encoded.len()).expect("a short name");
            out[record + 8..record + 10].copy_from_slice(&length.to_be_bytes());
        }
        if let Some(weight) = weight {
            let os2 = table(&out, b"OS/2");
            out[os2 + 4..os2 + 6].copy_from_slice(&weight.to_be_bytes());
        }
        out
    }

    /// A font file that is gone by the time the collection reads it is
    /// skipped, and the feed still completes: the other sources are added,
    /// the generics the collection already binds (the bundled Roboto) keep
    /// their binding though the host names another family for them, and the
    /// host's fallback order is installed, ending in the sans-serif family.
    /// Fails if the feed rebinds a bound generic, stops at the missing file,
    /// or skips the fallback order.
    #[test]
    fn a_missing_path_is_skipped_and_the_feed_completes() {
        const PROBE: &str = "FLUI Probe Mono";
        let host = HostFaces {
            sources: vec![
                HostSource {
                    data: HostData::Path("no/such/dir/ghost-face.ttf".into()),
                    families: vec!["Ghost Family".to_owned()],
                },
                HostSource {
                    data: HostData::Blob(Arc::new(PROBE_MONO)),
                    families: vec![PROBE.to_owned()],
                },
            ],
            sans_serif: PROBE.to_owned(),
            serif: "Ghost Family".to_owned(),
            monospace: PROBE.to_owned(),
            cursive: PROBE.to_owned(),
            fantasy: PROBE.to_owned(),
            chain: FallbackChain::from_lists(&[PROBE], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let mut collection =
            FontCollectionInner::build(Some(&host), Registration::Direct).collection;

        let probe = collection
            .family_id(PROBE)
            .expect("the readable source is fed");
        let roboto = collection.family_id("Roboto").expect("Roboto is bundled");
        assert!(collection.family_id("Ghost Family").is_none());
        for generic in [
            GenericFamily::SansSerif,
            GenericFamily::SystemUi,
            GenericFamily::Monospace,
            GenericFamily::Serif,
        ] {
            assert_eq!(
                collection.generic_families(generic).collect::<Vec<_>>(),
                [roboto],
                "{generic:?} keeps the bundled Roboto"
            );
        }
        assert_eq!(
            collection
                .fallback_families(FallbackKey::new(Script::from_bytes(*b"Latn"), None))
                .collect::<Vec<_>>(),
            [probe, roboto],
            "the host's order is installed, ending in the sans-serif family"
        );
        assert_eq!(
            collection
                .generic_families(GenericFamily::Emoji)
                .collect::<Vec<_>>(),
            [probe]
        );
    }

    /// A host source that panics when read is skipped by the off-thread
    /// feed, which goes on: the source after it is fed, the generation rises
    /// once, a context still shapes and a later registration succeeds; a
    /// restart's collection built from the same sources skips it too.
    /// Fails without the trial read: the panic then happens under fontique's
    /// shared lock, which it poisons, so the feed stops there and every
    /// later query or registration on the collection panics, and a restart's
    /// rebuild panics every time.
    #[test]
    fn a_source_that_panics_is_skipped_and_the_collection_stays_usable() {
        struct Unreadable;

        impl AsRef<[u8]> for Unreadable {
            #[expect(clippy::panic, reason = "a read that panics is the failure under test")]
            fn as_ref(&self) -> &[u8] {
                panic!("a font source that panics when read")
            }
        }

        const PROBE: &str = "FLUI Probe Mono";
        let host = HostFaces {
            sources: vec![
                HostSource {
                    data: HostData::Blob(Arc::new(Unreadable)),
                    families: vec!["Unreadable Family".to_owned()],
                },
                HostSource {
                    data: HostData::Blob(Arc::new(PROBE_MONO)),
                    families: vec![PROBE.to_owned()],
                },
            ],
            sans_serif: PROBE.to_owned(),
            serif: PROBE.to_owned(),
            monospace: PROBE.to_owned(),
            cursive: PROBE.to_owned(),
            fantasy: PROBE.to_owned(),
            chain: FallbackChain::from_lists(&[PROBE], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let (fonts, _unused) = FontCollection::with_host_feed();
        let before = fonts.generation();

        let fed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fonts.feed_shared(&host)));

        assert!(fed.is_ok(), "the feed contains the source's panic");
        assert!(fonts.holds(PROBE), "the source after it is fed");
        assert_eq!(fonts.generation(), before + 1);
        let spans: Vec<(String, Option<TextStyle>)> = vec![("Shaped".to_owned(), None)];
        let width = TextContext::new(&fonts)
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                default_style: None,
                font_size: 20.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .metrics()
            .width;
        assert!(width > 1.0, "a context still shapes, got {width}");
        assert_eq!(fonts.register_font(ROBOTO), Ok(()));

        // A restart's collection is built from the same sources, the one the
        // feed skipped included, and skips it too.
        let cache = HostFaceCache::holding(CacheState::Delivered {
            faces: Arc::new(host),
            locale: "en-US".to_owned(),
            answer: None,
        });
        let rebuilt = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| cache.collection()));
        let (fresh, _order) = rebuilt.expect("the rebuild skips the source that panics");
        assert!(fresh.holds(PROBE), "the source after it is held");
    }

    /// A collection from the cache holds the host's answer the feed kept
    /// (without the bundled faces the feed asks for it after it fed the
    /// faces), and installing it writes the answer's locale. Fails if the
    /// cache drops the answer, so a restart's order loses the host's
    /// fallback.
    #[test]
    fn a_collection_from_the_cache_holds_the_hosts_answer() {
        const ANSWERED: &str = "x-flui-probe";
        let host = HostFaces {
            sources: Vec::new(),
            sans_serif: String::new(),
            serif: String::new(),
            monospace: String::new(),
            cursive: String::new(),
            fantasy: String::new(),
            chain: FallbackChain::from_lists(&[], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let cache = HostFaceCache::holding(CacheState::Delivered {
            faces: Arc::new(host),
            locale: "en-US".to_owned(),
            answer: None,
        });
        cache.answered(crate::SystemFallback::none(ANSWERED));

        let (_fresh, order) = cache.collection();

        let order = order.expect("a delivered cache hands its order on");
        assert_eq!(order.locale(), ANSWERED);
    }

    /// A host never supplies an icon family FLUI embeds, whether this build
    /// holds that face or not: its "Material Icons" and "CupertinoIcons" are
    /// left out, and a text family beside them is fed. Without the feature
    /// the family is then absent; with it, it holds the embedded face alone.
    /// The families are spelled here, not taken from the feed's own list, so
    /// a name dropped from or misspelt in that list fails its row.
    #[test]
    fn a_host_never_supplies_an_icon_family_flui_embeds() {
        const PROBE: &str = "FLUI Probe Sans";
        const ICONS: [(&str, bool); 2] = [
            ("Material Icons", cfg!(feature = "material-icons")),
            ("CupertinoIcons", cfg!(feature = "cupertino-icons")),
        ];
        let source = |family: &str| HostSource {
            data: HostData::Blob(Arc::new(renamed(PROBE_SANS, family, None))),
            families: vec![family.to_owned()],
        };
        let host = HostFaces {
            sources: ICONS
                .iter()
                .map(|&(family, _)| source(family))
                .chain(std::iter::once(source(PROBE)))
                .collect(),
            sans_serif: PROBE.to_owned(),
            serif: PROBE.to_owned(),
            monospace: PROBE.to_owned(),
            cursive: PROBE.to_owned(),
            fantasy: PROBE.to_owned(),
            chain: FallbackChain::from_lists(&[PROBE], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let faces_of = |fonts: &FontCollection, family: &str| {
            let mut collection = fonts.0.collection.clone();
            collection
                .family_id(family)
                .and_then(|id| collection.family(id))
                .map_or(0, |family| family.fonts().len())
        };
        let fed = FontCollection(Arc::new(FontCollectionInner::build(
            Some(&host),
            Registration::Direct,
        )));
        assert_eq!(faces_of(&fed, PROBE), 1, "the text family is fed");
        for (family, embeds) in ICONS {
            assert_eq!(
                faces_of(&fed, family),
                usize::from(embeds),
                "`{family}` holds the face this build embeds and no host copy"
            );
        }
    }

    /// A host face joins a held family only when every face of it is one
    /// this build embeds: the bundled Roboto at 400 takes a host Bold, and a
    /// "Roboto" at 400 from other bytes, as an application registers one,
    /// takes none. Fails if a family the application registered opens: the
    /// host's Bold then replaces the application's emboldened Regular.
    #[cfg(feature = "bundled-fonts")]
    #[test]
    #[expect(
        clippy::disallowed_types,
        reason = "the feed's table type, keyed by family names that come from font files"
    )]
    fn only_a_family_this_build_embeds_takes_a_host_face() {
        use parley::fontique::Blob;

        let held_as = |blob: Blob<u8>| {
            let mut scratch =
                parley::fontique::Collection::new(parley::fontique::CollectionOptions {
                    shared: false,
                    system_fonts: false,
                });
            scratch.register_fonts(blob, None);
            let family = scratch
                .family_by_name("Roboto")
                .expect("the face registers as Roboto");
            std::collections::HashMap::from([("roboto".to_owned(), HeldFamily::of(family.fonts()))])
        };
        let bold = read_faces(&HostData::Blob(Arc::new(renamed(
            PROBE_SANS,
            "Roboto",
            Some(700),
        ))))
        .expect("the renamed face reads");
        assert_eq!(bold.len(), 1, "the probe holds one face");
        assert!(
            bold[0].joins(&held_as(Blob::new(Arc::new(crate::fonts::ROBOTO_REGULAR)))),
            "a host Bold did not join the embedded Roboto"
        );
        assert!(
            !bold[0].joins(&held_as(Blob::new(Arc::new(renamed(
                PROBE_SANS, "Roboto", None
            ))))),
            "a host Bold joined a Roboto the application registered"
        );
    }

    /// A host face joins the bundled Roboto only at SemiBold or heavier with
    /// a weight the bundle lacks, and only once per weight: a host whose
    /// "Roboto" is another face at 300, 400, 500, 700 (twice, from two
    /// files) and as a variable face is fed. "Roboto", sans-serif and a style
    /// naming no family measure "ABoo" (the probe's letters) at 300, 400 and
    /// 500 as on a bundled-only collection, and at 700 on the first host Bold,
    /// not emboldened. Fails if a host face below SemiBold or the variable
    /// copy joins (the light rows then measure in the host face), if the 700
    /// face is skipped (700 then paints the bundled Regular emboldened), or if
    /// the second Bold joins too (it is matched first and 700 measures in it).
    #[cfg(feature = "bundled-fonts")]
    #[test]
    fn a_host_face_joins_a_bundled_family_with_a_weight_it_lacks() {
        use crate::typography::FontWeight;

        const PROBE_VARIABLE: &[u8] = include_bytes!("../../assets/fonts/probe-variable-wght.ttf");
        let host = |sources: Vec<Vec<u8>>| HostFaces {
            sources: sources
                .into_iter()
                .map(|bytes| HostSource {
                    data: HostData::Blob(Arc::new(bytes)),
                    families: vec!["Roboto".to_owned()],
                })
                .collect(),
            sans_serif: "Roboto".to_owned(),
            serif: "Roboto".to_owned(),
            monospace: "Roboto".to_owned(),
            cursive: "Roboto".to_owned(),
            fantasy: "Roboto".to_owned(),
            chain: FallbackChain::from_lists(&["Roboto"], &[]),
            system: crate::SystemFallback::none("en-US"),
        };
        let every = host(vec![
            renamed(PROBE_SANS, "Roboto", Some(300)),
            renamed(PROBE_SANS, "Roboto", None),
            renamed(PROBE_SANS, "Roboto", Some(500)),
            renamed(PROBE_SANS, "Roboto", Some(700)),
            renamed(PROBE_MONO, "Roboto", Some(700)),
            renamed(PROBE_VARIABLE, "Roboto", None),
        ]);
        let first_bold = host(vec![renamed(PROBE_SANS, "Roboto", Some(700))]);
        let bundled = FontCollection::new();
        // (width, the weight synthetic bold adds to each run)
        let shape = |fonts: &FontCollection, family: Option<&str>, weight: FontWeight| {
            let style = TextStyle {
                font_family: family.map(Into::into),
                font_weight: Some(weight),
                ..TextStyle::default()
            };
            let spans: Vec<(String, Option<TextStyle>)> = vec![("ABoo".to_owned(), Some(style))];
            let layout = TextContext::new(fonts)
                .shape(&ParagraphSpec {
                    font_weight_adjustment: 0,
                    spans: &spans,
                    default_style: None,
                    font_size: 20.0,
                    max_width: None,
                    min_width: 0.0,
                    text_align: crate::typography::TextAlign::Start,
                    line_height: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    wrap: true,
                    overflow: TextOverflow::Visible,
                    max_height: None,
                })
                .expect("valid fixture shapes");
            let emboldened: Vec<u16> = layout
                .to_shaped()
                .runs()
                .map(|run| run.synthesis().embolden_weight)
                .collect();
            (layout.metrics().width, emboldened)
        };
        let mut failures = Vec::new();
        for registration in [Registration::Direct, Registration::TrialRead] {
            let build = |faces: &HostFaces| {
                FontCollection(Arc::new(FontCollectionInner::build(
                    Some(faces),
                    registration,
                )))
            };
            let (fed, one_bold) = (build(&every), build(&first_bold));
            for family in [Some("Roboto"), Some("sans-serif"), None] {
                for weight in [FontWeight::W300, FontWeight::W400, FontWeight::W500] {
                    let (got, want) =
                        (shape(&fed, family, weight), shape(&bundled, family, weight));
                    if (got.0 - want.0).abs() > 1e-6 {
                        failures.push(format!(
                            "{registration:?} {family:?} at {weight:?}: {} wide, bundled {}",
                            got.0, want.0
                        ));
                    }
                }
                let (host_bold, first, bundled_bold) = (
                    shape(&fed, family, FontWeight::W700),
                    shape(&one_bold, family, FontWeight::W700),
                    shape(&bundled, family, FontWeight::W700),
                );
                if host_bold.1 != [0]
                    || (host_bold.0 - first.0).abs() > 1e-6
                    || (host_bold.0 - bundled_bold.0).abs() < 1e-3
                {
                    failures.push(format!(
                        "{registration:?} {family:?} at 700: {} wide, emboldened by {:?}; \
                         the first host Bold is {} wide, the bundled Regular emboldened {}",
                        host_bold.0, host_bold.1, first.0, bundled_bold.0
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A collection over Roboto loaded from a file of its own, so one arm's blob
    /// is not reachable from another's source cache.
    fn file_backed_roboto(arm: &str) -> (FontCollection, std::path::PathBuf) {
        use parley::fontique::{Collection, CollectionOptions, SourceCache};

        let path = std::env::temp_dir().join(format!(
            "flui-prune-roboto-{arm}-{}-{:?}.ttf",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&path, ROBOTO).expect("the temp dir is writable");
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        collection.load_fonts_from_paths([path.as_path()]);
        collection.make_shared();
        let fonts = FontCollection(Arc::new(FontCollectionInner {
            generation: std::sync::atomic::AtomicU64::new(0),
            collection,
            source_cache: SourceCache::new_shared(),
            reported_icon_faces: std::sync::atomic::AtomicU8::new(0),
            host_fed: std::sync::atomic::AtomicBool::new(false),
        }));
        (fonts, path)
    }

    /// The key of the face `ctx` shapes "Hamburg" in, registering it when a
    /// registry is given.
    fn roboto_face(
        ctx: &mut TextContext,
        registry: Option<&mut crate::glyphs::FontRegistry>,
    ) -> crate::glyphs::FaceKey {
        let style = TextStyle {
            font_family: Some("Roboto".into()),
            ..TextStyle::default()
        };
        let spans: Vec<(String, Option<TextStyle>)> = vec![("Hamburg".to_owned(), Some(style))];
        let paragraph = ctx
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: crate::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: TextOverflow::Visible,
                max_height: None,
            })
            .expect("valid fixture shapes")
            .to_shaped();
        let run = paragraph.runs().next().expect("Roboto shapes a run");
        if let Some(registry) = registry {
            registry.prepare_run(&run).expect("Roboto registers");
        }
        run.face().key()
    }

    /// A critical trim gives back the font files nothing holds and a moderate
    /// one keeps the ones just used; either way the next shape works.
    #[test]
    fn trimming_gives_back_unheld_font_files_by_level() {
        for (level, reloads) in [
            (MemoryPressureLevel::Moderate, false),
            (MemoryPressureLevel::Critical, true),
        ] {
            let (fonts, path) = file_backed_roboto(&format!("trim-{level:?}"));
            let mut ctx = TextContext::new(&fonts);
            let before = roboto_face(&mut ctx, None);
            ctx.reclaim(level);
            let after = roboto_face(&mut ctx, None);
            let _ = std::fs::remove_file(&path);
            assert_eq!(before != after, reloads, "{level:?}");
        }
    }

    /// Keys stay equal across a source-cache prune while a registry holds
    /// the face's blob (ADR-0416 §5): fontique keeps a file-backed blob only
    /// weakly, so without a holder a prune drops it, the next shape loads
    /// the file again under a new blob id, and every key naming the old id
    /// changes. The arm without a registry shows the prune does that here.
    #[test]
    fn a_held_blob_keeps_its_keys_across_a_prune() {
        use crate::glyphs::FontRegistry;

        // The prune a critical reclaim runs, with the layout context and the spare
        // layout it drops: under Parley 0.14 they keep the blob alive.
        let pruned = |ctx: &mut TextContext| ctx.reclaim(MemoryPressureLevel::Critical);

        let (fonts, path) = file_backed_roboto("held");
        let mut ctx = TextContext::new(&fonts);
        let mut registry = FontRegistry::new();
        let held = roboto_face(&mut ctx, Some(&mut registry));
        pruned(&mut ctx);
        let again = roboto_face(&mut ctx, None);
        let _ = std::fs::remove_file(&path);

        let (fonts, path) = file_backed_roboto("control");
        let mut control = TextContext::new(&fonts);
        let first = roboto_face(&mut control, None);
        pruned(&mut control);
        let reloaded = roboto_face(&mut control, None);
        let _ = std::fs::remove_file(&path);

        assert_eq!(
            held, again,
            "a blob the registry holds keeps its id, so its keys stay equal"
        );
        assert!(registry.contains_face(held));
        assert_ne!(
            first, reloaded,
            "precondition: without a holder the prune reloads the file under a new id"
        );
    }

    /// Registration adds a face to the collection alone: measurement, paint
    /// and carets all read the layout shaped on it. Driven on a host scan of
    /// the test's own, over a database holding Roboto alone.
    mod registration_contract {
        use super::super::super::host::HostFonts;
        use super::super::FontCollection;
        use super::{PROBE_MONO, ROBOTO};

        const PROBE: &str = "FLUI Probe Mono";

        fn host() -> HostFonts {
            let mut db = fontdb::Database::new();
            db.load_font_data(ROBOTO.to_vec());
            HostFonts::from_database(db, "en-US")
        }

        /// A face registered on a collection fed from a host scan reaches
        /// the collection, whose generation rises by one. Fails if
        /// registration skips the collection.
        fn a_registration_reaches_the_collection() {
            let fonts = FontCollection::with_host_fonts(&host());
            let before = fonts.generation();
            assert!(!fonts.holds(PROBE));

            assert_eq!(
                fonts.register_font(PROBE_MONO),
                Ok(()),
                "the probe face loads"
            );

            assert!(fonts.holds(PROBE), "the collection holds the face");
            assert_eq!(fonts.generation(), before + 1);
        }

        /// Bytes with no face are refused and move nothing. Fails if a
        /// refused registration bumps the generation, which would lay out
        /// every UI runtime's text again for nothing.
        fn bytes_with_no_face_are_refused() {
            let fonts = FontCollection::with_host_fonts(&host());
            let before = fonts.generation();

            for bytes in [&b"not a font"[..], &[]] {
                assert!(fonts.register_font(bytes).is_err());
                assert!(FontCollection::check_font(bytes).is_err());
            }

            assert_eq!(fonts.generation(), before);
        }

        /// The probe face with its `cmap` table hidden (its tag renamed in
        /// the table directory): it parses as a font, but fontique finds no
        /// family in it.
        fn probe_without_cmap() -> Vec<u8> {
            let mut bytes = PROBE_MONO.to_vec();
            let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
            let record = (0..tables)
                .map(|table| 12 + table * 16)
                .find(|&record| &bytes[record..record + 4] == b"cmap");
            assert!(record.is_some(), "the probe face has a cmap table");
            if let Some(record) = record {
                bytes[record] = b'z';
            }
            bytes
        }

        /// Bytes that parse as a font but hold no family the collection can
        /// measure are refused, by `check_font` too, and move nothing.
        fn bytes_with_no_family_are_refused() {
            let fonts = FontCollection::with_host_fonts(&host());
            let before = fonts.generation();
            let bytes = probe_without_cmap();

            assert!(FontCollection::check_font(&bytes).is_err());
            assert!(fonts.register_font(bytes).is_err());

            assert!(!fonts.holds(PROBE));
            assert_eq!(fonts.generation(), before);
        }

        /// A collection fed from no host scan registers too.
        fn a_bundled_only_collection_registers() {
            let fonts = FontCollection::new();

            assert_eq!(
                fonts.register_font(PROBE_MONO),
                Ok(()),
                "the probe face loads"
            );

            assert!(fonts.holds(PROBE));
            assert_eq!(fonts.generation(), 1);
        }

        #[test]
        fn registration_contract() {
            let cases: &[(&str, fn())] = &[
                (
                    "a_registration_reaches_the_collection",
                    a_registration_reaches_the_collection,
                ),
                (
                    "bytes_with_no_face_are_refused",
                    bytes_with_no_face_are_refused,
                ),
                (
                    "bytes_with_no_family_are_refused",
                    bytes_with_no_family_are_refused,
                ),
                (
                    "a_bundled_only_collection_registers",
                    a_bundled_only_collection_registers,
                ),
            ];
            let failed: Vec<&str> = cases
                .iter()
                .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
                .map(|(name, _)| *name)
                .collect();
            assert!(
                failed.is_empty(),
                "registration_contract: failing cases: {failed:?}"
            );
        }
    }

    /// The family rule (`resolve_families`) over what a collection holds,
    /// and what it keeps out of a shaped run (ADR-0505).
    mod family_resolution {
        use std::sync::Arc;

        use parley::fontique::{Blob, Collection, CollectionOptions};

        use super::super::super::fallback_chain::FallbackChain;
        use super::super::super::font_resolve::{Family, resolve_families};
        use super::super::super::host::{HostData, HostFaces, HostSource};
        use super::super::{FontCollection, FontCollectionInner, Registration, TextContext};
        use super::ROBOTO;
        use crate::parley_text::{ParagraphSpec, holds_exactly};
        use crate::typography::{FontFamilyName, TextStyle};
        use flui_foundation::TextDirection;

        const MATERIAL_ICONS: &[u8] =
            include_bytes!("../../assets/fonts/MaterialIcons-Regular.ttf");
        /// Maps only `U+0020`, at 1.3 em, as family `FLUI Decoy Emoji` with
        /// "Emoji" in its PostScript name (`tools/decoy-face/generate.py`).
        const DECOY_WIDE_SPACE: &[u8] = include_bytes!("../../assets/fonts/decoy-wide-space.ttf");

        /// A collection holding exactly `faces`.
        fn holding(faces: &[&'static [u8]]) -> Collection {
            let mut collection = Collection::new(CollectionOptions {
                shared: false,
                system_fonts: false,
            });
            for bytes in faces {
                collection.register_fonts(Blob::new(Arc::new(*bytes)), None);
            }
            collection
        }

        fn chained(family: &str, chain: &[&str]) -> TextStyle {
            TextStyle {
                font_family: Some(family.into()),
                font_family_fallback: chain.iter().copied().collect(),
                ..TextStyle::default()
            }
        }

        /// The families each style is shaped with, in order: those of its own name and its chain
        /// that are held or generic. A held family that sets no Latin (Material Icons) keeps its
        /// chain behind it, and so does a generic; absent names, and a held family spelled in
        /// another case, are left out. A style of which nothing is held has the sans-serif
        /// generic, and one that names no family has it ahead of its chain.
        fn a_style_resolves_by_the_family_rule() {
            let mut collection = holding(&[ROBOTO, MATERIAL_ICONS]);
            let (roboto, icons) = (
                FontFamilyName::from("Roboto"),
                FontFamilyName::from("Material Icons"),
            );
            let (roboto, icons) = (Family::Name(&roboto), Family::Name(&icons));
            let unnamed = TextStyle {
                font_family: None,
                ..chained("", &["Absent", "Material Icons"])
            };
            let rows: [(TextStyle, &[Family<'_>]); 11] = [
                (TextStyle::default(), &[Family::SansSerif]),
                (unnamed, &[Family::SansSerif, icons]),
                (chained("Roboto", &[]), &[roboto]),
                (chained("roboto", &[]), &[Family::SansSerif]),
                (chained("material icons", &["Material Icons"]), &[icons]),
                (
                    chained("CupertinoSystemText", &["-apple-system", "Material Icons"]),
                    &[icons],
                ),
                (
                    chained(
                        "CupertinoSystemText",
                        &["-apple-system", "monospace", "Roboto"],
                    ),
                    &[Family::Monospace, roboto],
                ),
                (
                    chained("Nothing Carries This", &["system-ui"]),
                    &[Family::SansSerif],
                ),
                (chained("Material Icons", &["Roboto"]), &[icons, roboto]),
                (
                    chained("serif", &["Material Icons"]),
                    &[Family::Serif, icons],
                ),
                (chained("Nothing Carries This", &["Roboto"]), &[roboto]),
            ];
            for (style, expected) in rows {
                let got: Vec<_> = resolve_families(
                    style.font_family.as_ref(),
                    style.font_family_fallback.as_slice(),
                    |name| holds_exactly(&mut collection, name),
                )
                .collect();
                assert_eq!(got, expected, "{style:?}");
            }
        }

        /// A style naming a family the collection lacks never takes its space
        /// from an emoji face (issue #927). On a collection fed from a host
        /// whose only listed fallback family is its emoji face (the host
        /// shape of issue #927), ahead of Roboto, `"Ao Bo"`
        /// styled `CupertinoSystemText` shapes letters and space in one face,
        /// the space under half an em. Fails if the family reaches Parley
        /// unresolved: Parley then walks the fallback order per cluster, and
        /// the space, which the decoy maps, lands in it at 1.3 em while the
        /// letters fall through to Roboto.
        fn a_missing_family_never_takes_its_space_from_an_emoji_face() {
            const SIZE: f32 = 32.0;
            let host = HostFaces {
                sources: vec![
                    HostSource {
                        data: HostData::Blob(Arc::new(ROBOTO)),
                        families: vec!["Roboto".to_owned()],
                    },
                    HostSource {
                        data: HostData::Blob(Arc::new(DECOY_WIDE_SPACE)),
                        families: vec!["FLUI Decoy Emoji".to_owned()],
                    },
                ],
                sans_serif: "Roboto".to_owned(),
                serif: "Roboto".to_owned(),
                monospace: "Roboto".to_owned(),
                cursive: "Roboto".to_owned(),
                fantasy: "Roboto".to_owned(),
                chain: FallbackChain::from_lists(&["FLUI Decoy Emoji"], &[]),
                system: crate::SystemFallback::none("en-US"),
            };
            let fonts = FontCollection(Arc::new(FontCollectionInner::build(
                Some(&host),
                Registration::Direct,
            )));
            let style = TextStyle {
                font_family: Some("CupertinoSystemText".into()),
                ..TextStyle::default()
            };
            let spans: Vec<(String, Option<TextStyle>)> = vec![("Ao Bo".to_owned(), Some(style))];
            let paragraph = TextContext::new(&fonts)
                .shape(&ParagraphSpec {
                    font_weight_adjustment: 0,
                    spans: &spans,
                    default_style: None,
                    font_size: SIZE,
                    max_width: None,
                    min_width: 0.0,
                    text_align: crate::typography::TextAlign::Start,
                    line_height: None,
                    direction: TextDirection::Ltr,
                    max_lines: None,
                    wrap: true,
                    overflow: crate::typography::TextOverflow::Visible,
                    max_height: None,
                })
                .expect("valid fixture shapes")
                .to_shaped();
            let glyphs: Vec<_> = paragraph
                .runs()
                .flat_map(|run| {
                    let face = run.face().key();
                    run.glyphs().iter().map(move |glyph| (face, *glyph))
                })
                .collect();
            assert_eq!(glyphs.len(), 5, "one glyph per character: {glyphs:?}");
            assert!(
                glyphs
                    .iter()
                    .all(|(face, glyph)| glyph.id != 0 && *face == glyphs[0].0),
                "letters and space shape in one face, none as .notdef: {glyphs:?}"
            );
            let space_em = (glyphs[3].1.x - glyphs[2].1.x) / SIZE;
            assert!(
                space_em < 0.5,
                "a space of {space_em} em is a foreign face's advance, not a text face's"
            );
        }

        #[test]
        fn family_resolution() {
            let cases: &[(&str, fn())] = &[
                (
                    "a_style_resolves_by_the_family_rule",
                    a_style_resolves_by_the_family_rule,
                ),
                (
                    "a_missing_family_never_takes_its_space_from_an_emoji_face",
                    a_missing_family_never_takes_its_space_from_an_emoji_face,
                ),
            ];
            let failed: Vec<&str> = cases
                .iter()
                .filter(|(_, case)| std::panic::catch_unwind(*case).is_err())
                .map(|(name, _)| *name)
                .collect();
            assert!(
                failed.is_empty(),
                "family_resolution: failing cases: {failed:?}"
            );
        }
    }
}
