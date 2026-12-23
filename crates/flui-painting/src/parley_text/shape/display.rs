//! A layout as the display list carries it: the [`ShapedParagraph`] a
//! [`ParagraphLayout`] paints, its runs naming their faces by blob, its glyphs
//! placed in logical pixels, and the box its glyphs can ink (ADR-0416 §4).

use std::sync::Arc;

use parley::layout::PositionedLayoutItem;
use parley::{Alignment, FontData, Glyph, GlyphRun, Layout, Line};
use smallvec::SmallVec;

use super::{ParagraphLayout, SpanBrush, SpanSourceMap};
use crate::display_list::{FontBlob, FontFace, RunData, ShapedGlyph, ShapedParagraph};
use crate::display_list::{
    INLINE_COORDS, INLINE_FACES, INLINE_GLYPHS, INLINE_LINES, INLINE_RUNS, INLINE_SPANS,
    SpanDescription,
};
use crate::glyphs::{FaceKey, Synthesis};
use crate::parley_text::line_ends::{LineEnds, ROUNDED};
use crate::styling::Color;
use flui_foundation::geometry::{Rect, Size};

impl ParagraphLayout {
    /// The box of the kept lines as a painting of them states it: as high as the
    /// metrics say, and as wide as [`painted_width`](Self::painted_width).
    pub(crate) fn painted_size(&self) -> Size<f64> {
        Size::new(
            f64::from(self.painted_width()),
            f64::from(self.lines.height),
        )
    }

    /// A box every glyph of the kept lines inks within, relative to the
    /// paragraph's origin: what [`ShapedParagraph::ink_bounds`] says of its
    /// painting, read off the lines without collecting it, and a box that holds
    /// that one for lines no layout holds yet. `None` when a face gives no bounds
    /// to take it from.
    pub(crate) fn ink(&self) -> Option<Rect<f64>> {
        let ink = match &self.counted {
            Some(counted) => self.counted_ink(&counted.ends, counted.hang),
            None => *self.shaping.ink.get_or_init(|| {
                let lines = self.shaping.layout.lines().take(self.kept());
                ink_of(lines, |run| Pens::of(run.positioned_glyphs()))
            }),
        };
        ink.map(InkBox::rect)
    }

    /// The box around everywhere the counted lines can put a pen, grown by what any
    /// glyph of the text inks around its own; whitespace hangs up to `hang` past an
    /// end of its line.
    fn counted_ink(&self, ends: &LineEnds, hang: f32) -> Option<InkBox> {
        let around = ends.overhang(|| glyph_overhang(&self.shaping.layout))?;
        if around == InkBox::NOTHING {
            return Some(around);
        }
        let around = around.rect();
        let (width, reach) = (self.alignment_width, self.lines.reach);
        let (left, right) = match self.alignment {
            None => (0.0, reach + hang),
            Some(Alignment::Right) => (width - reach - hang, width + hang),
            Some(Alignment::Center) => {
                let beside = (width - reach) / 2.0 - hang;
                (beside, width - beside)
            }
            Some(_) => (-hang, reach + hang),
        };
        // A pen stands where the clusters before it were added to the start of its
        // line, which rounds otherwise than the line's own sum.
        let rounded = (width + hang) * ROUNDED;
        let (first, last) = self.lines.baselines();
        Some(InkBox::around(Rect::from_ltrb(
            f64::from(left - rounded) + around.min.x,
            f64::from(first) + around.min.y,
            f64::from(right + rounded) + around.max.x,
            f64::from(last) + around.max.y,
        )))
    }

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
        // glyph fills each list once and boxes it without reallocating.
        let (run_count, glyph_count) = self
            .layout()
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
        let mut known_faces = Faces::default();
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
        for (line_index, line) in self.layout().lines().take(self.kept()).enumerate() {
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
                let (position, traits) = known_faces.traits(font);
                if position == faces.len() {
                    faces.push(face_of(font));
                }
                let face = u32::try_from(position).unwrap_or(u32::MAX);
                let em_bounds = traits.em_bounds;
                let synthesis =
                    synthesis_of(&run.synthesis(), run.font_attrs().weight.value(), &traits);
                let font_size = run.font_size();
                let coords_start = coords.len();
                coords.extend(run.normalized_coords().iter().map(|coord| coord.to_bits()));
                let glyph_start = glyphs.len();
                let baseline = glyph_run.baseline();
                let mut pens = Pens::NONE;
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
                    pens.add(x, glyph.y);
                    glyphs.push(ShapedGlyph { id, x, dy });
                }
                if casts.is_some() && glyphs.len() == glyph_start {
                    // Nothing of this run casts the shadow.
                    coords.truncate(coords_start);
                    continue;
                }
                ink.add(em_bounds, pens, font_size, synthesis);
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
        let ink = ink.finish();
        if casts.is_none() && self.counted.is_none() {
            // Every glyph kept: the box `ink` would walk them again for.
            let known = self.shaping.ink.get_or_init(|| ink);
            debug_assert_eq!(*known, ink, "BUG: a painting inks where its layout says");
        }
        ShapedParagraph {
            text: Arc::clone(&self.shaping.text),
            size: self.painted_size(),
            baselines,
            ink: ink.map(InkBox::rect),
            faces,
            runs,
            glyphs,
            coords,
            spans,
        }
    }
}

