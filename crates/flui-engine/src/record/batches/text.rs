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

mod route;

use flui_foundation::geometry::Point;
use flui_painting::glyphs::{ColourGlyph, GlyphContent, GlyphKey, SubpixelBin, Synthesis};
use flui_painting::styling::Color;
use flui_painting::{GridPlacement, ShapedGlyph, ShapedParagraph};

pub(crate) use self::route::field_quad_bounds;
use self::route::{GlyphRoute, ParagraphRoute};
use super::{DrawBatcher, RecordTarget};
use crate::{
    record::command_ir::{DrawRun, DrawSegment},
    record::instancing::GlyphInstance,
    record::state_stack::GpuStateStack,
    resources::glyph_atlas::{GlyphSlotKind, TextAtlas},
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
    /// colour image on either route; on the device grid of a frame at rest a
    /// colour glyph of a run on the field route is drawn at its device size
    /// instead, keyed as a grid glyph, up to [`COLOUR_MAX_DEVICE_SIZE`]
    /// pixels and magnified from that size above it (ADR-0471 §2). One the
    /// atlas cannot place there draws its field image and is counted
    /// (`RasterCounters::colour_glyphs_unplaced`).
    ///
    /// `color` paints every glyph whose run carries no span colour; a span
    /// colour wins, and the same colour is the foreground of a `COLR` glyph
    /// whose paint reads one, on either route (`ink_key`). A
    /// [`GlyphInk::Silhouette`] paints every glyph in `color`, a colour
    /// glyph's coverage included, as a text shadow does (ADR-0309 §3).
    ///
    /// A run whose face the rasterizer cannot register (its blob holds no
    /// face at the run's index) is not drawn; the rest of the paragraph is.
    ///
    /// Under [`GlyphCull::Scissor`], a paragraph whose
    /// [`ShapedParagraph::ink_bounds`] lies wholly outside the active scissor
    /// returns before registering faces, rasterising glyphs, or walking
    /// placement. Otherwise, glyphs whose quad (on the field route, the device
    /// box of the mapped quad) lies outside the active scissor are not
    /// recorded.
    #[expect(
        clippy::too_many_arguments,
        reason = "the record target, the state and the atlas are disjoint FramePainter borrows; \
                  the paragraph, its position, colour, ink and cull each shape the draw"
    )]
    pub(crate) fn draw_paragraph(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        atlas: &mut TextAtlas,
        paragraph: &ShapedParagraph,
        position: Point<f64>,
        color: Color,
        ink: GlyphInk,
        cull: GlyphCull,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }

        let scissor = state.current_scissor();
        // The scissor a glyph outside of which is left out: the active one,
        // or none while the chunk is captured, whose recording is culled
        // where it is spliced instead (ADR-0306 §2).
        let cull = match cull {
            GlyphCull::Scissor => scissor,
            GlyphCull::None => None,
        };
        // Reject a wholly off-scissor paragraph before registering faces or
        // rasterizing masks/MSDF glyphs into the atlas.
        if let Some(cull_rect) = cull
            && paragraph_outside_scissor(paragraph, position, state, cull_rect)
        {
            return;
        }
        // On the device grid, the paragraph's top-left is the frame's whole
        // pixels plus the rest: the rest frame's fraction plus the scaled
        // `position`. Neither adds the whole pixels first, so a chunk
        // recorded at one whole pixel and replayed at another, and a carried
        // translation in every frame of its motion, place glyphs from the
        // same bits (ADR-0304 §9, ADR-0425 §3).
        let route = ParagraphRoute::of(state, position);

        let default_rgba = color.to_rgba_f32_array();
        let clip_id = Self::intern_state_clip(target, state);
        let run_start = target.segment.glyph_batch.len();

        for run in paragraph.runs() {
            // The face first, in a statement of its own: the placement below
            // borrows the atlas for each glyph's slot.
            let key = match atlas.rasterizer_mut().fonts_mut().prepare_run(&run) {
                Ok(key) => key,
                Err(error) => {
                    tracing::warn!(?error, face = ?run.face().key(), "a run's face is not drawn");
                    continue;
                }
            };
            match route.for_run(run.font_size()) {
                GlyphRoute::Grid {
                    scale,
                    whole,
                    offset,
                } => {
                    for glyph in run.placed_glyphs(key, whole, offset, scale) {
                        let glyph_key =
                            ink_key(atlas, ink, glyph.key, glyph.color.unwrap_or(color));
                        let Some(slot) = atlas.slot(glyph_key) else {
                            continue;
                        };
                        if slot.is_empty() {
                            continue;
                        }
                        // A grid key asks for no distance field, so its slot
                        // is a mask or a colour image.
                        debug_assert_ne!(slot.kind, GlyphSlotKind::Msdf);
                        // A representable placed origin can have bitmap bearings
                        // outside i32. Keep the quad wide until scissor exclusion.
                        let x = i64::from(glyph.x) + i64::from(slot.left);
                        let y = i64::from(glyph.y) - i64::from(slot.top);
                        let (w, h) = (i64::from(slot.size[0]), i64::from(slot.size[1]));
                        if outside_scissor(cull, x, y, w, h) {
                            continue;
                        }

                        let fill_rgba = resolve_fill_rgba(ink, glyph.color, default_rgba);
                        let mut instance = GlyphInstance::with_rgba(
                            [x as f32, y as f32, w as f32, h as f32],
                            slot.texel,
                            slot.kind.uses_color_page(),
                            fill_rgba,
                        );
                        if ink == GlyphInk::Silhouette {
                            instance = instance.silhouette(slot.kind == GlyphSlotKind::Color);
                        }
                        if clip_id != 0 {
                            instance = instance.with_clip_id(clip_id);
                        }

                        let _ = target
                            .segment
                            .glyph_batch
                            .add_budgeted(&mut target.segment.budget, instance);
                    }
                }
                GlyphRoute::Field { linear, origin } => {
                    let font_size = run.font_size();
                    if !font_size.is_finite() || font_size <= 0.0 {
                        continue;
                    }
                    let msdf_size = GlyphContent::MSDF_CANONICAL_SIZE;
                    let ratio = font_size / msdf_size;
                    let inv_ratio = msdf_size / font_size;
                    let affine_linear = linear.map(|v| v * ratio);
                    let run_color = run.color();
                    let synthesis = run.synthesis();
                    let edge_bias = field_edge_bias(synthesis, font_size, linear);
                    let baseline = run.baseline();
                    // At rest on the grid a colour glyph draws at its device
                    // size (ADR-0471 §2); off it, it keeps its field image.
                    let resting = match route.resting_grid() {
                        Some(GlyphRoute::Grid {
                            scale,
                            whole,
                            offset,
                        }) => Some(run.grid_placement(key, whole, offset, scale)),
                        _ => None,
                    };

                    for glyph in run.glyphs() {
                        if !glyph.x.is_finite() || !glyph.dy.is_finite() {
                            continue;
                        }
                        // Asked of the face before any key: the field key
                        // below would leave a 48 px entry for a glyph drawn
                        // at its device size.
                        if let Some(placement) = &resting
                            && let Some(colour) = atlas
                                .rasterizer_mut()
                                .fonts_mut()
                                .colour_glyph(key.face(), glyph.id)
                        {
                            let fill = RestingFill {
                                ink,
                                key_colour: run_color.unwrap_or(color),
                                rgba: resolve_fill_rgba(ink, run_color, default_rgba),
                            };
                            match resting_colour_glyph(atlas, placement, glyph, colour, fill, cull)
                            {
                                RestingColour::Drawn { mut instance, kind } => {
                                    if ink == GlyphInk::Silhouette {
                                        instance =
                                            instance.silhouette(kind == GlyphSlotKind::Color);
                                    }
                                    if clip_id != 0 {
                                        instance = instance.with_clip_id(clip_id);
                                    }
                                    let _ = target
                                        .segment
                                        .glyph_batch
                                        .add_budgeted(&mut target.segment.budget, instance);
                                    continue;
                                }
                                RestingColour::Skipped => continue,
                                RestingColour::Unplaced => atlas.count_colour_glyphs_unplaced(1),
                            }
                        }
                        let msdf_key = ink_key(
                            atlas,
                            ink,
                            GlyphKey::new(key.face(), glyph.id, msdf_size, SubpixelBin::Zero)
                                .with_variation(key.variation())
                                .with_synthesis(synthesis)
                                .with_msdf(true),
                            run_color.unwrap_or(color),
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
                        // The device box of the mapped quad: a glyph a
                        // rotation or zoom carries out of the scissor costs
                        // no instance, as a grid glyph outside it does not.
                        match field_quad_bounds(affine_linear, origin, dst_rect) {
                            Some((x, y, w, h)) if outside_scissor(cull, x, y, w, h) => continue,
                            None => continue,
                            Some(_) => {}
                        }
                        let fill_rgba = resolve_fill_rgba(ink, run_color, default_rgba);
                        let mut instance = match slot.kind {
                            GlyphSlotKind::Msdf => {
                                GlyphInstance::with_msdf(dst_rect, slot.texel, edge_bias, fill_rgba)
                            }
                            GlyphSlotKind::Mask | GlyphSlotKind::Color => GlyphInstance::with_rgba(
                                dst_rect,
                                slot.texel,
                                slot.kind.uses_color_page(),
                                fill_rgba,
                            ),
                        };
                        if ink == GlyphInk::Silhouette {
                            instance = instance.silhouette(slot.kind == GlyphSlotKind::Color);
                        }
                        instance = instance.with_affine(affine_linear, origin);
                        if clip_id != 0 {
                            instance = instance.with_clip_id(clip_id);
                        }

                        let _ = target
                            .segment
                            .glyph_batch
                            .add_budgeted(&mut target.segment.budget, instance);
                    }
                }
            }
        }
        let run_end = target.segment.glyph_batch.len();
        if run_end > run_start {
            target
                .segment
                .record_run(DrawRun::Glyph(run_start..run_end), state.clip_chain_ref());
            DrawSegment::push_scissor_span(
                &mut target.segment.budget,
                &mut target.segment.glyph_scissors,
                scissor,
                (run_end - run_start) as u32,
            );
        }
    }
}

