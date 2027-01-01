//! The part of its layer an image filter reads, and the frame each of its passes writes.
//!
//! Recording knows what shows of a filter ([`FilterDemand`]) and what its layer drew
//! ([`LayerReads`]). [`FilterPlan::of`] walks the chain back for what each pass is asked for,
//! forward for where its input holds anything, and gives one frame to every run of passes that no map
//! ends, nor a blur whose input has a frame of its own.

use flui_foundation::geometry::Rect;
use flui_painting::paint::TileMode;
use smallvec::SmallVec;

use super::{bounds::ContentBounds, filter_demand::FilterDemand};
use crate::{
    error::GeometryError,
    pixel_space::AttachmentOrigin,
    record::command_ir::{FilterFrame, ImageFilterPass, RecordError},
};

/// Why a filter draws nothing.
#[derive(Debug)]
pub(super) enum NoFilterReason {
    /// No pixel of it shows.
    Unseen,
    /// The frame cannot record it.
    Refused(RecordError),
}

impl From<RecordError> for NoFilterReason {
    fn from(error: RecordError) -> Self {
        Self::Refused(error)
    }
}

impl From<GeometryError> for NoFilterReason {
    fn from(error: GeometryError) -> Self {
        Self::Refused(RecordError::Geometry(error))
    }
}

/// What a filter's layer holds, in root pixels.
#[derive(Debug, Clone, Copy)]
pub(super) struct LayerReads {
    /// What it drew: the geometry of it where a pass tiles its input, its ink otherwise.
    pub(super) content: ContentBounds,
    /// What the backdrop filters in it read of its attachment.
    pub(super) backdrops: ContentBounds,
}

/// What the target and the device leave a filter's frames.
#[derive(Debug, Clone, Copy)]
pub(super) struct FrameLimits {
    /// The target, in root pixels.
    pub(super) viewport: Rect<f64>,
    /// The texels a side of a texture has.
    pub(super) texture: u32,
}

/// Where a filter reads and writes, in root pixels.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct FilterPlan {
    /// What the chain asks of its layer for what shows of it.
    pub(super) required: Rect<f64>,
    /// Where the layer holds content, whatever is asked for; `None` where that has no bound.
    pub(super) source: Option<Rect<f64>>,
    /// The part of the source the first pass is drawn from.
    pub(super) input_support: Rect<f64>,
    /// Where the last pass leaves anything that shows.
    pub(super) output_support: Rect<f64>,
    /// The frame the layer is drawn into.
    pub(super) input: FilterFrame,
    /// The frame each pass writes.
    pub(super) pass_frames: SmallVec<[FilterFrame; 4]>,
}

impl FilterPlan {
    /// The plan of `passes` over a layer holding `layer`, of which `demand` shows.
    pub(super) fn of(
        passes: &[ImageFilterPass],
        demand: FilterDemand,
        layer: LayerReads,
        limits: FrameLimits,
    ) -> Result<Self, NoFilterReason> {
        let chain = Chain::asked_for(passes, demand, layer.content, limits)?;
        let source = chain.source;
        let required = chain.reach.expand_to_int();
        let is_tiled = passes.iter().any(ImageFilterPass::tiles_its_input);
        // What the chain reads of its layer where that has no bound, or where a pass colours
        // transparency.
        let unbounded = if is_tiled {
            required.union(&limits.viewport).expand_to_int()
        } else {
            required
        };
        let input_support = match source {
            // No pass before the first that smears has coloured transparency.
            Some(bounds) if chain.smears.contains(&true) => bounds,
            Some(bounds) if !chain.creates_alpha && is_tiled => bounds,
            Some(bounds) if !chain.creates_alpha => {
                bounds.intersect(&required).unwrap_or(Rect::ZERO)
            }
            _ => unbounded,
        };
        // The frame of the input is as large as what a backdrop filter in it reads, and nothing of
        // the content is there.
        let read_inside = match layer.backdrops {
            ContentBounds::Empty => Rect::ZERO,
            ContentBounds::Bounded(read) => read
                .expand_to_int()
                .intersect(&required)
                .unwrap_or(Rect::ZERO),
            ContentBounds::Unbounded => unbounded,
        };
        let stages = chain.stages(input_support)?;
        let frames = chain.frames(&stages, read_inside)?;

        // A frame cut to a texture holds less than its supports. A tiled blur addresses its
        // frame's edges, whatever its input's support.
        let within = |support: Rect<f64>, frame: FilterFrame| {
            support.intersect(&frame.bounds()).unwrap_or(Rect::ZERO)
        };
        let (input, last) = (frames[0], frames[passes.len()]);
        let output_support = within(stages[passes.len()].support, last);
        if output_support.is_empty() {
            return Err(NoFilterReason::Unseen);
        }
        Ok(Self {
            required,
            source,
            input_support: if is_tiled {
                input_support
            } else {
                within(input_support, input)
            },
            output_support,
            input,
            pass_frames: SmallVec::from_slice(&frames[1..]),
        })
    }
}

