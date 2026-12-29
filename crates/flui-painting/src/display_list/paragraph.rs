//! [`ShapedParagraph`]: a shaped, line-broken paragraph as the display list
//! carries it (ADR-0416 §4).
//!
//! It names no shaper. A run names its face by a [`FontBlob`] the paragraph
//! holds, so a paragraph replayed from a retained picture frames later still
//! carries the bytes its keys name; there is no per-frame table to miss it
//! (painting `ARCHITECTURE.md`, mapping decision 18). Glyph positions are in
//! logical pixels relative to the paragraph's top-left; the device grid, the
//! subpixel bin and the raster size are applied at placement
//! ([`ShapedRun::placed_glyphs`]), where the device transform is known.

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use flui_foundation::geometry::{Offset, Rect, Size};
use smallvec::SmallVec;

use crate::glyphs::{FaceKey, FontBytes, GlyphKey, PlacedGlyph, RunKey, SubpixelBin, Synthesis};

use crate::typography::FontFamilyName;

use super::{GlyphFill, InkBox, InkReach, OwnFill, PlacedFills};

/// A font file's bytes and the id that names them in a [`FaceKey`].
///
/// The id is unique among the blobs alive in the process, and stays with
/// these bytes while any holder keeps them: a paragraph, or the raster side's
/// registry.
#[derive(Clone)]
pub struct FontBlob {
    id: u64,
    bytes: FontBytes,
}

impl FontBlob {
    /// A blob with id `id` over `bytes`. The shaper mints the id; two blobs
    /// over different bytes never share one while both are alive.
    #[must_use]
    pub(crate) fn new(id: u64, bytes: FontBytes) -> Self {
        Self { id, bytes }
    }

    /// The id a [`FaceKey`] names these bytes by.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The font file's bytes.
    #[must_use]
    pub fn bytes(&self) -> &FontBytes {
        &self.bytes
    }
}

impl fmt::Debug for FontBlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontBlob")
            .field("id", &self.id)
            .field("len", &(*self.bytes).as_ref().len())
            .finish()
    }
}

/// One face: a blob and the face index inside it (a collection file holds
/// several).
#[derive(Clone, Debug)]
pub struct FontFace {
    blob: FontBlob,
    index: u32,
}

impl FontFace {
    pub(crate) fn new(blob: FontBlob, index: u32) -> Self {
        Self { blob, index }
    }

    /// The key a glyph of this face names it by.
    #[must_use]
    pub fn key(&self) -> FaceKey {
        FaceKey {
            blob_id: self.blob.id,
            index: self.index,
        }
    }

    /// The font file the face is in.
    #[must_use]
    pub fn blob(&self) -> &FontBlob {
        &self.blob
    }
}

/// One glyph of a run.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct ShapedGlyph {
    /// The glyph index inside the run's face.
    pub id: u16,
    /// The glyph's pen position along its line, in logical pixels from the
    /// paragraph's left edge, offsets and alignment applied.
    pub x: f32,
    /// The glyph's vertical offset from its line's baseline, in logical
    /// pixels, positive down.
    pub dy: f32,
}

/// What a run holds besides its glyphs; indices into the paragraph's
/// tables.
#[derive(Clone, Debug)]
pub(crate) struct RunData {
    pub(crate) face: u32,
    pub(crate) font_size: f32,
    pub(crate) coords: Range<u32>,
    pub(crate) synthesis: Synthesis,
    pub(crate) fill: Option<OwnFill>,
    pub(crate) baseline: f32,
    pub(crate) glyphs: Range<u32>,
}

/// What reached the shaper for one span, printed by
/// [`ShapedParagraph::describe_spans`]. Kept as values and formatted only when
/// asked: a layout records it every time it shapes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SpanDescription {
    pub(crate) len: usize,
    /// The resolved family, printed when a snapshot asks.
    pub(crate) family: ShapedFamily,
    pub(crate) weight: f32,
    pub(crate) italic: bool,
    pub(crate) size: Option<f32>,
    /// The span's fill where it is not the paragraph command's, among [`ShapedParagraph::fills`].
    pub(crate) fill: Option<OwnFill>,
}

