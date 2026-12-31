//! Where a backdrop read copies and what each step of its filter chain reads
//! and writes, decided against the attachment's live backing (ADR-0468 §2).
//!
//! The frame lowering calls [`Geometry::plan`] and replay encodes what it planned
//! (ADR-0429).
//! Recording does not know the backing, which can lag the viewport while a
//! surface resizes, so no read rect is planned before them.

use flui_foundation::geometry::{Point, Rect};
use smallvec::SmallVec;

use crate::{
    error::{Error, GeometryError, Result},
    pixel_space::AttachmentOrigin,
    record::{
        command_ir::{BackdropOp, BlurTerminal, ChainStep, FilterFrame, ImageFilterPass},
        resample::mapped_bounds,
    },
};

/// The attachment a backdrop read copies from and writes into.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Attachment {
    /// Its first pixel in root space.
    pub(crate) origin: AttachmentOrigin,
    /// The viewport drawn into it, in pixels.
    pub(crate) size: (u32, u32),
    /// The texels of its texture, `None` when it cannot back a copy. During a
    /// resize the acquired image can still have the preceding extent.
    pub(crate) backing: Option<(u32, u32)>,
    /// The most texels a side of a texture of the device.
    pub(crate) max_extent: u32,
}

impl Attachment {
    fn over(self, size: (u32, u32)) -> Rect<f64> {
        let (left, top) = (self.origin.x as f64, self.origin.y as f64);
        Rect::from_xywh(left, top, f64::from(size.0), f64::from(size.1))
    }

    fn viewport(self) -> Rect<f64> {
        self.over(self.size)
    }

    /// The root pixels that both the viewport and the texture hold, `None`
    /// when no copy can read them: a copy never stretches what it reads
    /// through the painter's newer viewport.
    fn pixels(self) -> Option<Rect<f64>> {
        let (width, height) = self.backing?;
        Some(self.over((self.size.0.min(width), self.size.1.min(height))))
    }
}

/// The part of an attachment's `pixels` a copy for `op` may read, `None`
/// where there is none. A layer's children draw into it unclipped, and the
/// scene's cull skips a node its composite clip hides: past that clip the
/// filter reads transparency, as past the attachment.
fn readable(op: &BackdropOp, pixels: Rect<f64>) -> Option<Rect<f64>> {
    match op.layer_clip_bounds {
        Some(bound) => pixels.intersect(&bound),
        None => Some(pixels),
    }
    .filter(|rect| !rect.is_empty())
}

/// What a backdrop read does on its attachment.
#[expect(
    clippy::large_enum_variant,
    reason = "a plan is taken apart where it is made, and nearly every one is the large variant"
)]
pub(crate) enum Plan {
    /// The read writes nothing and captures no backdrop.
    Skip,
    /// The read would write pixels, but its attachment cannot back a copy.
    Unbacked,
    /// The read captures its group's backdrop, and writes when `draw` is set.
    Planned(Geometry),
}

/// Where a backdrop read captures and writes, in root pixels.
#[derive(Clone, Debug)]
pub(crate) struct Geometry {
    /// What the read writes; `None` when it only captures its group's
    /// backdrop.
    pub(crate) draw: Option<Draw>,
    /// The part of the drawn output the read shows: all of it, but of a pane of glass, which also
    /// reads what its clips hide.
    pub(crate) shown: Rect<f64>,
}

/// The one copy, the chain's steps and the composite of a backdrop read that
/// writes pixels.
#[derive(Clone, Debug)]
pub(crate) struct Draw {
    /// Device pixels the composite writes.
    pub(crate) output: Rect<f64>,
    /// The attachment texels the copy reads; `None` when the chain's demand
    /// lies wholly past the readable attachment and a later step fills the
    /// transparency the copy then holds.
    pub(crate) read: Option<CopyRead>,
    /// The frame the copy fills, in root pixels: the read, and the
    /// transparent texels a resample reads past the attachment.
    pub(crate) copy: FilterFrame,
    /// One plan per step of the chain, in order.
    pub(crate) steps: SmallVec<[ChainStep; 1]>,
}