/// How a paragraph's glyphs take colour: see [`DrawBatcher::draw_paragraph`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphInk {
    /// Span colours over the paragraph colour, colour glyphs as drawn.
    Text,
    /// Every glyph's coverage in the paragraph colour: a text shadow.
    Silhouette,
}

/// Whether recording a paragraph leaves out the glyphs outside the active
/// scissor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlyphCull {
    /// Left out: the IR is drawn only where it is recorded.
    Scissor,
    /// Kept: a chunk captured for the recording cache is spliced under
    /// other scissors, and the splice culls against each (ADR-0306 §2).
    None,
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

/// The largest device size, in pixels per em, a colour glyph at rest is
/// rasterized at (ADR-0471 §2): a side of its image at that size costs up to
/// 256 KiB of the colour page, and above it the image at this size is
/// magnified.
pub(crate) const COLOUR_MAX_DEVICE_SIZE: f32 = 256.0;

/// How a colour glyph at rest takes colour: the ink, the colour its `COLR`
/// foreground is keyed with, and the instance's fill.
#[derive(Clone, Copy)]
struct RestingFill {
    ink: GlyphInk,
    key_colour: Color,
    rgba: [f32; 4],
}

/// What [`resting_colour_glyph`] made of a colour glyph.
enum RestingColour {
    /// Its quad on the grid, in the fill's colour, before the ink's
    /// silhouette and the clip; `kind` is what the atlas placed.
    Drawn {
        instance: GlyphInstance,
        kind: GlyphSlotKind,
    },
    /// Nothing to draw: off the grid's coordinates, outside the scissor, or
    /// an image with no texels.
    Skipped,
    /// The atlas could not place its image: it draws its field image.
    Unplaced,
}

