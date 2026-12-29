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
mod route;

use flui_foundation::geometry::{Offset, Point, Rect};
use flui_painting::glyphs::{ColorImage, GlyphContent, GlyphKey, SubpixelBin, Synthesis};
use flui_painting::styling::Color;
use flui_painting::{GlyphFill, GridPlacement, ShapedGlyph, ShapedParagraph, ShapedRun};
use glam::Vec4Swizzles;
use smallvec::SmallVec;

use self::fill::{ParagraphGradients, RunFill};
pub(crate) use self::route::field_quad_bounds;
use self::route::{GlyphRoute, ParagraphRoute};
use super::{DrawBatcher, RecordTarget};
use crate::{
    pixel_space::RootRect,
    record::command_ir::{DrawRun, DrawSegment, ScissorRect},
    record::glyph_quad::{GlyphInstance, GlyphQuad},
    record::instancing::{GlyphPage, GlyphPageKind, PlacedGlyphInstance},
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
    /// glyphs are canonical 3-channel MSDF slots (`MSDF_CANONICAL_SIZE`)
    /// placed at exact floating-point coordinates, so a zoom or a spin asks
    /// the atlas for the same keys on every frame. A colour glyph keeps its
    /// colour image on either route; on the device grid a colour glyph of a
    /// run on the field route is drawn at its device size instead, keyed as
    /// a grid glyph, up to [`COLOR_MAX_DEVICE_SIZE`] pixels and magnified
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
        GlyphDraw { ink, cull, stripes }: GlyphDraw,
    ) -> ParagraphDrawn {
        if target.segment.recording_result().is_err() {
            return ParagraphDrawn::Whole;
        }

        let scissor = state.current_scissor();
        // What shows of it is found before a face is registered or a glyph
        // rasterized into the atlas.
        let shown = cull.map_or(Shown::Whole, |cull| {
            Shown::of(paragraph, position, state, cull)
        });
        let Some((drawn, runs)) = shown.runs(paragraph) else {
            return ParagraphDrawn::Part;
        };
        let cull = cull.filter(|_| drawn == ParagraphDrawn::Part);
        // On the device grid, the paragraph starts at the frame's whole pixels
        // plus the rest: along the lines the rest frame's fraction plus the
        // scaled `position`, across them the boundary that sum fits to. Neither
        // adds the whole pixels first, so a chunk recorded at one whole pixel
        // and replayed at another, and a carried translation in every frame of
        // its motion, place glyphs from the same bits (ADR-0304 §9, ADR-0425 §3).
        let route = ParagraphRoute::of(state, position);

        let mut clip_id = Self::intern_state_clip(target, state);
        let mut recorded = RecordedGlyphs::from(target);
        let mut gradients = ParagraphGradients::default();

        for run in runs {
            // The face first, in a statement of its own: the placement below
            // borrows the atlas for each glyph's slot.
            let key = match atlas.rasterizer_mut().fonts_mut().prepare_run(&run) {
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
            let run_fill = match ink {
                GlyphInk::Text => run.fill().unwrap_or(fill),
                GlyphInk::Silhouette => fill,
            };
            let run_fill = loop {
                let taken = gradients.run_fill(
                    target.segment,
                    target.ramps,
                    run_fill,
                    &run_route,
                    font_size,
                );
                if let Some(taken) = taken {
                    break taken;
                }
                // The next segment's stops start over.
                recorded.close(target, state, scissor);
                target.seal();
                clip_id = Self::intern_state_clip(target, state);
                recorded = RecordedGlyphs::from(target);
                gradients = ParagraphGradients::default();
            };
            recorded.in_gradient |= run_fill.is_gradient();
            match run_route {
                GlyphRoute::Grid(grid) => {
                    for glyph in run.placed_glyphs(key, grid.whole, grid.offset, grid.scale) {
                        let glyph_key = glyph.key.with_subpixels(stripes);
                        let glyph_key = ink_key(atlas, ink, glyph_key, run_fill.foreground);
                        let Some(slot) = atlas.slot(glyph_key) else {
                            continue;
                        };
                        if slot.is_empty() {
                            continue;
                        }
                        // A grid key asks for no distance field.
                        debug_assert_ne!(slot.kind, GlyphSlotKind::Msdf);
                        // A representable placed origin can have bitmap bearings
                        // outside i32. Keep the quad wide until scissor exclusion.
                        let x = i64::from(glyph.x) + i64::from(slot.left);
                        let y = i64::from(glyph.y) - i64::from(slot.top);
                        let (w, h) = (i64::from(slot.size[0]), i64::from(slot.size[1]));
                        if outside_scissor(cull, x, y, w, h) {
                            continue;
                        }

                        let (at, page) = ([x as f32, y as f32], slot_page(slot.kind));
                        if run_fill.is_gradient() {
                            let instance = PlacedGlyphInstance::with_rgba(
                                [at[0], at[1], w as f32, h as f32],
                                slot.texel,
                                page,
                                run_fill.rgba,
                            );
                            recorded.placed(target, run_fill.fill(instance), ink, clip_id);
                        } else if let Some(letter) =
                            GlyphInstance::new(at, slot.size, slot.texel, page, run_fill.rgba)
                        {
                            recorded.letter(target, letter, ink, clip_id);
                        }
                    }
                }
                GlyphRoute::Field { linear, origin } => {
                    let msdf_size = GlyphContent::MSDF_CANONICAL_SIZE;
                    let inv_ratio = msdf_size / font_size;
                    let affine_linear = linear.map(|v| v * field_ratio(font_size));
                    let synthesis = run.synthesis();
                    let edge_bias = field_edge_bias(synthesis, font_size, linear);
                    let baseline = run.baseline();
                    // On the device grid a colour glyph draws at its device
                    // size (ADR-0471 §2); off it, it keeps its field image.
                    let resting = route
                        .device_grid()
                        .map(|grid| run.grid_placement(key, grid.whole, grid.offset, grid.scale));

                    for glyph in run.glyphs() {
                        if !glyph.x.is_finite() || !glyph.dy.is_finite() {
                            continue;
                        }
                        // Asked of the face before any key: the field key
                        // below would leave a 48 px entry for a glyph drawn
                        // at its device size.
                        let mut unplaced = false;
                        if let Some(placement) = &resting
                            && atlas
                                .rasterizer_mut()
                                .fonts_mut()
                                .is_color_glyph(key.face(), glyph.id)
                        {
                            match resting_color_glyph(atlas, placement, glyph, ink, run_fill, cull)
                            {
                                RestingColor::Letter(letter) => {
                                    recorded.letter(target, letter, ink, clip_id);
                                    continue;
                                }
                                RestingColor::Magnified(instance) => {
                                    recorded.placed(target, instance, ink, clip_id);
                                    continue;
                                }
                                RestingColor::Skipped => continue,
                                RestingColor::Unplaced => unplaced = true,
                                RestingColor::NotColor => {}
                            }
                        }
                        let msdf_key = ink_key(
                            atlas,
                            ink,
                            GlyphKey::new(key.face(), glyph.id, msdf_size, SubpixelBin::Zero)
                                .with_variation(key.variation())
                                .with_synthesis(synthesis)
                                .with_msdf(true),
                            run_fill.foreground,
                        );
                        let Some(slot) = atlas.slot(msdf_key) else {
                            continue;
                        };
                        if slot.is_empty() {
                            continue;
                        }

                        let local_x = glyph.x.mul_add(inv_ratio, slot.left as f32);
                        let local_y = (baseline + glyph.dy).mul_add(inv_ratio, -(slot.top as f32));
                        let dst_rect = [local_x, local_y, slot.size[0] as f32, slot.size[1] as f32];
                        let rgba = run_fill.rgba;
                        let instance = match slot.kind {
                            GlyphSlotKind::Msdf => PlacedGlyphInstance::with_msdf(
                                dst_rect, slot.texel, edge_bias, rgba,
                            ),
                            // A field quad lands at any fraction of a pixel
                            // and nothing in the shader covers its edge, so
                            // it takes the slot's transparent gutter: the
                            // bitmap's edge fades into it under bilinear
                            // sampling instead of being cut where the quad
                            // ends (ADR-0454 §6).
                            GlyphSlotKind::Mask | GlyphSlotKind::Color | GlyphSlotKind::Stripes => {
                                PlacedGlyphInstance::with_rgba(
                                    gutter_quad(dst_rect),
                                    slot.texel.map(|texel| texel - GLYPH_BORDER),
                                    slot_page(slot.kind),
                                    rgba,
                                )
                            }
                        };
                        // The device box of the instance's mapped quad: a
                        // glyph a rotation or zoom carries out of the scissor
                        // costs no instance, as a grid glyph outside it does
                        // not. A cached splice culls by the same quad.
                        match field_quad_bounds(affine_linear, origin, instance.dst_rect) {
                            Some((x, y, w, h)) if outside_scissor(cull, x, y, w, h) => continue,
                            None => continue,
                            Some(_) => {}
                        }
                        recorded.placed(
                            target,
                            run_fill.fill(instance).with_affine(affine_linear, origin),
                            ink,
                            clip_id,
                        );
                        // Counted once its field image is recorded: a glyph
                        // neither image of which the atlas placed is not
                        // drawn, and is not counted as drawn.
                        if unplaced {
                            atlas.count_color_glyphs_unplaced(1);
                        }
                    }
                }
            }
        }
        recorded.close(target, state, scissor);
        drawn
    }
}