/// The attachment texels a backdrop's copy reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CopyRead {
    /// The first attachment texel read.
    pub(crate) origin: (u32, u32),
    /// Texels read, neither of them zero.
    pub(crate) dimensions: (u32, u32),
}

impl CopyRead {
    /// Transparent texels `copy` keeps past the read: left, top, right,
    /// bottom.
    pub(crate) fn pad(&self, copy: FilterFrame, root: AttachmentOrigin) -> [u32; 4] {
        let read_left = root.x + i64::from(self.origin.0);
        let read_top = root.y + i64::from(self.origin.1);
        let copy_right = copy.origin.x + i64::from(copy.dim.0);
        let copy_bottom = copy.origin.y + i64::from(copy.dim.1);
        [
            read_left - copy.origin.x,
            read_top - copy.origin.y,
            copy_right - (read_left + i64::from(self.dimensions.0)),
            copy_bottom - (read_top + i64::from(self.dimensions.1)),
        ]
        .map(|texels| u32::try_from(texels).expect("BUG: a backdrop's copy frame holds its read"))
    }
}

impl Geometry {
    /// Plans `op` on `attachment`.
    pub(crate) fn plan(op: &BackdropOp, attachment: Attachment) -> Result<Plan> {
        let viewport = attachment.viewport();
        let Some(mut output) = op
            .output_bounds
            .intersect(&viewport)
            .filter(|rect| !rect.is_empty())
        else {
            return Ok(Plan::Skip);
        };
        // In whole pixels: the clip may show a part of one whose centre it does not hold.
        if let Some(bound) = op.clip.chain.root_pixels()? {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(Plan::Skip);
            };
            output = cropped;
        }
        // The enclosing layers' composite clips hide the rest, and a filter
        // that wrote nothing there captures nothing (ADR-0230).
        if let Some(bound) = op.layer_clip_bounds {
            let Some(cropped) = output.intersect(&bound).filter(|rect| !rect.is_empty()) else {
                return Ok(Plan::Skip);
            };
            output = cropped;
        }
        if let Some(scissor) = op.scissor {
            let writes = scissor.bounds();
            let Some(cropped) = output.intersect(&writes).filter(|rect| !rect.is_empty()) else {
                return Ok(Plan::Skip);
            };
            output = cropped;
        }
        let shown = output;
        if op.lens.is_some() {
            output = (op.output_bounds.intersect(&viewport)).unwrap_or(output);
        }
        let Some(pixels) = attachment.pixels() else {
            return Ok(Plan::Unbacked);
        };
        let Some(readable) = readable(op, pixels) else {
            return Ok(Plan::Skip);
        };
        // A group captures its backdrop where the first member that gets here stands, whether or
        // not it then writes. A partial frame captures where a full one does because the damage
        // closure keeps every member of a group it meets inside one rect (ADR-0230).
        let draw = Self::draw(&op.chain, output, readable, attachment)?;
        Ok(Plan::Planned(Self { draw, shown }))
    }

    /// What the chain of `op` draws over `output`, which holds what `op` writes; `None` where it
    /// has no plan there, or one that a texture of the device cuts short.
    pub(crate) fn drawn_over(
        op: &BackdropOp,
        output: Rect<f64>,
        attachment: Attachment,
    ) -> Option<Draw> {
        let readable = readable(op, attachment.pixels()?)?;
        let draw = Self::draw(&op.chain, output, readable, attachment).ok()??;
        let frames = draw.steps.iter().flat_map(|step| [step.input, step.output]);
        // A frame cut short is as long as the device allows, and so is one that just fits: neither is
        // shared.
        let is_whole = |frame: FilterFrame| frame.dim.0.max(frame.dim.1) < attachment.max_extent;
        (frames.chain([draw.copy]).all(is_whole)).then_some(draw)
    }

    /// The copy, steps and output of `chain` past its capture point:
    /// `output` already cut to the attachment, the clips and the scissor,
    /// `readable` the pixels of `attachment` a copy may read.
    ///
    /// The chain is walked back from the output through each step's
    /// `required_input` to the rect the copy reads, cut to `readable`: past
    /// the attachment the first step reads by its own edge rule (a blur's
    /// tile mode, a resample's transparent pad), and a later step reads what
    /// the frame before it holds.
    fn draw(
        chain: &[ImageFilterPass],
        output: Rect<f64>,
        readable: Rect<f64>,
        attachment: Attachment,
    ) -> Result<Option<Draw>> {
        let Attachment {
            origin: root,
            max_extent,
            ..
        } = attachment;
        let Some(output) = output.intersect(&readable).filter(|rect| !rect.is_empty()) else {
            return Ok(None);
        };
        // Output that no step can bring content to shows nothing, and the
        // composite leaves it alone: cut it to what the readable attachment
        // reaches through the chain. An empty carry is not the end of the
        // walk, since a later step that fills its demand brings content back.
        let first = demands(chain, output)?;
        let mut shown = readable;
        for (step, demand) in chain.iter().zip(&first[1..]) {
            shown = carried(step, shown, *demand)?;
        }
        let Some(output) = output.intersect(&shown).filter(|rect| !rect.is_empty()) else {
            return Ok(None);
        };
        let demands = demands(chain, output)?;
        let (copy, read, mut support) = if let Some(read) = whole_pixels(demands[0])
            .intersect(&readable)
            .filter(|rect| !rect.is_empty())
        {
            // A resample that reads the copy takes transparent texels past
            // the attachment, `ceil(reach)` and at least one, so every tap
            // of its kernel blends toward transparency rather than repeating
            // the edge.
            let pad = chain
                .iter()
                .find_map(moved_reach)
                .map_or(0.0, |reach| reach.ceil().max(1.0));
            // A step that fills the copy fills all that is asked of it, past
            // the attachment too.
            let copy_rect = if is_filled(chain) {
                before_next_frame(whole_pixels(demands[0]), demands[0], chain, max_extent)
            } else if let Some(rect) = whole_pixels(demands[0])
                .intersect(&read.inflate(pad, pad))
                .filter(|rect| !rect.is_empty())
            {
                rect
            } else {
                return Ok(None);
            };
            // A copy cut to the device's textures reads what it holds.
            let Some(read) = read.intersect(&copy_rect).filter(|rect| !rect.is_empty()) else {
                return Ok(None);
            };
            let copy = frame_of(copy_rect, max_extent, "backdrop copy dimension")?;
            let copied = CopyRead {
                origin: (
                    texel(read.left() - root.x as f64)?,
                    texel(read.top() - root.y as f64)?,
                ),
                dimensions: (texel(read.width())?, texel(read.height())?),
            };
            if copied.dimensions.0 == 0 || copied.dimensions.1 == 0 {
                return Ok(None);
            }
            (copy, Some(copied), read)
        } else {
            // The chain reads nothing of the attachment, and a later step
            // fills the transparency the first one gives: the copy is that
            // transparency over the first step's demand, one texel when the
            // first step resamples, since it reads none of it.
            let demand = whole_pixels(demands[0]);
            let rect = if chain.first().and_then(moved_reach).is_some() {
                Rect::from_xywh(demand.left(), demand.top(), 1.0, 1.0)
            } else {
                before_next_frame(demand, demands[0], chain, max_extent)
            };
            (
                frame_of(rect, max_extent, "backdrop copy dimension")?,
                None,
                Rect::ZERO,
            )
        };
        let mut steps = SmallVec::with_capacity(chain.len());
        let mut frame = copy;
        for (index, step) in chain.iter().enumerate() {
            let demand = demands[index + 1];
            let reached = carried(step, support, demand)?;
            let output_frame = if writes_its_own_frame(step) {
                let rect = shown_frame(chain, index, reached, demand, output, max_extent)?;
                frame_of(rect, max_extent, "backdrop filter dimension")?
            } else {
                frame
            };
            steps.push(ChainStep {
                support,
                input: frame,
                output: output_frame,
                terminal: if index + 1 == chain.len() {
                    BlurTerminal::Reduced
                } else {
                    BlurTerminal::FullRes
                },
            });
            let bounds = output_frame.bounds();
            support = if step.fills_its_output() {
                bounds
            } else {
                reached.intersect(&bounds).unwrap_or(Rect::ZERO)
            };
            frame = output_frame;
        }
        Ok(Some(Draw {
            output,
            read,
            copy,
            steps,
        }))
    }
}

