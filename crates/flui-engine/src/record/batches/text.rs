//! Paragraph recording: shaped glyphs → atlas slots → glyph instances.
//!
//! A paragraph reaches the batcher already shaped ([`ShapedParagraph`],
//! ADR-0065, ADR-0092 §4); recording it is handing each run's face to the
//! atlas's rasterizer, placing each glyph in device pixels, fetching (or
//! rasterising) its bitmap through the [`TextAtlas`], and pushing one quad
//! per inked glyph into the segment's glyph batch — with the paint state
//! every other batch gets: the layer opacity, the active scissor run, and
//! the SDF clip, so a rounded clip rounds text exactly as it rounds the
//! rect behind it.

use flui_foundation::geometry::Point;
use flui_painting::ShapedParagraph;
use flui_painting::glyphs::{GlyphContent, GlyphKey, SubpixelBin};
use flui_painting::styling::Color;

use super::DrawBatcher;
use crate::{
    record::command_ir::{DrawItem, DrawRun, DrawSegment},
    record::instancing::GlyphInstance,
    record::state_stack::GpuStateStack,
    resources::glyph_atlas::{GlyphSlotKind, TextAtlas},
};

impl DrawBatcher {
    /// Records `paragraph` with its top-left at `position` (local pixels)
    /// under the painter's current state.
    ///
    /// Under a uniform CTM (device-pixel ratio, integer or fractional
    /// translation) glyphs are rasterised at `font_size * max_scale` and
    /// snapped to the device pixel grid with quarter-pixel `SubpixelBin`
    /// hinting. Under a rotated, sheared, or non-uniform CTM, vector glyphs
    /// switch to canonical 3-channel MSDF slots (`MSDF_CANONICAL_SIZE`) placed
    /// at exact floating-point coordinates so smooth rotation, zoom, and 3D
    /// projection neither shimmer nor thrash the atlas.
    ///
    /// `color` paints every glyph whose run carries no span colour; a span
    /// colour wins. Both are scaled by `opacity`. A [`GlyphInk::Silhouette`]
    /// paints every glyph in `color`, a colour glyph's coverage included, as
    /// a text shadow does (ADR-0309 §3).
    ///
    /// A run whose face the rasterizer cannot register (its blob holds no
    /// face at the run's index) is not drawn; the rest of the paragraph is.
    ///
    /// Under [`GlyphCull::Scissor`], glyphs whose quad lies entirely outside
    /// the active scissor are not recorded; a fully clipped paragraph costs
    /// its placement walk and nothing on the GPU.
    #[expect(
        clippy::too_many_arguments,
        reason = "borrow-seam design: segment/draw_order/state/atlas are disjoint FramePainter fields"
    )]
    pub(crate) fn draw_paragraph(
        segment: &mut DrawSegment,
        draw_order: &mut Vec<DrawItem>,
        state: &GpuStateStack,
        atlas: &mut TextAtlas,
        opacity: f32,
        paragraph: &ShapedParagraph,
        position: Point<f64>,
        color: Color,
        ink: GlyphInk,
        cull: GlyphCull,
    ) {
        if segment.recording_result().is_err() {
            return;
        }

        let scale = state.max_scale();
        let scissor = state.current_scissor();
        // The scissor a glyph outside of which is left out: the active one,
        // or none while the chunk is captured, whose recording is culled
        // where it is spliced instead (ADR-0306 §2).
        let cull = match cull {
            GlyphCull::Scissor => scissor,
            GlyphCull::None => None,
        };
        let origin = state.apply_transform(position);
        // Uniform: the linear part is `scale × I` (up to float noise), so the
        // raster space IS device space and glyphs snap to the device grid.
        // Otherwise the quads carry `linear / scale` and the paragraph's
        // device origin, and the raster-space origin is zero.
        let placement = match non_uniform_linear(state, scale) {
            None => Placement::Uniform,
            Some(linear_logical) => Placement::Affine {
                linear_logical,
                origin: [(origin.x as f32), (origin.y as f32)],
            },
        };
        // On the device grid, the paragraph's top-left is the translation's
        // whole pixels plus the rest: the translation's fraction plus the
        // linear part's image of `position`. Neither adds the whole pixels
        // first, so a chunk recorded at one whole pixel and replayed at
        // another places its glyphs from the same bits (ADR-0304 §9).
        let (whole, offset) = match placement {
            Placement::Uniform => {
                let m = state.current_transform_matrix().m;
                let (whole_x, fraction_x) = crate::record::pixel_shift::split_translation(m[12]);
                let (whole_y, fraction_y) = crate::record::pixel_shift::split_translation(m[13]);
                (
                    (whole_x, whole_y),
                    (
                        m[0] * position.x + m[4] * position.y + fraction_x,
                        m[1] * position.x + m[5] * position.y + fraction_y,
                    ),
                )
            }
            Placement::Affine { .. } => ((0.0, 0.0), (0.0, 0.0)),
        };

        let default_rgba = if opacity < 1.0 {
            color
                .with_opacity(f64::from(color.opacity() * opacity))
                .to_rgba_f32_array()
        } else {
            color.to_rgba_f32_array()
        };
        let clip_id = Self::intern_state_clip(segment, draw_order, state);
        let run_start = segment.glyph_batch.len();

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
            match placement {
                Placement::Uniform => {
                    for glyph in run.placed_glyphs(key, whole, offset, scale) {
                        let Some(slot) = atlas.slot(glyph.key) else {
                            continue;
                        };
                        if slot.is_empty() {
                            continue;
                        }
                        // A representable placed origin can have bitmap bearings
                        // outside i32. Keep the quad wide until scissor exclusion.
                        let x = i64::from(glyph.x) + i64::from(slot.left);
                        let y = i64::from(glyph.y) - i64::from(slot.top);
                        let (w, h) = (i64::from(slot.size[0]), i64::from(slot.size[1]));
                        if outside_scissor(cull, x, y, w, h) {
                            continue;
                        }

                        let fill_rgba = resolve_fill_rgba(ink, glyph.color, opacity, default_rgba);
                        let mut instance = match slot.kind {
                            GlyphSlotKind::Msdf => GlyphInstance::with_msdf(
                                [x as f32, y as f32, w as f32, h as f32],
                                slot.texel,
                                GlyphContent::MSDF_PX_RANGE,
                                fill_rgba,
                            ),
                            GlyphSlotKind::Mask | GlyphSlotKind::Color => GlyphInstance::with_rgba(
                                [x as f32, y as f32, w as f32, h as f32],
                                slot.texel,
                                slot.kind.uses_color_page(),
                                fill_rgba,
                            ),
                        };
                        if ink == GlyphInk::Silhouette {
                            instance = instance.silhouette(slot.kind == GlyphSlotKind::Color);
                        }
                        if clip_id != 0 {
                            instance = instance.with_clip_id(clip_id);
                        }

                        let _ = segment
                            .glyph_batch
                            .add_budgeted(&mut segment.budget, instance);
                    }
                }
                Placement::Affine {
                    linear_logical,
                    origin,
                } => {
                    let font_size = run.font_size();
                    if !font_size.is_finite() || font_size <= 0.0 {
                        continue;
                    }
                    let msdf_size = GlyphContent::MSDF_CANONICAL_SIZE;
                    let ratio = font_size / msdf_size;
                    let inv_ratio = msdf_size / font_size;
                    let affine_linear = linear_logical.map(|v| v * ratio);
                    let run_color = run.color();
                    let synthesis = run.synthesis();
                    let baseline = run.baseline();

                    for glyph in run.glyphs() {
                        if !glyph.x.is_finite() || !glyph.dy.is_finite() {
                            continue;
                        }
                        let msdf_key =
                            GlyphKey::new(key.face(), glyph.id, msdf_size, SubpixelBin::Zero)
                                .with_variation(key.variation())
                                .with_synthesis(synthesis)
                                .with_msdf(true);
                        let Some(slot) = atlas.slot(msdf_key) else {
                            continue;
                        };
                        if slot.is_empty() {
                            continue;
                        }

                        let local_x = glyph.x.mul_add(inv_ratio, slot.left as f32);
                        let local_y = (baseline + glyph.dy).mul_add(inv_ratio, -(slot.top as f32));
                        let dst_rect = [local_x, local_y, slot.size[0] as f32, slot.size[1] as f32];
                        let fill_rgba = resolve_fill_rgba(ink, run_color, opacity, default_rgba);
                        let mut instance = match slot.kind {
                            GlyphSlotKind::Msdf => GlyphInstance::with_msdf(
                                dst_rect,
                                slot.texel,
                                GlyphContent::MSDF_PX_RANGE,
                                fill_rgba,
                            ),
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

                        let _ = segment
                            .glyph_batch
                            .add_budgeted(&mut segment.budget, instance);
                    }
                }
            }
        }
        let run_end = segment.glyph_batch.len();
        if run_end > run_start {
            segment.record_run(DrawRun::Glyph(run_start..run_end), state.clip_chain_ref());
            DrawSegment::push_scissor_span(
                &mut segment.budget,
                &mut segment.glyph_scissors,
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

/// How a paragraph's quads are placed: see [`DrawBatcher::draw_paragraph`].
#[derive(Clone, Copy)]
enum Placement {
    Uniform,
    Affine {
        linear_logical: [f32; 4],
        origin: [f32; 2],
    },
}

#[inline]
fn resolve_fill_rgba(
    ink: GlyphInk,
    glyph_color: Option<Color>,
    opacity: f32,
    default_rgba: [f32; 4],
) -> [f32; 4] {
    match ink {
        GlyphInk::Text => match glyph_color {
            Some(c) if opacity < 1.0 => c
                .with_opacity(f64::from(c.opacity() * opacity))
                .to_rgba_f32_array(),
            Some(c) => c.to_rgba_f32_array(),
            None => default_rgba,
        },
        GlyphInk::Silhouette => default_rgba,
    }
}

/// `None` when the CTM's linear part is `scale * I` (a uniform scale, which
/// is what the device-pixel ratio and every plain translation produce);
/// otherwise the CTM's logical-to-device 2x2 linear part, column-major.
fn non_uniform_linear(state: &GpuStateStack, scale: f32) -> Option<[f32; 4]> {
    let m = state.current_transform();
    let linear = [m.x_axis.x, m.x_axis.y, m.y_axis.x, m.y_axis.y];
    let uniform = [scale, 0.0, 0.0, scale];
    let is_uniform = linear
        .iter()
        .zip(uniform)
        .all(|(a, b)| (a - b).abs() <= 1e-4 * scale.max(1.0));
    if is_uniform || scale <= 0.0 {
        return None;
    }
    Some(linear)
}

/// Whether a `w × h` quad at `(x, y)` shares no pixel with `scissor`.
pub(crate) fn outside_scissor(
    scissor: crate::record::command_ir::ScissorRect,
    x: i64,
    y: i64,
    w: i64,
    h: i64,
) -> bool {
    let Some((sx, sy, sw, sh)) = scissor else {
        return false;
    };
    let (sr, sb) = (sx + i64::from(sw), sy + i64::from(sh));
    x + w <= sx || y + h <= sy || x >= sr || y >= sb
}
