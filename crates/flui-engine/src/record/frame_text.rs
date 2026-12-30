//! Which glyphs of a frame take the stripes of its display (ADR-0528 §2).
//!
//! A glyph recorded for a striped display holds a coverage for each stripe of a pixel, and the
//! grayscale mask in the middle one. Three coverages are right only where the place under the
//! glyph is opaque and what it is drawn on is shown pixel for pixel, which no recording knows:
//! it is drawn on a window here and in a translucent group there. The frame does, once it is
//! recorded, so it is walked in painting order and each glyph asks for its place. One that
//! asks for nothing, or in vain, is drawn from its middle coverage.

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlendMode, CoverageClass};
use flui_platform::SubpixelOrder;
use smallvec::SmallVec;

use crate::record::{
    clip_chain::ClipForm,
    command_ir::{
        DrawItem, DrawRun, DrawSegment, ImageFilterPass, ScissorRegion, SealedSegment, spans_within,
    },
    glyph_quad::{GlyphQuad, MappedQuad, UPRIGHT},
    ink::{PixelBox, transform_quad_aabb},
    instancing::RectInstance,
    opaque_place::OpaquePlace,
};

/// A part of a frame drawn anew on a cleared ground: the whole of it, or one damaged rectangle.
pub(crate) struct FramePart {
    /// The items that draw it, of the frame's.
    pub(crate) items: std::ops::Range<usize>,
    pub(crate) pixels: PixelBox,
    /// Whether it is cleared to an opaque colour.
    pub(crate) starts_opaque: bool,
}

/// The walk of a frame whose display has stripes.
pub(crate) struct StripedText {
    order: SubpixelOrder,
    /// What the draws ahead of the walk read all channels of at once: of the targets around the
    /// one that is walked and, on top, of that one, the nearest last.
    mixed: SmallVec<[PixelBox; 4]>,
}

impl StripedText {
    /// Has each glyph of `items`, a frame of `parts` recorded for stripes, take those of `order`
    /// or not.
    pub(crate) fn settle(
        order: SubpixelOrder,
        items: &mut [DrawItem],
        parts: impl IntoIterator<Item = FramePart>,
    ) {
        let mut text = Self {
            order,
            mixed: SmallVec::new(),
        };
        for part in parts {
            text.settle_target(
                &mut items[part.items],
                None,
                part.pixels,
                part.starts_opaque,
            );
        }
    }

    /// [`Self::settle`] of the items drawn on `target`, and of `last` after them.
    fn settle_target(
        &mut self,
        items: &mut [DrawItem],
        last: Option<&mut SealedSegment>,
        target: PixelBox,
        starts_opaque: bool,
    ) {
        let mut place = if starts_opaque {
            OpaquePlace::of(target)
        } else {
            OpaquePlace::default()
        };
        let last_reach = last
            .as_deref()
            .and_then(|last| last.reach_of_mixed_channels());
        self.mixed.extend(last_reach);
        for item in items.iter().rev() {
            if let Some(reached) = reach_of_mixed_channels(item, &self.mixed) {
                self.mixed.push(reached);
            }
        }
        for item in items {
            // Whether there is a reach does not depend on what is drawn after the item.
            if reach_of_mixed_channels(item, &[]).is_some() {
                self.mixed.pop();
            }
            match item {
                DrawItem::Segment(segment) => {
                    segment.settle_text(self.order, target, &mut place, &self.mixed);
                }
                DrawItem::OpacityLayer(layer) => {
                    let bounds = whole_pixels(layer.bounds);
                    // A group is composited pixel for pixel and weighs its channels alike,
                    // unless it is filtered or its mode makes one of them from all.
                    if layer.filters.is_empty() && !mixes_channels(layer.blend) {
                        let last = Some(&mut layer.final_segment);
                        self.settle_target(&mut layer.items, last, bounds, false);
                    }
                    if lowers_alpha(layer.blend) {
                        place.cut(bounds);
                    }
                }
                DrawItem::AdvancedShape(shape) => {
                    if lowers_alpha(shape.mode) {
                        place.cut(PixelBox::EVERYWHERE);
                    }
                }
                DrawItem::PathShadow(shadow) => {
                    if lowers_alpha(shadow.blend_mode) {
                        place.cut(PixelBox::EVERYWHERE);
                    }
                }
                DrawItem::Backdrop(op) => {
                    // What it filtered is a copy, composited over the target it was taken from.
                    if let Some(written) = op.written().filter(|_| lowers_alpha(op.blend)) {
                        place.cut(whole_pixels(written));
                    }
                }
                // What a filter reads is not shown pixel for pixel, nor is a surface of a 3D
                // scene, and both are composited over the target.
                DrawItem::Filter(_) | DrawItem::Spatial(_) => {}
            }
        }
        if last_reach.is_some() {
            self.mixed.pop();
        }
        if let Some(last) = last {
            last.settle_text(self.order, target, &mut place, &self.mixed);
        }
    }
}