/// What each step must have as input to draw `output`, from the copy's
/// demand at index 0 to `output` at the last.
fn demands(chain: &[ImageFilterPass], output: Rect<f64>) -> Result<SmallVec<[Rect<f64>; 2]>> {
    let mut demands: SmallVec<[Rect<f64>; 2]> = SmallVec::with_capacity(chain.len() + 1);
    demands.push(output);
    for step in chain.iter().rev() {
        let demand = step.required_input(*demands.last().expect("BUG: demands start at output"))?;
        // A chain's growth sums over its steps: a sum that leaves the finite
        // range is a typed refusal, not an infinite copy.
        if !demand.is_finite()
            || ![demand.left(), demand.top(), demand.right(), demand.bottom()]
                .iter()
                .all(|edge| edge.abs() <= MAX_FRAME_EDGE)
        {
            return Err(Error::from(GeometryError::Unrepresentable {
                context: "backdrop filter read",
            }));
        }
        demands.push(demand);
    }
    demands.reverse();
    Ok(demands)
}

/// The largest root coordinate the edge of a filter's frame may take: the last at which `f32` holds
/// every whole pixel.
pub(crate) const MAX_FRAME_EDGE: f64 = 16_777_216.0;

/// Where `step` carries content that lies in `support`, inside its output
/// `demand`.
///
/// A resample shows the part of its demand whose source it can read: the
/// demand's mapped box cut to the support and its filter reach, mapped back.
/// A step that fills its demand (a non-`Decal` blur, a colour step that
/// colours transparency) carries content to all of it.
fn carried(step: &ImageFilterPass, support: Rect<f64>, demand: Rect<f64>) -> Result<Rect<f64>> {
    if step.fills_its_output() {
        return Ok(demand);
    }
    if support.is_empty() {
        return Ok(Rect::ZERO);
    }
    if let ImageFilterPass::Resample { map, filter } = step {
        let reach = filter.reach();
        let Some(source) = mapped_bounds(*map, demand)
            .intersect(&support.inflate(reach, reach))
            .filter(|rect| !rect.is_empty())
        else {
            return Ok(Rect::ZERO);
        };
        return Ok(mapped_bounds(map.inverse(), source)
            .intersect(&demand)
            .unwrap_or(Rect::ZERO));
    }
    Ok(step
        .output_support(support)?
        .intersect(&demand)
        .unwrap_or(Rect::ZERO))
}

