//! A layout as the display list carries it: the [`ShapedParagraph`] a
//! [`ParagraphLayout`] paints, its runs naming their faces by blob, its glyphs
//! placed in logical pixels, and the box its glyphs can ink (ADR-0416 §4).

use std::sync::Arc;

use parley::FontData;
use parley::layout::PositionedLayoutItem;
use smallvec::SmallVec;

use super::{ParagraphLayout, SpanSourceMap};
use crate::display_list::{FontBlob, FontFace, RunData, ShapedGlyph, ShapedParagraph};
use crate::display_list::{
    INLINE_COORDS, INLINE_FACES, INLINE_GLYPHS, INLINE_LINES, INLINE_RUNS, INLINE_SPANS,
    SpanDescription,
};
use crate::glyphs::{FaceKey, Synthesis, fake_bold_width};
use crate::styling::Color;
use flui_foundation::geometry::{Rect, Size};

impl ParagraphLayout {
    /// The paragraph with its paint runs coloured `runs`; with `casts`, only
    /// the glyphs whose cluster starts in a paragraph span it names.
    pub(super) fn shaped_with(
        &self,
        root: Option<Color>,
        runs: &[Option<Color>],
        casts: Option<&dyn Fn(usize) -> bool>,
    ) -> ShapedParagraph {
        let run_color = |run: usize| {
            runs.get(run)
                .copied()
                .flatten()
                .filter(|color| Some(*color) != root)
        };
        let sources = casts.map(|_| SpanSourceMap::of(&self.shaping.spans));
        // Sized from the kept lines up front, so a paragraph that casts every
        // glyph fills each list once and boxes it without reallocating. A
        // paragraph names a face or two: they are found by a scan.
        let (run_count, glyph_count) = self
            .shaping
            .layout
            .lines()
            .take(self.kept())
            .flat_map(|line| line.items())
            .fold((0_usize, 0_usize), |(runs, glyphs), item| match item {
                PositionedLayoutItem::GlyphRun(glyph_run) => {
                    (runs + 1, glyphs + glyph_run.glyphs().count())
                }
                PositionedLayoutItem::InlineBox(_) => (runs, glyphs),
            });
        let mut faces: SmallVec<[FontFace; INLINE_FACES]> = SmallVec::new();
        let mut runs: SmallVec<[RunData; INLINE_RUNS]> = SmallVec::with_capacity(run_count);
        let mut glyphs: SmallVec<[ShapedGlyph; INLINE_GLYPHS]> =
            SmallVec::with_capacity(glyph_count);
        let mut coords: SmallVec<[i16; INLINE_COORDS]> = SmallVec::new();
        let mut baselines: SmallVec<[f32; INLINE_LINES]> = SmallVec::with_capacity(self.kept());
        let mut ink = InkBounds::default();
        // For `casts`: the line item the glyph runs come from, the byte its
        // clusters start at for each of its glyphs in glyph order, and how
        // many of those the item's earlier glyph runs took.
        let mut item: Option<(usize, std::ops::Range<usize>)> = None;
        let mut starts: Vec<usize> = Vec::new();
        let mut taken = 0_usize;
        for (line_index, line) in self.shaping.layout.lines().take(self.kept()).enumerate() {
            let line_metrics = line.metrics();
            baselines.push(line_metrics.baseline);
            for line_item in line.items() {
                let PositionedLayoutItem::GlyphRun(glyph_run) = line_item else {
                    continue;
                };
                let run = glyph_run.run();
                let first = if casts.is_some() {
                    let key = (line_index, run.text_range());
                    if item.as_ref() != Some(&key) {
                        starts.clear();
                        starts.extend(run.visual_clusters().flat_map(|cluster| {
                            let start = cluster.text_range().start;
                            cluster.glyphs().map(move |_| start)
                        }));
                        taken = 0;
                        item = Some(key);
                    }
                    let first = taken;
                    taken += glyph_run.glyphs().count();
                    first
                } else {
                    0
                };
                let font = run.font();
                let key = FaceKey {
                    blob_id: font.data.id(),
                    index: font.index,
                };
                let position = faces
                    .iter()
                    .position(|face| face.key() == key)
                    .unwrap_or_else(|| {
                        faces.push(face_of(font));
                        faces.len() - 1
                    });
                let face = u32::try_from(position).unwrap_or(u32::MAX);
                let em_bounds = head_bounds(font);
                let synthesis = synthesis_of(&run.synthesis());
                let font_size = run.font_size();
                let coords_start = coords.len();
                coords.extend(run.normalized_coords().iter().map(|coord| coord.to_bits()));
                let glyph_start = glyphs.len();
                let baseline = glyph_run.baseline();
                for (index, glyph) in glyph_run.positioned_glyphs().enumerate() {
                    if let (Some(casts), Some(sources)) = (casts, sources.as_ref()) {
                        let cast = starts
                            .get(first + index)
                            .and_then(|&start| sources.at(start))
                            .is_some_and(casts);
                        if !cast {
                            continue;
                        }
                    }
                    let Ok(id) = u16::try_from(glyph.id) else {
                        warn_glyph_id(glyph.id);
                        continue;
                    };
                    let x = glyph.x;
                    let dy = glyph.y - baseline;
                    ink.add(em_bounds, x, glyph.y, font_size, synthesis);
                    glyphs.push(ShapedGlyph { id, x, dy });
                }
                if casts.is_some() && glyphs.len() == glyph_start {
                    // Nothing of this run casts the shadow.
                    coords.truncate(coords_start);
                    continue;
                }
                runs.push(RunData {
                    face,
                    font_size,
                    coords: range32(coords_start, coords.len()),
                    synthesis,
                    color: run_color(glyph_run.style().brush.0),
                    baseline,
                    glyphs: range32(glyph_start, glyphs.len()),
                });
            }
        }
        let spans = self
            .shaping
            .spans
            .iter()
            .map(|span| span.description(span.paint_run.and_then(run_color)))
            .collect::<SmallVec<[SpanDescription; INLINE_SPANS]>>();
        ShapedParagraph {
            text: Arc::clone(&self.shaping.text),
            // The box `metrics` reports, without the walk its widest line takes.
            size: Size::new(
                f64::from(self.alignment_width),
                f64::from(self.kept_height()),
            ),
            baselines,
            ink: ink.finish(),
            faces,
            runs,
            glyphs,
            coords,
            spans,
        }
    }
}

