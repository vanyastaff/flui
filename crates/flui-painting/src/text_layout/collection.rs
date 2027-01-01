//! The app's font collection (ADR-0416 §2, §7).
//!
//! One [`FontCollection`] serves the app: every UI runtime builds its own
//! [`TextContext`](super::TextContext) from it, and a face registered on the collection reaches
//! every context built from it, including ones built earlier. The collection
//! offers no way to remove a face, so a glyph key that names a
//! face never outlives it (ADR-0416 §2); a face it writes itself (ADR-0644) gives way to a larger one that
//! has all its glyphs under the same numbers.
//!
//! No FLUI lock guards a read of it. The collection is fontique's shared mode:
//! a registration writes under fontique's own mutex and bumps a version, and
//! each context re-reads the data on its next query after a bump, one atomic
//! load otherwise.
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

mod embedded;
mod fallback_order;
mod host_face_cache;
mod host_faces;
mod host_feed;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::fmt;
#[cfg(any(test, feature = "testing"))]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

pub use self::fallback_order::FallbackOrder;
pub use self::host_face_cache::HostFaceCache;
pub use self::host_feed::HostFontFeed;

use self::embedded::bind_unbound_generics;
#[cfg(any(
    feature = "bundled-fonts",
    feature = "material-icons",
    feature = "cupertino-icons"
))]
use self::embedded::register_embedded_faces;
use self::host_faces::{Registration, feed_host_faces};
use super::drawn_faces::{DrawnFaces, SeenClusters};
use super::fallback_chain::{Han, HostHan};
use super::host::{HostFaces, HostFonts};
use super::registered_faces::RegisteredFaces;
use crate::error::RegisterFontError;
use crate::glyphs::HostGlyphs;

/// The app's font collection: shared, passed explicitly, its faces never taken away.
///
/// A clone is the same collection ([`FontCollection::ptr_eq`]). Built once by
/// the composition root and handed to every UI runtime, which shapes through a
/// [`TextContext`](super::TextContext) of its own.
#[derive(Clone)]
pub struct FontCollection(Arc<FontCollectionInner>);

struct FontCollectionInner {
    /// Bumped once per registration that added a face; a measurement
    /// cached against an older value is stale.
    generation: AtomicU64,
    /// fontique's collection in shared mode. It never scans the host itself:
    /// host faces come from a [`HostFonts`] scan.
    collection: parley::fontique::Collection,
    /// Whose Han faces the default lists of the collection start with.
    host_han: HostHan,
    /// The families `register_font` added, which end the fallback lists.
    registered: RegisteredFaces,
    /// The faces written for the host to draw, where it draws any (ADR-0644).
    drawn: DrawnFaces,
    /// One source cache shared by every context built from the collection.
    source_cache: parley::fontique::SourceCache,
    /// One bit per icon face of [`embedded`]'s table whose absence from this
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

    /// Has `host` draw the characters no face of the page has: a character is looked for in every face of
    /// this collection first, and one that none has is measured and drawn by `host` (ADR-0644).
    ///
    /// For a platform that draws text but hands out no font files, as a browser. Called once, before a
    /// text is laid out; a second host is not taken.
    pub fn set_host_glyphs(&self, host: Arc<dyn HostGlyphs>) {
        self.0.drawn.set_host(host);
    }