/// The rect the step at `index`, a blur or one that moves its content,
/// writes: the whole pixels the composite reads when no step follows, else
/// what the steps up to the next that writes a frame of its own read of what
/// it carries: their reach and the pad of a resample, none for a blur, which
/// extends its input itself. A frame the composite reads holds the output's
/// whole pixels, and one that a step up to the next fills holds all that is
/// asked of it. Where the step carries nothing to a later one, a texel of
/// transparency.
fn shown_frame(
    chain: &[ImageFilterPass],
    index: usize,
    reached: Rect<f64>,
    demand: Rect<f64>,
    output: Rect<f64>,
    max_extent: u32,
) -> Result<Rect<f64>> {
    let shown = whole_pixels(output);
    let later = &chain[index + 1..];
    let next_frame = later.iter().position(writes_its_own_frame);
    let in_place = &later[..next_frame.unwrap_or(later.len())];
    if later.is_empty() {
        return Ok(shown);
    }
    let (mut margin_x, mut margin_y) = (0.0, 0.0);
    for step in in_place {
        let (x, y) = step.support_radius()?;
        margin_x += f64::from(x);
        margin_y += f64::from(y);
    }
    let next = next_frame.map(|at| &later[at]);
    if let Some(reach) = next.and_then(moved_reach) {
        let pad = reach.ceil().max(1.0);
        margin_x += pad;
        margin_y += pad;
    }
    let held = if is_filled(later) {
        Some(whole_pixels(demand))
    } else if reached.is_empty() {
        None
    } else {
        reached
            .inflate(margin_x, margin_y)
            .intersect(&demand)
            .filter(|rect| !rect.is_empty())
            .map(whole_pixels)
    };
    Ok(match (held, next) {
        (Some(held), Some(_)) => before_next_frame(held, demand, later, max_extent),
        (Some(held), None) => held.union(&shown),
        (None, Some(_)) => Rect::from_xywh(demand.left(), demand.top(), 1.0, 1.0),
        (None, None) => shown,
    })
}

