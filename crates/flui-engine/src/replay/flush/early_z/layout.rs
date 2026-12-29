//! What an occluder pass draws of one segment, laid out before any of it is encoded: the compact
//! instances of its runs with the depth of each, and the draws of the pass in the order they were
//! painted in.

use std::ops::Range;

use crate::{
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        clip_chain::ClipForm,
        command_ir::{RecordedRun, spans_within},
        glyph_quad::CompactGlyphInstance,
        instancing::{
            CompactOpaqueRectInstance, CompactRoundedRectInstance, RectInstance, pack_texel_scissor,
        },
    },
};

use super::{
    super::{DrawRun, DrawSegment, ScissorRect, clip_stretch, scissor_texels},
    EarlyZState, cut_by_scissor, has_compact_draws, is_compact_rect, is_strictly_opaque_rect,
    occluder, solid_part, worth_hiding,
};

/// The compact instances a draw takes, and the pipeline that goes with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Batch {
    Rounded,
    Glyph,
    LinearGradient,
    Shadow,
}

/// Draws of the pass's own instances.
#[derive(Clone, Debug)]
pub(super) struct BatchDraw {
    pub(super) batch: Batch,
    /// The first run they are of.
    pub(super) run: usize,
    pub(super) instances: Range<u32>,
    /// Whether a draw among them names a slot of the clip table.
    pub(super) slots: bool,
    /// The scissor of the pass, which instances that carry their own leave whole.
    pub(super) scissor: TexelRect,
}

/// Draws of one run that go by the pipelines of the ordered pass, in the twins of them that test
/// the depth of this one.
#[derive(Clone, Debug)]
pub(super) struct OrdinaryDraws {
    pub(super) run: usize,
    pub(super) draws: Range<usize>,
    /// The depth of them all.
    pub(super) depth: f32,
}

/// What the pass draws at a time, in the order it was painted in.
#[derive(Clone, Debug)]
pub(super) enum Step {
    Compact(BatchDraw),
    Ordinary(OrdinaryDraws),
}

/// Adds `draw` to what the pass draws: to its last draw where one call draws
/// both.
fn add_draw(steps: &mut Vec<Step>, draw: BatchDraw) {
    if draw.instances.is_empty() {
        return;
    }
    if let Some(Step::Compact(last)) = steps.last_mut()
        && last.batch == draw.batch
        && last.slots == draw.slots
        && last.scissor == draw.scissor
        && last.instances.end == draw.instances.start
    {
        last.instances.end = draw.instances.end;
        return;
    }
    steps.push(Step::Compact(draw));
}

/// Adds the draws of `instances`, each its clip's id and its `[x, y, width,
/// height]`, which lie in the arena of `whole.batch` from `whole.instances.start` on and hold
/// their own scissors: one draw where none of them names a slot (`whole.slots`), else one a
/// stretch ([`clip_stretch`]).
fn add_stretches(
    steps: &mut Vec<Step>,
    whole: &BatchDraw,
    instances: impl ExactSizeIterator<Item = (u32, [f32; 4])>,
) {
    let first = whole.instances.start as usize;
    let mut add = |range: Range<usize>, slots| {
        add_draw(
            steps,
            BatchDraw {
                instances: range.start as u32..range.end as u32,
                slots,
                ..whole.clone()
            },
        );
    };
    if !whole.slots {
        add(first..first + instances.len(), false);
        return;
    }
    let areas = instances.map(|(clip, [_, _, width, height])| (clip != 0, width * height));
    for stretch in clip_stretch::split(first, areas) {
        add(stretch.draws, stretch.slots);
    }
}

/// How many of the boxes `rects` begins with are all compact ([`is_compact_rect`]) or all not.
fn stretch_len(rects: &[RectInstance]) -> usize {
    let is_compact = rects.first().is_some_and(is_compact_rect);
    let end = rects
        .iter()
        .skip(1)
        .position(|rect| is_compact_rect(rect) != is_compact);
    end.map_or(rects.len(), |at| at + 1)
}

/// The stretches a run of boxes is drawn in, those of the pass's own instances and those of the
/// ordered pass's in turn, before the rest of it is one draw, whose opaque boxes hide what is painted
/// before it, not each other.
const MOST_STRETCHES: usize = 4;

/// The depths of a pass, falling through `(0.0, 1.0)` in the order its draws are painted in.
struct Depths {
    handed_out: usize,
    /// The most the pass takes.
    most: usize,
}

impl Depths {
    /// Those `segment` takes at most: one a run, and two a box, its own and one before it for its
    /// solid part.
    fn of(segment: &DrawSegment) -> Self {
        Self {
            handed_out: 0,
            most: 2 * segment.rect_batch.len() + segment.runs.len(),
        }
    }

    /// The next depth, nearer than every one before it.
    fn nearer(&mut self) -> f32 {
        self.handed_out += 1;
        1.0 - (self.handed_out as f32) / ((self.most + 2) as f32)
    }

