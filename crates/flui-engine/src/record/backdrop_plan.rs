//! Where a backdrop read copies and what each step of its filter chain reads
//! and writes, decided against the attachment's live backing (ADR-0468 §2).
//!
//! The frame lowering and replay both call [`Geometry::plan`], so the
//! textures the one declares are the ones the other encodes into (ADR-0429).
//! Recording does not know the backing, which can lag the viewport while a
//! surface resizes, so no read rect is planned before them.

use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

use crate::{
    error::{Error, GeometryError, Result},
    pixel_space::AttachmentOrigin,
    record::{
        command_ir::{BackdropOp, FilterFrame, ImageFilterPass},
        resample::mapped_bounds,
        stage_geometry::BlurTerminal,
    },
};

/// What a backdrop read does on its attachment.
pub(crate) enum Plan {
    /// The read writes nothing and captures no group snapshot.
    Skip,
    /// The read would write pixels, but its attachment cannot back a copy.
    Unbacked,
    /// The read captures its group's snapshot, and writes when `draw` is set.
    Planned(Geometry),
}

/// Where a backdrop read captures and writes, in texels of its attachment.
#[derive(Clone, Debug)]
pub(crate) struct Geometry {
    /// The texels `0..extent` of the attachment a group snapshot holds.
    pub(crate) snapshot_extent: (u32, u32),
    /// What the read writes; `None` when it only captures its group's
    /// snapshot.
    pub(crate) draw: Option<Draw>,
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
    pub(crate) steps: SmallVec<[Step; 1]>,
}

/// What one step of a backdrop's chain reads and writes, in root pixels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Step {
    /// Where the step's input holds content: a kernel's tile mode addresses
    /// its edge, and a resample reads transparency past it.
    pub(crate) support: Rect<f64>,
    /// The frame the step reads.
    pub(crate) input: FilterFrame,
    /// The frame the step writes: `input` unless it moves its content.
    pub(crate) output: FilterFrame,
    /// The resolution a blur's last pass writes: reduced only for the last
    /// step, whose texture the composite samples bilinearly.
    pub(crate) terminal: BlurTerminal,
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

impl Draw {
    /// The frame the composite reads: the last step's, or the copy's for an
    /// empty chain.
    pub(crate) fn last_frame(&self) -> FilterFrame {
        self.steps.last().map_or(self.copy, |step| step.output)
    }
}