    /// Writes the drawn faces `text`, bold or not, needs, where `seen` does not say they are there.
    pub(super) fn cover(
        &self,
        text: &str,
        is_bold: bool,
        seen: &mut SeenClusters,
        collection: &mut parley::fontique::Collection,
    ) {
        (self.0.drawn).cover(
            text,
            is_bold,
            seen,
            self.generation(),
            collection,
            &self.0.registered,
        );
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

    /// Parley's font context over this collection, which sees every face registered on it.
    pub(super) fn font_context(&self) -> parley::FontContext {
        parley::FontContext {
            collection: self.0.collection.clone(),
            source_cache: self.0.source_cache.clone(),
        }
    }

    /// `collection`, shared, as a font collection at generation zero.
    #[cfg(test)]
    pub(super) fn over(mut collection: parley::fontique::Collection) -> Self {
        collection.make_shared();
        let host_han = HostHan::default();
        Self(Arc::new(FontCollectionInner {
            generation: AtomicU64::new(0),
            collection,
            registered: RegisteredFaces::default(),
            drawn: DrawnFaces::default(),
            source_cache: parley::fontique::SourceCache::new_shared(),
            reported_icon_faces: AtomicU8::new(0),
            host_han,
            host_fed: AtomicBool::new(false),
        }))
    }

    /// The language whose Han faces the default lists start with, where the host names one.
    pub(crate) fn host_han(&self) -> Option<Han> {
        self.0.host_han.get()
    }

    /// How many handles hold this collection: every clone, including the one
    /// inside each [`TextContext`](super::TextContext) built from it.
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
    /// Visible to every [`TextContext`](super::TextContext) built from this collection, including
    /// ones built before the call: each measures, paints and places carets
    /// with it from its next shape. This is the one registration door.
    /// [`Self::generation`] rises by one, which is how a
    /// pipeline learns that text it laid out may measure differently now.
    ///
    /// Text whose style names none of its families uses the font only for characters no earlier face
    /// has: the host's faces and FLUI's come first, and a face with colour glyph tables comes after
    /// the other registered ones, except for emoji. A private character, as an icon is, is drawn only
    /// for text that names the family (ADR-0505).
    ///
    /// Registration goes through a local clone of fontique's collection,
    /// whose shared mode propagates the change. FLUI's one lock is taken as the fallback lists are
    /// written: as text is shaped only where it holds characters a host draws and none was drawn of. Faces are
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
        if !is_registrable(&blob) {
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
        self.0
            .registered
            .add(&mut collection, blob.clone(), families);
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
        let blob = parley::fontique::Blob::new(Arc::new(font_bytes.to_vec()));
        if !is_registrable(&blob) {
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

/// Whether `blob` is a font file an application may register: one with a family, and none that says it is a face
/// FLUI wrote, which would be drawn by the host in place of that face (ADR-0644 §1).
fn is_registrable(blob: &parley::fontique::Blob<u8>) -> bool {
    let of_flui = ::skrifa::Tag::new(&crate::drawn_face::table::TAG);
    let Ok(file) = ::skrifa::raw::FileRef::new(blob.data()) else {
        return false;
    };
    let is_of_flui = |font: ::skrifa::FontRef<'_>| {
        use ::skrifa::raw::TableProvider;

        font.data_for_tag(of_flui).is_some()
    };
    !file.fonts().flatten().any(is_of_flui) && measures_a_family(blob)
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
        let host_han = HostHan::default();
        let registered = RegisteredFaces::default();
        if let Some(host) = host {
            // A private build starts at generation zero whatever it holds,
            // so whether the feed changed anything does not matter here.
            let _changed = feed_host_faces(&mut collection, host, registration, &registered);
            let _changed = host_han.set(host.chain.own_han());
        }
        collection.make_shared();
        Self {
            generation: AtomicU64::new(0),
            collection,
            registered,
            drawn: DrawnFaces::default(),
            source_cache: SourceCache::new_shared(),
            reported_icon_faces: AtomicU8::new(0),
            host_han,
            #[cfg(any(test, feature = "testing"))]
            host_fed: AtomicBool::new(host.is_some()),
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

#[cfg(test)]
mod drawn_face_tests {
    use super::*;
    use crate::drawn_face::DrawnFace;
    use crate::glyphs::HostGlyphStyle;

    #[test]
    fn an_application_registers_no_face_of_the_host() {
        let bytes = DrawnFace::new(HostGlyphStyle::Text, &[]).file();
        let fonts = FontCollection::new();
        assert!(FontCollection::check_font(&bytes).is_err());
        assert!(fonts.register_font(bytes).is_err());
    }
}