/// A colour glyph of a run on the field route drawn on the grid of a frame at
/// rest, at its device size up to [`COLOUR_MAX_DEVICE_SIZE`] and above it
/// that size's image magnified about its pen (ADR-0471 §2).
fn resting_colour_glyph(
    atlas: &mut TextAtlas,
    placement: &GridPlacement,
    glyph: &ShapedGlyph,
    colour: ColourGlyph,
    fill: RestingFill,
    cull: crate::record::command_ir::ScissorRect,
) -> RestingColour {
    let Some(placed) = placement.place(glyph) else {
        return RestingColour::Skipped;
    };
    let device_size = placed.key.size();
    let pen = [
        placed.x as f32 + placed.key.x_bin().offset(),
        placed.y as f32,
    ];
    // The glyph is culled against the scissor from the ink box its face
    // states before it is rasterized: a paragraph of emoji larger than its
    // viewport would otherwise rasterize every one, and the invisible ones
    // would fill the colour page and evict the visible ones. A face that
    // states no box is culled once its image is placed, below.
    if let Some([left, top, right, bottom]) = colour.ink_ems {
        let quad = [
            left * device_size,
            top * device_size,
            (right - left) * device_size,
            (bottom - top) * device_size,
        ];
        // A pixel of margin on each side for the image's rounded bearings.
        let padded = [quad[0] - 1.0, quad[1] - 1.0, quad[2] + 2.0, quad[3] + 2.0];
        match field_quad_bounds([1.0, 0.0, 0.0, 1.0], pen, padded) {
            Some((x, y, w, h)) if outside_scissor(cull, x, y, w, h) => {
                return RestingColour::Skipped;
            }
            None => return RestingColour::Skipped,
            Some(_) => {}
        }
    }
    let magnified = device_size > COLOUR_MAX_DEVICE_SIZE;
    let raster_key = if magnified {
        GlyphKey::new(
            placed.key.face(),
            placed.key.glyph_id(),
            COLOUR_MAX_DEVICE_SIZE,
            SubpixelBin::Zero,
        )
        .with_variation(placed.key.variation())
        .with_synthesis(placed.key.synthesis())
    } else {
        placed.key
    };
    let raster_key = ink_key(atlas, fill.ink, raster_key, fill.key_colour);
    let Some(slot) = atlas.slot(raster_key) else {
        return RestingColour::Unplaced;
    };
    if slot.is_empty() {
        return RestingColour::Skipped;
    }
    // A grid key asks for no distance field.
    debug_assert_ne!(slot.kind, GlyphSlotKind::Msdf);
    let size = [slot.size[0] as f32, slot.size[1] as f32];
    let instance = if magnified {
        let ratio = device_size / COLOUR_MAX_DEVICE_SIZE;
        let linear = [ratio, 0.0, 0.0, ratio];
        let dst_rect = [slot.left as f32, -(slot.top as f32), size[0], size[1]];
        match field_quad_bounds(linear, pen, dst_rect) {
            Some((x, y, w, h)) if outside_scissor(cull, x, y, w, h) => {
                return RestingColour::Skipped;
            }
            None => return RestingColour::Skipped,
            Some(_) => {}
        }
        GlyphInstance::with_rgba(dst_rect, slot.texel, slot.kind.uses_color_page(), fill.rgba)
            .with_affine(linear, pen)
    } else {
        let x = i64::from(placed.x) + i64::from(slot.left);
        let y = i64::from(placed.y) - i64::from(slot.top);
        if outside_scissor(cull, x, y, i64::from(slot.size[0]), i64::from(slot.size[1])) {
            return RestingColour::Skipped;
        }
        GlyphInstance::with_rgba(
            [x as f32, y as f32, size[0], size[1]],
            slot.texel,
            slot.kind.uses_color_page(),
            fill.rgba,
        )
    };
    RestingColour::Drawn {
        instance,
        kind: slot.kind,
    }
}

