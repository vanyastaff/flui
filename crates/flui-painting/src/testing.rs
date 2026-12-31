//! Painting test harness, compiled for this crate's own tests and for a
//! consumer that enables the `testing` feature.
//!
//! ```
//! use flui_painting::{paint::Paint, testing::record};
//! use flui_foundation::geometry::Rect;
//! use flui_painting::styling::Color;
//!
//! let list = record(|canvas| {
//!     canvas.draw_rect(
//!         Rect::from_ltrb(0.0, 0.0, 40.0, 40.0),
//!         &Paint::fill(Color::RED),
//!     );
//! });
//! assert_eq!(list.len(), 1);
//! ```

mod bitmap_font;
mod colr_font;
pub(crate) mod font_file;
#[cfg(feature = "decode")]
mod gain_map_jpeg;
mod stroke_font;
mod svg_font;

pub use bitmap_font::{SbixStrike, sbix_strike_font, sbix_strikes_font};
pub use colr_font::{
    colrv1_foreground_font, colrv1_gradient_font, colrv1_large_font, colrv1_variable_font,
};
#[cfg(feature = "decode")]
pub use gain_map_jpeg::{GainMapForm, gain_mapped_jpeg};
pub use stroke_font::stroke_font;
pub use svg_font::{
    SvgDocument, gzip_member, svg_glyph_font, svg_glyph_font_over_colr, svg_glyph_font_over_strike,
    svg_paths_font,
};

use crate::paint::BlendMode;
use crate::{Canvas, DisplayList, FontCollection, HostFontFeed, HostFonts, TextContext};

/// Lists the variants once for both [`EVERY_BLEND_MODE`] and a match with no
/// wildcard arm: a variant missing from the list fails to compile (E0004), and
/// a repeated one is `unreachable_patterns`.
macro_rules! every_blend_mode {
    ($($variant:ident),+ $(,)?) => {
        /// Every [`BlendMode`] variant, in declaration order: what a test of a
        /// blend classification iterates, so no mode escapes it.
        pub const EVERY_BLEND_MODE: &[BlendMode] = &[$(BlendMode::$variant),+];

        const _: () = match BlendMode::SrcOver {
            $(BlendMode::$variant)|+ => (),
        };
    };
}

every_blend_mode![
    Clear, Src, Dst, SrcOver, DstOver, SrcIn, DstIn, SrcOut, DstOut, SrcAtop, DstAtop, Xor, Plus,
    Modulate, Screen, Overlay, Darken, Lighten, ColorDodge, ColorBurn, HardLight, SoftLight,
    Difference, Exclusion, Multiply, Hue, Saturation, Color, Luminosity,
];

/// The FLUI Probe Mono face at weight 100: a generated family no host
/// carries, which maps `A` one em wide. A consumer's tests register it on a
/// collection to tell which collection measured a paragraph; it ships inside
/// this package, so they build from a published archive too.
pub const PROBE_MONO_100: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");

/// Records drawing commands into a fresh [`DisplayList`]: runs `f` against
/// a new [`Canvas`] and finishes it.
pub fn record(f: impl FnOnce(&mut Canvas)) -> DisplayList {
    let mut canvas = Canvas::new();
    f(&mut canvas);
    canvas.finish()
}

/// How many handles hold `fonts`: the caller's own clones plus one inside
/// each [`TextContext`] built from it. A consumer's tests use it to pin who
/// holds the collection and when they let go.
#[must_use]
pub fn font_collection_holders(fonts: &FontCollection) -> usize {
    fonts.holders()
}

/// How many measurements `text` was lent for: one per layout, intrinsic or
/// dry query a [`TextPainter`](crate::TextPainter) made through it. A
/// consumer's tests use it to show which UI runtime's context a layout measured
/// on.
#[must_use]
pub fn text_context_lends(text: &TextContext) -> u64 {
    text.lends()
}

/// How many times `text` has shaped spans: a paragraph found among the laid-out
/// paragraphs it keeps shares that layout and does not count.
#[must_use]
pub fn text_context_shapings(text: &TextContext) -> u64 {
    text.shaped
}

/// How many times `text` had Parley find the lines of text it had shaped: for a width
/// outside the ones found to leave the lines as they are, where sums do not tell them,
/// and once more for each box the lines it found are placed in. Lines that are added
/// up count nothing here, and neither does placing them.
#[must_use]
pub fn text_context_rebreaks(text: &TextContext) -> u64 {
    text.rebroken
}

/// Whether `fonts` was fed from a host scan: built by
/// [`FontCollection::with_host_fonts`], or a [`HostFontFeed`] on it has
/// finished. A composition root's tests use it to show the collection its
/// UI runtimes share is the host-fed one.
#[must_use]
pub fn host_fed(fonts: &FontCollection) -> bool {
    fonts.host_fed()
}