/// The first of the families a span was shaped with (`resolve_families`). A paragraph
/// records one per span every time it is shaped, so it holds the style's own shared name or
/// a one-byte generic, and its text is made only when a snapshot prints it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShapedFamily {
    /// One the collection holds.
    Named(FontFamilyName),
    Generic(GenericFamily),
}

// Each span of a paragraph holds one: a generic stands where a name has its length.
const _: () = assert!(size_of::<ShapedFamily>() == size_of::<FontFamilyName>());

/// A CSS generic family.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GenericFamily {
    Serif,
    SansSerif,
    Cursive,
    Fantasy,
    Monospace,
}

impl fmt::Display for ShapedFamily {
    /// `Name("Roboto")` for a held family, the generic's name (`SansSerif`) otherwise.
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Named(name) => write!(out, "Name({:?})", name.as_str()),
            Self::Generic(generic) => fmt::Debug::fmt(generic, out),
        }
    }
}

/// A span as [`ShapedParagraph::describe_spans`] prints it.
struct PrintedSpan<'a> {
    span: &'a SpanDescription,
    /// What it is painted with where that is not the paragraph command's fill.
    fill: Option<&'a GlyphFill>,
}

impl fmt::Display for PrintedSpan<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { span, fill } = self;
        write!(
            out,
            "len={} family={} weight={} style={}",
            span.len,
            span.family,
            span.weight,
            if span.italic { "Italic" } else { "Normal" }
        )?;
        if let Some(size) = span.size {
            write!(out, " size={size:.2}")?;
        }
        match fill {
            None => {}
            Some(GlyphFill::Color(color)) => {
                let [r, g, b, a] = color.to_rgba8();
                write!(out, " color=#{r:02x}{g:02x}{b:02x}{a:02x}")?;
            }
            Some(GlyphFill::Gradient(placed)) => {
                let stops = placed.shader().ramp().map_or(0, |ramp| ramp.stops().len());
                write!(out, " gradient of {stops} stops")?;
            }
        }
        Ok(())
    }
}

/// A shaped, line-broken paragraph: what `DrawOp::Paragraph` carries and the
/// engine rasterizes.
///
/// Built from the one layout that measured the paragraph
/// (`TextPainter::layout`), so its size, lines and glyphs are what was laid
/// out: line breaks, `max_lines`, the ellipsis, per-span faces.
///
/// The tables a label needs (its faces, runs, glyphs, variation
/// coordinates and spans) live inline in the paragraph up to the capacities
/// below, so a paragraph within them is one allocation, the `Arc` the display
/// list holds it in; its text is the shaping's, shared. A larger table spills
/// to the heap whole.
#[derive(Clone)]
pub struct ShapedParagraph {
    /// The text, shared with the shaping the paragraph was painted from.
    pub(crate) text: Arc<str>,
    pub(crate) size: Size<f64>,
    /// How many lines are kept. Where each stands is in the runs on it.
    pub(crate) lines: usize,
    /// The box its glyphs ink within, before its lines were lowered by `lead`.
    pub(crate) ink: Option<InkBox>,
    /// How far down its box its lines were lowered ([`lowered`](Self::lowered)).
    pub(crate) lead: f32,
    /// How far any run inks from its baseline; `None` when a face gives no bounds, or when the
    /// runs do not stand in the order of their baselines.
    pub(crate) reach: Option<InkReach>,
    /// The largest size a run is set at, in logical pixels.
    pub(crate) largest_font_size: f32,
    pub(crate) faces: SmallVec<[FontFace; INLINE_FACES]>,
    pub(crate) runs: SmallVec<[RunData; INLINE_RUNS]>,
    pub(crate) glyphs: SmallVec<[ShapedGlyph; INLINE_GLYPHS]>,
    pub(crate) coords: SmallVec<[i16; INLINE_COORDS]>,
    pub(crate) spans: SmallVec<[SpanDescription; INLINE_SPANS]>,
    /// What the spans are painted with that have a fill of their own.
    pub(crate) fills: PlacedFills,
}

