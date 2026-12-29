//! The pass in which opaque boxes hide what lies beneath them, for one segment (ADR-0427 §3).
//!
//! Strictly opaque, pixel-aligned axis-aligned rectangles, each cut by its scissor, and the solid
//! part of each opaque rounded box ([`solid_part`]) get monotonically decreasing depths in
//! `(0.0, 1.0)` and draw front to back in one compact 36-byte instanced draw, so hardware Hi-Z
//! rejects what they hide. Every other draw then tests that depth, in the order of its run in
//! the segment. Recording has joined the runs of a kind (`record::run_order`),
//! so a page comes to about one draw a kind (ADR-0510).
//!
//! Upright boxes, letters, linear gradients and shadows have compact instances, which hold their
//! depth ([`has_compact_draws`]). A run of them under a clip is drawn so when its draws carry the
//! clip and no coverage mask is read for it (`run_clip`): their scissor holds the rectangles that
//! leave whole pixels, and the slot they name in the clip table one other shape among them. A
//! gradient and a shadow draw once a scissor, and under no slot.
//!
//! Every other run the pass takes ([`is_drawn_among_occluders`]) is drawn as the ordered pass
//! draws it, by pipelines that test the depth, at the one depth the viewport gives it. A segment
//! of compact draws alone, a box among them, takes the pass from a few boxes or a second run on; any
//! other where enough is hidden
//! ([`hides_enough`]).

use std::ops::Range;

use flui_painting::paint::BlendMode;

use super::{
    DrawRun, DrawSegment, OpenPass, ScissorRect, clip_stretch,
    coverage::run_needs_portable,
    ordered::{PreparedSegment, QuadReplayState},
    run_clip::run_clip,
    scissor_texels,
};

use crate::{
    device::samples::{OCCLUDER_DEPTH, Samples},
    pipelines::runs::EarlyZPipeline,
    pixel_space::{AttachmentOrigin, TexelRect},
    record::{
        clip_chain::ClipForm,
        command_ir::{RecordedRun, spans_within},
        effects::LinearGradientInstance,
        glyph_quad::CompactGlyphInstance,
        instancing::{
            CompactOpaqueRectInstance, CompactRoundedRectInstance, RectInstance, ShadowInstance,
            pack_texel_scissor,
        },
    },
    replay::{GpuReplay, ReplayContext, quad},
    resources::{
        glyph_atlas::GlyphBindings,
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
    shaders::keys::PipelineKey,
};

/// Scratch arenas owned by [`super::GpuReplay`] for Painter's-Order Early-Z
/// passes (ADR-0427 §3). The depth a pass tests against is one of the
/// attachments the painter's passes take in turn (ADR-0542 §2).
pub(crate) struct EarlyZState {
    opaque_rects: Vec<CompactOpaqueRectInstance>,
    rounded_rects: Vec<CompactRoundedRectInstance>,
    glyphs: Vec<CompactGlyphInstance>,
    linear_gradients: Vec<LinearGradientInstance>,
    shadows: Vec<ShadowInstance>,
    steps: Vec<Step>,
    /// Whether a test leaves every segment to the ordered pass.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) draws_in_order: bool,
    /// The passes drawn so far, by which a test names the route of its frame.
    #[cfg(all(test, feature = "testing"))]
    passes: usize,
}

impl EarlyZState {
    pub(crate) fn new() -> Self {
        Self {
            opaque_rects: Vec::new(),
            rounded_rects: Vec::new(),
            glyphs: Vec::new(),
            linear_gradients: Vec::new(),
            shadows: Vec::new(),
            steps: Vec::new(),
            #[cfg(all(test, feature = "testing"))]
            draws_in_order: false,
            #[cfg(all(test, feature = "testing"))]
            passes: 0,
        }
    }

    /// Whether a segment may be drawn in a pass with occluders: always, but where a test compares
    /// the two passes.
    #[cfg_attr(
        not(all(test, feature = "testing")),
        expect(clippy::unused_self, reason = "a test asks its own state")
    )]
    fn takes_segments(&self) -> bool {
        #[cfg(all(test, feature = "testing"))]
        return !self.draws_in_order;
        #[cfg(not(all(test, feature = "testing")))]
        true
    }

    /// Lets the scratch arenas' room go.
    pub(crate) fn release_scratch(&mut self) {
        self.opaque_rects.clear();
        self.opaque_rects.shrink_to_fit();
        self.rounded_rects.clear();
        self.rounded_rects.shrink_to_fit();
        self.glyphs.clear();
        self.glyphs.shrink_to_fit();
        self.linear_gradients.clear();
        self.linear_gradients.shrink_to_fit();
        self.shadows.clear();
        self.shadows.shrink_to_fit();
        self.steps.clear();
        self.steps.shrink_to_fit();
    }

    fn clear_batches(&mut self) {
        self.steps.clear();
        self.opaque_rects.clear();
        self.rounded_rects.clear();
        self.glyphs.clear();
        self.linear_gradients.clear();
        self.shadows.clear();
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reserve_scratch_for_test(&mut self) {
        self.opaque_rects.reserve(64);
    }

    /// The passes drawn since this state was made.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn passes_drawn(&self) -> usize {
        self.passes
    }

    /// The depths of the last early-Z pass in the order its boxes were painted in, each with
    /// whether an opaque rectangle has it: `None` where no pass was drawn.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn box_depths(&self) -> Option<Vec<(f32, bool)>> {
        let opaque = self.opaque_rects.iter().map(|rect| (rect.depth_z, true));
        let boxes = self.rounded_rects.iter().map(|rect| (rect.depth_z, false));
        let mut depths: Vec<_> = opaque.chain(boxes).collect();
        depths.sort_by(|one, other| other.0.total_cmp(&one.0));
        (self.passes > 0).then_some(depths)
    }

    /// Whether an early-Z pass since this state was made, or since a critical
    /// reclaim, drew a box or a circle through the compact rounded shader
    /// (`rect_rounded_z.wgsl`): each pass clears its arena and keeps its capacity.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_box_drawn(&self) -> bool {
        self.rounded_rects.capacity() > 0
    }

    /// Whether an early-Z pass drew a glyph through the compact glyph shader
    /// (`glyph_compact_z.wgsl`): the pass keeps its arena's capacity.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn compact_glyphs_drawn(&self) -> bool {
        self.glyphs.capacity() > 0
    }

    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn retained_scratch_capacity(&self) -> usize {
        self.opaque_rects.capacity()
            + self.rounded_rects.capacity()
            + self.glyphs.capacity()
            + self.linear_gradients.capacity()
            + self.shadows.capacity()
            + self.steps.capacity()
    }
}