    /// Whether the last depth handed out lies before another.
    fn has_one_behind(&self) -> bool {
        self.handed_out > 1
    }
}

/// The attachment a pass draws into.
#[derive(Clone, Copy)]
pub(super) struct PassPlace {
    pub(super) size: (u32, u32),
    /// The scissor that leaves all of it.
    pub(super) whole: TexelRect,
    pub(super) origin: AttachmentOrigin,
}

/// One segment on its way into the arenas of `state`.
struct Layout<'a> {
    state: &'a mut EarlyZState,
    segment: &'a DrawSegment,
    place: PassPlace,
    depths: Depths,
}

impl EarlyZState {
    /// Fills the arenas with the compact instances of `runs` of `segment`, each under the clip
    /// `clip_of` gives it, and lists the draws of the pass. Every run is one
    /// [`is_drawn_among_occluders`](super::is_drawn_among_occluders) is true of. `base_stop` is
    /// where the stops of the segment's gradients begin.
    pub(super) fn lay_out(
        &mut self,
        segment: &DrawSegment,
        runs: Range<usize>,
        clip_of: impl Fn(&RecordedRun) -> ClipForm,
        place: PassPlace,
        base_stop: u32,
    ) {
        self.clear_batches();
        let mut layout = Layout {
            state: self,
            segment,
            place,
            depths: Depths::of(segment),
        };
        for index in runs {
            let recorded = &segment.runs[index];
            let clip = clip_of(recorded);
            let run = &recorded.kind;
            if !has_compact_draws(segment, run, clip) {
                layout.add_ordinary(index, run.range());
                continue;
            }
            let slots = clip == ClipForm::Slot;
            match run {
                DrawRun::Rect(range) => layout.add_boxes(index, range.clone(), slots),
                DrawRun::Glyph(range) => layout.add_glyphs(index, range.clone(), slots),
                DrawRun::LinearGradient(_) => layout.add_gradients(index, run, base_stop),
                DrawRun::Shadow(range) => layout.add_shadows(index, range.clone()),
                _ => unreachable!("BUG: a run without compact instances is drawn by its own"),
            }
        }
        // Front to back: hardware Hi-Z rejects what an opaque rectangle hides
        // before a fragment shader runs.
        self.opaque_rects.reverse();
    }
}