// Each capacity is sized so the inline table costs no more bytes than the
// boxed slice and heap block it replaces for a short one-line label: a
// `SmallVec` holds at least two words inline whatever its capacity, so the
// coordinates fill those words.

/// Faces a paragraph keeps inline: one, unless a fallback face shaped a run.
pub(crate) const INLINE_FACES: usize = 1;
/// Runs a paragraph keeps inline: one line of one face, size and fill.
pub(crate) const INLINE_RUNS: usize = 1;
/// Glyphs a paragraph keeps inline: a short label, 12 bytes each.
pub(crate) const INLINE_GLYPHS: usize = 8;
/// Variation coordinates a paragraph keeps inline: eight `i16` in the two words.
pub(crate) const INLINE_COORDS: usize = 8;
/// Spans a paragraph keeps inline: a plain label is one.
pub(crate) const INLINE_SPANS: usize = 1;

// Every text on a page is painted as one of these, kept while it is shown.
const _: () = assert!(size_of::<ShapedParagraph>() <= 384);

impl ShapedParagraph {
    /// The whole text the paragraph was shaped from: what an ellipsis stands for and what a line
    /// limit leaves out are in it, and the ellipsis is not.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The box of the paragraph's lines, in logical pixels: as wide as the
    /// box they were laid out in where the alignment places them by it, and as
    /// the widest of them otherwise.
    #[must_use]
    pub fn size(&self) -> Size<f64> {
        self.size
    }

    /// How many lines the paragraph keeps; at least one.
    #[must_use]
    pub fn line_count(&self) -> usize {
        self.lines.max(1)
    }

    /// A box covering every pixel the glyphs can ink, relative to the
    /// paragraph's top-left, or `None` when a face gives no bounds to take it
    /// from.
    ///
    /// The laid-out box is where lines sit, not where glyphs end: under a
    /// line height tighter than the face's ascent and descent, or for a
    /// swash, an oblique overhang, a synthetic bold or a stacked mark, the
    /// ink reaches past it. A damage extent is built from this, since a rect
    /// that misses a glyph's pixel leaves it stale on a partial repaint.
    #[must_use]
    pub fn ink_bounds(&self) -> Option<Rect<f64>> {
        let lead = Offset::new(0.0, f64::from(self.lead));
        self.ink.map(|ink| ink.rect().translate_offset(lead))
    }

    /// One line per span naming what reached the shaper (family, weight,
    /// style, size, and a span fill where one differs from the root's), so
    /// a snapshot that prints them moves when a span is restyled.
    #[must_use]
    pub fn describe_spans(&self) -> Vec<String> {
        self.spans
            .iter()
            .map(|span| {
                let fill = span.fill.and_then(|own| self.fills.get(own));
                PrintedSpan { span, fill }.to_string()
            })
            .collect::<Vec<String>>()
    }