/// `start..end` as `u32`s; a paragraph holds fewer than 2^32 glyphs.
fn range32(start: usize, end: usize) -> std::ops::Range<u32> {
    let narrow = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    narrow(start)..narrow(end)
}

/// Parley's face as a blob FLUI owns: the same bytes under the same id. The
/// shared handle keeps fontique's source-cache entry alive, so the id does
/// not change while a paragraph or a registry holds it.
fn face_of(font: &FontData) -> FontFace {
    let (bytes, id) = font.data.clone().into_raw_parts();
    FontFace::new(FontBlob::new(id, bytes), font.index)
}

/// fontique's synthesis suggestion as a raster key's: the skew rounded to
/// whole degrees.
fn synthesis_of(synthesis: &parley::fontique::Synthesis) -> Synthesis {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a skew angle in degrees, clamped to the i8 range first"
    )]
    let skew_degrees = synthesis
        .skew()
        .map_or(0, |degrees| degrees.round().clamp(-127.0, 127.0) as i8);
    Synthesis {
        embolden: synthesis.embolden(),
        skew_degrees,
    }
}

/// A glyph id past `u16` has no raster key; the glyph is skipped. OpenType
/// glyph ids are 16-bit, so no face Parley shapes with produces one.
fn warn_glyph_id(id: u32) {
    tracing::warn!(id, "a glyph id past u16 is not painted");
}