#[inline]
/// The atlas key of `key` drawn in `ink`, `fill` being the colour a text
/// glyph is painted in.
///
/// Text keys a `COLR` glyph whose paint reads the foreground with `fill`
/// ([`FontRegistry::colr_foreground`]); every other glyph keeps its key, so
/// a colour animation misses the atlas only for those glyphs. A silhouette
/// keeps every key: it reads the image's alpha alone, which an opaque
/// foreground leaves as the rasterizer's opaque default does, so a text
/// shadow rasterizes a colour glyph once whatever its colour.
///
/// [`FontRegistry::colr_foreground`]: flui_painting::glyphs::FontRegistry::colr_foreground
fn ink_key(atlas: &mut TextAtlas, ink: GlyphInk, key: GlyphKey, fill: Color) -> GlyphKey {
    match ink {
        GlyphInk::Text => atlas
            .rasterizer_mut()
            .fonts_mut()
            .colr_foreground(key, fill),
        GlyphInk::Silhouette => key,
    }
}

fn resolve_fill_rgba(
    ink: GlyphInk,
    glyph_color: Option<Color>,
    default_rgba: [f32; 4],
) -> [f32; 4] {
    match ink {
        GlyphInk::Text => match glyph_color {
            Some(c) => c.to_rgba_f32_array(),
            None => default_rgba,
        },
        GlyphInk::Silhouette => default_rgba,
    }
}