    /// The CSS weight (100 to 900, 400 regular, 700 bold) each span was shaped
    /// with, in the order of the text. An ellipsis is no span of it.
    pub fn span_weights(&self) -> impl ExactSizeIterator<Item = f32> + '_ {
        self.spans.iter().map(|span| span.weight)
    }

    /// The glyph runs, line by line, in visual order within each line.
    pub fn runs(&self) -> impl ExactSizeIterator<Item = ShapedRun<'_>> + '_ {
        self.runs.iter().map(move |data| ShapedRun {
            paragraph: self,
            data,
        })
    }

    /// The runs whose glyphs can ink between `top` and `bottom`, logical pixels down from the
    /// paragraph's top, in the order of [`runs`](Self::runs): a run left out inks nothing there,
    /// and one given may not either. Every run where a face gives no bounds to tell by.
    ///
    /// They are found by a binary search, so drawing the part of a long paragraph that shows costs
    /// what that part holds.
    pub fn runs_between(
        &self,
        top: f64,
        bottom: f64,
    ) -> impl ExactSizeIterator<Item = ShapedRun<'_>> + '_ {
        let runs = self.reach.as_ref().map_or(&self.runs[..], |reach| {
            let (above, below) = (f64::from(reach.above), f64::from(reach.below));
            let first = self
                .runs
                .partition_point(|run| f64::from(run.baseline) + below < top);
            let shown = &self.runs[first..];
            &shown[..shown.partition_point(|run| f64::from(run.baseline) - above <= bottom)]
        });
        runs.iter().map(move |data| ShapedRun {
            paragraph: self,
            data,
        })
    }

    /// The largest size a run of the paragraph is set at, in logical pixels; zero without a run.
    #[must_use]
    pub fn largest_font_size(&self) -> f32 {
        self.largest_font_size
    }

    /// The paragraph with its lines `by` further down its box, which is that much
    /// taller.
    pub(crate) fn lowered(mut self, by: f32) -> Self {
        self.size.height += f64::from(by);
        self.lead += by;
        for run in &mut self.runs {
            run.baseline += by;
        }
        self
    }
}

impl fmt::Debug for ShapedParagraph {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapedParagraph")
            .field("text", &self.text)
            .field("size", &self.size)
            .field("lines", &self.line_count())
            .field("runs", &self.runs.len())
            .field("glyphs", &self.glyphs.len())
            .finish_non_exhaustive()
    }
}

/// One run of a [`ShapedParagraph`]: glyphs of one face, size, variation
/// instance, synthesis and fill on one line.
#[derive(Clone, Copy)]
pub struct ShapedRun<'a> {
    paragraph: &'a ShapedParagraph,
    data: &'a RunData,
}

