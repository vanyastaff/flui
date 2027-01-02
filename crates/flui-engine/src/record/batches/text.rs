//! Paragraph recording: shaped glyphs → atlas slots → glyph instances.
//!
//! A paragraph reaches the batcher already shaped ([`ShapedParagraph`],
//! ADR-0065, ADR-0416 §4); recording it is handing each run's face to the
//! atlas's rasterizer, routing the run to hinted masks or canonical distance
//! fields (`route`, ADR-0430), placing each glyph in device pixels,
//! fetching (or rasterising) its bitmap through the [`TextAtlas`], and
//! pushing one quad per inked glyph into the segment's glyph batch, with the
//! paint state every other batch gets: the active scissor run and the SDF
//! clip, so a rounded clip rounds text exactly as it rounds the rect behind
//! it.

mod fill;
mod recorder;
mod resting;
mod route;

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::glyphs::{GlyphContent, GlyphKey, Synthesis};
use flui_painting::styling::Color;
use flui_painting::{GlyphFill, ShapedParagraph, ShapedRun};
use glam::Vec4Swizzles;

use self::fill::RunFill;
use self::recorder::ParagraphRecorder;
#[cfg(all(test, feature = "testing"))]
pub(crate) use self::resting::COLOR_MAX_DEVICE_SIZE;
pub(crate) use self::route::field_quad_bounds;
use self::route::{GlyphRoute, ParagraphRoute};
use super::{DrawBatcher, RecordTarget};
use crate::{
    pixel_space::RootRect,
    record::command_ir::ScissorRect,
    record::instancing::{GlyphPage, GlyphPageKind},
    record::resample::mapped_bounds,
    record::state_stack::GpuStateStack,
    resources::glyph_atlas::{GLYPH_BORDER, GlyphSlotKind, TextAtlas},
};