/// The glyphs of a paragraph recorded into one segment, drawn as one run: letters on the device
/// grid ([`GlyphInstance`]) until one of them is mapped, read off a field or drawn in a gradient,
/// and from there placed glyphs, those before it among them.
struct RecordedGlyphs {
    /// Where its glyphs start in the segment's list of letters and in that of placed glyphs.
    letters: usize,
    placed: usize,
    are_placed: bool,
    /// Whether some of them are drawn in a gradient: the rest then draw through its pipeline.
    in_gradient: bool,
}

impl RecordedGlyphs {
    fn from(target: &RecordTarget<'_>) -> Self {
        Self {
            letters: target.segment.glyph_batch.len(),
            placed: target.segment.placed_glyph_batch.len(),
            are_placed: false,
            in_gradient: false,
        }
    }

    /// Records a letter in `ink`, clipped by `clip_id` (`0` for none).
    fn letter(
        &mut self,
        target: &mut RecordTarget<'_>,
        letter: GlyphInstance,
        ink: GlyphInk,
        clip_id: u32,
    ) {
        if self.are_placed {
            return self.placed(target, letter.as_placed(), ink, clip_id);
        }
        let segment = &mut **target.segment;
        // The batch reports that it is full; the segment's budget, not this
        // batch, decides what a full batch costs.
        let _ = segment.glyph_batch.add_budgeted(
            &mut segment.budget,
            inked(letter, ink).with_clip_id(clip_id),
        );
    }

