//! The faces and variation instances keys name, held by the raster side.

use rustc_hash::FxHashMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::sync::Arc;

use super::key::{FaceKey, GlyphKey, VariationId};
use super::svg::{SvgGlyphEntry, SvgGlyphs};
use crate::display_list::ShapedRun;
use crate::drawn_face::{DrawnGlyphs, table};
use crate::error::RegisterFaceError;
use crate::styling::Color;

/// A font file's bytes, shared with whoever else holds them.
pub type FontBytes = Arc<dyn AsRef<[u8]> + Send + Sync>;

/// What a run's glyph keys share, resolved against one registry: the face
/// and the interned variation instance. [`FontRegistry::prepare_run`] makes
/// it; [`ShapedRun::placed_glyphs`] keys each glyph with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RunKey {
    pub(crate) face: FaceKey,
    pub(crate) variation: Option<VariationId>,
    pub(crate) has_colr: bool,
    pub(crate) has_svg: bool,
    pub(crate) has_bitmaps: bool,
}

impl RunKey {
    /// Whether the face draws colour glyphs from vectors, which place their
    /// paint at the key's subpixel offset: a bitmap strike does not.
    #[inline]
    #[must_use]
    pub const fn has_vector_color(self) -> bool {
        self.has_colr || self.has_svg
    }

    /// Whether this run's face carries any colour glyph table (`COLR`, `SVG `, or bitmaps).
    ///
    /// When `false`, no glyph in the run is a colour glyph.
    #[inline]
    #[must_use]
    pub const fn has_color(self) -> bool {
        self.has_colr || self.has_svg || self.has_bitmaps
    }

    /// The registered face key for this run.
    #[must_use]
    pub const fn face(self) -> FaceKey {
        self.face
    }

    /// The interned variation instance for this run (`None` = default instance).
    #[must_use]
    pub const fn variation(self) -> Option<VariationId> {
        self.variation
    }
}

/// The faces and variation instances keys name, kept alive by the raster
/// side.
///
/// Append-only: a face registered once stays for the registry's life, so a
/// key naming it never dangles.
#[expect(
    clippy::disallowed_types,
    reason = "interns variation coordinates an application's text styles author, so the table keeps SipHash's random seed against chosen collisions"
)]
pub struct FontRegistry {
    /// This registry's identity, stamped on every [`VariationId`] it mints: a
    /// random 64-bit value, so two registries collide with negligible
    /// probability and no process-wide counter is needed.
    identity: u64,
    faces: FxHashMap<FaceKey, Face>,
    /// The first file of each drawn face, by the number all its files have, and that file for each later one:
    /// a glyph keeps its key as its face grows.
    drawn: FxHashMap<u64, FaceKey>,
    grown_from: FxHashMap<FaceKey, FaceKey>,
    owned_sources: bool,
    /// Interned coordinate sets; a [`VariationId`] is an index into this.
    variations: Vec<Box<[i16]>>,
    variation_ids: std::collections::HashMap<Box<[i16]>, VariationId>,
    /// The faces' SVG glyphs, converted once per glyph (ADR-0476 §4).
    svg_glyphs: SvgGlyphs,
}

enum FaceBytes {
    Shared(FontBytes),
    Owned(Arc<[u8]>),
}

impl AsRef<[u8]> for FaceBytes {
    fn as_ref(&self) -> &[u8] {
        match self {
            Self::Shared(bytes) => (**bytes).as_ref(),
            Self::Owned(bytes) => bytes.as_ref(),
        }
    }
}

/// One registered face and its parsed directory index.
pub(super) struct Face {
    bytes: FaceBytes,
    /// Face index inside `bytes` (0 for standalone TTF/OTF, `0..N` for TTC).
    index: u32,
    /// Stable per-face cache identity `[registry_identity, serial]` so
    /// `FontRasterizer`'s hinting cache reuses `HintingInstance` state across
    /// glyphs of the same face.
    cache_id: [u64; 2],
    /// Whether this face contains a `COLR` table (checked once at registration).
    has_colr: bool,
    /// Whether this face contains an `SVG ` table (checked once at registration).
    has_svg: bool,
    /// Whether this face contains embedded colour bitmap strikes (`CBDT`/`sbix`/`EBDT`).
    has_bitmaps: bool,
    /// Whether its glyphs are the host's to draw (ADR-0644).
    is_drawn: bool,
    /// Whether a glyph's colour paint (`COLR`, else `SVG `) reads the
    /// foreground, per glyph asked about: at most one entry per glyph id of
    /// the face.
    paints_foreground: FxHashMap<u16, bool>,
    /// Whether a glyph draws as a colour image, per glyph asked about: at
    /// most one entry per glyph id of the face.
    color_glyphs: FxHashMap<u16, bool>,
}