impl<'a> ShapedRun<'a> {
    /// The run's face.
    #[must_use]
    pub fn face(&self) -> &'a FontFace {
        &self.paragraph.faces[self.data.face as usize]
    }

    /// The normalized variation coordinates, synthesis variations included;
    /// empty for the default instance.
    #[must_use]
    pub fn coords(&self) -> &'a [i16] {
        let range = self.data.coords.start as usize..self.data.coords.end as usize;
        &self.paragraph.coords[range]
    }

    /// The size the run's glyphs are set at, in logical pixels.
    #[must_use]
    pub fn font_size(&self) -> f32 {
        self.data.font_size
    }

    /// The line baseline offset from the paragraph's top-left, in logical pixels.
    #[must_use]
    pub fn baseline(&self) -> f32 {
        self.data.baseline
    }

    /// Synthetic styling (embolden and oblique skew) applied to this run.
    #[must_use]
    pub fn synthesis(&self) -> crate::glyphs::Synthesis {
        self.data.synthesis
    }

    /// What the run is painted with where that is not the paragraph command's
    /// fill: a span with one of its own. `None` paints with the command's.
    #[must_use]
    pub fn fill(&self) -> Option<&'a GlyphFill> {
        self.data.fill.and_then(|own| self.paragraph.fills.get(own))
    }

    /// The run's glyphs, in visual order.
    #[must_use]
    pub fn glyphs(&self) -> &'a [ShapedGlyph] {
        let range = self.data.glyphs.start as usize..self.data.glyphs.end as usize;
        &self.paragraph.glyphs[range]
    }

    /// Every glyph of the run placed in device pixels, keyed for an atlas.
    ///
    /// `key` is what the raster side's registry returned for this run
    /// ([`FontRegistry::prepare_run`](crate::glyphs::FontRegistry::prepare_run)).
    /// The paragraph's top-left in device pixels is `whole + offset`: `whole`
    /// is whole pixels (a fraction of it is moved into `offset`), which only
    /// move the glyphs, and `offset` the rest, which places them. `scale` is
    /// the device-pixel ratio. `offset` is split in `f64` into whole pixels
    /// and a fraction, narrowed to `f32`. A glyph's pen position, that
    /// fraction plus `x × scale`, is split into a whole column and a
    /// quarter-pixel bin ([`SubpixelBin::split`]); its baseline row is
    /// `round(baseline × scale)` plus the floor of the fraction plus
    /// `dy × scale`; both then add the whole pixels of `whole` and `offset`.
    /// Its bitmap is rasterized at `font_size × scale` rounded to
    /// [`GlyphKey::SIZE_STEP`] ([`GlyphKey::rounded_size`]). The key carries
    /// no colour-glyph foreground: the colour a glyph is drawn in is the
    /// renderer's to resolve (the span's, or the paragraph's), and it keys
    /// the glyph with it through
    /// [`FontRegistry::color_glyph_foreground`](crate::glyphs::FontRegistry::color_glyph_foreground).
    ///
    /// A glyph's column, row and bin thus depend on the bits of `offset`
    /// alone: two calls with the same `offset` and `whole`s that differ by
    /// whole pixels place every glyph that many pixels apart with the same
    /// key, on either side of 0 and at any magnitude. Folding a translation's
    /// whole pixels into `offset` instead rounds its fraction at the
    /// translation's magnitude, which can pick another row or bin. For a
    /// non-negative position these are cosmic-text's rules.
    ///
    /// Glyphs with non-finite or unrepresentable device coordinates are
    /// omitted, as is a glyph whose pen position alone is outside the `i32`
    /// range, which the split would saturate. The rounded baseline, the
    /// whole rows and the floored vertical offset are added in `f64` before
    /// checking the final row, preserving cancellation between them.
    pub fn placed_glyphs(
        &self,
        key: RunKey,
        whole: (f64, f64),
        offset: (f64, f64),
        scale: f32,
    ) -> impl Iterator<Item = PlacedGlyph> + 'a {
        let placement = self.grid_placement(key, whole, offset, scale);
        self.glyphs()
            .iter()
            .filter_map(move |glyph| placement.place(glyph))
    }

    /// The placement [`Self::placed_glyphs`] gives each glyph, to place one
    /// glyph of the run at a time: a renderer that draws most of a run
    /// another way places on the grid only the glyphs it draws there.
    #[must_use]
    pub fn grid_placement(
        &self,
        key: RunKey,
        whole: (f64, f64),
        offset: (f64, f64),
        scale: f32,
    ) -> GridPlacement {
        let lead = (whole.0.floor(), whole.1.floor());
        let offset = (offset.0 + (whole.0 - lead.0), offset.1 + (whole.1 - lead.1));
        let inner = (offset.0.floor(), offset.1.floor());
        // In [0, 1) before narrowing, which can round it up to 1.0; the pen
        // then starts a pixel on, as the same bits do in every call.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a fraction narrows to f32; every caller with the same offset bits gets the same f32"
        )]
        let fraction = ((offset.0 - inner.0) as f32, (offset.1 - inner.1) as f32);
        GridPlacement {
            key,
            size: self.data.font_size * scale,
            scale,
            synthesis: self.data.synthesis,
            baseline: (self.data.baseline * scale).round(),
            base: (lead.0 + inner.0, lead.1 + inner.1),
            fraction,
        }
    }
}

/// Where the glyphs of one run land on the device grid, as
/// [`ShapedRun::placed_glyphs`] states, for one glyph at a time
/// ([`ShapedRun::grid_placement`]).
#[derive(Clone, Copy, Debug)]
pub struct GridPlacement {
    key: RunKey,
    /// The device size, `font_size × scale`, before the key rounds it.
    size: f32,
    scale: f32,
    synthesis: Synthesis,
    /// The line's baseline in device pixels, rounded.
    baseline: f32,
    /// The whole pixels of the paragraph's top-left.
    base: (f64, f64),
    /// The paragraph's top-left past `base`, narrowed.
    fraction: (f32, f32),
}