/// Where the input of a pass holds anything.
#[derive(Debug, Clone, Copy)]
struct Stage {
    /// Inside what the pass is asked for.
    support: Rect<f64>,
    /// All of it, which a periodic blur tiles whatever the passes before it are asked for.
    period: Rect<f64>,
}

/// The input of each pass, and the output of the last.
type Stages = SmallVec<[Stage; 5]>;

/// A chain of passes and what is asked of each.
struct Chain<'a> {
    passes: &'a [ImageFilterPass],
    /// What is asked of the input of each pass, and of the output of the last.
    demands: SmallVec<[FilterDemand; 5]>,
    /// What the kernels and the transforms alone ask of the layer, wherever it holds anything.
    reach: Rect<f64>,
    /// Where the layer holds content, whatever is asked for; `None` where that has no bound.
    source: Option<Rect<f64>>,
    /// The passes that carry the edges of their input on, where the input has a bound: such a blur
    /// reads the part of it nearest to what it writes, so its input has a frame of its own, as the
    /// one of a map. One frame over both is past any texture where they are far apart.
    smears: SmallVec<[bool; 4]>,
    /// Whether a pass draws where its input is transparent.
    creates_alpha: bool,
    limits: FrameLimits,
}

impl<'a> Chain<'a> {
    /// `passes` over a layer that holds `content`, asked for `demand` of what the last of them
    /// draws.
    fn asked_for(
        passes: &'a [ImageFilterPass],
        demand: FilterDemand,
        content: ContentBounds,
        limits: FrameLimits,
    ) -> Result<Self, NoFilterReason> {
        let creates_alpha = passes
            .iter()
            .any(ImageFilterPass::modifies_transparent_black);
        let source = source(passes, content, creates_alpha)?;

        // Forward, where the input of each pass holds anything, whatever is asked for.
        let mut held = source;
        let mut inputs: SmallVec<[Option<Rect<f64>>; 4]> = SmallVec::with_capacity(passes.len());
        for pass in passes {
            inputs.push(held);
            held = match held {
                Some(input) if !pass.fills_its_output() && !input.is_empty() => {
                    Some(pass.output_support(input)?)
                }
                Some(input) if !pass.fills_its_output() => Some(input),
                _ => None,
            };
        }

        // Back, what is asked of each.
        let mut demands = SmallVec::with_capacity(passes.len() + 1);
        let mut smears = SmallVec::with_capacity(passes.len());
        demands.push(demand);
        let (mut demand, mut reach) = (demand, demand);
        for (pass, input) in passes.iter().zip(&inputs).rev() {
            demand = demand.before(pass)?;
            reach = reach.before(pass)?;
            let edges = input.filter(|input| carries_its_edges_on(pass) && !input.is_empty());
            if let Some(input) = edges {
                demand.shown = nearest_part(input, demand.shown, pass.support_radius()?.into());
            }
            smears.push(edges.is_some());
            demands.push(demand);
        }
        demands.reverse();
        smears.reverse();
        Ok(Self {
            passes,
            demands,
            reach: reach.shown,
            source,
            smears,
            creates_alpha,
            limits,
        })
    }

    /// Whether a blur among `index` and the passes after it tiles all that they are asked for: one
    /// that repeats its input, or carries the edges of one without a bound on. What follows a blur
    /// that [`smears`](Self::smears) reads what that one writes, and no more.
    fn is_tiled_from(&self, index: usize) -> bool {
        (self.passes[index..].iter())
            .zip(&self.smears[index..])
            .take_while(|&(_, &smears)| !smears)
            .any(|(pass, _)| pass.tiles_its_input())
    }