/// The pixels under `item` that it shows elsewhere or whose channels it makes one from another
/// of, as a colour matrix over a backdrop does: stripes under it would come out as colours.
/// `None` for one that reads none. A plain blur keeps each channel apart, but spreads them to where
/// something of `later`, the reaches of what is drawn after it, may mix them; its reach is empty
/// where nothing does.
fn reach_of_mixed_channels(item: &DrawItem, later: &[PixelBox]) -> Option<PixelBox> {
    let of_mode = |mode, reached| mixes_channels(mode).then_some(reached);
    match item {
        DrawItem::OpacityLayer(layer) => of_mode(layer.blend, whole_pixels(layer.bounds)),
        DrawItem::AdvancedShape(shape) => of_mode(shape.mode, whole_pixels(shape.device_bounds)),
        DrawItem::PathShadow(shadow) => of_mode(shadow.blend_mode, PixelBox::EVERYWHERE),
        DrawItem::Backdrop(op) => {
            let keeps_apart = |pass: &ImageFilterPass| match pass {
                ImageFilterPass::Blur { .. } => true,
                ImageFilterPass::Morph { .. }
                | ImageFilterPass::Lut(_)
                | ImageFilterPass::ColorMatrix(_)
                | ImageFilterPass::Resample { .. }
                | ImageFilterPass::Projective(_)
                | ImageFilterPass::Program(_) => false,
            };
            let written = op.written()?;
            // A lens shows a pixel elsewhere, each channel in a place of its own, and reads what the
            // clips of its pane hide.
            let (written, bends) = match op.lens {
                Some(_) => (op.output_bounds, true),
                None => (written, false),
            };
            let mixes = bends
                || mixes_channels(op.blend)
                || !op.chain.iter().all(keeps_apart)
                || op.coloring.is_some();
            if !mixes && !later.iter().any(|read| read.meets(whole_pixels(written))) {
                return Some(PixelBox::EMPTY);
            }
            let read = (op.chain.iter().rev())
                .try_fold(written, |output, pass| pass.required_input(output));
            // A chain that reads what no number holds is refused when it is drawn.
            Some(read.map_or(PixelBox::EVERYWHERE, |read| {
                whole_pixels(read).union(whole_pixels(written))
            }))
        }
        DrawItem::Segment(segment) => segment.reach_of_mixed_channels(),
        DrawItem::Filter(_) | DrawItem::Spatial(_) => None,
    }
}

/// The whole pixels `bounds` touches.
fn whole_pixels(bounds: Rect<f64>) -> PixelBox {
    PixelBox::from(bounds.to_array().map(|edge| edge as f32)).rounded_out()
}

/// Whether what is drawn in `mode` can leave an opaque destination translucent.
const fn lowers_alpha(mode: BlendMode) -> bool {
    match mode.coverage_class() {
        CoverageClass::Replacing | CoverageClass::Masking => true,
        CoverageClass::Absorbing => matches!(mode, BlendMode::DstOut | BlendMode::Xor),
        CoverageClass::Saturating | CoverageClass::Advanced => false,
    }
}