    /// [`Self::letter`] of a glyph no letter holds, which has the letters before it placed too.
    fn placed(
        &mut self,
        target: &mut RecordTarget<'_>,
        glyph: PlacedGlyphInstance,
        ink: GlyphInk,
        clip_id: u32,
    ) {
        let DrawSegment {
            glyph_batch,
            placed_glyph_batch,
            budget,
            ..
        } = &mut **target.segment;
        if !self.are_placed {
            self.are_placed = true;
            // Given back first: the budget never holds a glyph twice.
            let letters: SmallVec<[GlyphInstance; 32]> =
                SmallVec::from_slice(&glyph_batch.instances[self.letters..]);
            glyph_batch.instances.truncate(budget, self.letters);
            for letter in &letters {
                let _ = placed_glyph_batch.add_budgeted(budget, letter.as_placed());
            }
        }
        let glyph = inked(glyph, ink).with_clip_id(clip_id);
        let _ = placed_glyph_batch.add_budgeted(budget, glyph);
    }

    fn close(&self, target: &mut RecordTarget<'_>, state: &GpuStateStack, scissor: ScissorRect) {
        let segment = &mut **target.segment;
        let glyphs = if self.are_placed {
            self.placed..segment.placed_glyph_batch.len()
        } else {
            self.letters..segment.glyph_batch.len()
        };
        if glyphs.is_empty() {
            return;
        }
        let count = glyphs.len() as u32;
        let run = match (self.are_placed, self.in_gradient) {
            (false, _) => DrawRun::Glyph(glyphs),
            (true, false) => DrawRun::PlacedGlyph(glyphs),
            (true, true) => DrawRun::GradientGlyph(glyphs),
        };
        segment.record_run(run, state.clip_chain_ref());
        let scissors = if self.are_placed {
            &mut segment.placed_glyph_scissors
        } else {
            &mut segment.glyph_scissors
        };
        DrawSegment::push_scissor_span(&mut segment.budget, scissors, scissor, count);
    }
}