impl Geometry {
    /// Plans `op` on an attachment of `viewport_size` at `origin`, whose
    /// texture is `backing` texels (`None` when it cannot back a copy), on a
    /// device whose textures are at most `max_extent` texels on a side.
    pub(crate) fn plan(
        op: &BackdropOp,
        origin: AttachmentOrigin,
        viewport_size: (u32, u32),
        backing: Option<(u32, u32)>,
        max_extent: u32,
    ) -> Result<Plan> {
        let (root_x, root_y) = (origin.x as f64, origin.y as f64);
        let viewport = Rect::from_xywh(
            root_x,
            root_y,
            f64::from(viewport_size.0),
            f64::from(viewport_size.1),
        );
        let Some(mut output) = op
            .output_bounds
            .intersect(&viewport)
            .filter(|rect| !rect.is_empty())
        else {
            return Ok(Plan::Skip);
        };
        if let Some(bound) = op.clip.chain.root_bounds()? {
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
        let Some(attachment_size) = backing else {
            return Ok(Plan::Unbacked);
        };
        // During resize the acquired image can still have the preceding extent.
        // Copy and output use attachment texels; never stretch their correspondence
        // through the painter's newer viewport uniform.
        let snapshot_extent = (
            viewport_size.0.min(attachment_size.0),
            viewport_size.1.min(attachment_size.1),
        );
        let attachment = Rect::from_xywh(
            root_x,
            root_y,
            f64::from(snapshot_extent.0),
            f64::from(snapshot_extent.1),
        );
        // A layer's children draw into it unclipped, and the scene's cull
        // skips a node its composite clip hides: past that clip the filter
        // reads transparency, as past the attachment.
        let Some(readable) = (match op.layer_clip_bounds {
            Some(bound) => attachment.intersect(&bound),
            None => Some(attachment),
        })
        .filter(|rect| !rect.is_empty()) else {
            return Ok(Plan::Skip);
        };
        // A grouped filter reads the backdrop its group captured on this
        // surface; the first member that gets here captures the whole
        // readable attachment, whether or not it then writes. A partial frame
        // captures where a full one does because the damage closure keeps
        // every member of a group it meets inside one rect (ADR-0230).
        let draw = Self::draw(&op.chain, output, readable, origin, max_extent)?;
        Ok(Plan::Planned(Self {
            snapshot_extent,
            draw,
        }))
    }

    /// The copy, steps and output of `chain` past its capture point:
    /// `output` already cut to the attachment, the clips and the scissor,
    /// `readable` the attachment pixels a copy may read, `root` the
    /// attachment origin.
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
        root: AttachmentOrigin,
        max_extent: u32,
    ) -> Result<Option<Draw>> {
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
            let Some(copy_rect) = whole_pixels(demands[0])
                .intersect(&read.inflate(pad, pad))
                .filter(|rect| !rect.is_empty())
            else {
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
                demand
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
            let output_frame = if moved_reach(step).is_some() {
                let Some(rect) = moved_frame(chain, index, reached, demand, output)? else {
                    return Ok(None);
                };
                frame_of(rect, max_extent, "backdrop filter dimension")?
            } else {
                frame
            };
            steps.push(Step {
                support,
                input: frame,
                output: output_frame,
                terminal: if index + 1 == chain.len() {
                    BlurTerminal::Reduced
                } else {
                    BlurTerminal::FullRes
                },
            });
            let bounds = frame_rect(output_frame);
            support = if fills_its_demand(step) {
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

/// The largest root coordinate a backdrop frame's edge may take.
const MAX_FRAME_EDGE: f64 = 16_777_216.0;

/// Where `step` carries content that lies in `support`, inside its output
/// `demand`.
///
/// A resample shows the part of its demand whose source it can read: the
/// demand's mapped box cut to the support and its filter reach, mapped back.
/// A step that fills its demand (a non-`Decal` blur, a colour step that
/// colours transparency) carries content to all of it.
fn carried(step: &ImageFilterPass, support: Rect<f64>, demand: Rect<f64>) -> Result<Rect<f64>> {
    if fills_its_demand(step) {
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

/// The rect the step at `index`, which moves its content, writes: the whole
/// pixels the composite reads when no step follows, else what the steps
/// after it read of what it carries, with their reach and the pad of the
/// next resample, and the output's whole pixels when the composite reads the
/// frame after them.
fn moved_frame(
    chain: &[ImageFilterPass],
    index: usize,
    reached: Rect<f64>,
    demand: Rect<f64>,
    output: Rect<f64>,
) -> Result<Option<Rect<f64>>> {
    let shown = whole_pixels(output);
    let later = &chain[index + 1..];
    let next_move = later.iter().position(|step| moved_reach(step).is_some());
    let stationary = &later[..next_move.unwrap_or(later.len())];
    if stationary.is_empty() && next_move.is_none() {
        return Ok(Some(shown));
    }
    let (mut margin_x, mut margin_y) = (0.0, 0.0);
    for step in stationary {
        let (x, y) = step.support_radius()?;
        margin_x += f64::from(x);
        margin_y += f64::from(y);
    }
    if let Some(reach) = next_move.and_then(|at| moved_reach(&later[at])) {
        let pad = reach.ceil().max(1.0);
        margin_x += pad;
        margin_y += pad;
    }
    let held = if reached.is_empty() {
        None
    } else {
        reached
            .inflate(margin_x, margin_y)
            .intersect(&demand)
            .filter(|rect| !rect.is_empty())
            .map(whole_pixels)
    };
    Ok(match (held, next_move) {
        (held, Some(_)) => held,
        (Some(held), None) => Some(held.union(&shown)),
        (None, None) => Some(shown),
    })
}

/// A resample's filter reach; `None` for a step that keeps its content in
/// place.
fn moved_reach(step: &ImageFilterPass) -> Option<f64> {
    match step {
        ImageFilterPass::Resample { filter, .. } => Some(filter.reach()),
        ImageFilterPass::Projective(pass) => Some(pass.filter.reach()),
        ImageFilterPass::Identity
        | ImageFilterPass::Morph { .. }
        | ImageFilterPass::Blur { .. }
        | ImageFilterPass::Lut(_)
        | ImageFilterPass::ColorMatrix(_)
        | ImageFilterPass::Program(_) => None,
    }
}

/// Whether `step` writes content over its whole demand, wherever its input
/// holds any.
fn fills_its_demand(step: &ImageFilterPass) -> bool {
    match step {
        ImageFilterPass::ColorMatrix(matrix) => matrix[19] > 0.0,
        ImageFilterPass::Lut(lut) => lut.modifies_transparent_black(),
        ImageFilterPass::Blur { tile_mode, .. } => {
            *tile_mode != flui_painting::paint::TileMode::Decal
        }
        ImageFilterPass::Identity
        | ImageFilterPass::Morph { .. }
        | ImageFilterPass::Resample { .. }
        | ImageFilterPass::Projective(_)
        | ImageFilterPass::Program(_) => false,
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

/// The root-pixel rect `frame` covers.
fn frame_rect(frame: FilterFrame) -> Rect<f64> {
    Rect::from_xywh(
        frame.origin.x as f64,
        frame.origin.y as f64,
        f64::from(frame.dim.0),
        f64::from(frame.dim.1),
    )
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Rect;

    use super::{BlurTerminal, Geometry, Plan};
    use crate::{
        pixel_space::AttachmentOrigin,
        record::{
            clip_chain::ClipChain,
            command_ir::{BackdropOp, GroupClip, ImageFilterPass},
        },
    };

    /// Only the last step of a chain ends a blur at reduced resolution: an
    /// earlier step's output is read again by the next step at full
    /// resolution, so reducing it would drop detail the composite never
    /// restores.
    #[test]
    fn only_the_last_step_of_a_chain_ends_reduced() {
        let blur = ImageFilterPass::Blur {
            sigma_x: 30.0,
            sigma_y: 30.0,
            tile_mode: flui_painting::paint::TileMode::Decal,
        };
        for length in 1..=3 {
            let op = BackdropOp {
                attachment_to_root: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                clip: GroupClip {
                    chain: ClipChain::default(),
                },
                scissor: None,
                output_bounds: Rect::from_xywh(0.0, 0.0, 64.0, 64.0),
                layer_clip_bounds: None,
                chain: std::iter::repeat_n(blur.clone(), length).collect(),
                blend: flui_painting::paint::BlendMode::SrcOver,
                group: None,
                region_pass: 0,
                stage: None,
            };
            let Plan::Planned(geometry) = Geometry::plan(
                &op,
                AttachmentOrigin::new(0, 0),
                (64, 64),
                Some((64, 64)),
                8192,
            )
            .expect("a chain of blurs plans") else {
                panic!("a chain of {length} blurs over the attachment plans a draw");
            };
            let draw = geometry.draw.expect("the chain writes the attachment");
            let terminals: Vec<BlurTerminal> =
                draw.steps.iter().map(|step| step.terminal).collect();
            let mut expected = vec![BlurTerminal::FullRes; length - 1];
            expected.push(BlurTerminal::Reduced);
            assert_eq!(terminals, expected, "a chain of {length} blurs");
        }
    }
}