    /// Where each pass finds and leaves anything, from `input` on.
    fn stages(&self, input: Rect<f64>) -> Result<Stages, NoFilterReason> {
        let mut stage = Stage {
            support: input,
            period: input,
        };
        let mut stages = Stages::with_capacity(self.demands.len());
        for (index, (pass, demand)) in self.passes.iter().zip(&self.demands[1..]).enumerate() {
            if stage.support.is_empty() && !self.creates_alpha {
                return Err(NoFilterReason::Unseen);
            }
            stages.push(stage);
            let output = |input: Rect<f64>| {
                if pass.fills_its_output() {
                    Ok(demand.shown)
                } else if input.is_empty() {
                    Ok(Rect::ZERO)
                } else {
                    pass.output_support(input)
                }
            };
            let support = output(stage.support)?;
            // What a later blur tiles is held whole.
            let tiled_later = self.is_tiled_from(index + 1);
            stage = Stage {
                support: if tiled_later {
                    support
                } else {
                    support.intersect(&demand.shown).unwrap_or(Rect::ZERO)
                },
                period: output(stage.period)?,
            };
        }
        if stage.support.is_empty() {
            return Err(NoFilterReason::Unseen);
        }
        stages.push(stage);
        Ok(stages)
    }

    /// The frame each stage is drawn into: one for every run of stages with no map between them, and none
    /// that carries the edges of its input on. A blur alone in its chain that reads transparency past its input
    /// has that in a frame of its own, with no texel around it. In a longer chain the input is of the size of
    /// what the later passes write, so they may write into its texture.
    fn frames(
        &self,
        stages: &Stages,
        read_inside: Rect<f64>,
    ) -> Result<SmallVec<[FilterFrame; 5]>, NoFilterReason> {
        let mut frames = SmallVec::with_capacity(stages.len());
        let only_blur = matches!(
            self.passes,
            [ImageFilterPass::Blur {
                tile_mode: TileMode::Decal,
                ..
            }]
        );
        let ends = (self.passes.iter().zip(&self.smears).enumerate()).filter_map(
            |(index, (pass, &smears))| {
                (pass.moves_its_input() || smears || only_blur).then_some(index)
            },
        );
        for last in ends.chain([self.passes.len()]) {
            let frame = self.shared(frames.len(), last, stages, read_inside)?;
            frames.resize(last + 1, frame);
        }
        Ok(frames)
    }

    /// The frame the stages `first..=last` share.
    fn shared(
        &self,
        first: usize,
        last: usize,
        stages: &Stages,
        read_inside: Rect<f64>,
    ) -> Result<FilterFrame, NoFilterReason> {
        let demand = self.demands[first];
        let run = &stages[first..=last];
        let periodic = || {
            (first..last).filter_map(|index| {
                periodic_blur_mode(&self.passes[index])
                    .map(|mode| (mode, self.demands[index].shown, stages[index].period))
            })
        };
        let held = || {
            let supports = run.iter().map(|stage| stage.support);
            supports.chain(periodic().map(|(_, _, period)| period))
        };

        // A periodic or clamped blur reads its source domain even when enclosing clips restrict the
        // visible output to a disjoint region. The source domain stays inside the frame while the
        // combined span stays within twice `max(demand, viewport)` and the device's texture.
        let mut ceiling = periodic().fold(
            demand.shown.expand_to_int(),
            |ceiling, (mode, demand, period)| hold_period(ceiling, demand, period, mode),
        );
        if self.is_tiled_from(first) {
            let texture = (f64::from(self.limits.texture) - 16.0).max(256.0);
            let longest = |demand: f64, viewport: f64| (2.0 * demand.max(viewport)).min(texture);
            let viewport = self.limits.viewport;
            let width = longest(demand.shown.width(), viewport.width());
            let height = longest(demand.shown.height(), viewport.height());
            ceiling = held().fold(ceiling, |ceiling, part| {
                widen_within_cap(ceiling, part, width, height)
            });
        }

        let inside = (first == 0).then_some(read_inside);
        let smeared = self.smears.get(last).is_some_and(|&smears| smears);
        if smeared && let Some(inside) = inside.filter(|inside| !inside.is_empty()) {
            // What a backdrop filter in the layer reads lies off the edge the blur reads.
            ceiling = ceiling.union(&inside);
        }
        let mut read = held()
            .chain(inside)
            .filter(|part| !part.is_empty())
            .reduce(|held, part| held.union(&part))
            .and_then(|held| held.intersect(&ceiling))
            .unwrap_or(Rect::ZERO);
        if read.is_empty() && self.creates_alpha {
            read = ceiling;
        }
        // Every demand of the run has one core, since a map ends a run: around it the frame is cut
        // where a texture could not hold it.
        let read = demand.held_to_a_texture(read, self.limits.texture);
        if read.is_empty() {
            return Err(NoFilterReason::Unseen);
        }
        match frame_over(read, self.limits.texture) {
            // An edge the transforms do not ask for lies past every pixel a frame can be placed at:
            // where it is, is not known.
            Err(RecordError::Geometry(GeometryError::Unrepresentable { .. }))
                if smeared && !demand.asks_for(read) =>
            {
                Err(NoFilterReason::Unseen)
            }
            frame => Ok(frame?),
        }
    }
}

