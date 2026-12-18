//! OpenType `SVG ` glyphs, read by a bounded subset interpreter into the
//! colour-glyph canvas (ADR-0476).
//!
//! A glyph's document is found through the record covering it, refused over
//! [`MAX_SVG_DOCUMENT_BYTES`] as stored, inflated (gzip) into a writer that
//! stops at [`MAX_SVG_INFLATED_BYTES`], and parsed with a node limit of
//! [`MAX_SVG_NODES`] and no DTD (`document`). The element `id="glyphN"` and
//! what it references convert into at most [`MAX_SVG_GLYPH_OPS`] canvas
//! operations within the canvas's layer and clip bounds (`convert`), whose
//! paint stays symbolic until the raster resolves `currentColor` from the
//! key's foreground and a CPAL variable from the face's palette (`raster`).
//! A glyph that uses more than the subset is refused, and the rasterizer
//! draws its outline.

mod convert;
mod document;
mod raster;

use std::sync::Arc;

use lru::LruCache;
use rustc_hash::FxBuildHasher;
use skrifa::FontRef;
use zeno::{Point, Verb};

use super::colr::Affine2d;
use super::key::FaceKey;

pub(super) use raster::{rasterize_svg_glyph, svg_glyph_box};

/// The most bytes a document may take as stored, compressed or not.
pub(crate) const MAX_SVG_DOCUMENT_BYTES: usize = 1 << 20;
/// The most bytes a gzip document may inflate to, checked while inflating.
pub(crate) const MAX_SVG_INFLATED_BYTES: usize = 4 << 20;
/// `roxmltree`'s `nodes_limit` for one document.
pub(crate) const MAX_SVG_NODES: u32 = 20_000;
/// The most canvas operations one glyph converts into.
pub(crate) const MAX_SVG_GLYPH_OPS: usize = 2_048;
/// The most path segments one glyph's operations draw, a `<use>` counted at
/// each use: what bounds the raster's work where the operations do not.
pub(crate) const MAX_SVG_GLYPH_SEGMENTS: usize = 1 << 18;
/// The most `<use>` and gradient references followed one inside another.
pub(crate) const MAX_SVG_USE_DEPTH: usize = 8;
/// The farthest a glyph's geometry may lie from its origin, in font units
/// after its transforms: the range of a `glyf` coordinate.
pub(crate) const MAX_SVG_COORD: f32 = 32_768.0;
/// The converted glyphs (and refusals) kept, least recently used first out.
const MAX_CACHED_SVG_GLYPHS: usize = 512;
/// The inflated document bytes kept, least recently used first out.
const MAX_CACHED_SVG_DOCUMENT_BYTES: usize = 8 << 20;

/// A colour of a glyph's paint, resolved at raster time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SvgColor {
    /// A colour the document names, straight alpha.
    Rgba([u8; 4]),
    /// `currentColor`: the key's foreground.
    CurrentColor,
    /// `var(--colorN, fallback)`: the face's CPAL entry `index`, else
    /// `fallback`.
    Palette { index: u16, fallback: [u8; 4] },
}

/// What a shape is painted with.
#[derive(Clone, Debug)]
pub(crate) enum SvgPaint {
    Color(SvgColor),
    Gradient(Arc<SvgGradient>),
}

impl SvgPaint {
    fn reads_current_color(&self) -> bool {
        match self {
            Self::Color(color) => *color == SvgColor::CurrentColor,
            Self::Gradient(gradient) => gradient
                .stops
                .iter()
                .any(|stop| stop.color == SvgColor::CurrentColor),
        }
    }
}

/// A gradient's geometry, in gradient space.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SvgGradientShape {
    /// From `(x1, y1)` at offset 0 to `(x2, y2)` at offset 1.
    Linear { x1: f32, y1: f32, x2: f32, y2: f32 },
    /// From the focal circle `(fx, fy, fr)` at offset 0 to `(cx, cy, r)` at
    /// offset 1.
    Radial {
        cx: f32,
        cy: f32,
        r: f32,
        fx: f32,
        fy: f32,
        fr: f32,
    },
}

/// How a gradient continues past its ends (`spreadMethod`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SvgSpread {
    Pad,
    Reflect,
    Repeat,
}

/// One stop: its offset in `0..=1`, never below the stop before it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SvgStop {
    pub(crate) offset: f32,
    pub(crate) color: SvgColor,
    pub(crate) opacity: f32,
}

/// A gradient its stops interpolate unpremultiplied, as SVG specifies.
#[derive(Clone, Debug)]
pub(crate) struct SvgGradient {
    pub(crate) shape: SvgGradientShape,
    /// At least two stops; a paint of fewer is converted to a colour.
    pub(crate) stops: Box<[SvgStop]>,
    pub(crate) spread: SvgSpread,
    /// Gradient space to the drawn shape's local space: its bounding box
    /// for `objectBoundingBox`, then its `gradientTransform`.
    pub(crate) to_local: Affine2d,
}