impl DrawBatcher {
    /// Records `paragraph` with its top-left at `position` (local pixels)
    /// under the painter's current state.
    ///
    /// Each run takes the route [`ParagraphRoute::for_run`] gives it. On the
    /// device grid of a frame at rest and uniformly scaled, a run whose
    /// device size is at most 64 pixels per em is rasterised at
    /// `font_size × scale` rounded to `GlyphKey::SIZE_STEP` as hinted masks,
    /// snapped to the device grid with quarter-pixel `SubpixelBin`s. Under a
    /// moving scale or rotation, a
    /// rotated, sheared or non-uniform transform, or above that size, vector
    /// glyphs are 3-channel MSDF slots (`MSDF_CANONICAL_SIZE`, or finer: ADR-0620)
    /// placed at exact floating-point coordinates, so a zoom or a spin asks
    /// the atlas for the same keys on every frame. A colour glyph keeps its
    /// colour image on either route; on the device grid a colour glyph of a
    /// run on the field route is drawn at its device size instead, keyed as
    /// a grid glyph, up to [`resting::COLOR_MAX_DEVICE_SIZE`] pixels and magnified
    /// from that size above it, or from the largest size whose image the
    /// compositor draws (ADR-0471 §2). One the atlas cannot place there
    /// draws its field image and, once that is recorded, is counted
    /// (`RasterCounters::color_glyphs_unplaced`).
    ///
    /// `fill` paints every glyph whose run carries no fill of its own; a
    /// span's fill wins. Its colour, or [`PlacedGradient::flat`] of a
    /// gradient, is the foreground of a colour glyph whose `COLR` paint or
    /// `SVG ` glyph reads one, on either route (`ink_key`); a colour glyph
    /// keeps its own colours under a gradient (ADR-0509). A
    /// [`GlyphInk::Silhouette`] paints every glyph in `fill`, a colour
    /// glyph's coverage included, as a text shadow does (ADR-0309 §3).
    ///
    /// The stops of the gradients its runs are drawn in stand in the segment
    /// its glyphs are recorded in: a run whose gradient the segment has no
    /// room for begins the next one.
    ///
    /// [`PlacedGradient::flat`]: flui_painting::PlacedGradient::flat
    ///
    /// A run whose face the rasterizer cannot register (its blob holds no
    /// face at the run's index) is not drawn; the rest of the paragraph is.
    ///
    /// With [`GlyphDraw::stripes`], a grid glyph's mask holds a coverage for each stripe of a
    /// pixel, which the frame takes or leaves (ADR-0528).
    ///
    /// Glyphs outside [`GlyphDraw::cull`] are not recorded: a paragraph whose ink it misses returns
    /// before registering a face or rasterising a glyph, only the runs that ink on the rows it shows
    /// are walked, and each of their glyphs is tested by its quad (on the field route, the device
    /// box of the mapped quad). The answer says whether one may have been left out.
    pub(crate) fn draw_paragraph(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        atlas: &mut TextAtlas,
        paragraph: &ShapedParagraph,
        position: Point<f64>,
        fill: &GlyphFill,
        draw: GlyphDraw,
    ) -> ParagraphDrawn {
        if target.segment.recording_result().is_err() {
            return ParagraphDrawn::Whole;
        }

        // What shows of it is found before a face is registered or a glyph
        // rasterized into the atlas.
        let visible_text = (draw.cull).map_or(VisibleText::Whole, |cull| {
            VisibleText::of(paragraph, position, state, cull)
        });
        let Some((drawn, runs)) = visible_text.runs(paragraph) else {
            return ParagraphDrawn::Part;
        };
        let cull = draw.cull.filter(|_| drawn == ParagraphDrawn::Part);
        let draw = GlyphDraw { cull, ..draw };
        // On the device grid, the paragraph starts at the frame's whole pixels
        // plus the rest: along the lines the rest frame's fraction plus the
        // scaled `position`, across them the boundary that sum fits to. Neither
        // adds the whole pixels first, so a chunk recorded at one whole pixel
        // and replayed at another, and a carried translation in every frame of
        // its motion, place glyphs from the same bits (ADR-0304 §9, ADR-0425 §3).
        let route = if paragraph.is_along() {
            ParagraphRoute::along(state, position)
        } else {
            ParagraphRoute::of(state, position)
        };
        let mut recorder = ParagraphRecorder::new(target, state, atlas, draw);
        for run in runs {
            let key = match recorder
                .atlas
                .rasterizer_mut()
                .fonts_mut()
                .prepare_run(&run)
            {
                Ok(key) => key,
                Err(error) => {
                    tracing::warn!(?error, face = ?run.face().key(), "a run's face is not drawn");
                    continue;
                }
            };
            let font_size = run.font_size();
            let run_route = route.for_run(font_size);
            if matches!(run_route, GlyphRoute::Field { .. })
                && (!font_size.is_finite() || font_size <= 0.0)
            {
                continue;
            }
            let run_fill = match draw.ink {
                GlyphInk::Text => run.fill().unwrap_or(fill),
                GlyphInk::Silhouette => fill,
            };
            // Along a line the space of a glyph's quad is turned with it, and that of a gradient is
            // the paragraph's: one colour stands for the gradient there.
            let run_fill = match run_fill {
                GlyphFill::Gradient(gradient) if paragraph.is_along() => {
                    RunFill::color(gradient.flat())
                }
                _ => recorder.run_fill(run_fill, &run_route, font_size),
            };
            match run_route {
                GlyphRoute::Grid(grid) => recorder.grid_run(&run, key, grid, run_fill),
                GlyphRoute::Field { linear, origin } => {
                    recorder.field_run(&run, key, (linear, origin), route.device_grid(), run_fill);
                }
            }
        }
        recorder.close();
        drawn
    }
}

/// Logical pixels per texel of a canonical field, in a run set at `font_size`.
fn field_ratio(font_size: f32) -> f32 {
    font_size / GlyphContent::MSDF_CANONICAL_SIZE
}

/// How a paragraph's glyphs are recorded.
#[derive(Clone, Copy, Debug)]
pub(crate) struct GlyphDraw {
    pub(crate) ink: GlyphInk,
    /// The pixels a glyph outside of which is left out; `None` keeps every glyph.
    pub(crate) cull: ScissorRect,
    /// Whether the display it is drawn for has stripes.
    pub(crate) stripes: bool,
}

/// What a paragraph's glyphs are drawn in: see [`DrawBatcher::draw_paragraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphInk {
    /// The fills of its runs over the fill of the paragraph, colour glyphs as drawn.
    Text,
    /// Every glyph's coverage in the paragraph colour: a text shadow.
    Silhouette,
}