fn is_strictly_opaque_rect(inst: &RectInstance) -> bool {
    inst.color[3] >= 1.0
        && inst.stroke_width == 0.0
        && inst.corner_radii == [0.0; 4]
        && inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.clip_id == 0
        && inst.bounds[0].fract() == 0.0
        && inst.bounds[1].fract() == 0.0
        && inst.bounds[2].fract() == 0.0
        && inst.bounds[3].fract() == 0.0
        && inst.bounds[2] > 0.0
        && inst.bounds[3] > 0.0
}

/// Whether the compact rounded shader draws `inst`: axis-aligned, its
/// bounds and band in device pixels, anti-aliased, a rounded box.
fn is_compact_rounded_rect(inst: &RectInstance) -> bool {
    inst.transform == [1.0, 0.0, 0.0, 1.0]
        && inst.transform_translate[0] == 0.0
        && inst.transform_translate[1] == 0.0
        && inst.shape_flags == 0
}

/// The least area of a [`solid_part`], cut by its scissor, worth a rectangle of its own, in
/// device pixels: a smaller one hides less than its vertices cost.
const LEAST_SOLID_AREA: f32 = 1024.0;

/// The least whole number not under `value`. `f32::ceil` is a call where the target has no
/// instruction for it, four times a box. Past the range of `i32` the answer stops at its end,
/// which lies outside every attachment.
fn ceil(value: f32) -> f32 {
    debug_assert!(
        value.is_finite(),
        "BUG: a box is recorded with finite sides"
    );
    let whole = value as i32 as f32;
    if whole < value { whole + 1.0 } else { whole }
}

/// The greatest whole number not over `value`, as [`ceil`].
fn floor(value: f32) -> f32 {
    -ceil(-value)
}

/// The whole pixels a compact rounded box covers with its opaque colour, as one rectangle
/// `[x, y, width, height]`: the box inset at each side by what its longer corner there takes,
/// `r (1 - 1/√2)`, where a square between two arcs touches both. The centre of a pixel within it
/// lies half a pixel or more inside every side and arc, which is where coverage is whole.
///
/// `None` for a box that hides nothing: a translucent one, a band, or one its clip may cut.
fn solid_part(inst: &RectInstance) -> Option<[f32; 4]> {
    const CORNER: f32 = 1.0 - std::f32::consts::FRAC_1_SQRT_2;
    if inst.color[3] < 1.0 || inst.stroke_width != 0.0 || inst.clip_id != 0 {
        return None;
    }
    let [x, y, width, height] = inst.bounds;
    let [top_left, top_right, bottom_right, bottom_left] = inst.corner_radii;
    let left = ceil(x + top_left.max(bottom_left) * CORNER);
    let top = ceil(y + top_left.max(top_right) * CORNER);
    let right = floor(x + width - top_right.max(bottom_right) * CORNER);
    let bottom = floor(y + height - bottom_right.max(bottom_left) * CORNER);
    let (width, height) = (right - left, bottom - top);
    (width > 0.0 && height > 0.0).then_some([left, top, width, height])
}

/// The compact instances a draw takes, and the pipeline that goes with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Batch {
    Rounded,
    Glyph,
    LinearGradient,
    Shadow,
}

/// Draws of the pass's own instances.
#[derive(Clone, Debug)]
struct BatchDraw {
    batch: Batch,
    /// The first run they are of.
    run: usize,
    instances: Range<u32>,
    /// Whether a draw among them names a slot of the clip table.
    slots: bool,
    /// The scissor of the pass, which instances that carry their own leave whole.
    scissor: TexelRect,
}

/// Draws of one run that go by the pipelines of the ordered pass, in the twins of them that test
/// the depth of this one.
#[derive(Clone, Debug)]
struct OrdinaryDraws {
    run: usize,
    draws: Range<usize>,
    /// The depth of them all.
    depth: f32,
}