impl GridPlacement {
    /// `glyph` placed in device pixels and keyed for an atlas; `None` where
    /// its coordinates are not finite or not representable.
    #[must_use]
    pub fn place(&self, glyph: &ShapedGlyph) -> Option<PlacedGlyph> {
        let horizontal = glyph.x.mul_add(self.scale, self.fraction.0);
        device_coordinate(f64::from(horizontal))?;
        device_coordinate(self.base.0 + f64::from(horizontal))?;
        let (column, raw_bin) = SubpixelBin::split(horizontal);
        // Embedded bitmap strikes (`CBDT`/`sbix`/`EBDT`) ignore subpixel X
        // offsets during rasterization, so collapsing them to `Zero` avoids
        // 4x duplicate entries on the RGBA8 color atlas page. COLR and SVG
        // vector glyphs apply `x_bin` in their root CTM and keep subpixel
        // binning.
        let bin = if !self.key.has_vector_color() && self.key.has_bitmaps {
            SubpixelBin::Zero
        } else {
            raw_bin
        };
        let x = device_coordinate(self.base.0 + f64::from(column))?;
        let dy = glyph.dy.mul_add(self.scale, self.fraction.1).floor();
        let y = device_coordinate(f64::from(self.baseline) + self.base.1 + f64::from(dy))?;
        let glyph_key = GlyphKey::new(self.key.face, glyph.id, self.size, bin)
            .with_variation(self.key.variation)
            .with_synthesis(self.synthesis);
        Some(PlacedGlyph {
            key: glyph_key,
            x,
            y,
        })
    }
}

impl fmt::Debug for ShapedRun<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShapedRun")
            .field("face", &self.face().key())
            .field("font_size", &self.data.font_size)
            .field("synthesis", &self.data.synthesis)
            .field("glyphs", &self.glyphs().len())
            .finish_non_exhaustive()
    }
}

/// Validate before casting: i32::MAX rounds up to 2^31 when cast to f32.
#[expect(
    clippy::cast_possible_truncation,
    reason = "finite coordinates are checked against exact i32 bounds before truncation"
)]
fn device_coordinate(value: f64) -> Option<i32> {
    if value.is_finite() && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value) {
        Some(value as i32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::TextDirection;

    use super::ShapedParagraph;
    use crate::parley_text::ParagraphSpec;
    use crate::text_layout::{FontCollection, TextContext};
    use crate::typography::{Hyphens, TextAlign, TextOverflow, TextWrap};

    /// Lines moved down their box are found where they were moved to, and ink there.
    #[test]
    fn a_lowered_paragraph_is_searched_where_its_lines_moved() {
        let still = TextContext::new(&FontCollection::new())
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &[("line\n".repeat(50).into(), None)],
                inline_boxes: &[],
                default_style: None,
                font_size: 16.0,
                max_width: None,
                min_width: 0.0,
                text_align: TextAlign::Start,
                line_height: None,
                language: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: TextWrap::Wrap,
                overflow: TextOverflow::Visible,
                hyphens: Hyphens::Manual,
                max_height: None,
            })
            .expect("the lines shape")
            .to_shaped();
        let ink = still.ink_bounds().expect("the fallback face has bounds");
        let lowered = still.clone().lowered(300.0);
        let moved = lowered.ink_bounds().expect("the same face");
        assert_eq!(moved.min_y(), ink.min_y() + 300.0);
        assert_eq!(moved.max_y(), ink.max_y() + 300.0);

        let between = |paragraph: &ShapedParagraph, top: f64| {
            let runs = paragraph.runs_between(top, top + 30.0);
            runs.map(|run| run.data.glyphs.clone()).collect::<Vec<_>>()
        };
        for top in [0.0, 200.0, 410.0] {
            let found = between(&still, top);
            assert!((1..10).contains(&found.len()), "{} runs", found.len());
            assert_eq!(between(&lowered, top + 300.0), found, "from {top}");
        }
        assert_eq!(lowered.runs_between(0.0, 200.0).len(), 0);
    }
}