/// Whether [`GlyphDraw::cull`] may have left out a glyph of the paragraph drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(crate) enum ParagraphDrawn {
    /// Every glyph is recorded, whatever the rect.
    Whole,
    /// The rect does not hold the box of its ink.
    Part,
}

/// The texels a field glyph's outline grows by on each side, at the field's
/// canonical size, so that its synthetic bold is the grid's at the run's
/// device size (painting ARCHITECTURE, mapping decision 10). The slot was
/// emboldened at the canonical size, where the fake-bold ratio is 1/32; a
/// run drawn smaller grows by the ratio at its own size, up to 1/24, and the
/// difference is drawn by the shader. The device size is the font size under
/// the area scale of `linear` (the CTM's linear part, column-major); `0.0`
/// for a run with no synthetic bold or a degenerate transform.
fn field_edge_bias(synthesis: Synthesis, font_size: f32, linear: [f32; 4]) -> f32 {
    let canonical = GlyphContent::MSDF_CANONICAL_SIZE;
    let [a, b, c, d] = linear;
    let device_size = font_size * (a * d - b * c).abs().sqrt();
    if synthesis.embolden_weight == 0 || !device_size.is_finite() || device_size <= 0.0 {
        return 0.0;
    }
    let at_device = synthesis.embolden_width(device_size) * canonical / device_size;
    ((at_device - synthesis.embolden_width(canonical)) / 2.0).max(0.0)
}

/// `quad` (`[x, y, w, h]` in a slot's texels) grown by the clear texels on
/// each side of the slot.
fn gutter_quad(quad: [f32; 4]) -> [f32; 4] {
    let border = GLYPH_BORDER as f32;
    let [x, y, width, height] = quad;
    [
        x - border,
        y - border,
        2.0f32.mul_add(border, width),
        2.0f32.mul_add(border, height),
    ]
}

/// The page a slot of `kind` is sampled as.
const fn slot_page(kind: GlyphSlotKind) -> GlyphPage {
    GlyphPage::new(match kind {
        GlyphSlotKind::Mask => GlyphPageKind::Mask,
        GlyphSlotKind::Color => GlyphPageKind::Color,
        GlyphSlotKind::Msdf(fineness) => GlyphPageKind::Msdf(fineness),
        GlyphSlotKind::Stripes => GlyphPageKind::Stripes,
    })
}

#[inline]
/// The atlas key of `key` drawn in `ink`, `fill` being the colour a text
/// glyph is painted in.
///
/// Text keys a colour glyph a form of which reads the foreground (a `COLR`
/// paint of `CPAL` index `0xFFFF`, an `SVG ` glyph painting `currentColor`)
/// with `fill` ([`FontRegistry::color_glyph_foreground`]); every other
/// glyph keeps its key, so a colour animation misses the atlas only for
/// those glyphs. A silhouette keeps every key: it reads the image's alpha
/// alone, which an opaque foreground leaves as the rasterizer's opaque
/// default does, so a text shadow rasterizes a colour glyph once whatever
/// its colour.
///
/// [`FontRegistry::color_glyph_foreground`]: flui_painting::glyphs::FontRegistry::color_glyph_foreground
fn ink_key(atlas: &mut TextAtlas, ink: GlyphInk, key: GlyphKey, fill: Color) -> GlyphKey {
    match ink {
        GlyphInk::Text => atlas
            .rasterizer_mut()
            .fonts_mut()
            .color_glyph_foreground(key, fill),
        GlyphInk::Silhouette => key,
    }
}

/// Whether a `w × h` quad at `(x, y)` shares no pixel with `scissor`.
pub(crate) fn outside_scissor(scissor: ScissorRect, x: i64, y: i64, w: i64, h: i64) -> bool {
    scissor.is_some_and(|scissor| scissor.misses(x, y, w, h))
}

/// What a cull rect leaves of a paragraph, found from the box of its ink before any of its runs is
/// walked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum VisibleText {
    /// The rect holds the whole box: no glyph is tested.
    Whole,
    /// Some of it: the runs that ink between these rows, logical pixels down from the paragraph's
    /// top, each glyph of which is tested.
    Rows(f64, f64),
    /// The rect misses the box.
    Nothing,
}

