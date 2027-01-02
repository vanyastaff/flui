//! The glyphs of one paragraph on their way into the segments it is recorded in.

use flui_painting::glyphs::{GlyphContent, GlyphKey, RunKey, SubpixelBin};
use flui_painting::{GlyphFill, GlyphTurn, GridPlacement, ShapedGlyph, ShapedRun};
use smallvec::SmallVec;

use super::{
    DrawBatcher, GlyphDraw, GlyphInk, RecordTarget, field_edge_bias, field_quad_bounds,
    field_ratio,
    fill::{ParagraphGradients, RunFill},
    gutter_quad, ink_key, outside_scissor,
    resting::{RestingColor, resting_color_glyph},
    route::{DeviceGrid, GlyphRoute},
    slot_page,
};
use crate::{
    record::command_ir::{DrawRun, DrawSegment, ScissorRect},
    record::glyph_quad::{GlyphInstance, GlyphQuad},
    record::instancing::PlacedGlyphInstance,
    record::state_stack::GpuStateStack,
    resources::glyph_atlas::{GLYPH_BORDER, GlyphSlotKind, TextAtlas},
};

/// Records the runs of one paragraph, each glyph from the atlas into the open segment.
pub(super) struct ParagraphRecorder<'r, 't, 'p> {
    target: &'r mut RecordTarget<'t>,
    state: &'r GpuStateStack,
    pub(super) atlas: &'r mut TextAtlas,
    draw: GlyphDraw,
    /// The row the open segment's clip table has for the paragraph's clip, `0` for none.
    clip_id: u32,
    recorded: RecordedGlyphs,
    gradients: ParagraphGradients<'p>,
}

/// How the glyphs of a run on the field route are mapped to device pixels.
struct FieldSpace {
    /// From texels of a canonical field, column-major, about `origin`.
    linear: [f32; 4],
    origin: [f32; 2],
    /// Texels of a field per logical pixel.
    texels: f32,
    edge_bias: f32,
}

impl FieldSpace {
    /// The space of a glyph whose pen is at `pen`, in logical pixels, and that is turned about it:
    /// its quad is then about its own pen.
    fn turned(&self, pen: [f32; 2], turn: GlyphTurn) -> Self {
        let [across_x, across_y, down_x, down_y] = self.linear;
        let mapped = |x: f32, y: f32| {
            [
                across_x.mul_add(x, down_x * y),
                across_y.mul_add(x, down_y * y),
            ]
        };
        let (cos, sin) = turn.cos_sin();
        let ([ax, ay], [bx, by]) = (mapped(cos, sin), mapped(-sin, cos));
        let [x, y] = mapped(pen[0] * self.texels, pen[1] * self.texels);
        Self {
            linear: [ax, ay, bx, by],
            origin: [self.origin[0] + x, self.origin[1] + y],
            ..*self
        }
    }
}

impl<'r, 't, 'p> ParagraphRecorder<'r, 't, 'p> {
    pub(super) fn new(
        target: &'r mut RecordTarget<'t>,
        state: &'r GpuStateStack,
        atlas: &'r mut TextAtlas,
        draw: GlyphDraw,
    ) -> Self {
        let clip_id = DrawBatcher::intern_state_clip(target, state);
        let recorded = RecordedGlyphs::from(target);
        Self {
            target,
            state,
            atlas,
            draw,
            clip_id,
            recorded,
            gradients: ParagraphGradients::default(),
        }
    }

    /// What a run of `font_size` on `route` is drawn in. Where the open segment has no room for the
    /// stops of its gradient, the glyphs recorded so far close as a run and the next segment opens.
    pub(super) fn run_fill(
        &mut self,
        fill: &'p GlyphFill,
        route: &GlyphRoute,
        font_size: f32,
    ) -> RunFill {
        loop {
            let (segment, ramps) = (&mut *self.target.segment, &mut *self.target.ramps);
            let taken = (self.gradients).run_fill(segment, ramps, fill, route, font_size);
            if let Some(taken) = taken {
                self.recorded.in_gradient |= taken.is_gradient();
                return taken;
            }
            self.close();
            self.target.seal();
            self.clip_id = DrawBatcher::intern_state_clip(self.target, self.state);
            self.recorded = RecordedGlyphs::from(self.target);
            self.gradients = ParagraphGradients::default();
        }
    }