/// `glyph` in `ink`: a silhouette under [`GlyphInk::Silhouette`].
fn inked<T: GlyphQuad>(glyph: T, ink: GlyphInk) -> T {
    match ink {
        GlyphInk::Text => glyph,
        GlyphInk::Silhouette => glyph.silhouette(),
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

/// The largest device size, in pixels per em, a colour glyph at rest is
/// rasterized at (ADR-0471 §2): a side of its image at that size costs up to
/// 256 KiB of the colour page, and above it the image at this size is
/// magnified.
pub(crate) const COLOR_MAX_DEVICE_SIZE: f32 = 256.0;

/// How many smaller sizes a colour glyph at rest whose image is wider than
/// the compositor draws is asked at before it keeps its field image: each
/// size is chosen to fit within two pixels, so the second covers a box the
/// first's rounding left a pixel too wide, and the rest a paint whose box
/// does not shrink with its size.
const OVERSIZED_ASKS: usize = 4;

/// What [`resting_color_glyph`] made of a colour glyph.
enum RestingColor {
    /// Its quad on the grid, sampled from its colour image, in the fill's
    /// colour, before the ink's silhouette and the clip.
    Letter(GlyphInstance),
    /// The same with a smaller size's image magnified to the device size.
    Magnified(PlacedGlyphInstance),
    /// Nothing to draw: off the grid's coordinates, an image with no texels,
    /// or an image the scissor shows none of.
    Skipped,
    /// The atlas could not place its image: it draws its field image.
    Unplaced,
    /// No size up to its device size rasterizes to a colour image the
    /// compositor draws: it draws its field image.
    NotColor,
}

/// A colour glyph of a run on the field route drawn on the device grid, at
/// its device size up to [`COLOR_MAX_DEVICE_SIZE`] and above it that size's
/// image magnified about its pen (ADR-0471 §2). Where the image at that size
/// is wider than the compositor draws, the largest size that fits is drawn
/// magnified instead, never the glyph's outline as a mask.
fn resting_color_glyph(
    atlas: &mut TextAtlas,
    placement: &GridPlacement,
    glyph: &ShapedGlyph,
    ink: GlyphInk,
    fill: RunFill,
    cull: ScissorRect,
) -> RestingColor {
    let Some(placed) = placement.place(glyph) else {
        return RestingColor::Skipped;
    };
    let Some((raster_key, image)) = color_raster(atlas, placed.key) else {
        return RestingColor::NotColor;
    };
    let pen = [
        placed.x as f32 + placed.key.x_bin().offset(),
        placed.y as f32,
    ];
    let [left, top] = image.offset;
    let [width, height] = image.size;
    // On the grid at the device size the image's box is whole pixels from
    // the placed origin; smaller, it is that size's box magnified about the
    // pen.
    let quad = if raster_key == placed.key {
        let x = i64::from(placed.x) + i64::from(left);
        let y = i64::from(placed.y) - i64::from(top);
        ColorQuad::Grid([x, y, i64::from(width), i64::from(height)])
    } else {
        let ratio = placed.key.size() / raster_key.size();
        ColorQuad::Magnified {
            linear: [ratio, 0.0, 0.0, ratio],
            dst_rect: [left as f32, -(top as f32), width as f32, height as f32],
        }
    };
    // Culled against the scissor from the box the rasterizer places the
    // image at, before it is rasterized: a paragraph of emoji larger than its
    // viewport would otherwise rasterize every one, and the invisible ones
    // would fill the colour page and evict the visible ones.
    let visible = match quad {
        ColorQuad::Grid([x, y, w, h]) => !outside_scissor(cull, x, y, w, h),
        ColorQuad::Magnified { linear, dst_rect } => field_quad_bounds(linear, pen, dst_rect)
            .is_some_and(|(x, y, w, h)| !outside_scissor(cull, x, y, w, h)),
    };
    if !visible || width == 0 || height == 0 {
        return RestingColor::Skipped;
    }
    let raster_key = ink_key(atlas, ink, raster_key, fill.foreground);
    let Some(slot) = atlas.slot(raster_key) else {
        return RestingColor::Unplaced;
    };
    if slot.kind != GlyphSlotKind::Color {
        return RestingColor::NotColor;
    }
    debug_assert_eq!(
        (slot.left, slot.top, slot.size),
        (left, top, image.size),
        "BUG: the rasterizer places a colour image where `color_image` said it would"
    );
    let page = GlyphPage::new(GlyphPageKind::Color);
    match quad {
        ColorQuad::Grid([x, y, ..]) => {
            let at = [x as f32, y as f32];
            GlyphInstance::new(at, slot.size, slot.texel, page, fill.rgba)
                .map_or(RestingColor::Skipped, RestingColor::Letter)
        }
        ColorQuad::Magnified { linear, dst_rect } => RestingColor::Magnified(
            PlacedGlyphInstance::with_rgba(dst_rect, slot.texel, page, fill.rgba)
                .with_affine(linear, pen),
        ),
    }
}

/// Where a resting colour glyph's image lands.
#[derive(Clone, Copy)]
enum ColorQuad {
    /// `[x, y, w, h]` device pixels, at the device size.
    Grid([i64; 4]),
    /// `dst_rect`, about the pen, mapped by `linear`: a smaller size's
    /// image magnified to the device size.
    Magnified {
        linear: [f32; 4],
        dst_rect: [f32; 4],
    },
}

/// A colour image's box: its top-left `offset` (`left`, and `top` up from
/// the baseline) and its `size`, in pixels.
#[derive(Clone, Copy)]
struct ColorBox {
    offset: [i32; 2],
    size: [u32; 2],
}

/// The key a colour glyph placed at `placed` is rasterized at, and its
/// image's box: `placed` up to [`COLOR_MAX_DEVICE_SIZE`], that size above
/// it, and a smaller size where the image there is wider than the
/// compositor draws. `None` where no such size draws a colour image.
fn color_raster(atlas: &mut TextAtlas, placed: GlyphKey) -> Option<(GlyphKey, ColorBox)> {
    let at_size = |size: f32| {
        GlyphKey::new(placed.face(), placed.glyph_id(), size, SubpixelBin::Zero)
            .with_variation(placed.variation())
            .with_synthesis(placed.synthesis())
    };
    let mut key = if placed.size() > COLOR_MAX_DEVICE_SIZE {
        at_size(COLOR_MAX_DEVICE_SIZE)
    } else {
        placed
    };
    for _ in 0..OVERSIZED_ASKS {
        match atlas.rasterizer_mut().color_image(key)? {
            ColorImage::Image {
                left,
                top,
                width,
                height,
            } => {
                let image = ColorBox {
                    offset: [left, top],
                    size: [width, height],
                };
                return Some((key, image));
            }
            ColorImage::Oversized {
                width,
                height,
                max_axis,
            } => {
                let fit = max_axis.saturating_sub(2) as f32 / width.max(height) as f32;
                key = at_size(key.size() * fit);
            }
            _ => return None,
        }
    }
    None
}

/// The page a slot of `kind` is sampled as.
const fn slot_page(kind: GlyphSlotKind) -> GlyphPage {
    GlyphPage::new(match kind {
        GlyphSlotKind::Mask => GlyphPageKind::Mask,
        GlyphSlotKind::Color => GlyphPageKind::Color,
        GlyphSlotKind::Msdf => GlyphPageKind::Msdf,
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
enum Shown {
    /// The rect holds the whole box: no glyph is tested.
    Whole,
    /// Some of it: the runs that ink between these rows, logical pixels down from the paragraph's
    /// top, each glyph of which is tested.
    Rows(f64, f64),
    /// The rect misses the box.
    Nothing,
}

impl Shown {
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
        const EVERY_ROW: Shown = Shown::Rows(f64::NEG_INFINITY, f64::INFINITY);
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

        use super::{ParagraphDrawn, Shown};
        use crate::pixel_space::RootRect;
        use crate::record::state_stack::GpuStateStack;
        use crate::tests::support::shaped_lines;

        let cull = RootRect::new(0, 200, 100, 100);
        let asked = |count: usize, position: Point<f64>, state: &GpuStateStack| {
            let paragraph = shaped_lines(count);
            let shown = Shown::of(&paragraph, position, state, cull);
            shown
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
        let inside = Shown::of(&paragraph, Point::new(40.0, 240.0), &upright, cull);
        assert_eq!(inside, Shown::Whole);

        let empty = Shown::of(
            &paragraph,
            Point::new(40.0, 240.0),
            &upright,
            RootRect::new(45, 245, 0, 9),
        );
        assert_eq!(empty, Shown::Nothing);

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