impl Face {
    /// Parsed `skrifa::FontRef` view of this face.
    pub(super) fn font_ref(&self) -> Option<skrifa::FontRef<'_>> {
        skrifa::FontRef::from_index(self.bytes.as_ref(), self.index).ok()
    }

    /// Stable cache key for `HintingInstance` reuse.
    pub(super) const fn cache_id(&self) -> [u64; 2] {
        self.cache_id
    }

    /// Whether this face carries a `COLR` vector paint table.
    #[inline]
    pub(super) const fn has_colr(&self) -> bool {
        self.has_colr
    }

    /// Whether this face carries an `SVG ` glyph table.
    #[inline]
    pub(super) const fn has_svg(&self) -> bool {
        self.has_svg
    }

    /// Whether this face carries embedded bitmap strikes.
    #[inline]
    pub(super) const fn has_bitmaps(&self) -> bool {
        self.has_bitmaps
    }

    /// The glyphs of a face the host draws; `None` for a face that has its own.
    pub(super) fn drawn_glyphs(&self) -> Option<DrawnGlyphs<'_>> {
        if !self.is_drawn {
            return None;
        }
        let font = skrifa::FontRef::from_index(self.bytes.as_ref(), self.index).ok()?;
        DrawnGlyphs::read(font.table_data(skrifa::Tag::new(&table::TAG))?.as_bytes())
    }

    /// Whether this face draws any glyph in colour: from `COLR`, `SVG ` or a
    /// bitmap strike.
    const fn has_color(&self) -> bool {
        self.has_colr || self.has_svg || self.has_bitmaps
    }
}

impl Default for FontRegistry {
    #[expect(
        clippy::disallowed_types,
        reason = "interns variation coordinates an application's text styles author, so the table keeps SipHash's random seed against chosen collisions"
    )]
    fn default() -> Self {
        Self {
            // std's randomly keyed hasher over no input: a fresh random value
            // per registry, from state std already keeps.
            identity: RandomState::new().build_hasher().finish(),
            faces: FxHashMap::default(),
            drawn: FxHashMap::default(),
            grown_from: FxHashMap::default(),
            owned_sources: false,
            variations: Vec::new(),
            variation_ids: std::collections::HashMap::new(),
            svg_glyphs: SvgGlyphs::default(),
        }
    }
}

impl FontRegistry {
    /// An empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty registry that copies new faces into concrete owned storage.
    ///
    /// Use for font sources from unloadable images. The source's erased
    /// implementation and backing allocation can retire after registration.
    /// Ordinary registries retain sources so a shaper's weak cache keeps its
    /// blob identity while the registered face remains live.
    #[must_use]
    pub fn with_owned_sources() -> Self {
        Self {
            owned_sources: true,
            ..Self::default()
        }
    }

    /// Adds `face` over `bytes`. Registering a present face again over equal
    /// bytes is a no-op. The default registry retains the source; a registry
    /// constructed with [`Self::with_owned_sources`] copies it on first admission.
    ///
    /// # Errors
    ///
    /// - [`RegisterFaceError::NotAFace`] when `bytes` at `face.index` is not
    ///   a face.
    /// - [`RegisterFaceError::Conflict`] when `face` is already registered
    ///   over different bytes: the key keeps naming the first face, so glyph
    ///   ids of the second are never drawn from the first.
    pub fn register_face(
        &mut self,
        face: FaceKey,
        bytes: FontBytes,
    ) -> Result<(), RegisterFaceError> {
        if self.grown_from.contains_key(&face) {
            return Ok(());
        }
        if let Some(held) = self.faces.get(&face) {
            let (held, new) = (held.bytes.as_ref(), (*bytes).as_ref());
            let same = (held.as_ptr() == new.as_ptr() && held.len() == new.len()) || held == new;
            return if same {
                Ok(())
            } else {
                Err(RegisterFaceError::Conflict)
            };
        }
        let bytes = if self.owned_sources {
            // Retain neither an unloadable image's erased AsRef vtable nor
            // a slice into that image. Ordinary sources keep their blob alive.
            FaceBytes::Owned(Arc::from((*bytes).as_ref()))
        } else {
            FaceBytes::Shared(bytes)
        };
        let Ok(font) = skrifa::FontRef::from_index(bytes.as_ref(), face.index) else {
            return Err(RegisterFaceError::NotAFace);
        };
        let has_colr = skrifa::raw::TableProvider::colr(&font).is_ok();
        let has_svg = skrifa::raw::TableProvider::svg(&font).is_ok();
        let has_bitmaps = !skrifa::MetadataProvider::bitmap_strikes(&font).is_empty();
        let drawn = font.table_data(skrifa::Tag::new(&table::TAG));
        let drawn = drawn.and_then(|data| DrawnGlyphs::read(data.as_bytes()));
        let is_drawn = drawn.is_some();
        if let Some(drawn) = drawn {
            let first = *self.drawn.entry(drawn.lineage()).or_insert(face);
            if let Some(held) = self.faces.get_mut(&first) {
                let count = held.drawn_glyphs().map_or(0, |held| held.count());
                if drawn.count() > count {
                    (held.bytes, held.index) = (bytes, face.index);
                }
                self.grown_from.insert(face, first);
                return Ok(());
            }
        }
        let cache_id = [self.identity, self.faces.len() as u64 + 1];
        self.faces.insert(
            face,
            Face {
                bytes,
                index: face.index,
                cache_id,
                has_colr,
                has_svg,
                has_bitmaps,
                is_drawn,
                paints_foreground: FxHashMap::default(),
                color_glyphs: FxHashMap::default(),
            },
        );
        Ok(())
    }