impl VisibleText {
    /// The runs of `paragraph` to draw, and whether one of its glyphs may be left out; `None` for
    /// none of them.
    fn runs(
        self,
        paragraph: &ShapedParagraph,
    ) -> Option<(ParagraphDrawn, impl ExactSizeIterator<Item = ShapedRun<'_>>)> {
        let (drawn, top, bottom) = match self {
            Self::Nothing => return None,
            Self::Whole => (ParagraphDrawn::Whole, f64::NEG_INFINITY, f64::INFINITY),
            Self::Rows(top, bottom) => (ParagraphDrawn::Part, top, bottom),
        };
        Some((drawn, paragraph.runs_between(top, bottom)))
    }

    /// What `cull` leaves of `paragraph` at `position` under `state`'s transform.
    ///
    /// The box and the rows are grown by what hinting and the padding of a distance field put
    /// around a glyph. Every row is asked for where they are not known: a face without bounds, a
    /// transform with no inverse, a coordinate that is not finite.
    fn of(
        paragraph: &ShapedParagraph,
        position: Point<f64>,
        state: &GpuStateStack,
        cull: RootRect,
    ) -> Self {
        const EVERY_ROW: VisibleText = VisibleText::Rows(f64::NEG_INFINITY, f64::INFINITY);
        if cull.is_empty() {
            return Self::Nothing;
        }
        let finite = |rect: Rect<f64>| {
            [rect.min_x(), rect.min_y(), rect.max_x(), rect.max_y()]
                .iter()
                .all(|side| side.is_finite())
                .then_some(rect)
        };
        let ctm = state.ctm();
        let matrix = ctm.draw();
        let to_device =
            glam::DAffine2::from_cols(matrix.x_axis.xy(), matrix.y_axis.xy(), matrix.w_axis.xy());
        let ink = paragraph
            .ink_bounds()
            .and_then(|ink| finite(ink.translate_offset(Offset::new(position.x, position.y))));
        let Some(ink) = ink.filter(|_| to_device.is_finite()) else {
            return EVERY_ROW;
        };
        let texel = f64::from(paragraph.largest_font_size() / GlyphContent::MSDF_CANONICAL_SIZE);
        let linear = to_device.matrix2;
        let scale = linear.x_axis.length().max(linear.y_axis.length());
        let padding = (f64::from(GlyphContent::MSDF_PX_RANGE) * texel * scale).ceil() + 4.0;
        let Some(ink) = finite(mapped_bounds(to_device, ink).inflate(padding, padding)) else {
            return EVERY_ROW;
        };
        if cull.holds(ink.min_x(), ink.min_y(), ink.width(), ink.height()) {
            return Self::Whole;
        }
        let cull = cull.bounds();
        if ink.max_x() <= cull.min_x()
            || ink.max_y() <= cull.min_y()
            || ink.min_x() >= cull.max_x()
            || ink.min_y() >= cull.max_y()
        {
            return Self::Nothing;
        }
        if !linear.determinant().is_normal() {
            return EVERY_ROW;
        }
        let shown = mapped_bounds(to_device.inverse(), cull.inflate(padding, padding));
        finite(shown).map_or(EVERY_ROW, |shown| {
            Self::Rows(shown.min_y() - position.y, shown.max_y() - position.y)
        })
    }
}

#[cfg(test)]
mod tests {
    use flui_painting::glyphs::Synthesis;

    use super::field_edge_bias;

    fn bold(embolden_weight: u16) -> Synthesis {
        Synthesis::new(embolden_weight, 0)
    }