/// Whether a `w × h` quad at `(x, y)` shares no pixel with `scissor`.
pub(crate) fn outside_scissor(
    scissor: crate::record::command_ir::ScissorRect,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
) -> bool {
    scissor.is_some_and(|scissor| scissor.misses(x, y, w, h))
}

/// Conservative paragraph-level scissor rejection using [`ShapedParagraph::ink_bounds`]
/// expanded by hinting and scaled MSDF padding. Returns `false` when bounds are
/// unavailable, non-finite, or could overlap `scissor`.
fn paragraph_outside_scissor(
    paragraph: &ShapedParagraph,
    position: Point<f64>,
    state: &GpuStateStack,
    scissor: crate::pixel_space::RootRect,
) -> bool {
    let Some(ink) = paragraph.ink_bounds() else {
        return false;
    };
    if !position.x.is_finite()
        || !position.y.is_finite()
        || !ink.min_x().is_finite()
        || !ink.min_y().is_finite()
        || !ink.max_x().is_finite()
        || !ink.max_y().is_finite()
    {
        return false;
    }
    let (x0, y0) = (position.x + ink.min_x(), position.y + ink.min_y());
    let (x1, y1) = (position.x + ink.max_x(), position.y + ink.max_y());
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    let (mut max_x, mut max_y) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (cx, cy) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
        let p = state.apply_transform(Point::new(cx, cy));
        if !p.x.is_finite() || !p.y.is_finite() {
            return false;
        }
        min_x = min_x.min(p.x);
        min_y = min_y.min(p.y);
        max_x = max_x.max(p.x);
        max_y = max_y.max(p.y);
    }
    let ctm = state.current_transform();
    let max_scale = f64::from(ctm.x_axis.x.hypot(ctm.x_axis.y))
        .max(f64::from(ctm.y_axis.x.hypot(ctm.y_axis.y)));
    let max_font_size = paragraph
        .runs()
        .map(|run| run.font_size())
        .filter(|size| size.is_finite() && *size > 0.0)
        .fold(0.0_f32, f32::max);
    let msdf_pad = f64::from(GlyphContent::MSDF_PX_RANGE)
        * (f64::from(max_font_size) / f64::from(GlyphContent::MSDF_CANONICAL_SIZE))
        * max_scale;
    if !msdf_pad.is_finite() {
        return false;
    }
    let pad = msdf_pad.ceil() + 4.0;
    let left = (min_x - pad).floor();
    let top = (min_y - pad).floor();
    let right = (max_x + pad).ceil();
    let bottom = (max_y + pad).ceil();
    let in_range = |v: f64| v.is_finite() && v.abs() <= 1e15;
    if !in_range(left) || !in_range(top) || !in_range(right) || !in_range(bottom) {
        return false;
    }
    let (pixel_x, pixel_y) = (left as i64, top as i64);
    let (pixel_w, pixel_h) = (
        (right as i64).saturating_sub(pixel_x),
        (bottom as i64).saturating_sub(pixel_y),
    );
    scissor.misses(pixel_x, pixel_y, pixel_w, pixel_h)
}

#[cfg(test)]
mod tests {
    use flui_painting::glyphs::Synthesis;

    use super::field_edge_bias;

    fn bold(embolden_weight: u16) -> Synthesis {
        Synthesis {
            embolden_weight,
            skew_degrees: 0,
        }
    }

    const IDENTITY: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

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