    /// Records the glyphs of `run` as hinted masks on the device grid.
    pub(super) fn grid_run(
        &mut self,
        run: &ShapedRun<'_>,
        key: RunKey,
        grid: DeviceGrid,
        fill: RunFill,
    ) {
        let GlyphDraw { ink, cull, stripes } = self.draw;
        let has_vector_color = key.has_vector_color();
        for glyph in run.placed_glyphs(key, grid.whole, grid.offset, grid.scale) {
            let glyph_key = glyph.key.with_subpixels(stripes);
            let glyph_key = if has_vector_color {
                ink_key(self.atlas, ink, glyph_key, fill.foreground)
            } else {
                glyph_key
            };
            let Some(slot) = self.atlas.slot(glyph_key) else {
                continue;
            };
            if slot.is_empty() {
                continue;
            }
            // A grid key asks for no distance field.
            debug_assert!(!matches!(slot.kind, GlyphSlotKind::Msdf(_)));
            // A representable placed origin can have bitmap bearings
            // outside i32. Keep the quad wide until scissor exclusion.
            let x = i64::from(glyph.x) + i64::from(slot.left);
            let y = i64::from(glyph.y) - i64::from(slot.top);
            let (w, h) = (i64::from(slot.size[0]), i64::from(slot.size[1]));
            if outside_scissor(cull, x, y, w, h) {
                continue;
            }

            let (at, page) = ([x as f32, y as f32], slot_page(slot.kind));
            if fill.is_gradient() {
                let quad = [at[0], at[1], w as f32, h as f32];
                let instance = PlacedGlyphInstance::with_rgba(quad, slot.texel, page, fill.rgba);
                self.placed(fill.fill(instance, 1.0));
            } else if let Some(letter) =
                GlyphInstance::new(at, slot.size, slot.texel, page, fill.rgba)
            {
                self.letter(letter);
            }
        }
    }

    /// Records the glyphs of `run` from canonical distance fields, mapped by `linear` about
    /// `origin`. On the device `grid` a colour glyph draws at its device size (ADR-0471 §2); off it,
    /// it keeps its field image.
    pub(super) fn field_run(
        &mut self,
        run: &ShapedRun<'_>,
        key: RunKey,
        (linear, origin): ([f32; 4], [f32; 2]),
        grid: Option<DeviceGrid>,
        fill: RunFill,
    ) {
        let font_size = run.font_size();
        let space = FieldSpace {
            linear: linear.map(|v| v * field_ratio(font_size)),
            origin,
            texels: GlyphContent::MSDF_CANONICAL_SIZE / font_size,
            edge_bias: field_edge_bias(run.synthesis(), font_size, linear),
        };
        let resting = grid.map(|grid| run.grid_placement(key, grid.whole, grid.offset, grid.scale));
        let has_color = key.has_color();
        for (at, glyph) in run.glyphs().iter().enumerate() {
            if !glyph.x.is_finite() || !glyph.dy.is_finite() {
                continue;
            }
            // Asked of the face before any key: the field key would leave a 48 px entry for a
            // glyph drawn at its device size.
            let mut unplaced = false;
            if has_color
                && let Some(placement) = &resting
                && (self.atlas.rasterizer_mut().fonts_mut()).is_color_glyph(key.face(), glyph.id)
            {
                match self.resting_color(placement, glyph, fill) {
                    Resting::Settled => continue,
                    Resting::Unplaced => unplaced = true,
                    Resting::NotColor => {}
                }
            }
            let pen = [glyph.x, run.baseline() + glyph.dy];
            let turned = (run.turns()).map(|turns| space.turned(pen, turns[at]));
            let recorded = match &turned {
                Some(space) => self.field_glyph(run, key, (glyph.id, [0.0; 2]), space, fill),
                None => self.field_glyph(run, key, (glyph.id, pen), &space, fill),
            };
            // Counted once its field image is recorded: a glyph neither image of which the atlas
            // placed is not drawn, and is not counted as drawn.
            if recorded && unplaced {
                self.atlas.count_color_glyphs_unplaced(1);
            }
        }
    }