/// The face's `head` bounds in em units: `[x_min, y_min, x_max, y_max]`,
/// y up. `None` when the face has no `head` table or no units per em.
fn head_bounds(font: &FontData) -> Option<[f32; 4]> {
    use skrifa::raw::TableProvider;

    let face = skrifa::FontRef::from_index(font.data.data(), font.index).ok()?;
    let head = face.head().ok()?;
    let units = f32::from(head.units_per_em());
    if units <= 0.0 {
        return None;
    }
    Some([
        f32::from(head.x_min()) / units,
        f32::from(head.y_min()) / units,
        f32::from(head.x_max()) / units,
        f32::from(head.y_max()) / units,
    ])
}

/// The tangent of the steepest skew a glyph's bitmap may carry, per degree:
/// `tan(θ)` for the run's skew.
fn skew_slant(skew_degrees: i8) -> f32 {
    f32::from(skew_degrees.unsigned_abs()).to_radians().tan()
}

/// What a glyph's bitmap may add around its outline's bounds: the snap of
/// its origin to a pixel, hinting, and the coverage of partly covered edge
/// pixels, in logical pixels.
const GLYPH_INK_MARGIN: f32 = 2.0;

/// The union of every glyph's ink box, relative to the paragraph's origin.
#[derive(Default)]
struct InkBounds {
    rect: Option<Rect<f64>>,
    /// A glyph's face had no bounds to take its ink from.
    unbounded: bool,
}

impl InkBounds {
    /// Adds a glyph of a face with `em` bounds, its pen at `x` on a baseline
    /// at `y`, at `size` px.
    ///
    /// A glyph's outline lies within its face's `head` bounds (the union of
    /// every glyph in the face), scaled to its size and placed at its pen
    /// position. An oblique grows it by the skew over the taller of ascent
    /// and descent, a synthetic bold by the rasterizer's outline growth on
    /// each side at any scale (at most `size / 48`), and every glyph by
    /// [`GLYPH_INK_MARGIN`] plus a twentieth of an em for a variable face's
    /// instance reaching past its default one's bounds.
    fn add(&mut self, em: Option<[f32; 4]>, x: f32, y: f32, size: f32, synthesis: Synthesis) {
        let Some([x_min, y_min, x_max, y_max]) = em else {
            self.unbounded = true;
            return;
        };
        // Logical ink geometry is f64. Widen before arithmetic: finite
        // backend coordinates can overflow when adding an aligned pen and
        // the face's overhang in f32.
        let [x_min, y_min, x_max, y_max] = [x_min, y_min, x_max, y_max].map(f64::from);
        let logical_size = f64::from(size);
        let slant = f64::from(skew_slant(synthesis.skew_degrees))
            * y_max.abs().max(y_min.abs())
            * logical_size;
        // `fake_bold_width` over two is at most `size / 48` per side at any
        // device scale: its ratio peaks at 1/24 for small sizes.
        let bold = if synthesis.embolden {
            (f64::from(fake_bold_width(size)) / 2.0).max(logical_size / 48.0)
        } else {
            0.0
        };
        let margin = f64::from(GLYPH_INK_MARGIN) + 0.05 * logical_size + bold;
        let x = f64::from(x);
        let y = f64::from(y);
        let rect = Rect::from_ltrb(
            x + x_min * logical_size - slant - margin,
            y - y_max * logical_size - margin,
            x + x_max * logical_size + slant + margin,
            y - y_min * logical_size + margin,
        );
        self.rect = Some(self.rect.map_or(rect, |ink| ink.union(&rect)));
    }

    /// The box, `None` when a face gave no bounds; a paragraph with no glyph
    /// inks nothing.
    fn finish(self) -> Option<Rect<f64>> {
        if self.unbounded {
            return None;
        }
        Some(self.rect.unwrap_or(Rect::from_ltrb(0.0, 0.0, 0.0, 0.0)))
    }
}