/// The faces a paragraph's runs name, each with what a run's paint reads of its
/// tables, read once per paragraph. A paragraph names a face or two: they are
/// found by a scan.
#[derive(Default)]
struct Faces(SmallVec<[(FaceKey, FaceTraits); INLINE_FACES]>);

impl Faces {
    /// Where `font` stands among the faces met so far, after them when it is a new
    /// one, and its traits.
    fn traits(&mut self, font: &FontData) -> (usize, FaceTraits) {
        let key = FaceKey {
            blob_id: font.data.id(),
            index: font.index,
        };
        let position = self
            .0
            .iter()
            .position(|(known, _)| *known == key)
            .unwrap_or_else(|| {
                self.0.push((key, FaceTraits::of(font)));
                self.0.len() - 1
            });
        (position, self.0[position].1)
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

/// A run's raster synthesis: fontique's skew rounded to whole degrees, and
/// the bold of painting ARCHITECTURE mapping decision 10, from the run's
/// requested weight and the face's own ([`Synthesis::embolden_weight_for`]).
/// A face with a `wght` axis reaches the weight through its variation
/// coordinates, and a face whose weight class is not a CSS weight
/// (`1..=1000`) has no weight to compare: neither is emboldened.
pub(super) fn synthesis_of(
    synthesis: &parley::fontique::Synthesis,
    requested_weight: f32,
    face: &FaceTraits,
) -> Synthesis {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a skew angle in degrees, clamped to the i8 range first"
    )]
    let skew_degrees = synthesis
        .skew()
        .map_or(0, |degrees| degrees.round().clamp(-127.0, 127.0) as i8);
    let embolden_weight = match face.weight {
        Some(weight) if !face.has_weight_axis => {
            Synthesis::embolden_weight_for(requested_weight, weight)
        }
        _ => 0,
    };
    Synthesis {
        embolden_weight,
        skew_degrees,
    }
}

/// A glyph id past `u16` has no raster key; the glyph is skipped. A sound face holds
/// at most 65,535 glyphs, and a damaged `cmap` can name a larger id. The event runs
/// the subscriber, code of the application's, which may paint the same text.
fn warn_glyph_id(id: u32) {
    tracing::warn!(id, "a glyph id past u16 is not painted");
}

/// What a run's paint reads of its face's tables.
#[derive(Clone, Copy)]
pub(super) struct FaceTraits {
    /// The `head` bounds in em units: `[x_min, y_min, x_max, y_max]`, y up.
    /// `None` when the face has no `head` table or no units per em.
    em_bounds: Option<[f32; 4]>,
    /// The `OS/2` weight class (skrifa falls back to `head`'s `macStyle`);
    /// `None` when the face cannot be read or the class is outside
    /// `1..=1000`.
    weight: Option<f32>,
    /// Whether `fvar` has a `wght` axis.
    has_weight_axis: bool,
}