/// Whether a step of `later` fills the frame it is handed before the next
/// writes one of its own.
fn is_filled(later: &[ImageFilterPass]) -> bool {
    later
        .iter()
        .take_while(|step| !writes_its_own_frame(step))
        .any(ImageFilterPass::fills_its_output)
}

/// `held`, a frame's rect that `later` reads by `demand`, cut to `limit`
/// pixels a side where a blur writes the next frame: around what that blur
/// draws, which then draws as if the backdrop ended there.
fn before_next_frame(
    held: Rect<f64>,
    demand: Rect<f64>,
    later: &[ImageFilterPass],
    limit: u32,
) -> Rect<f64> {
    let next = later.iter().find(|step| writes_its_own_frame(step));
    if matches!(next, Some(ImageFilterPass::Blur { .. })) {
        middle_of(held, demand.center(), limit)
    } else {
        held
    }
}

/// At most `limit` pixels a side of `rect`, those nearest to `center`.
fn middle_of(rect: Rect<f64>, center: Point<f64>, limit: u32) -> Rect<f64> {
    let limit = f64::from(limit);
    let along = |start: f64, end: f64, center: f64| {
        if end - start <= limit {
            return (start, end);
        }
        let from = (center - limit / 2.0).floor().clamp(start, end - limit);
        (from, from + limit)
    };
    let (left, right) = along(rect.left(), rect.right(), center.x);
    let (top, bottom) = along(rect.top(), rect.bottom(), center.y);
    Rect::from_ltrb(left, top, right, bottom)
}

/// Whether `step` writes a frame cut to what the steps after it show, and not
/// over the one it reads.
fn writes_its_own_frame(step: &ImageFilterPass) -> bool {
    moved_reach(step).is_some() || matches!(step, ImageFilterPass::Blur { .. })
}

/// A resample's filter reach; `None` for a step that keeps its content in
/// place.
fn moved_reach(step: &ImageFilterPass) -> Option<f64> {
    match step {
        ImageFilterPass::Resample { filter, .. } => Some(filter.reach()),
        ImageFilterPass::Projective(pass) => Some(pass.filter.reach()),
        ImageFilterPass::Morph { .. }
        | ImageFilterPass::Blur { .. }
        | ImageFilterPass::Lut(_)
        | ImageFilterPass::ColorMatrix(_)
        | ImageFilterPass::Program(_) => None,
    }
}

/// The whole pixels `rect` touches.
fn whole_pixels(rect: Rect<f64>) -> Rect<f64> {
    Rect::from_ltrb(
        rect.left().floor(),
        rect.top().floor(),
        rect.right().ceil(),
        rect.bottom().ceil(),
    )
}

/// A whole, non-negative texel count or offset.
fn texel(value: f64) -> Result<u32> {
    if value.is_finite() && (0.0..=f64::from(u32::MAX)).contains(&value) {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole value checked to lie in u32's range"
        )]
        Ok(value as u32)
    } else {
        Err(Error::from(GeometryError::Unrepresentable {
            context: "backdrop filter frame",
        }))
    }
}