    const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    /// A cull rect many lines up a long paragraph asks for the few runs beside it, whatever its
    /// length, and for every run where the rows cannot be told: under a transform with no inverse
    /// or at a position that is not finite.
    #[cfg(feature = "testing")]
    #[test]
    fn a_cut_paragraph_asks_for_the_runs_beside_the_rect() {
        use flui_foundation::geometry::{Offset, Point};

        use super::{ParagraphDrawn, VisibleText};
        use crate::pixel_space::RootRect;
        use crate::record::state_stack::GpuStateStack;
        use crate::tests::support::shaped_lines;

        let cull = RootRect::new(0, 200, 100, 100);
        let asked = |count: usize, position: Point<f64>, state: &GpuStateStack| {
            let paragraph = shaped_lines(count);
            let visible_text = VisibleText::of(&paragraph, position, state, cull);
            visible_text
                .runs(&paragraph)
                .map(|(drawn, runs)| (drawn, runs.len()))
        };
        let upright = GpuStateStack::new();
        let (drawn, few) = asked(100, Point::ZERO, &upright).expect("some lines show");
        assert_eq!(drawn, ParagraphDrawn::Part);
        assert!((4..20).contains(&few), "{few} runs");
        assert_eq!(asked(1000, Point::ZERO, &upright), Some((drawn, few)));
        assert_eq!(asked(100, Point::new(200.0, 0.0), &upright), None);

        let paragraph = shaped_lines(1);
        let inside = VisibleText::of(&paragraph, Point::new(40.0, 240.0), &upright, cull);
        assert_eq!(inside, VisibleText::Whole);

        let empty = VisibleText::of(
            &paragraph,
            Point::new(40.0, 240.0),
            &upright,
            RootRect::new(45, 245, 0, 9),
        );
        assert_eq!(empty, VisibleText::Nothing);

        let mut flat = GpuStateStack::new();
        flat.translate(Offset::new(0.0, 250.0));
        flat.scale(1.0, 0.0);
        let every = Some((ParagraphDrawn::Part, 100));
        assert_eq!(asked(100, Point::ZERO, &flat), every, "no inverse");
        assert_eq!(asked(100, Point::new(0.0, f64::NAN), &upright), every);
    }

    /// The edge bias is half the fake-bold width the run's device size asks
    /// for over the canonical slot's, in canonical texels: a quarter texel
    /// for a Bold at 9 px and below (1/24 against 1/32 of 48), scaled by
    /// the added weight, nothing from 36 px up, and the device size is the
    /// font size under the transform's area scale, whatever its rotation or
    /// mirror.
    #[test]
    fn field_edge_bias_is_the_width_the_canonical_slot_lacks() {
        let full = bold(Synthesis::FULL_EMBOLDEN_WEIGHT);
        let close = |got: f32, want: f32| (got - want).abs() < 1e-5;
        assert!(close(field_edge_bias(full, 9.0, IDENTITY), 0.25));
        assert!(close(field_edge_bias(full, 4.0, IDENTITY), 0.25));
        assert!(close(
            field_edge_bias(bold(Synthesis::MAX_EMBOLDEN_WEIGHT), 9.0, IDENTITY),
            0.5
        ));
        assert!(close(
            field_edge_bias(bold(200), 9.0, IDENTITY),
            0.25 * 2.0 / 3.0
        ));
        for size in [36.0, 48.0, 200.0] {
            assert!(
                close(field_edge_bias(full, size, IDENTITY), 0.0),
                "{size} px"
            );
        }
        let at_20 = field_edge_bias(full, 20.0, IDENTITY);
        assert!(at_20 > 0.0 && at_20 < 0.25, "between the keys: {at_20}");
        let (sin, cos) = 0.7_f32.sin_cos();
        for linear in [
            [2.0, 0.0, 0.0, 2.0],
            [-2.0, 0.0, 0.0, 2.0],
            [2.0 * cos, 2.0 * sin, -2.0 * sin, 2.0 * cos],
        ] {
            assert!(
                close(field_edge_bias(full, 10.0, linear), at_20),
                "{linear:?} draws 10 px at 20 device px"
            );
        }
    }

    /// No synthetic bold, or a transform with no area, draws no bias.
    #[test]
    fn field_edge_bias_is_zero_without_bold_or_area() {
        let full = bold(Synthesis::FULL_EMBOLDEN_WEIGHT);
        assert_eq!(field_edge_bias(bold(0), 9.0, IDENTITY), 0.0);
        for linear in [
            [0.0; 4],
            [1.0, 2.0, 0.5, 1.0],
            [f32::NAN, 0.0, 0.0, 1.0],
            [f32::INFINITY, 0.0, 0.0, 1.0],
        ] {
            assert_eq!(field_edge_bias(full, 9.0, linear), 0.0, "{linear:?}");
        }
    }
}