impl Layout<'_> {
    /// Adds `draws` of the run `run` by the pipelines of the ordered pass, at one depth.
    fn add_ordinary(&mut self, run: usize, draws: Range<usize>) {
        let depth = self.depths.nearer();
        self.state
            .steps
            .push(Step::Ordinary(OrdinaryDraws { run, draws, depth }));
    }

    /// Adds a run of boxes in stretches of those with instances of the pass's own and those
    /// without, and what is left after [`MOST_STRETCHES`] in one.
    fn add_boxes(&mut self, run: usize, range: Range<usize>, slots: bool) {
        let rects = &self.segment.rect_batch.instances;
        let mut start = range.start;
        for number in 0.. {
            if start == range.end {
                break;
            }
            let draws = start..start + stretch_len(&rects[start..range.end]);
            start = draws.end;
            if number == MOST_STRETCHES && draws.end < range.end {
                let rest = draws.start..range.end;
                // Behind the rest of the run, whose boxes all lie at one depth.
                self.add_occluders(rest.clone());
                self.add_ordinary(run, rest);
                break;
            }
            if is_compact_rect(&rects[draws.start]) {
                self.add_compact_boxes(run, draws, slots);
            } else {
                self.add_ordinary(run, draws);
            }
        }
    }

    /// Adds the solid parts of the boxes `range` alone, for what lies beneath them all.
    fn add_occluders(&mut self, range: Range<usize>) {
        let segment = self.segment;
        for (piece, region) in spans_within(&segment.rect_scissors, range) {
            let Some(scissor) = self.texels(region.scissor) else {
                continue;
            };
            for rect in &segment.rect_batch.instances[piece] {
                if let Some(bounds) = occluder(rect, scissor, self.place.origin) {
                    let depth = self.depths.nearer();
                    self.add_opaque(bounds, rect, depth);
                }
            }
        }
    }

    /// Adds the boxes `range` by the pass's own instances: the opaque ones among the occluders,
    /// the others in the order they were painted in, each with its solid part beneath it.
    fn add_compact_boxes(&mut self, run: usize, range: Range<usize>, slots: bool) {
        let segment = self.segment;
        let origin = self.place.origin;
        let first = self.state.rounded_rects.len();
        for (piece, region) in spans_within(&segment.rect_scissors, range) {
            let Some(scissor) = self.texels(region.scissor) else {
                continue;
            };
            let packed = pack_texel_scissor(Some(scissor));
            for rect in &segment.rect_batch.instances[piece] {
                let depth_z = self.depths.nearer();
                if is_strictly_opaque_rect(rect) {
                    if let Some(bounds) = cut_by_scissor(rect.bounds, scissor, origin) {
                        self.add_opaque(bounds, rect, depth_z);
                    }
                    continue;
                }
                // Nearer than the box itself, so it is not shaded twice, and
                // farther than whatever stands on it. The first box painted has
                // nothing beneath it to hide.
                let solid = self
                    .depths
                    .has_one_behind()
                    .then(|| solid_part(rect))
                    .flatten()
                    .and_then(|part| worth_hiding(part, scissor, origin));
                if let Some(bounds) = solid {
                    let depth = self.depths.nearer();
                    self.add_opaque(bounds, rect, depth);
                }
                self.state.rounded_rects.push(CompactRoundedRectInstance {
                    bounds: rect.bounds,
                    color: rect.color,
                    corner_radii: rect.corner_radii,
                    depth_z,
                    stroke_width: rect.stroke_width,
                    clip_id: rect.clip_id,
                    scissor: packed,
                });
            }
        }
        let whole = self.batch(Batch::Rounded, run, first..first, slots);
        let rects = self.state.rounded_rects[first..].iter();
        let rects = rects.map(|rect| (rect.clip_id, rect.bounds));
        add_stretches(&mut self.state.steps, &whole, rects);
    }

    /// Adds a run of letters, at one depth.
    fn add_glyphs(&mut self, run: usize, range: Range<usize>, slots: bool) {
        let segment = self.segment;
        let depth_z = self.depths.nearer();
        let first = self.state.glyphs.len();
        for (piece, region) in spans_within(&segment.glyph_scissors, range) {
            let Some(scissor) = self.texels(region.scissor) else {
                continue;
            };
            let scissor = pack_texel_scissor(Some(scissor));
            let glyphs = segment.glyph_batch.instances[piece].iter();
            self.state
                .glyphs
                .extend(glyphs.map(|&glyph| CompactGlyphInstance {
                    glyph,
                    depth_z,
                    scissor,
                }));
        }
        let whole = self.batch(Batch::Glyph, run, first..first, slots);
        let glyphs = self.state.glyphs[first..].iter().map(|compact| {
            let ([x, y], [width, height]) = (compact.glyph.at, compact.glyph.size);
            let bounds = [x, y, f32::from(width), f32::from(height)];
            (compact.glyph.clip_id(), bounds)
        });
        add_stretches(&mut self.state.steps, &whole, glyphs);
    }

    /// Adds the gradients of `gradients`, at one depth, in a draw for each scissor.
    fn add_gradients(&mut self, run: usize, gradients: &DrawRun, base_stop: u32) {
        let segment = self.segment;
        let depth_z = self.depths.nearer();
        for (piece, span) in segment.gradient_spans(gradients) {
            let Some(scissor) = self.texels(span.scissor) else {
                continue;
            };
            let first = self.state.linear_gradients.len();
            let gradients = segment.linear_gradient_batch.instances[piece].iter();
            self.state
                .linear_gradients
                .extend(gradients.map(|gradient| {
                    let mut gradient = *gradient;
                    gradient.stop_offset += base_stop;
                    gradient.transform_translate[2] = depth_z;
                    gradient
                }));
            let instances = first..self.state.linear_gradients.len();
            let draw = self.batch(Batch::LinearGradient, run, instances, false);
            add_draw(&mut self.state.steps, BatchDraw { scissor, ..draw });
        }
    }

    /// Adds a run of shadows, at one depth, in a draw for each scissor.
    fn add_shadows(&mut self, run: usize, range: Range<usize>) {
        let segment = self.segment;
        let depth_z = self.depths.nearer();
        for (piece, region) in spans_within(&segment.shadow_scissors, range) {
            let Some(scissor) = self.texels(region.scissor) else {
                continue;
            };
            let first = self.state.shadows.len();
            let shadows = segment.shadow_batch.instances[piece].iter();
            self.state.shadows.extend(shadows.map(|shadow| {
                let mut shadow = *shadow;
                shadow.flags_and_depth[1] = depth_z.to_bits();
                shadow
            }));
            let instances = first..self.state.shadows.len();
            let draw = self.batch(Batch::Shadow, run, instances, false);
            add_draw(&mut self.state.steps, BatchDraw { scissor, ..draw });
        }
    }

    /// Adds `bounds` of `rect` to what hides the draws beneath it.
    fn add_opaque(&mut self, bounds: [f32; 4], rect: &RectInstance, depth_z: f32) {
        self.state.opaque_rects.push(CompactOpaqueRectInstance {
            bounds,
            color: rect.color,
            depth_z,
        });
    }

    /// A draw of `instances` of the arena of `batch`, under the scissor that leaves all of the pass.
    fn batch(&self, batch: Batch, run: usize, instances: Range<usize>, slots: bool) -> BatchDraw {
        BatchDraw {
            batch,
            run,
            instances: instances.start as u32..instances.end as u32,
            slots,
            scissor: self.place.whole,
        }
    }

    /// The texels `scissor` leaves of the pass, `None` for none.
    fn texels(&self, scissor: ScissorRect) -> Option<TexelRect> {
        scissor_texels(scissor, self.place.size, self.place.origin)
    }
}