/// The pixels `passes` take the `content` of their layer to cover, or `None` where it has no bound.
fn source(
    passes: &[ImageFilterPass],
    content: ContentBounds,
    creates_alpha: bool,
) -> Result<Option<Rect<f64>>, NoFilterReason> {
    Ok(match content {
        ContentBounds::Empty if !creates_alpha => return Err(NoFilterReason::Unseen),
        ContentBounds::Empty | ContentBounds::Unbounded => None,
        ContentBounds::Bounded(bounds) => {
            Some(if passes.iter().any(ImageFilterPass::tiles_its_input) {
                bounds
            } else if passes.iter().any(ImageFilterPass::moves_its_input) {
                // Transparent texels around the content, for an edge read between them to fade over.
                bounds.expand(2.0).expand_to_int()
            } else {
                bounds.expand_to_int()
            })
        }
    })
}

/// Whether `pass` is a blur that carries the edges of its input on.
fn carries_its_edges_on(pass: &ImageFilterPass) -> bool {
    matches!(
        pass,
        ImageFilterPass::Blur {
            tile_mode: TileMode::Clamp,
            ..
        }
    )
}

/// The tile mode of `pass` when it is a blur that tiles its input (`Repeat`
/// or `Mirror`).
fn periodic_blur_mode(pass: &ImageFilterPass) -> Option<TileMode> {
    match pass {
        ImageFilterPass::Blur {
            tile_mode: mode @ (TileMode::Repeat | TileMode::Mirror),
            ..
        } => Some(*mode),
        _ => None,
    }
}

/// The span of `period` along one axis that a periodic blur's taps read
/// once they leave it, given the span `demand` they cover, or `None` when no
/// tap leaves it.
///
/// A `Repeat` tap past one end reads the other end; a `Mirror` tap reads
/// its reflection, beside the end it crossed.
fn wrapped_span(mode: TileMode, demand: (f64, f64), period: (f64, f64)) -> Option<(f64, f64)> {
    let (d0, d1) = demand;
    let (p0, p1) = period;
    let before = (d0 < p0).then_some(p0 - d0);
    let after = (d1 > p1).then_some(d1 - p1);
    let spans = match mode {
        TileMode::Mirror => [
            before.map(|over| (p0, p1.min(p0 + over))),
            after.map(|over| (p0.max(p1 - over), p1)),
        ],
        _ => [
            before.map(|over| (p0.max(p1 - over), p1)),
            after.map(|over| (p0, p1.min(p0 + over))),
        ],
    };
    spans
        .into_iter()
        .flatten()
        .reduce(|(a0, a1), (b0, b1)| (a0.min(b0), a1.max(b1)))
}

/// `ceiling` widened, along each axis, to hold the part of `period` that a
/// periodic blur of `mode` reads past it over `demand`.
///
/// An axis is widened only while the frame stays within twice the demand's
/// extent along it: a `Repeat` period longer than that would put the whole
/// period, which may be any length, in the frame. Along such an axis the
/// blur wraps at the frame's edge.
fn hold_period(
    ceiling: Rect<f64>,
    demand: Rect<f64>,
    period: Rect<f64>,
    mode: TileMode,
) -> Rect<f64> {
    if period.is_empty() {
        return ceiling;
    }
    let widen = |ceiling: (f64, f64), demand: (f64, f64), period: (f64, f64)| {
        let Some((lo, hi)) = wrapped_span(mode, demand, period) else {
            return ceiling;
        };
        let widened = (ceiling.0.min(lo), ceiling.1.max(hi));
        if widened.1 - widened.0 <= 2.0 * (demand.1 - demand.0) {
            widened
        } else {
            ceiling
        }
    };
    let (left, right) = widen(
        (ceiling.left(), ceiling.right()),
        (demand.left(), demand.right()),
        (period.left(), period.right()),
    );
    let (top, bottom) = widen(
        (ceiling.top(), ceiling.bottom()),
        (demand.top(), demand.bottom()),
        (period.top(), period.bottom()),
    );
    Rect::from_ltrb(left, top, right, bottom).expand_to_int()
}