    /// Registers the face `run` is shaped in, unless it is already, and
    /// interns its variation coordinates: what every glyph key of the run
    /// shares. One hash lookup per run once the face is held.
    ///
    /// # Errors
    ///
    /// As [`Self::register_face`]: the run's blob holds no face at its index,
    /// or another blob was registered under the same key.
    pub fn prepare_run(&mut self, run: &ShapedRun<'_>) -> Result<RunKey, RegisterFaceError> {
        let face = run.face();
        let key = face.key();
        let key = self.first_of(key);
        let (key, has_colr, has_svg, has_bitmaps) = if let Some(registered) = self.faces.get(&key) {
            (
                key,
                registered.has_colr(),
                registered.has_svg(),
                registered.has_bitmaps(),
            )
        } else {
            self.register_face(key, face.blob().bytes().clone())?;
            let key = self.first_of(key);
            let (has_colr, has_svg, has_bitmaps) =
                self.faces.get(&key).map_or((false, false, false), |f| {
                    (f.has_colr(), f.has_svg(), f.has_bitmaps())
                });
            (key, has_colr, has_svg, has_bitmaps)
        };
        Ok(RunKey {
            face: key,
            variation: self.intern_variation(run.coords()),
            has_colr,
            has_svg,
            has_bitmaps,
        })
    }

    /// `key` for a glyph drawn as text in `color`, the run's resolved fill
    /// (its span colour, or the paragraph's where it has none).
    ///
    /// A glyph a colour form of which reads the foreground takes `color` as
    /// its foreground: a `COLR` paint that reads `CPAL` index `0xFFFF`, or an
    /// `SVG ` glyph the subset reads that paints `currentColor`. Both forms
    /// are asked, since the rasterizer draws the `SVG ` glyph wherever the
    /// `COLR` paint draws nothing at a size (its image too large, its graph
    /// failing to walk), so the key holds what either form draws with.
    /// Every other key is returned unchanged: a face without either table, a
    /// glyph that has no colour form or whose forms use only fixed and
    /// palette colours, an `SVG ` glyph drawn as its outline, a face this
    /// registry does not hold. Only a key whose bitmap depends on the colour
    /// changes with it, so a colour animation rasterizes nothing again for
    /// any other glyph. Whether a glyph reads the foreground is found once
    /// per glyph, by a walk of its paint graph and its conversion, and kept
    /// with the face.
    ///
    /// The foreground is `color` made opaque. A renderer multiplies a colour
    /// glyph's image by its fill's alpha, as FLUI's does, so an alpha kept in
    /// the key would weigh the foreground layers twice, and a fade would
    /// rasterize a bitmap per step. For the same reason a text shadow, which
    /// reads the image's alpha alone, keys no foreground: the default one is
    /// opaque too, so its alpha is the same.
    #[must_use]
    pub fn color_glyph_foreground(&mut self, key: GlyphKey, color: Color) -> GlyphKey {
        let Self {
            faces, svg_glyphs, ..
        } = self;
        let Some(face) = faces.get_mut(&key.face()) else {
            return key;
        };
        if !face.has_colr && !face.has_svg {
            return key;
        }
        let glyph = key.glyph_id();
        let paints_foreground = if let Some(paints) = face.paints_foreground.get(&glyph) {
            *paints
        } else {
            let paints = face.font_ref().is_some_and(|font| {
                let colr = face.has_colr
                    && super::colr::has_paint(&font, glyph)
                    && super::colr::paints_foreground(&font, glyph);
                colr || (face.has_svg
                    && svg_glyphs
                        .glyph(key.face(), &font, glyph)
                        .is_some_and(|entry| entry.is_ok_and(|svg| svg.reads_current_color)))
            });
            face.paints_foreground.insert(glyph, paints);
            paints
        };
        if paints_foreground {
            let [red, green, blue, _] = color.to_rgba8();
            key.with_foreground([red, green, blue, u8::MAX])
        } else {
            key
        }
    }