/// Whether `mode` makes a channel of its result from all three of the destination or the source.
const fn mixes_channels(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Hue | BlendMode::Saturation | BlendMode::Color | BlendMode::Luminosity
    )
}

/// Where an opaque box paints every pixel in full, less its corners: inside the box that touches
/// each rounded corner at its middle. `None` for a ring, a box that is turned, and one whose
/// colour is not opaque.
fn painted_opaque(rect: &RectInstance) -> Option<PixelBox> {
    let [across, down, right, up] = rect.transform;
    let [.., alpha] = rect.color;
    let is_whole = alpha >= 1.0 && rect.stroke_width == 0.0 && down == 0.0 && right == 0.0;
    if !is_whole {
        return None;
    }
    let [left, top, right, bottom] =
        transform_quad_aabb(rect.bounds, rect.transform, rect.transform_translate)?;
    // Half a chord is shorter than its arc's radius by this part of it. A superellipse leaves
    // less of its corner out than a circle does.
    let corner = rect.corner_radii.into_iter().fold(0.0_f32, f32::max)
        * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
    let (inset_x, inset_y) = (corner * across.abs(), corner * up.abs());
    let held = PixelBox {
        left: left + inset_x,
        top: top + inset_y,
        right: right - inset_x,
        bottom: bottom - inset_y,
    };
    Some(held.rounded_in()).filter(|held| !held.is_empty())
}

/// The whole pixels a glyph is drawn on texel for texel; `None` for one that is not.
fn on_the_grid(glyph: &impl GlyphQuad) -> Option<PixelBox> {
    let MappedQuad {
        rect: [left, top, width, height],
        linear,
        origin: [x, y],
    } = glyph.quad();
    let (left, top) = (left + x, top + y);
    let on_the_grid = linear == UPRIGHT && left.fract() == 0.0 && top.fract() == 0.0;
    on_the_grid.then_some(PixelBox {
        left,
        top,
        right: left + width,
        bottom: top + height,
    })
}

/// The ground glyphs are drawn on, for [`settle`].
struct Ground<'a> {
    order: SubpixelOrder,
    target: PixelBox,
    place: &'a OpaquePlace,
    /// Whether what is drawn later mixes the channels of the pixels of a box.
    is_mixed: &'a dyn Fn(PixelBox) -> bool,
}

/// Has each of the `glyphs` in `range` that lies on opaque ground, whole on it and under nothing
/// that mixes its channels, take stripes; whether one does.
fn settle<T: GlyphQuad>(
    glyphs: &mut [T],
    scissors: &[ScissorRegion],
    range: std::ops::Range<usize>,
    ground: &Ground<'_>,
) -> bool {
    let mut takes_stripes = false;
    for (piece, region) in spans_within(scissors, range) {
        for glyph in &mut glyphs[piece] {
            let Some(striped) = glyph
                .page()
                .and_then(|page| page.in_stripes(Some(ground.order)))
            else {
                continue;
            };
            let Some(drawn) = on_the_grid(glyph)
                .map(|on| on.within(region.scissor).cut_to(ground.target))
                .filter(|drawn| !drawn.is_empty())
            else {
                continue;
            };
            if ground.place.holds(drawn) && !(ground.is_mixed)(drawn) {
                glyph.set_page(striped);
                takes_stripes = true;
            }
        }
    }
    takes_stripes
}

impl DrawSegment {
    /// Gives each letter drawn in one colour `rgb`, its alpha kept.
    pub(crate) fn colour_letters(&mut self, rgb: [f32; 3]) {
        fn colour<T: GlyphQuad>(glyphs: &mut [T], [r, g, b]: [f32; 3]) {
            for glyph in glyphs
                .iter_mut()
                .filter(|glyph| glyph.is_in_its_own_colour())
            {
                glyph.recolor(|[.., alpha]| [r, g, b, alpha]);
            }
        }
        colour(&mut self.glyph_batch.instances, rgb);
        colour(&mut self.placed_glyph_batch.instances, rgb);
    }