/// Widens `ceiling` along each axis to include `target` while the resulting
/// span stays within `(max_w, max_h)`.
fn widen_within_cap(ceiling: Rect<f64>, target: Rect<f64>, max_w: f64, max_h: f64) -> Rect<f64> {
    if target.is_empty() {
        return ceiling;
    }
    if ceiling.is_empty() {
        return target.expand_to_int();
    }
    let union_l = ceiling.left().min(target.left());
    let union_r = ceiling.right().max(target.right());
    let (left, right) = if union_r - union_l <= max_w {
        (union_l, union_r)
    } else {
        (ceiling.left(), ceiling.right())
    };
    let union_t = ceiling.top().min(target.top());
    let union_b = ceiling.bottom().max(target.bottom());
    let (top, bottom) = if union_b - union_t <= max_h {
        (union_t, union_b)
    } else {
        (ceiling.top(), ceiling.bottom())
    };
    Rect::from_ltrb(left, top, right, bottom).expand_to_int()
}

/// The part of `content` a blur that carries its edges on reads for what shows in `demand`, which
/// holds the reach of the kernel already: what lies in it, and no less than a reach along an axis
/// from the edge nearest to it, nor than a pixel, past which every read is of that edge.
fn nearest_part(content: Rect<f64>, demand: Rect<f64>, reach: [u32; 2]) -> Rect<f64> {
    let along = |content: (f64, f64), demand: (f64, f64), reach: u32| {
        let least = f64::from(reach.max(1)).min(content.1 - content.0);
        (
            demand.0.min(content.1 - least).max(content.0),
            demand.1.max(content.0 + least).min(content.1),
        )
    };
    let (left, right) = along(
        (content.left(), content.right()),
        (demand.left(), demand.right()),
        reach[0],
    );
    let (top, bottom) = along(
        (content.top(), content.bottom()),
        (demand.top(), demand.bottom()),
        reach[1],
    );
    Rect::from_ltrb(left, top, right, bottom)
}