/// A path in a shape's local space, y down.
#[derive(Debug, Default)]
pub(crate) struct SvgPath {
    pub(crate) points: Vec<Point>,
    pub(crate) verbs: Vec<Verb>,
}

impl SvgPath {
    /// The box of its points, `None` for a path without one.
    pub(crate) fn bounds(&self) -> Option<GlyphRect> {
        let mut rect = GlyphRect::EMPTY;
        for point in &self.points {
            rect = rect.include(point.x, point.y);
        }
        rect.is_valid().then_some(rect)
    }
}

/// An axis-aligned box: in glyph space (font units, y down, origin at the
/// glyph origin), or in a shape's local space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GlyphRect {
    pub(crate) min_x: f32,
    pub(crate) min_y: f32,
    pub(crate) max_x: f32,
    pub(crate) max_y: f32,
}

impl GlyphRect {
    pub(crate) const EMPTY: Self = Self {
        min_x: f32::INFINITY,
        min_y: f32::INFINITY,
        max_x: f32::NEG_INFINITY,
        max_y: f32::NEG_INFINITY,
    };

    fn include(self, x: f32, y: f32) -> Self {
        Self {
            min_x: self.min_x.min(x),
            min_y: self.min_y.min(y),
            max_x: self.max_x.max(x),
            max_y: self.max_y.max(y),
        }
    }

    /// Whether it holds a point: an empty rect from [`Self::EMPTY`] does not.
    fn is_valid(self) -> bool {
        self.min_x <= self.max_x && self.min_y <= self.max_y
    }

    fn outset(self, by: f32) -> Self {
        Self {
            min_x: self.min_x - by,
            min_y: self.min_y - by,
            max_x: self.max_x + by,
            max_y: self.max_y + by,
        }
    }

    fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.max(other.min_x),
            min_y: self.min_y.max(other.min_y),
            max_x: self.max_x.min(other.max_x),
            max_y: self.max_y.min(other.max_y),
        }
    }

    /// The box of its corners mapped by `affine`.
    pub(crate) fn mapped(self, affine: Affine2d) -> Self {
        [
            (self.min_x, self.min_y),
            (self.max_x, self.min_y),
            (self.min_x, self.max_y),
            (self.max_x, self.max_y),
        ]
        .into_iter()
        .fold(Self::EMPTY, |rect, (x, y)| {
            let p = affine.apply(x, y);
            rect.include(p.x, p.y)
        })
    }
}

/// How a shape's path covers: filled by a rule, or stroked.
#[derive(Clone, Copy, Debug)]
pub(crate) enum SvgPen {
    Fill(zeno::Fill),
    Stroke {
        width: f32,
        join: zeno::Join,
        cap: zeno::Cap,
        miter_limit: f32,
    },
}

/// A path placed in glyph space, covering by `pen`.
#[derive(Clone, Debug)]
pub(crate) struct SvgShape {
    pub(crate) path: Arc<SvgPath>,
    /// The shape's local space to glyph space.
    pub(crate) to_glyph: Affine2d,
    pub(crate) pen: SvgPen,
}

/// One canvas operation of a converted glyph.
#[derive(Clone, Debug)]
pub(crate) enum SvgOp {
    /// `shape` painted with `paint` at `opacity`.
    Draw {
        shape: SvgShape,
        paint: SvgPaint,
        opacity: f32,
    },
    /// Clips what follows to the union of `shapes`, inside the clip before.
    PushClip(Box<[SvgShape]>),
    PopClip,
    /// What follows to [`SvgOp::PopGroup`] is composited at `opacity`.
    PushGroup {
        opacity: f32,
    },
    PopGroup,
}

/// A glyph converted into canvas operations.
#[derive(Debug)]
pub(crate) struct SvgGlyph {
    pub(crate) ops: Box<[SvgOp]>,
    /// The box its operations can ink, in glyph space; `None` when they ink
    /// nothing.
    pub(crate) ink: Option<GlyphRect>,
    /// The deepest nesting of its groups.
    pub(crate) groups: usize,
    /// Whether a paint reads `currentColor`: only then does the key carry the
    /// run's foreground.
    pub(crate) reads_current_color: bool,
}

/// Why a glyph is drawn from its outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SvgGlyphRefusal {
    /// The document is larger than its bound, as stored or inflated.
    TooLarge,
    /// The document or the glyph does not read: bad XML, a missing glyph
    /// element, a non-finite or out-of-range number, a reference cycle, a
    /// panic while reading.
    Malformed,
    /// The glyph needs more nodes, operations, segments, nesting or
    /// references than their bounds.
    TooComplex,
    /// The glyph uses more than the subset.
    Unsupported(SvgFeature),
}

/// What of SVG a refused glyph used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SvgFeature {
    /// An element outside the subset: a filter, mask, pattern, image, style
    /// sheet, a nested `svg` or `symbol`.
    Element,
    /// An attribute or style property outside the subset.
    Attribute,
    /// A value the subset does not read: a unit, a keyword, `context-fill`.
    Value,
    /// A reference outside the document.
    Reference,
}