    /// Has each glyph of the segment whose part on `target` lies in `place` and under nothing of
    /// `mixed` take stripes of `order`, and leaves in `place` what the segment's draws make of
    /// it.
    pub(crate) fn settle_text(
        &mut self,
        order: SubpixelOrder,
        target: PixelBox,
        place: &mut OpaquePlace,
        mixed: &[PixelBox],
    ) {
        let own_mixed: SmallVec<[(usize, PixelBox); 2]> = self.mixing_runs().collect();
        for index in 0..self.runs.len() {
            let recorded = &self.runs[index];
            let (kind, form) = (recorded.kind.clone(), recorded.form);
            match &kind {
                DrawRun::Rect(range) => {
                    // A mask leaves a part of the box that nothing here tells.
                    if form == ClipForm::Mask {
                        continue;
                    }
                    for (piece, region) in spans_within(&self.rect_scissors, range.clone()) {
                        for rect in &self.rect_batch.instances[piece] {
                            let held = painted_opaque(rect).map(|on| on.within(region.scissor));
                            // The clip, where the box names one.
                            let shown = match self.clip_table.get(rect.clip_id) {
                                Some(slot) => held.and_then(|held| slot.part_held(held)),
                                None => held,
                            };
                            if let Some(shown) = shown {
                                place.paint(shown);
                            }
                        }
                    }
                }
                run if run.is_of_glyphs() => {
                    let is_mixed = |drawn: PixelBox| {
                        let later = own_mixed.iter().filter(|(at, _)| *at > index);
                        let mut readers = mixed.iter().chain(later.map(|(_, reached)| reached));
                        readers.any(|under| under.meets(drawn))
                    };
                    let ground = Ground {
                        order,
                        target,
                        place,
                        is_mixed: &is_mixed,
                    };
                    let range = run.range();
                    self.takes_stripes |= if matches!(run, DrawRun::Glyph(_)) {
                        let glyphs = &mut self.glyph_batch.instances;
                        settle(glyphs, &self.glyph_scissors, range, &ground)
                    } else {
                        let glyphs = &mut self.placed_glyph_batch.instances;
                        settle(glyphs, &self.placed_glyph_scissors, range, &ground)
                    };
                }
                _ if self.lowers_alpha(&kind) => {
                    place.cut(self.ink_of(&kind));
                }
                _ => {}
            }
        }
    }