/// The whole pixels over `read`, off the viewport as well as on it.
///
/// Its corner lies on even pixels, so a quad of 2x2 pixels shares its derivatives with the root's.
fn frame_over(read: Rect<f64>, limit: u32) -> Result<FilterFrame, RecordError> {
    let left = (read.left() / 2.0).floor() * 2.0;
    let top = (read.top() / 2.0).floor() * 2.0;
    let (right, bottom) = (read.right().ceil(), read.bottom().ceil());
    if [left, top, right, bottom]
        .iter()
        .any(|edge| !edge.is_finite() || edge.abs() > crate::record::backdrop_plan::MAX_FRAME_EDGE)
    {
        return Err(RecordError::Geometry(GeometryError::Unrepresentable {
            context: "filter framebuffer origin",
        }));
    }
    let width = (right - left).max(1.0);
    let height = (bottom - top).max(1.0);
    if width > f64::from(limit) || height > f64::from(limit) {
        return Err(RecordError::Limit {
            resource: "filter texture dimension",
            requested: width.max(height) as usize,
            limit: limit as usize,
        });
    }
    Ok(FilterFrame {
        origin: AttachmentOrigin::new(left as i64, top as i64),
        dim: (width as u32, height as u32),
    })
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::Rect;
    use flui_painting::paint::TileMode;

    use super::{FilterPlan, FrameLimits, LayerReads, hold_period, wrapped_span};
    use crate::{
        painter::{bounds::ContentBounds, filter_demand::FilterDemand},
        record::{command_ir::ImageFilterPass, resample::ResampleFilter},
    };

    /// Passes write one frame up to a map and one past it, and so up to a blur that carries the edges of
    /// its input on, where that has any, and to a decal blur alone in its chain.
    #[test]
    fn a_map_ends_the_frame_the_passes_before_it_share() {
        let blur = |tile_mode| ImageFilterPass::Blur {
            sigma_x: 2.0,
            sigma_y: 2.0,
            correlation: 0.0,
            tile_mode,
        };
        let shift = || ImageFilterPass::Resample {
            map: glam::DAffine2::from_translation(glam::DVec2::new(500.0, 0.0)),
            filter: ResampleFilter::Nearest,
        };
        let decal = || blur(TileMode::Decal);
        let rows = [
            (vec![decal()], [0, 1].as_slice()),
            (vec![decal(), decal()], &[0, 0, 0]),
            (vec![decal(), blur(TileMode::Mirror)], &[0, 0, 0]),
            (vec![decal(), shift(), decal()], &[0, 0, 1, 1]),
            (vec![shift(), shift()], &[0, 1, 2]),
            (vec![blur(TileMode::Clamp), decal()], &[0, 1, 1]),
            (vec![decal(), blur(TileMode::Clamp)], &[0, 0, 1]),
            (
                vec![blur(TileMode::Clamp), blur(TileMode::Clamp)],
                &[0, 1, 1],
            ),
            (vec![blur(TileMode::Clamp), shift()], &[0, 1, 2]),
        ];
        let viewport = Rect::from_ltrb(0.0, 0.0, 200.0, 100.0);
        for (passes, runs) in rows {
            let maps = passes.iter().filter(|pass| pass.moves_its_input()).count();
            let left = 500.0 * maps as f64;
            let plan = FilterPlan::of(
                &passes,
                FilterDemand::of_viewport(viewport),
                LayerReads {
                    content: ContentBounds::Bounded(Rect::from_ltrb(
                        left + 40.0,
                        30.0,
                        left + 60.0,
                        50.0,
                    )),
                    backdrops: ContentBounds::Empty,
                },
                FrameLimits {
                    viewport,
                    texture: 4096,
                },
            )
            .expect("content in the viewport is planned");
            let mut frames = vec![plan.input];
            frames.extend(plan.pass_frames);
            let mut run = 0;
            let found: Vec<i32> = (0..frames.len())
                .map(|at| {
                    run += i32::from(at > 0 && frames[at] != frames[at - 1]);
                    run
                })
                .collect();
            assert_eq!(found, runs, "{passes:?}");
        }
    }

    /// Each tile mode reads its own end of the period past each side: a
    /// `Repeat` tap the far end, a `Mirror` tap its reflection; a demand
    /// inside the period reads nothing past it.
    #[test]
    fn a_wrapped_tap_reads_the_end_its_tile_mode_names() {
        let period = (0.0, 100.0);
        let rows = [
            (TileMode::Repeat, (-10.0, 50.0), Some((90.0, 100.0))),
            (TileMode::Repeat, (50.0, 120.0), Some((0.0, 20.0))),
            (TileMode::Repeat, (-10.0, 120.0), Some((0.0, 100.0))),
            (TileMode::Mirror, (-10.0, 50.0), Some((0.0, 10.0))),
            (TileMode::Mirror, (50.0, 120.0), Some((80.0, 100.0))),
            (TileMode::Mirror, (-300.0, 50.0), Some((0.0, 100.0))),
            (TileMode::Repeat, (10.0, 90.0), None),
        ];
        for (mode, demand, read) in rows {
            assert_eq!(
                wrapped_span(mode, demand, period),
                read,
                "{mode:?} over {demand:?}"
            );
        }
    }

    /// The frame holds what a wrapped tap reads while it stays within twice
    /// the demand along that axis, and an empty period widens nothing.
    #[test]
    fn the_frame_holds_a_period_only_within_twice_its_demand() {
        let demand = Rect::from_ltrb(-10.0, -10.0, 90.0, 90.0);
        let held = hold_period(
            demand,
            demand,
            Rect::from_ltrb(-100.0, 0.0, 80.0, 80.0),
            TileMode::Repeat,
        );
        assert_eq!(held, Rect::from_ltrb(-100.0, -10.0, 90.0, 90.0));
        let too_long = hold_period(
            demand,
            demand,
            Rect::from_ltrb(-150.0, 0.0, 80.0, 80.0),
            TileMode::Repeat,
        );
        assert_eq!(too_long, demand);
        assert_eq!(
            hold_period(
                demand,
                demand,
                Rect::from_ltrb(150.0, 0.0, 150.0, 80.0),
                TileMode::Mirror,
            ),
            demand
        );
    }
}