impl SvgGlyphRefusal {
    /// The refusal named for a log line.
    const fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "too large",
            Self::Malformed => "malformed",
            Self::TooComplex => "too complex",
            Self::Unsupported(SvgFeature::Element) => "unsupported element",
            Self::Unsupported(SvgFeature::Attribute) => "unsupported attribute",
            Self::Unsupported(SvgFeature::Value) => "unsupported value",
            Self::Unsupported(SvgFeature::Reference) => "external reference",
        }
    }
}

/// A converted glyph or its refusal, as the cache keeps it.
pub(crate) type SvgGlyphEntry = Result<Arc<SvgGlyph>, SvgGlyphRefusal>;

/// The converted glyphs and inflated documents of a registry's faces, and
/// the refusals counted since the last read.
pub(crate) struct SvgGlyphs {
    /// Per face and glyph id: the operations or the refusal, so a refused
    /// glyph is not read again while its entry lives.
    glyphs: LruCache<(FaceKey, u16), SvgGlyphEntry, FxBuildHasher>,
    /// Per face and document offset: records that share a document share it.
    documents: LruCache<(FaceKey, u32), Arc<str>, FxBuildHasher>,
    /// The bytes `documents` holds, at most [`MAX_CACHED_SVG_DOCUMENT_BYTES`].
    document_bytes: usize,
    /// Refusals cached since [`Self::take_drawn_as_fallback`] last read them.
    drawn_as_fallback: u64,
}

impl Default for SvgGlyphs {
    fn default() -> Self {
        Self {
            glyphs: LruCache::unbounded_with_hasher(FxBuildHasher),
            documents: LruCache::unbounded_with_hasher(FxBuildHasher),
            document_bytes: 0,
            drawn_as_fallback: 0,
        }
    }
}

impl SvgGlyphs {
    /// `glyph_id` of `face`, over `font`, converted or refused: `None` for a
    /// glyph no document record covers. A refusal is counted once, when its
    /// entry is made.
    pub(crate) fn glyph(
        &mut self,
        face: FaceKey,
        font: &FontRef<'_>,
        glyph_id: u16,
    ) -> Option<SvgGlyphEntry> {
        if let Some(entry) = self.glyphs.get(&(face, glyph_id)) {
            return Some(entry.clone());
        }
        let record = document::record(font, glyph_id)?;
        let entry = self.convert(face, font, glyph_id, record);
        if let Err(refusal) = &entry {
            self.drawn_as_fallback = self.drawn_as_fallback.saturating_add(1);
            tracing::debug!(
                blob = face.blob_id,
                index = face.index,
                glyph = glyph_id,
                reason = refusal.as_str(),
                "an SVG glyph draws its outline"
            );
        }
        if self.glyphs.len() >= MAX_CACHED_SVG_GLYPHS {
            self.glyphs.pop_lru();
        }
        self.glyphs.put((face, glyph_id), entry.clone());
        Some(entry)
    }

    /// The SVG glyphs refused since the last call, each once per cache entry.
    pub(crate) fn take_drawn_as_fallback(&mut self) -> u64 {
        std::mem::take(&mut self.drawn_as_fallback)
    }

    fn convert(
        &mut self,
        face: FaceKey,
        font: &FontRef<'_>,
        glyph_id: u16,
        record: document::DocumentRecord<'_>,
    ) -> SvgGlyphEntry {
        let text = self.document(face, record)?;
        let upem = skrifa::raw::TableProvider::head(font)
            .map(|head| head.units_per_em())
            .map_err(|_| SvgGlyphRefusal::Malformed)?;
        // A panic while reading is this glyph's alone: it is refused, and its
        // entry keeps it from being read again.
        match flui_foundation::panic::catch(|| convert::convert(&text, glyph_id, upem)) {
            Ok(converted) => converted.map(Arc::new),
            Err(_caught) => Err(SvgGlyphRefusal::Malformed),
        }
    }

    /// The document `record` names, as text: from the cache, or read from
    /// the font and kept within [`MAX_CACHED_SVG_DOCUMENT_BYTES`].
    fn document(
        &mut self,
        face: FaceKey,
        record: document::DocumentRecord<'_>,
    ) -> Result<Arc<str>, SvgGlyphRefusal> {
        let key = (face, record.offset);
        if let Some(text) = self.documents.get(&key) {
            return Ok(Arc::clone(text));
        }
        let text: Arc<str> = document::read(record.bytes)?.into();
        if text.len() <= MAX_CACHED_SVG_DOCUMENT_BYTES {
            while self.document_bytes + text.len() > MAX_CACHED_SVG_DOCUMENT_BYTES {
                let Some((_, evicted)) = self.documents.pop_lru() else {
                    break;
                };
                self.document_bytes -= evicted.len();
            }
            self.document_bytes += text.len();
            self.documents.put(key, Arc::clone(&text));
        }
        Ok(text)
    }
}

impl std::fmt::Debug for SvgGlyphs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SvgGlyphs")
            .field("glyphs", &self.glyphs.len())
            .field("document_bytes", &self.document_bytes)
            .finish_non_exhaustive()
    }
}