/// The frame over the whole pixels `rect` holds, refused past the device's
/// texture limit as `resource`.
fn frame_of(rect: Rect<f64>, max_extent: u32, resource: &'static str) -> Result<FilterFrame> {
    let rect = whole_pixels(rect);
    if ![rect.left(), rect.top(), rect.right(), rect.bottom()]
        .iter()
        .all(|edge| edge.is_finite() && edge.abs() <= MAX_FRAME_EDGE)
    {
        return Err(Error::from(GeometryError::Unrepresentable {
            context: "backdrop filter frame",
        }));
    }
    let dim = (texel(rect.width())?, texel(rect.height())?);
    let longest = dim.0.max(dim.1);
    if longest > max_extent {
        return Err(Error::PreparedResourceLimit {
            resource,
            requested: longest as usize,
            limit: max_extent as usize,
        });
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a whole edge checked to lie within 2^24"
    )]
    let origin = AttachmentOrigin::new(rect.left() as i64, rect.top() as i64);
    Ok(FilterFrame { origin, dim })
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Rect;

    use flui_painting::paint::{ColorMatrix, TileMode};

    use super::{Attachment, BlurTerminal, Draw, Geometry, Plan, Result};
    use crate::{
        pixel_space::AttachmentOrigin,
        record::{
            clip_chain::ClipChain,
            command_ir::{BackdropOp, GroupClip, ImageFilterPass},
        },
    };

    fn blur(sigma: f32, tile_mode: TileMode) -> ImageFilterPass {
        ImageFilterPass::Blur {
            sigma_x: sigma,
            sigma_y: sigma,
            correlation: 0.0,
            tile_mode,
        }
    }

    /// A chain of `chain` over a whole attachment of `size`, and that
    /// attachment on a device whose textures hold `max_extent` pixels a side.
    fn read(
        chain: &[ImageFilterPass],
        size: (u32, u32),
        max_extent: u32,
    ) -> (BackdropOp, Attachment) {
        let op = BackdropOp {
            clip: GroupClip {
                chain: ClipChain::default(),
            },
            scissor: None,
            output_bounds: Rect::from_xywh(0.0, 0.0, f64::from(size.0), f64::from(size.1)),
            layer_clip_bounds: None,
            chain: chain.iter().cloned().collect(),
            coloring: None,
            blend: flui_painting::paint::BlendMode::SrcOver,
            lens: None,
            group: None,
            is_group_given: false,
            region_pass: 0,
            ends_a_rect: false,
            read: None,
            stage: None,
        };
        let attachment = Attachment {
            origin: AttachmentOrigin::ROOT,
            size,
            backing: Some(size),
            max_extent,
        };
        (op, attachment)
    }

    /// The plan of [`read`].
    fn plan(chain: &[ImageFilterPass], size: (u32, u32), max_extent: u32) -> Result<Plan> {
        let (op, attachment) = read(chain, size, max_extent);
        Geometry::plan(&op, attachment)
    }

    /// Two panes at the ends of a wide surface share no frame that a texture
    /// of the device cuts short: the second blur would read transparency
    /// where the first one's frame ends. A device that holds it whole plans it.
    #[test]
    fn a_shared_frame_the_device_cuts_short_is_no_plan() {
        let chain = [blur(1.0, TileMode::Clamp), blur(100.0, TileMode::Decal)];
        let across = Rect::from_xywh(0.0, 400.0, 3840.0, 100.0);
        let drawn_over = |max_extent| {
            let (op, attachment) = read(&chain, (3840, 1000), max_extent);
            Geometry::drawn_over(&op, across, attachment)
        };
        assert!(drawn_over(4096).is_none());
        assert!(drawn_over(8192).is_some());
    }

    /// The draw [`plan`] gives a chain that draws.
    fn drawn(chain: &[ImageFilterPass], size: (u32, u32), max_extent: u32) -> Draw {
        let Ok(Plan::Planned(geometry)) = plan(chain, size, max_extent) else {
            panic!("{chain:?} over {size:?} plans no draw");
        };
        geometry.draw.expect("the chain writes the attachment")
    }

    /// Only the last step of a chain ends a blur at reduced resolution: an
    /// earlier step's output is read again by the next step at full
    /// resolution, so reducing it would drop detail the composite never
    /// restores.
    #[test]
    fn only_the_last_step_of_a_chain_ends_reduced() {
        for length in 1..=3 {
            let chain = vec![blur(30.0, TileMode::Decal); length];
            let draw = drawn(&chain, (64, 64), 8192);
            let terminals: Vec<BlurTerminal> =
                draw.steps.iter().map(|step| step.terminal).collect();
            let mut expected = vec![BlurTerminal::FullRes; length - 1];
            expected.push(BlurTerminal::Reduced);
            assert_eq!(terminals, expected, "a chain of {length} blurs");
        }
    }

    /// A blur before a wider one draws what it carries and no more of the
    /// second's reach, within the device's textures: one that fills all of
    /// that reach is cut around what the chain shows.
    #[test]
    fn a_blur_before_a_wide_one_stays_within_the_devices_textures() {
        const LIMIT: u32 = 4096;
        let size = (3120, 200);
        for wide in [40.0, 150.0, 540.0] {
            for tile_mode in [
                TileMode::Decal,
                TileMode::Clamp,
                TileMode::Repeat,
                TileMode::Mirror,
            ] {
                let chain = [blur(10.0, tile_mode), blur(wide, TileMode::Decal)];
                let draw = drawn(&chain, size, LIMIT);
                let first = draw.steps[0].output;
                let reach = draw.steps[0].support;
                let (before, after) = (
                    -first.origin.x,
                    first.origin.x + i64::from(first.dim.0) - i64::from(size.0),
                );
                assert!(
                    first.dim.0 <= LIMIT
                        && before >= 0
                        && after >= 0
                        && before.abs_diff(after) <= 1,
                    "{tile_mode:?} then sigma {wide}: {before} and {after} px around the output"
                );
                if tile_mode == TileMode::Decal {
                    let carried = flui_painting::paint::BlurAxis::of(10.0).reach();
                    assert_eq!(
                        first.bounds(),
                        reach.expand(carried),
                        "what a blur of sigma 10 carries of {reach:?}, before one of {wide}"
                    );
                }
            }
        }
    }

    /// What a step fills before a blur is cut to the device's textures around
    /// what the blur draws, whichever frame it fills. What a transform reads
    /// is no edge of a blur's, and is refused.
    #[test]
    fn a_filled_frame_is_cut_before_a_blur_and_refused_before_a_transform() {
        const LIMIT: u32 = 4096;
        let size = (1000, 200);
        let flood = || {
            ImageFilterPass::ColorMatrix(ColorMatrix::new(std::array::from_fn(|at| {
                f32::from(at == 19)
            })))
        };
        let map = |scale: f64, along: f64| ImageFilterPass::Resample {
            map: glam::DAffine2::from_scale_angle_translation(
                glam::DVec2::splat(scale),
                0.0,
                glam::DVec2::new(along, 0.0),
            ),
            filter: crate::record::resample::ResampleFilter::Linear,
        };
        let wide = || blur(800.0, TileMode::Decal);
        let margins = |frame: crate::record::command_ir::FilterFrame| {
            let after = frame.origin.x + i64::from(frame.dim.0) - i64::from(size.0);
            (-frame.origin.x, after)
        };
        for chain in [
            vec![flood(), wide()],
            vec![map(1.0, 5000.0), flood(), wide()],
            vec![blur(2.0, TileMode::Decal), flood(), wide()],
        ] {
            let draw = drawn(&chain, size, LIMIT);
            let filled = draw.steps.last().expect("a chain has steps").input;
            assert_eq!(
                margins(filled),
                (1548, 1548),
                "{chain:?}: what the blur reads around its output"
            );
        }
        let chain = [blur(2.0, TileMode::Clamp), map(10.0, 0.0)];
        assert!(
            plan(&chain, size, LIMIT).is_err(),
            "a tenth of ten thousand pixels cannot be drawn from {LIMIT}"
        );
    }
}