/// What the pass draws at a time, in the order it was painted in.
#[derive(Clone, Debug)]
enum Step {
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

/// Whether the pass has instances of its own for `rect`.
fn is_compact_rect(rect: &RectInstance) -> bool {
    // Most boxes are, and by the shorter of the two rules.
    is_compact_rounded_rect(rect) || is_strictly_opaque_rect(rect)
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

/// Whether the compact pipelines draw `run` under `clip`: all of it, or of a run of boxes those
/// that are [`is_compact_rect`].
fn has_compact_draws(segment: &DrawSegment, run: &DrawRun, clip: ClipForm) -> bool {
    if clip == ClipForm::Mask {
        return false;
    }
    match run {
        DrawRun::Rect(_) | DrawRun::Glyph(_) => true,
        DrawRun::Shadow(_) => clip != ClipForm::Slot,
        DrawRun::LinearGradient(_) => clip != ClipForm::Slot && draws_plain_boxes(segment, run),
        _ => false,
    }
}

/// Whether each gradient of `run` is laid over what is beneath it and fills a box, not a mesh.
fn draws_plain_boxes(segment: &DrawSegment, run: &DrawRun) -> bool {
    segment
        .gradient_spans(run)
        .all(|(_, span)| span.blend == BlendMode::SrcOver && span.mesh.is_none())
}

/// Whether the pass draws `recorded`, by its own instances or by a twin of the ordered pass's
/// pipelines, of which there are those for a draw over what is beneath it (`SrcOver`) that needs
/// neither four samples nor its coverage apart.
fn is_drawn_among_occluders(
    device: &wgpu::Device,
    segment: &DrawSegment,
    recorded: &RecordedRun,
) -> bool {
    let run = &recorded.kind;
    if recorded.single_coverage_steps > 0 || run_needs_portable(device, segment, recorded) {
        return false;
    }
    match run {
        DrawRun::Rect(_)
        | DrawRun::EllipticalRect(_)
        | DrawRun::Arc(_)
        | DrawRun::Shadow(_)
        | DrawRun::Glyph(_)
        | DrawRun::PlacedGlyph(_)
        | DrawRun::GradientGlyph(_)
        | DrawRun::ExternalImage(_) => true,
        DrawRun::LinearGradient(_) | DrawRun::RadialGradient(_) | DrawRun::SweepGradient(_) => {
            draws_plain_boxes(segment, run)
        }
        DrawRun::PathTiles(range) => segment.resident_mesh_batches[range.clone()]
            .iter()
            .all(|batch| batch.pipeline_key == PipelineKey::alpha_blend()),
        DrawRun::CachedImage(range) => segment.cached_images[range.clone()]
            .iter()
            .all(|draw| draw.filter.is_none() && draw.mode == BlendMode::SrcOver),
        DrawRun::Tess(_) | DrawRun::ResidentMesh(_) | DrawRun::ShaderFill(_) => false,
    }
}

/// The part of an opaque rectangle its scissor leaves, both on whole pixels:
/// `[x, y, width, height]` in root pixels, `None` for nothing.
fn cut_by_scissor(
    [x, y, width, height]: [f32; 4],
    scissor: TexelRect,
    origin: AttachmentOrigin,
) -> Option<[f32; 4]> {
    let root = |origin: i64, texel: u32| (origin + i64::from(texel)) as f32;
    let left = x.max(root(origin.x, scissor.x()));
    let top = y.max(root(origin.y, scissor.y()));
    let right = (x + width).min(root(origin.x, scissor.x() + scissor.width()));
    let bottom = (y + height).min(root(origin.y, scissor.y() + scissor.height()));
    (left < right && top < bottom).then_some([left, top, right - left, bottom - top])
}

/// The stretches a run of boxes is drawn in, those of the pass's own instances and those of the
/// ordered pass's in turn, before the rest of it is one draw, whose opaque boxes hide what is painted
/// before it, not each other.
const MOST_STRETCHES: usize = 4;

fn area([_, _, width, height]: [f32; 4]) -> f32 {
    width * height
}

/// `part` cut by its scissor, in root pixels, where at least [`LEAST_SOLID_AREA`] is left of it.
fn worth_hiding(part: [f32; 4], scissor: TexelRect, origin: AttachmentOrigin) -> Option<[f32; 4]> {
    if area(part) < LEAST_SOLID_AREA {
        return None;
    }
    cut_by_scissor(part, scissor, origin).filter(|&part| area(part) >= LEAST_SOLID_AREA)
}

/// The part of `rect` that hides what is beneath it ([`worth_hiding`]).
fn occluder(rect: &RectInstance, scissor: TexelRect, origin: AttachmentOrigin) -> Option<[f32; 4]> {
    let solid = if is_strictly_opaque_rect(rect) {
        Some(rect.bounds)
    } else if is_compact_rounded_rect(rect) {
        solid_part(rect)
    } else {
        None
    };
    solid.and_then(|part| worth_hiding(part, scissor, origin))
}

/// The least part of the attachment that occluders cover, by the estimate of [`hides_enough`], for a
/// pass with ordinary draws to be worth its depth, as one in so many pixels.
const LEAST_HIDDEN_SHARE: f32 = 32.0;

/// The least such area in device pixels, whatever the attachment: a smaller one saves less than
/// the change between the two kinds of draws costs.
const LEAST_HIDDEN_AREA: f32 = 4096.0;

/// Whether the opaque boxes of `segment` after its first, whose areas are added up as if none met
/// another and each lay on something, cover enough of `size` for a depth to pay
/// ([`LEAST_HIDDEN_SHARE`]).
fn hides_enough(
    segment: &DrawSegment,
    clip_of: impl Fn(&RecordedRun) -> ClipForm,
    size: (u32, u32),
    origin: AttachmentOrigin,
) -> bool {
    let share = size.0 as f32 * size.1 as f32 / LEAST_HIDDEN_SHARE;
    let mut left = share.max(LEAST_HIDDEN_AREA);
    let mut is_first = true;
    for recorded in &segment.runs {
        let DrawRun::Rect(range) = &recorded.kind else {
            is_first = false;
            continue;
        };
        if clip_of(recorded) == ClipForm::Mask {
            is_first = false;
            continue;
        }
        for (piece, region) in spans_within(&segment.rect_scissors, range.clone()) {
            let Some(scissor) = scissor_texels(region.scissor, size, origin) else {
                continue;
            };
            for rect in &segment.rect_batch.instances[piece] {
                if std::mem::take(&mut is_first) {
                    continue;
                }
                left -= occluder(rect, scissor, origin).map_or(0.0, area);
                if left <= 0.0 {
                    return true;
                }
            }
        }
    }
    false
}

impl EarlyZState {
    /// Fills the arenas with the compact instances of `segment`'s runs and
    /// lists the draws of the pass. Every run is one [`is_drawn_among_occluders`] is
    /// true of. `base_stop` is where the stops of the segment's gradients begin.
    fn lay_out(
        &mut self,
        segment: &DrawSegment,
        clip_of: impl Fn(&RecordedRun) -> ClipForm,
        size: (u32, u32),
        whole: TexelRect,
        origin: AttachmentOrigin,
        base_stop: u32,
    ) {
        self.clear_batches();
        let texels = |scissor: ScissorRect| scissor_texels(scissor, size, origin);
        // Decreasing depths in (0.0, 1.0) in the order the runs are drawn in.
        // A box takes two, its own and one before it for its solid part.
        let steps = 2 * segment.rect_batch.len() + segment.runs.len();
        let depth_of = |step: usize| 1.0 - (step as f32) / ((steps + 2) as f32);
        let mut step = 0_usize;
        let mut next_depth = || {
            step += 1;
            depth_of(step)
        };
        for (index, recorded) in segment.runs.iter().enumerate() {
            let clip = clip_of(recorded);
            let run = &recorded.kind;
            let batch_of = |batch, first: usize| BatchDraw {
                batch,
                run: index,
                instances: first as u32..first as u32,
                slots: clip == ClipForm::Slot,
                scissor: whole,
            };
            if !has_compact_draws(segment, run, clip) {
                self.steps.push(Step::Ordinary(OrdinaryDraws {
                    run: index,
                    draws: run.range(),
                    depth: next_depth(),
                }));
                continue;
            }
            match run {
                DrawRun::Rect(range) => {
                    let mut start = range.start;
                    let rects = &segment.rect_batch.instances;
                    for number in 0.. {
                        if start == range.end {
                            break;
                        }
                        let draws = start..start + stretch_len(&rects[start..range.end]);
                        start = draws.end;
                        if number == MOST_STRETCHES && draws.end < range.end {
                            let rest = draws.start..range.end;
                            // Behind the rest of the run, whose boxes all lie at one depth.
                            for (piece, region) in
                                spans_within(&segment.rect_scissors, rest.clone())
                            {
                                let Some(scissor) = texels(region.scissor) else {
                                    continue;
                                };
                                for rect in &segment.rect_batch.instances[piece] {
                                    if let Some(bounds) = occluder(rect, scissor, origin) {
                                        self.opaque_rects.push(CompactOpaqueRectInstance {
                                            bounds,
                                            color: rect.color,
                                            depth_z: next_depth(),
                                        });
                                    }
                                }
                            }
                            self.steps.push(Step::Ordinary(OrdinaryDraws {
                                run: index,
                                draws: rest,
                                depth: next_depth(),
                            }));
                            break;
                        }
                        if !is_compact_rect(&rects[draws.start]) {
                            self.steps.push(Step::Ordinary(OrdinaryDraws {
                                run: index,
                                draws,
                                depth: next_depth(),
                            }));
                            continue;
                        }
                        let first = self.rounded_rects.len();
                        for (piece, region) in spans_within(&segment.rect_scissors, draws) {
                            let Some(scissor) = texels(region.scissor) else {
                                continue;
                            };
                            let packed = pack_texel_scissor(Some(scissor));
                            for rect in &segment.rect_batch.instances[piece] {
                                let depth_z = next_depth();
                                if is_strictly_opaque_rect(rect) {
                                    if let Some(bounds) =
                                        cut_by_scissor(rect.bounds, scissor, origin)
                                    {
                                        self.opaque_rects.push(CompactOpaqueRectInstance {
                                            bounds,
                                            color: rect.color,
                                            depth_z,
                                        });
                                    }
                                    continue;
                                }
                                // Nearer than the box itself, so it is not shaded twice, and
                                // farther than whatever stands on it. The first box painted has
                                // nothing beneath it to hide.
                                let solid = (depth_z < depth_of(1))
                                    .then(|| solid_part(rect))
                                    .flatten()
                                    .and_then(|part| worth_hiding(part, scissor, origin));
                                if let Some(bounds) = solid {
                                    self.opaque_rects.push(CompactOpaqueRectInstance {
                                        bounds,
                                        color: rect.color,
                                        depth_z: next_depth(),
                                    });
                                }
                                self.rounded_rects.push(CompactRoundedRectInstance {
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
                        let rects = self.rounded_rects[first..].iter();
                        let rects = rects.map(|rect| (rect.clip_id, rect.bounds));
                        add_stretches(&mut self.steps, &batch_of(Batch::Rounded, first), rects);
                    }
                }
                DrawRun::Glyph(range) => {
                    let depth_z = next_depth();
                    let first = self.glyphs.len();
                    for (piece, region) in spans_within(&segment.glyph_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let packed = pack_texel_scissor(Some(scissor));
                        self.glyphs
                            .extend(segment.glyph_batch.instances[piece].iter().map(|&glyph| {
                                CompactGlyphInstance {
                                    glyph,
                                    depth_z,
                                    scissor: packed,
                                }
                            }));
                    }
                    let glyphs = self.glyphs[first..].iter();
                    let glyphs = glyphs.map(|compact| {
                        let ([x, y], [width, height]) = (compact.glyph.at, compact.glyph.size);
                        let bounds = [x, y, f32::from(width), f32::from(height)];
                        (compact.glyph.clip_id(), bounds)
                    });
                    add_stretches(&mut self.steps, &batch_of(Batch::Glyph, first), glyphs);
                }
                DrawRun::LinearGradient(_) => {
                    let depth_z = next_depth();
                    for (piece, span) in segment.gradient_spans(run) {
                        let Some(scissor) = texels(span.scissor) else {
                            continue;
                        };
                        let first = self.linear_gradients.len();
                        self.linear_gradients.extend(
                            segment.linear_gradient_batch.instances[piece]
                                .iter()
                                .map(|gradient| {
                                    let mut gradient = *gradient;
                                    gradient.stop_offset += base_stop;
                                    gradient.transform_translate[2] = depth_z;
                                    gradient
                                }),
                        );
                        let instances = first as u32..self.linear_gradients.len() as u32;
                        add_draw(
                            &mut self.steps,
                            BatchDraw {
                                instances,
                                scissor,
                                ..batch_of(Batch::LinearGradient, first)
                            },
                        );
                    }
                }
                DrawRun::Shadow(range) => {
                    let depth_z = next_depth();
                    for (piece, region) in spans_within(&segment.shadow_scissors, range.clone()) {
                        let Some(scissor) = texels(region.scissor) else {
                            continue;
                        };
                        let first = self.shadows.len();
                        self.shadows
                            .extend(segment.shadow_batch.instances[piece].iter().map(|shadow| {
                                let mut shadow = *shadow;
                                shadow.flags_and_depth[1] = depth_z.to_bits();
                                shadow
                            }));
                        let instances = first as u32..self.shadows.len() as u32;
                        add_draw(
                            &mut self.steps,
                            BatchDraw {
                                instances,
                                scissor,
                                ..batch_of(Batch::Shadow, first)
                            },
                        );
                    }
                }
                _ => unreachable!("BUG: a run without compact instances is drawn by its own"),
            }
        }
        // Front to back: hardware Hi-Z rejects what an opaque rectangle hides
        // before a fragment shader runs.
        self.opaque_rects.reverse();
    }

    /// Whether a run of the kind `of` accepts is drawn from the arenas of the ordered pass.
    pub(super) fn draws_from_arena(
        &self,
        segment: &DrawSegment,
        of: impl Fn(&DrawRun) -> bool,
    ) -> bool {
        self.steps.iter().any(|step| match step {
            Step::Compact(_) => false,
            Step::Ordinary(draws) => of(&segment.runs[draws.run].kind),
        })
    }
}

/// The depth of one pass and what was uploaded for the draws of its own.
pub(super) struct OccluderPass {
    depth: wgpu::TextureView,
    opaque: Option<wgpu::Buffer>,
    rounded: Option<wgpu::Buffer>,
    glyphs: Option<wgpu::Buffer>,
    gradients: Option<wgpu::Buffer>,
    shadows: Option<wgpu::Buffer>,
    clip_table: Option<DynamicUniformBinding>,
}

/// What the ordinary draws of a pass read, and the clip binding of each run where one reads a
/// coverage mask.
#[derive(Clone, Copy)]
pub(super) struct OrdinaryInputs<'a> {
    pub(super) prepared: &'a PreparedSegment<'a>,
    pub(super) bindings: Option<&'a [wgpu::BindGroup]>,
}

impl GpuReplay {
    /// Draws `segment` in one pass with a depth attachment when every one of
    /// its runs has a compact pipeline; draws nothing and answers `false`
    /// otherwise.
    pub(super) fn try_flush_segment_early_z(
        &mut self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
        target: crate::device::RenderTarget<'_>,
        initial_load: wgpu::LoadOp<wgpu::Color>,
    ) -> crate::error::Result<bool> {
        let has_compact = |recorded: &RecordedRun| {
            let clip = run_clip(ctx.device, segment, recorded);
            has_compact_draws(segment, &recorded.kind, clip)
        };
        // A run of rectangles may hold some that go by the ordered pass's pipelines.
        let is_compact = |recorded: &RecordedRun| match &recorded.kind {
            DrawRun::Rect(range) => segment.rect_batch.instances[range.clone()]
                .iter()
                .all(is_compact_rect),
            _ => true,
        };
        if !self.early_z.takes_segments()
            || segment.rect_batch.is_empty()
            || (segment.rect_batch.len() < 4 && segment.runs.len() < 2)
            || !segment.runs.iter().all(has_compact)
            || !segment.runs.iter().all(is_compact)
        {
            return Ok(false);
        }
        self.prepare_viewport_binding(ctx.device, ctx.pipelines, ctx.resources)?;
        // A refused depth leaves the segment to the ordered route, before a
        // gradient stop slot is reserved or an instance uploaded.
        let Some(depth) = take_depth(ctx) else {
            return Ok(false);
        };
        let (stops, base_stop) = if segment.linear_gradient_batch.is_empty() {
            (None, 0)
        } else {
            self.prepare_gradient_stops(segment, ctx)?
        };
        let pass = self.prepare_occluder_pass(segment, depth, base_stop, ctx);
        self.draw_occluder_pass(
            segment,
            &pass,
            stops.as_ref(),
            None,
            ctx,
            target,
            initial_load,
        );
        Ok(true)
    }

    /// The depth for a pass that draws `segment` by compact instances and ordinary draws, where
    /// it can and its occluders hide enough; `None` leaves it to the ordered pass.
    pub(super) fn take_occluder_depth(
        &self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Option<wgpu::TextureView> {
        let device = ctx.device;
        let clip_of = |run: &RecordedRun| run_clip(device, segment, run);
        let is_drawn = self.early_z.takes_segments()
            && segment
                .runs
                .iter()
                .all(|run| is_drawn_among_occluders(device, segment, run));
        (is_drawn && hides_enough(segment, clip_of, ctx.viewport_size, self.attachment_origin))
            .then(|| take_depth(ctx))
            .flatten()
    }

    /// Lays out the pass that draws `segment` against `depth` and uploads its own instances.
    pub(super) fn prepare_occluder_pass(
        &mut self,
        segment: &DrawSegment,
        depth: wgpu::TextureView,
        base_stop: u32,
        ctx: &mut ReplayContext<'_>,
    ) -> OccluderPass {
        let size = ctx.viewport_size;
        let whole = TexelRect::whole(size).expect("BUG: an attachment with a depth has texels");
        let clip_of = |run: &RecordedRun| run_clip(ctx.device, segment, run);
        self.early_z.lay_out(
            segment,
            clip_of,
            size,
            whole,
            self.attachment_origin,
            base_stop,
        );
        #[cfg(all(test, feature = "testing"))]
        {
            self.early_z.passes += 1;
        }
        let state = &self.early_z;
        let reads_slots = |step: &Step| matches!(step, Step::Compact(draw) if draw.slots);
        let clip_table = state.steps.iter().any(reads_slots).then(|| {
            ctx.resources.uniform_pool_mut().alloc_block(
                RingBlock::ClipTable,
                segment.clip_table.as_bytes(),
                &ctx.pipelines.clip_table_bind_group_layout,
            )
        });
        let mut upload = |label: &'static str, bytes: &[u8]| {
            (!bytes.is_empty()).then(|| {
                ctx.resources
                    .buffer_pool_mut()
                    .acquire_vertex_buffer_with_belt(
                        ctx.device,
                        ctx.encoder.untallied(),
                        label,
                        bytes,
                    )
                    .clone()
            })
        };
        OccluderPass {
            depth,
            opaque: upload(
                "Early-Z Opaque Rects",
                bytemuck::cast_slice(&state.opaque_rects),
            ),
            rounded: upload(
                "Early-Z Rounded Rects",
                bytemuck::cast_slice(&state.rounded_rects),
            ),
            glyphs: upload("Early-Z Glyphs", bytemuck::cast_slice(&state.glyphs)),
            gradients: upload(
                "Early-Z Linear Gradients",
                bytemuck::cast_slice(&state.linear_gradients),
            ),
            shadows: upload("Early-Z Shadows", bytemuck::cast_slice(&state.shadows)),
            clip_table,
        }
    }

    /// Draws the pass laid out for `segment`: its occluders front to back, then every other draw
    /// in the order it was painted in. `ordinary` is what those of the ordered pass read, `None`
    /// where the pass has none.
    #[expect(
        clippy::too_many_arguments,
        reason = "the segment, what was uploaded for it, and the target"
    )]
    pub(super) fn draw_occluder_pass(
        &self,
        segment: &DrawSegment,
        prepared: &OccluderPass,
        stops: Option<&wgpu::BindGroup>,
        ordinary: Option<OrdinaryInputs<'_>>,
        ctx: &mut ReplayContext<'_>,
        target: crate::device::RenderTarget<'_>,
        load: wgpu::LoadOp<wgpu::Color>,
    ) {
        let size = ctx.viewport_size;
        let pass = ctx
            .encoder
            .begin_occluder_pass(&wgpu::RenderPassDescriptor {
                label: Some("Ordered Geometry Runs (Early-Z)"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load,
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &prepared.depth,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
        let mut open = OpenPass {
            pass,
            size,
            device: ctx.device,
            pipelines: ctx.pipelines,
        };
        let state = &self.early_z;
        let bindings = ordinary.and_then(|inputs| inputs.bindings);
        let root_of = |run: usize| bindings.map_or(&self.viewport_bind_group, |all| &all[run]);

        open.pass.set_viewport(size);
        let whole = TexelRect::whole(size).expect("BUG: an attachment with a depth has texels");
        open.pass.set_scissor(whole);
        // An occluder reads no clip, whatever the run whose binding this is.
        let mut root = root_of(0);
        open.pass.set_bind_group(0, root, &[]);
        self.quads.bind(&mut open.pass);
        // Pass 1: the opaque rectangles, front to back, which write depth.
        if let Some(opaque) = &prepared.opaque {
            let pipeline = open
                .pipelines
                .early_z(open.device, EarlyZPipeline::OpaqueRect);
            open.pass.set_pipeline(pipeline);
            open.pass.set_vertex_buffer(1, opaque.slice(..));
            open.pass
                .draw_indexed(quad::QUAD, 0, 0..state.opaque_rects.len() as u32);
        }

        // Pass 2: the other draws in their order, tested against that depth.
        let mut compact = CompactState {
            bound: None,
            scissor: Some(whole),
        };
        let mut replayed: Option<QuadReplayState> = None;
        for step in &state.steps {
            let run = match step {
                Step::Compact(draw) => draw.run,
                Step::Ordinary(draws) => draws.run,
            };
            if root != root_of(run) {
                root = root_of(run);
                open.pass.set_bind_group(0, root, &[]);
            }
            match step {
                Step::Compact(draw) => {
                    if replayed.take().is_some() {
                        open.pass.set_viewport(size);
                        self.quads.bind(&mut open.pass);
                        compact = CompactState::default();
                    }
                    let stripes = segment.takes_stripes;
                    self.draw_compact(draw, prepared, stops, stripes, &mut open, &mut compact);
                }
                Step::Ordinary(draws) => {
                    let inputs = ordinary.expect("BUG: a pass of ordinary draws was given none");
                    let recorded = &segment.runs[draws.run];
                    let run = recorded.kind.with_range(draws.draws.clone());
                    open.pass.set_viewport_at(size, draws.depth);
                    let state = replayed.get_or_insert_default();
                    self.replay_run(inputs.prepared, recorded, &run, &mut open, state);
                }
            }
        }
    }

    /// Draws `draw` from the instances of `prepared`; `stripes` for a target that takes them.
    fn draw_compact(
        &self,
        draw: &BatchDraw,
        prepared: &OccluderPass,
        stops: Option<&wgpu::BindGroup>,
        stripes: bool,
        open: &mut OpenPass<'_, '_>,
        state: &mut CompactState,
    ) {
        let OpenPass {
            pass,
            device,
            pipelines,
            ..
        } = open;
        if state.bound != Some((draw.batch, draw.slots)) {
            let table = prepared.clip_table.as_ref().filter(|_| draw.slots);
            let instances = match draw.batch {
                Batch::Rounded => {
                    if let Some(table) = table {
                        pass.set_pipeline(
                            pipelines.early_z(device, EarlyZPipeline::RoundedRectClipped),
                        );
                        pass.set_bind_group(1, &pipelines.shape_group_one, &[]);
                        table.bind(2, pass);
                    } else {
                        pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::RoundedRect));
                    }
                    &prepared.rounded
                }
                Batch::Glyph => {
                    let Some(atlas) = self.glyph_bindings.as_ref().map(GlyphBindings::group) else {
                        return;
                    };
                    let kind = match (table, stripes) {
                        (None, false) => EarlyZPipeline::Glyph,
                        (None, true) => EarlyZPipeline::GlyphStripes,
                        (Some(_), false) => EarlyZPipeline::GlyphClipped,
                        (Some(_), true) => EarlyZPipeline::GlyphClippedStripes,
                    };
                    pass.set_pipeline(pipelines.early_z(device, kind));
                    if let Some(table) = table {
                        table.bind(2, pass);
                    }
                    pass.set_bind_group(1, atlas, &[]);
                    &prepared.glyphs
                }
                Batch::LinearGradient => {
                    let Some(stops) = stops else {
                        return;
                    };
                    pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::LinearGradient));
                    pass.set_bind_group(1, stops, &[]);
                    &prepared.gradients
                }
                Batch::Shadow => {
                    pass.set_pipeline(pipelines.early_z(device, EarlyZPipeline::Shadow));
                    &prepared.shadows
                }
            };
            let Some(instances) = instances else {
                return;
            };
            pass.set_vertex_buffer(1, instances.slice(..));
            state.bound = Some((draw.batch, draw.slots));
        }
        if state.scissor != Some(draw.scissor) {
            pass.set_scissor(draw.scissor);
            state.scissor = Some(draw.scissor);
        }
        let mesh = match draw.batch {
            Batch::Rounded | Batch::LinearGradient => self.quads.of_box(),
            Batch::Glyph | Batch::Shadow => quad::QUAD,
        };
        pass.draw_indexed(mesh, 0, draw.instances.clone());
    }
}

/// What the compact draws of a pass left bound.
#[derive(Default)]
struct CompactState {
    bound: Option<(Batch, bool)>,
    scissor: Option<TexelRect>,
}

/// The depth of a pass over an attachment of `ctx`, `None` where the memory ledger refuses it.
fn take_depth(ctx: &mut ReplayContext<'_>) -> Option<wgpu::TextureView> {
    TexelRect::whole(ctx.viewport_size)?;
    let taken =
        ctx.resources
            .take_spare_attachment(ctx.viewport_size, OCCLUDER_DEPTH, Samples::One);
    taken
        .inspect_err(|refused| {
            tracing::debug!(
                requested = refused.requested,
                limit = refused.limit,
                "the memory ledger's hard limit refused the depth of an early-Z pass"
            );
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::instancing::{GlyphPage, GlyphPageKind};
    use flui_platform::SubpixelOrder;

    /// An upright opaque box in device pixels.
    fn upright_box(bounds: [f32; 4], corner_radii: [f32; 4]) -> RectInstance {
        RectInstance {
            bounds,
            color: [0.5, 0.5, 0.5, 1.0],
            corner_radii,
            transform: [1.0, 0.0, 0.0, 1.0],
            transform_translate: [0.0; 2],
            clip_id: 0,
            shape_flags: 0,
            stroke_width: 0.0,
        }
    }

    /// Every pixel of a solid part lies half a pixel or more inside the box's sides and arcs, so
    /// its coverage is whole, wherever the box stands on the grid; and the part is not needlessly
    /// small: at a corner of one radius it leaves out under a pixel past the square in the arc.
    ///
    /// Red-check: halve `CORNER`, and a pixel past an arc is in the part.
    #[test]
    fn a_solid_part_holds_whole_pixels_alone() {
        let radii = [
            [0.0; 4],
            [16.0; 4],
            [40.0; 4],
            [3.0, 24.0, 0.0, 11.5],
            [30.0, 0.0, 7.0, 0.0],
        ];
        for corners in radii {
            for offset in [0.0, 0.3, 0.5, 0.9] {
                let (x, y, width, height) = (10.0 + offset, 20.0 + offset, 80.4, 80.0);
                let bounds = [x, y, width, height].map(|side| side as f32);
                let inst = upright_box(bounds, corners);
                let part = solid_part(&inst).expect("an opaque box of 80 by 80 hides something");
                let [left, top, across, down] = part.map(f64::from);
                assert!(
                    part.iter().all(|side| side.fract() == 0.0),
                    "{corners:?} at {offset}: whole pixels, {part:?}"
                );
                let longest = f64::from(corners.iter().copied().fold(0.0, f32::max));
                assert!(
                    across.min(down) >= 80.0 - 2.0 * (longest * 0.293 + 1.0),
                    "{corners:?} at {offset}: {part:?}"
                );
                let ends = |start: f64, length: f64| [start + 0.5, start + length - 0.5];
                for (column, pixel_x) in ends(left, across).into_iter().enumerate() {
                    for (row, pixel_y) in ends(top, down).into_iter().enumerate() {
                        // Past the sides, then past the arc about the corner nearest the pixel.
                        let to_side = [
                            pixel_x - x,
                            pixel_y - y,
                            x + width - pixel_x,
                            y + height - pixel_y,
                        ];
                        let radius = f64::from(corners[[[0, 3], [1, 2]][column][row]]);
                        let within = [to_side[column * 2], to_side[row * 2 + 1]];
                        let past = within.map(|within| (radius - within).max(0.0));
                        let to_arc = if past[0] > 0.0 && past[1] > 0.0 {
                            radius - past[0].hypot(past[1])
                        } else {
                            f64::MAX
                        };
                        let inside = to_side.into_iter().fold(to_arc, f64::min);
                        assert!(
                            inside >= 0.5 - 1e-4,
                            "{corners:?} at {offset}: ({pixel_x}, {pixel_y}) is {inside} inside"
                        );
                    }
                }
            }
        }
    }

    /// A box that lets anything through, or may be cut, hides nothing.
    #[test]
    fn a_box_that_shows_what_is_under_it_has_no_solid_part() {
        let opaque = upright_box([0.0, 0.0, 80.0, 80.0], [8.0; 4]);
        assert!(solid_part(&opaque).is_some());
        let mut translucent = opaque;
        translucent.color[3] = 0.99;
        let mut band = opaque;
        band.stroke_width = 2.0;
        let mut cut = opaque;
        cut.clip_id = 1;
        for (name, inst) in [
            ("translucent", translucent),
            ("a band", band),
            ("under a clip", cut),
        ] {
            assert_eq!(solid_part(&inst), None, "{name}");
        }
    }

    /// A page survives its lane, and a silhouette's silhouette is itself:
    /// the uncorrected bit is set, never added again.
    #[test]
    fn a_glyph_page_reads_back_from_its_lane() {
        for kind in [
            GlyphPageKind::Mask,
            GlyphPageKind::Color,
            GlyphPageKind::ColorSilhouette,
            GlyphPageKind::Msdf,
            GlyphPageKind::Stripes,
        ] {
            let page = GlyphPage::new(kind);
            for page in [page, page.silhouette(), page.silhouette().silhouette()] {
                assert_eq!(GlyphPage::from_lane(page.lane()), Some(page), "{page:?}");
            }
            assert_eq!(
                page.silhouette().silhouette(),
                page.silhouette(),
                "{kind:?}"
            );
        }
        // The values the glyph shaders decode: kind in bits 0 and 1, bit 2
        // for coverage drawn uncorrected, bit 3 for a mask of three
        // coverages, bits 4 and 5 for the order it is drawn in, bit 6 for a
        // glyph filled with a gradient.
        let lanes = [
            GlyphPage::new(GlyphPageKind::Mask).lane(),
            GlyphPage::new(GlyphPageKind::Color).lane(),
            GlyphPage::new(GlyphPageKind::Color).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).lane(),
            GlyphPage::new(GlyphPageKind::Mask).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Msdf).silhouette().lane(),
            GlyphPage::new(GlyphPageKind::Stripes).lane(),
            GlyphPage::new(GlyphPageKind::Stripes).silhouette().lane(),
        ];
        assert_eq!(lanes, [0.0, 1.0, 2.0, 3.0, 4.0, 7.0, 8.0, 12.0]);
        for (order, lane) in [(SubpixelOrder::Rgb, 24.0), (SubpixelOrder::Bgr, 40.0)] {
            let page = GlyphPage::new(GlyphPageKind::Stripes).in_stripes(Some(order));
            assert_eq!(page.map(GlyphPage::lane), Some(lane), "{order:?}");
            for lane in [lane, lane + 64.0] {
                let page = GlyphPage::from_lane(lane).expect("a page in stripes");
                assert_eq!(page.lane(), lane);
                assert_eq!(page.in_stripes(Some(order)), Some(page), "{order:?}");
            }
        }
        for lane in [64.0, 67.0, 72.0] {
            assert_eq!(GlyphPage::from_lane(lane).map(GlyphPage::lane), Some(lane));
        }
        // Stripes of a mask with one coverage, of both orders at once, and
        // of a shadow; a colour image drawn uncorrected; a gradient shadow.
        for lane in [5.0, 16.0, 28.0, 48.0, 56.0, 68.0] {
            assert_eq!(GlyphPage::from_lane(lane), None, "{lane}");
        }
    }
}

#[cfg(all(test, feature = "testing"))]
mod early_z_state_tests {
    use super::EarlyZState;

    #[test]
    fn a_reclaim_lets_the_arenas_go() {
        let mut state = EarlyZState::new();
        state.opaque_rects.reserve(16);
        state.rounded_rects.reserve(16);
        state.glyphs.reserve(16);
        state.linear_gradients.reserve(16);
        state.shadows.reserve(16);
        state.steps.reserve(16);
        assert!(state.retained_scratch_capacity() >= 6 * 16);

        state.release_scratch();
        assert_eq!(state.retained_scratch_capacity(), 0);
    }
}