    /// Records a colour glyph at its device size, where it is drawn there.
    fn resting_color(
        &mut self,
        placement: &GridPlacement,
        glyph: &ShapedGlyph,
        fill: RunFill,
    ) -> Resting {
        match resting_color_glyph(self.atlas, placement, glyph, self.draw, fill) {
            RestingColor::Letter(letter) => self.letter(letter),
            RestingColor::Magnified(instance) => self.placed(instance),
            RestingColor::Skipped => {}
            RestingColor::Unplaced => return Resting::Unplaced,
            RestingColor::NotColor => return Resting::NotColor,
        }
        Resting::Settled
    }

    /// Records the glyph of this index, its pen there in the logical pixels of `space`, from its field,
    /// or its colour image at the field's size, and answers whether it did.
    fn field_glyph(
        &mut self,
        run: &ShapedRun<'_>,
        key: RunKey,
        (glyph, [pen_x, pen_y]): (u16, [f32; 2]),
        space: &FieldSpace,
        fill: RunFill,
    ) -> bool {
        let size = GlyphContent::MSDF_CANONICAL_SIZE;
        let field_key = GlyphKey::new(key.face(), glyph, size, SubpixelBin::Zero)
            .with_variation(key.variation())
            .with_synthesis(run.synthesis())
            .with_msdf(true);
        let field_key = if key.has_vector_color() {
            ink_key(self.atlas, self.draw.ink, field_key, fill.foreground)
        } else {
            field_key
        };
        let Some(slot) = self.atlas.slot(field_key) else {
            return false;
        };
        if slot.is_empty() {
            return false;
        }

        // The quad is counted in the slot's own texels, which the run's space holds so many of.
        let finer = match slot.kind {
            GlyphSlotKind::Msdf(fineness) => fineness.texels() as f32,
            GlyphSlotKind::Mask | GlyphSlotKind::Color | GlyphSlotKind::Stripes => 1.0,
        };
        let texels = space.texels * finer;
        let linear = space.linear.map(|part| part / finer);
        let local_x = pen_x.mul_add(texels, slot.left as f32);
        let local_y = pen_y.mul_add(texels, -(slot.top as f32));
        let dst_rect = [local_x, local_y, slot.size[0] as f32, slot.size[1] as f32];
        let instance = match slot.kind {
            GlyphSlotKind::Msdf(fineness) => PlacedGlyphInstance::with_msdf(
                dst_rect,
                slot.texel,
                fineness,
                space.edge_bias,
                fill.rgba,
            ),
            // A field quad lands at any fraction of a pixel and nothing in the shader covers its
            // edge, so it takes the slot's transparent gutter: the bitmap's edge fades into it under
            // bilinear sampling instead of being cut where the quad ends (ADR-0454 §6).
            GlyphSlotKind::Mask | GlyphSlotKind::Color | GlyphSlotKind::Stripes => {
                PlacedGlyphInstance::with_rgba(
                    gutter_quad(dst_rect),
                    slot.texel.map(|texel| texel - GLYPH_BORDER),
                    slot_page(slot.kind),
                    fill.rgba,
                )
            }
        };
        // The device box of the instance's mapped quad: a glyph a rotation or zoom carries out of
        // the scissor costs no instance, as a grid glyph outside it does not. A cached splice culls
        // by the same quad.
        let bounds = field_quad_bounds(linear, space.origin, instance.dst_rect);
        if bounds.is_none_or(|(x, y, w, h)| outside_scissor(self.draw.cull, x, y, w, h)) {
            return false;
        }
        self.placed(fill.fill(instance, finer).with_affine(linear, space.origin));
        true
    }

    fn letter(&mut self, letter: GlyphInstance) {
        (self.recorded).letter(self.target, letter, self.draw.ink, self.clip_id);
    }

    fn placed(&mut self, glyph: PlacedGlyphInstance) {
        (self.recorded).placed(self.target, glyph, self.draw.ink, self.clip_id);
    }

    /// Records a run of the glyphs the open segment has of the paragraph.
    pub(super) fn close(&mut self) {
        let scissor = self.state.current_scissor();
        self.recorded.close(self.target, self.state, scissor);
    }
}

/// What became of a colour glyph asked for at its device size.
enum Resting {
    /// It is recorded there, or shows nothing.
    Settled,
    /// The atlas had no room for its image: it draws its field image.
    Unplaced,
    /// It has no colour image that is drawn: it draws its field image.
    NotColor,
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