impl FaceTraits {
    pub(super) fn of(font: &FontData) -> Self {
        use skrifa::MetadataProvider;
        use skrifa::raw::TableProvider;

        let Ok(face) = skrifa::FontRef::from_index(font.data.data(), font.index) else {
            return Self {
                em_bounds: None,
                weight: None,
                has_weight_axis: false,
            };
        };
        let em_bounds = face.head().ok().and_then(|head| {
            let units = f32::from(head.units_per_em());
            (units > 0.0).then(|| {
                [
                    f32::from(head.x_min()) / units,
                    f32::from(head.y_min()) / units,
                    f32::from(head.x_max()) / units,
                    f32::from(head.y_max()) / units,
                ]
            })
        });
        let weight = face.attributes().weight.value();
        let weight_axis = skrifa::Tag::new(b"wght");
        Self {
            em_bounds,
            weight: (1.0..=1000.0).contains(&weight).then_some(weight),
            has_weight_axis: face.axes().iter().any(|axis| axis.tag() == weight_axis),
        }
    }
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

/// How far the contour emboldener moves an outline point, in fake-bold
/// widths: half a width of offset, plus a miter at most `sqrt(2 / 0.0604)`
/// (about 5.75) half-widths long at the sharpest corner it still miters
/// (`dot > -0.9396` in `rasterizer.rs`), rounded up.
const EMBOLDEN_REACH: f64 = 3.4;

/// Where the pens of a glyph run's glyphs lie: the leftmost and the rightmost,
/// the highest and the lowest, relative to the paragraph's origin.
#[derive(Clone, Copy)]
struct Pens {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

impl Pens {
    /// The pens of a run without a glyph.
    const NONE: Self = Self {
        min_x: f32::INFINITY,
        max_x: f32::NEG_INFINITY,
        min_y: f32::INFINITY,
        max_y: f32::NEG_INFINITY,
    };

    /// The pens of `glyphs`, where each stands. A glyph past `u16` is not painted.
    fn of(glyphs: impl Iterator<Item = Glyph>) -> Self {
        let mut pens = Self::NONE;
        for glyph in glyphs.filter(|glyph| u16::try_from(glyph.id).is_ok()) {
            pens.add(glyph.x, glyph.y);
        }
        pens
    }