    /// Whether `face` draws glyph `glyph_id` as a colour image: it has a
    /// `COLR` paint, an `SVG ` glyph the subset reads, or an embedded colour
    /// bitmap. `false` for a glyph drawn from its outline and for a face this
    /// registry does not hold. Read from the face's tables once per glyph
    /// and kept with the face, so a renderer routes a colour glyph before it
    /// asks for any key of it; where the image of one key lies is
    /// [`FontRasterizer::color_image`](super::FontRasterizer::color_image).
    #[must_use]
    pub fn is_color_glyph(&mut self, face: FaceKey, glyph_id: u16) -> bool {
        let face_key = self.first_of(face);
        let Self {
            faces, svg_glyphs, ..
        } = self;
        let Some(face) = faces.get_mut(&face_key) else {
            return false;
        };
        if let Some(drawn) = face.drawn_glyphs() {
            let mut room = [0; 4];
            let glyph = drawn.glyph(glyph_id, &mut room);
            return glyph.is_some_and(|glyph| glyph.in_colour);
        }
        if !face.has_color() {
            return false;
        }
        if let Some(known) = face.color_glyphs.get(&glyph_id) {
            return *known;
        }
        let found = face.font_ref().is_some_and(|font| {
            super::color_glyph::is_color_glyph(&font, glyph_id, face.has_colr, face.has_bitmaps)
                || (face.has_svg
                    && svg_glyphs
                        .glyph(face_key, &font, glyph_id)
                        .is_some_and(|entry| entry.is_ok()))
        });
        face.color_glyphs.insert(glyph_id, found);
        found
    }

    /// Glyph `glyph_id` of `face` as an SVG glyph, converted or refused;
    /// `None` for a face without the table, a face this registry does not
    /// hold, or a glyph no document of it covers.
    pub(super) fn svg_glyph(&mut self, face: FaceKey, glyph_id: u16) -> Option<SvgGlyphEntry> {
        let held = self.faces.get(&face)?;
        if !held.has_svg {
            return None;
        }
        let font = held.font_ref()?;
        self.svg_glyphs.glyph(face, &font, glyph_id)
    }

    /// The `SVG ` glyphs refused since the last call, each drawn as its
    /// outline: counted once per entry of the conversion cache.
    pub(super) fn take_svg_glyphs_drawn_as_fallback(&mut self) -> u64 {
        self.svg_glyphs.take_drawn_as_fallback()
    }

    /// Whether `face` is registered.
    #[must_use]
    pub fn contains_face(&self, face: FaceKey) -> bool {
        self.faces.contains_key(&self.first_of(face))
    }

    /// How many faces are registered.
    #[must_use]
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// The id for `coords`: `None` for the default instance (empty or
    /// all-zero coordinates); equal slices share one id.
    #[expect(
        clippy::expect_used,
        reason = "2^32 distinct variation instances in one registry is not a reachable state"
    )]
    pub fn intern_variation(&mut self, coords: &[i16]) -> Option<VariationId> {
        if coords.iter().all(|c| *c == 0) {
            return None;
        }
        if let Some(id) = self.variation_ids.get(coords) {
            return Some(*id);
        }
        let id = VariationId::from_index(self.identity, self.variations.len())
            .expect("BUG: fewer than 2^32 distinct variation instances");
        let coords: Box<[i16]> = coords.into();
        self.variations.push(coords.clone());
        self.variation_ids.insert(coords, id);
        Some(id)
    }

    /// The coordinates `id` was interned from; `None` for an id this registry
    /// did not mint.
    #[must_use]
    pub fn variation(&self, id: VariationId) -> Option<&[i16]> {
        if id.registry() != self.identity {
            return None;
        }
        self.variations.get(id.index()).map(|coords| &**coords)
    }

    /// The key the glyphs of `face` have: its own, or where it is a later file of a drawn face that of the
    /// first.
    fn first_of(&self, face: FaceKey) -> FaceKey {
        self.grown_from.get(&face).copied().unwrap_or(face)
    }

    pub(super) fn face(&self, face: FaceKey) -> Option<&Face> {
        self.faces.get(&self.first_of(face))
    }
}

impl std::fmt::Debug for FontRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontRegistry")
            .field("faces", &self.faces.len())
            .field("variations", &self.variations.len())
            .finish_non_exhaustive()
    }
}