/// A host whose installed fonts are exactly `faces`, in memory, with the
/// generic families and fallback lists [`HostFonts::scan`] would pick for
/// them under `en-US`. A test feeds a collection from it to control what
/// the feed adds.
#[must_use]
pub fn host_fonts_from(faces: &[&'static [u8]]) -> HostFonts {
    let mut db = fontdb::Database::new();
    for bytes in faces {
        db.load_font_source(fontdb::Source::Binary(std::sync::Arc::new(*bytes)));
    }
    HostFonts::from_database(db, "en-US")
}

/// `feed`, reading `host` when it runs instead of scanning the machine's
/// fonts.
pub fn feed_with_host(feed: HostFontFeed, host: HostFonts) -> HostFontFeed {
    feed.with_host(host)
}

/// Whether some face `host` found maps each character of `text` that is not
/// whitespace. A test comparing measurement with paint on host faces skips
/// text no host face can draw.
#[must_use]
pub fn host_covers(host: &HostFonts, text: &str) -> bool {
    host.covers(text)
}

/// Whether every character of `text` that is not whitespace is mapped by a
/// face a collection fed from `host` falls back to: one of the sans-serif
/// generic's family, the fallback list for the character's script, or the
/// common list. A test comparing measurement with paint on host faces skips
/// text only a face outside those lists covers, which the collection never
/// reaches.
#[must_use]
pub fn host_chain_covers(host: &HostFonts, text: &str) -> bool {
    host.chain_covers(text)
}

/// The family `host`'s sans-serif generic names.
#[must_use]
pub fn host_sans_serif_family(host: &HostFonts) -> String {
    host.sans_serif_family().to_owned()
}

/// The family names `host`'s faces carry first, each once: the families a
/// collection fed from it can hold.
#[must_use]
pub fn host_family_names(host: &HostFonts) -> Vec<String> {
    host.family_names()
}

/// Whether `fonts` holds a family named `family`: the check the Parley
/// path's family rule makes against the collection.
#[must_use]
pub fn collection_holds(fonts: &FontCollection, family: &str) -> bool {
    fonts.holds(family)
}

/// The paragraph with every face's font bytes replaced by `bytes`, so a test
/// owns what a recorded paragraph's last owner drops: the caller's bytes are
/// user code, run when the last `Arc` to them goes. Ids, glyphs and placement
/// stay unchanged.
#[must_use]
pub fn paragraph_with_font_bytes(
    paragraph: &crate::ShapedParagraph,
    bytes: &crate::glyphs::FontBytes,
) -> crate::ShapedParagraph {
    let mut paragraph = paragraph.clone();
    for face in &mut paragraph.faces {
        *face = crate::display_list::FontFace::new(
            crate::display_list::FontBlob::new(face.blob().id(), std::sync::Arc::clone(bytes)),
            face.key().index,
        );
    }
    paragraph
}

/// The paragraph with every run keyed by `synthesis` and the variation
/// coordinates `coords`, as the glyph registry keys a run's rasterization, so a
/// test can tell paragraphs apart by those keys alone. Text, glyphs and
/// placement stay unchanged; the ink bounds, which shaping took with the old
/// synthesis, are dropped, so the paragraph reports an unbounded damage extent
/// rather than one that misses a synthetic overhang. Coordinates on a face
/// without variation axes key a cache entry of their own and draw as the
/// face does.
///
/// # Errors
///
/// Returns an error if `coords` holds more than `u32::MAX` entries.
pub fn paragraph_with_run_styles(
    paragraph: &crate::ShapedParagraph,
    synthesis: crate::glyphs::Synthesis,
    coords: &[i16],
) -> Result<crate::ShapedParagraph, &'static str> {
    let end = u32::try_from(coords.len()).map_err(|_| "coordinates do not fit u32")?;
    let mut paragraph = paragraph.clone();
    paragraph.coords = coords.into();
    paragraph.ink = None;
    paragraph.reach = None;
    for run in &mut paragraph.runs {
        run.synthesis = synthesis;
        run.coords = 0..end;
    }
    Ok(paragraph)
}

/// Gives the paragraph's faces deterministic ids to model independent plugin
/// images whose local blob counters restart. This fixture changes ids only;
/// the font bytes, shaped glyphs and placement stay unchanged.
///
/// # Errors
///
/// Returns an error if the face indices or requested ids do not fit in `u64`.
pub fn paragraph_with_font_ids(
    paragraph: &crate::ShapedParagraph,
    first_id: u64,
) -> Result<crate::ShapedParagraph, &'static str> {
    let mut paragraph = paragraph.clone();
    for (index, face) in paragraph.faces.iter_mut().enumerate() {
        let index = u64::try_from(index).map_err(|_| "face index does not fit u64")?;
        let id = first_id
            .checked_add(index)
            .ok_or("fixture font ids overflow u64")?;
        *face = crate::display_list::FontFace::new(
            crate::display_list::FontBlob::new(id, std::sync::Arc::clone(face.blob().bytes())),
            face.key().index,
        );
    }
    Ok(paragraph)
}

/// How many bytes `text` counts the paragraphs it keeps for.
#[must_use]
pub fn kept_text_bytes(text: &TextContext) -> usize {
    text.shape_cache.bytes().0
}

/// How many of the [`kept_text_bytes`] are of paragraphs no painter holds.
#[must_use]
pub fn idle_text_bytes(text: &TextContext) -> usize {
    text.shape_cache.bytes().1
}

/// Drops the paragraphs `text` keeps for the next request of the same text, and none of the
/// hashes it remembers: what the heap gets back is what [`kept_text_bytes`] counts.
pub fn drop_kept_texts(text: &mut TextContext) {
    text.shape_cache.drop_kept();
}

/// Bounds the paragraphs `text` keeps to `paragraphs`, those of them no painter holds to `idle_bytes`,
/// and the hashes it remembers to about `seen`, dropping what it holds: a test of the
/// eviction rules fills small bounds instead of the production ones.
pub fn bound_shape_cache(
    text: &mut TextContext,
    paragraphs: usize,
    idle_bytes: usize,
    seen: usize,
) {
    text.shape_cache
        .bound(crate::parley_text::ShapeCacheBounds {
            paragraphs,
            idle_bytes,
            seen,
        });
}