    /// Adds a glyph whose pen is at `x` on a baseline at `y`.
    fn add(&mut self, x: f32, y: f32) {
        self.min_x = self.min_x.min(x);
        self.max_x = self.max_x.max(x);
        self.min_y = self.min_y.min(y);
        self.max_y = self.max_y.max(y);
    }
}

/// How far around its pen any glyph of `layout`, whose lines hold all of them, inks.
pub(super) fn glyph_overhang(layout: &Layout<SpanBrush>) -> Option<InkBox> {
    ink_of(layout.lines(), |run| Pens::of(run.glyphs()))
}

/// The box the glyphs of `lines` ink within, the pens of each run where `pens` puts
/// them; `None` when a face gives no bounds to take it from.
fn ink_of<'l>(
    lines: impl Iterator<Item = Line<'l, SpanBrush>>,
    pens: impl Fn(&GlyphRun<'l, SpanBrush>) -> Pens,
) -> Option<InkBox> {
    let mut faces = Faces::default();
    let mut ink = InkBounds::default();
    for item in lines.flat_map(|line| line.items()) {
        let PositionedLayoutItem::GlyphRun(glyph_run) = item else {
            continue;
        };
        let run = glyph_run.run();
        let traits = faces.traits(run.font()).1;
        let synthesis = synthesis_of(&run.synthesis(), run.font_attrs().weight.value(), &traits);
        ink.add(
            traits.em_bounds,
            pens(&glyph_run),
            run.font_size(),
            synthesis,
        );
    }
    ink.finish()
}

/// The union of every glyph's ink box, relative to the paragraph's origin.
#[derive(Default)]
struct InkBounds {
    rect: Option<Rect<f64>>,
    /// A glyph's face had no bounds to take its ink from.
    unbounded: bool,
}

impl InkBounds {
    /// Adds the glyphs of a run at `size` px, of a face with `em` bounds, their
    /// pens within `pens`. The glyphs of a run reach alike around their pens, so
    /// the union of their boxes is the box around the outermost pens.
    ///
    /// A glyph's outline lies within its face's `head` bounds (the union of
    /// every glyph in the face), scaled to its size and placed at its pen
    /// position. A synthetic bold moves an outline point by up to
    /// [`EMBOLDEN_REACH`] fake-bold widths, each at most `size / 24` at any
    /// device scale, times the run's `embolden_scale`; an oblique grows it by
    /// the skew over the taller of ascent and descent plus that bold reach;
    /// and every glyph grows by [`GLYPH_INK_MARGIN`] plus a twentieth of an
    /// em for a variable face's instance reaching past its default one's
    /// bounds.
    fn add(&mut self, em: Option<[f32; 4]>, pens: Pens, size: f32, synthesis: Synthesis) {
        if pens.min_x > pens.max_x {
            return;
        }
        let Some([x_min, y_min, x_max, y_max]) = em else {
            self.unbounded = true;
            return;
        };
        // Logical ink geometry is f64. Widen before arithmetic: finite
        // backend coordinates can overflow when adding an aligned pen and
        // the face's overhang in f32.
        let [x_min, y_min, x_max, y_max] = [x_min, y_min, x_max, y_max].map(f64::from);
        let logical_size = f64::from(size);
        // `Synthesis::embolden_width`'s ratio peaks at 1/24, so a width is at most
        // `size / 24` whatever the device scale the rasterizer draws at.
        let bold = EMBOLDEN_REACH * logical_size / 24.0 * f64::from(synthesis.embolden_scale());
        // The rasterizer skews after it emboldens, so the bold reach is
        // skewed too.
        let slant = f64::from(skew_slant(synthesis.skew_degrees))
            * (y_max.abs().max(y_min.abs()) * logical_size + bold);
        let margin = f64::from(GLYPH_INK_MARGIN) + 0.05 * logical_size + bold;
        let rect = Rect::from_ltrb(
            f64::from(pens.min_x) + x_min * logical_size - slant - margin,
            f64::from(pens.min_y) - y_max * logical_size - margin,
            f64::from(pens.max_x) + x_max * logical_size + slant + margin,
            f64::from(pens.max_y) - y_min * logical_size + margin,
        );
        self.rect = Some(self.rect.map_or(rect, |ink| ink.union(&rect)));
    }

    /// The box, `None` when a face gave no bounds; a paragraph with no glyph
    /// inks nothing.
    fn finish(self) -> Option<InkBox> {
        if self.unbounded {
            return None;
        }
        Some(self.rect.map_or(InkBox::NOTHING, InkBox::around))
    }
}

/// The box a paragraph inks within, held in the 16 bytes every laid-out
/// paragraph has room for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::parley_text) struct InkBox([f32; 4]);

impl InkBox {
    /// The box of a paragraph without a glyph.
    const NOTHING: Self = Self([0.0; 4]);

    /// The narrowest box of `f32`s that holds `rect`. A side past their range stands at its
    /// end: a glyph is placed in `f32`, so nothing is drawn past it.
    fn around(rect: Rect<f64>) -> Self {
        #[expect(
            clippy::cast_possible_truncation,
            reason = "stepped to the `f32` below when the nearest one is above"
        )]
        let below = |value: f64| {
            let near = value as f32;
            if f64::from(near) > value {
                near.next_down()
            } else {
                near
            }
        };
        Self(
            [
                below(rect.min.x),
                below(rect.min.y),
                -below(-rect.max.x),
                -below(-rect.max.y),
            ]
            .map(|side: f32| side.clamp(f32::MIN, f32::MAX)),
        )
    }

    fn rect(self) -> Rect<f64> {
        let [min_x, min_y, max_x, max_y] = self.0.map(f64::from);
        Rect::from_ltrb(min_x, min_y, max_x, max_y)
    }
}