    /// Each run that makes a channel from all three of what it is drawn on, by its place in the
    /// segment, with the pixels it reads. Images and programs over a shape are the draws of a
    /// segment that can: any other shape in such a mode is a [`DrawItem::AdvancedShape`].
    fn mixing_runs(&self) -> impl Iterator<Item = (usize, PixelBox)> + '_ {
        self.runs.iter().enumerate().filter_map(move |(at, run)| {
            let DrawRun::ShaderFill(range) = &run.kind else {
                return None;
            };
            let mixes =
                (self.shader_fills[range.clone()].iter()).any(|fill| mixes_channels(fill.blend));
            mixes.then(|| (at, self.ink_of(&run.kind)))
        })
    }

    /// The pixels [`Self::mixing_runs`] read; `None` without one.
    fn reach_of_mixed_channels(&self) -> Option<PixelBox> {
        self.mixing_runs()
            .map(|(_, reached)| reached)
            .reduce(PixelBox::union)
    }

    /// Whether a draw of `run` can leave an opaque destination translucent.
    fn lowers_alpha(&self, run: &DrawRun) -> bool {
        match run {
            DrawRun::LinearGradient(_) | DrawRun::RadialGradient(_) | DrawRun::SweepGradient(_) => {
                self.gradient_spans(run)
                    .any(|(_, span)| lowers_alpha(span.blend))
            }
            DrawRun::Tess(range) => self.tess_batches[range.clone()]
                .iter()
                .any(|batch| lowers_alpha(batch.pipeline_key.blend_mode())),
            DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range) => self.resident_mesh_batches
                [range.clone()]
            .iter()
            .any(|batch| lowers_alpha(batch.pipeline_key.blend_mode())),
            DrawRun::CachedImage(range) => self.cached_images[range.clone()]
                .iter()
                .any(|image| lowers_alpha(image.mode)),
            DrawRun::ShaderFill(range) => self.shader_fills[range.clone()]
                .iter()
                .any(|fill| fill.is_mask() || lowers_alpha(fill.blend)),
            // These are blended over the destination.
            DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::ExternalImage(_)
            | DrawRun::ReadingImage(_)
            | DrawRun::Glyph(_)
            | DrawRun::PlacedGlyph(_)
            | DrawRun::GradientGlyph(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use bytemuck::Zeroable as _;

    use crate::record::instancing::PlacedGlyphInstance;

    use super::*;

    /// A rounded box of 40 by 20 at (10, 30), scaled by 2 and 3 and moved by (5, 7): from
    /// (25, 97) to (105, 157), its corners' curves 20 pixels by 30.
    fn card() -> RectInstance {
        RectInstance {
            bounds: [10.0, 30.0, 40.0, 20.0],
            color: [0.5, 0.5, 0.5, 1.0],
            corner_radii: [2.0, 10.0, 0.0, 4.0],
            transform: [2.0, 0.0, 0.0, 3.0],
            transform_translate: [5.0, 7.0],
            ..RectInstance::zeroed()
        }
    }

    #[test]
    fn a_box_is_opaque_between_the_middles_of_its_corners() {
        // The largest radius leaves 2.93 of its 10 units outside the box at a corner's middle.
        let held = PixelBox::from([31.0, 106.0, 99.0, 148.0]);
        assert_eq!(painted_opaque(&card()), Some(held));
        let sharp = RectInstance {
            corner_radii: [0.0; 4],
            ..card()
        };
        let whole = PixelBox::from([25.0, 97.0, 105.0, 157.0]);
        assert_eq!(painted_opaque(&sharp), Some(whole));
        for (what, other) in [
            (
                "a translucent box",
                RectInstance {
                    color: [0.5, 0.5, 0.5, 0.99],
                    ..card()
                },
            ),
            ("a ring", card().band(1.0)),
            (
                "a leaning box",
                RectInstance {
                    transform: [2.0, 0.1, 0.0, 3.0],
                    ..card()
                },
            ),
            (
                "a slanted box",
                RectInstance {
                    transform: [2.0, 0.0, 0.1, 3.0],
                    ..card()
                },
            ),
            (
                "a box of no pixel",
                RectInstance {
                    bounds: [10.0, 30.0, 0.2, 20.0],
                    ..card()
                },
            ),
        ] {
            assert_eq!(painted_opaque(&other), None, "{what}");
        }
    }

    #[test]
    fn a_glyph_is_on_the_grid_by_all_of_its_place() {
        let glyph = PlacedGlyphInstance {
            dst_rect: [3.0, 4.5, 8.0, 9.0],
            transform: [1.0, 0.0, 0.0, 1.0],
            origin: [20.0, 30.5, 0.0],
            ..PlacedGlyphInstance::zeroed()
        };
        let drawn = PixelBox::from([23.0, 35.0, 31.0, 44.0]);
        assert_eq!(on_the_grid(&glyph), Some(drawn));
        for (what, other) in [
            (
                "between columns",
                PlacedGlyphInstance {
                    origin: [20.25, 30.5, 0.0],
                    ..glyph
                },
            ),
            (
                "between rows",
                PlacedGlyphInstance {
                    origin: [20.0, 30.0, 0.0],
                    ..glyph
                },
            ),
            (
                "scaled",
                PlacedGlyphInstance {
                    transform: [2.0, 0.0, 0.0, 2.0],
                    ..glyph
                },
            ),
        ] {
            assert_eq!(on_the_grid(&other), None, "{what}");
        }
    }
}
