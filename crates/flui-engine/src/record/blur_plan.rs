//! What each pass of a blur reads and writes (ADR-0506 §3).
//!
//! A blur halves its input, blurs it along each axis, and along an oblique line
//! where the axes do not hold its kernel (ADR-0447 §5), and doubles the result
//! back. The passes are planned from the last to the first, each writing the
//! texels the one after it reads, so a blur that shows in a small rect costs
//! that rect and the reach around it whatever the size of its input.
//!
//! Every level's texels are counted from the root's origin. A texel covers
//! the same device pixels in every frame, so a panel that moves over still
//! content, or a cut that moves with a viewport, draws the same pixels.

use flui_foundation::geometry::Rect;
use flui_painting::paint::{BlurAxis, BlurKernel, BlurLine, LineStep, TileMode};
use smallvec::SmallVec;

use crate::record::{
    command_ir::{BlurTerminal, ChainStep, FilterFrame, FilterOp, ImageFilterPass, blur_kernel},
    texel_map::TexelMap,
};

/// The levels of an axis: the device's pixels and one a halving.
const LEVELS: usize = BlurAxis::MAX_HALVINGS as usize + 1;

/// The most Gaussian passes a blur takes: one along each axis, or along one
/// of them and the passes of a line.
const MAX_GAUSSIANS: usize = BlurLine::MAX_STEPS + 1;

/// The most passes a blur takes: a halving and a doubling a level, and its
/// Gaussians.
pub(crate) const MAX_PASSES: usize = 2 * BlurAxis::MAX_HALVINGS as usize + MAX_GAUSSIANS;

/// The bilinear fetches a halving makes.
const HALVE_FETCHES: usize = 4;

/// The taps a Gaussian pass makes on each side of its centre, each over two
/// texels, for a kernel of up to twice as many texels.
pub(crate) const NEAR_TAPS: u32 = 3;

/// The taps on each side for a kernel past [`NEAR_TAPS`].
pub(crate) const ALL_TAPS: u32 = BlurAxis::MAX_RADIUS.div_ceil(2);

/// The texels `start..end` along one axis of a level, whose texels each
/// cover `2^level` device pixels, counted from the root's origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Span {
    level: u32,
    start: i64,
    end: i64,
}

impl Span {
    fn pixels(start: i64, length: u32) -> Self {
        Self {
            level: 0,
            start,
            end: start + i64::from(length),
        }
    }

    fn length(self) -> u32 {
        u32::try_from(self.end - self.start)
            .expect("BUG: a pass's span is cut to the device's texture limit")
    }

    /// The texels of the level below that halving onto these reads: a texel
    /// weighs the two it covers and one on each side.
    fn halved_from(self) -> Self {
        Self {
            level: self.level - 1,
            start: 2 * self.start - 1,
            end: 2 * self.end + 1,
        }
    }

    /// The texels of the level above that a bilinear read at the centre of
    /// each of these weighs. An even number of them that begins on an odd one
    /// needs a texel fewer than one that begins on an even one, and gets that
    /// texel too: a panel that slides over its content draws into textures of
    /// one size.
    fn doubled_from(self) -> Self {
        let start = (self.start - 1).div_euclid(2);
        Self {
            level: self.level + 1,
            start,
            end: start + (self.end - self.start).div_euclid(2) + 2,
        }
    }

    /// These texels and `texels` more on each side.
    fn around(self, texels: u32) -> Self {
        Self {
            start: self.start - i64::from(texels),
            end: self.end + i64::from(texels),
            ..self
        }
    }

    /// The part of these texels in `held`, or the texel of `held` nearest to
    /// them where they share none. The part is as long as the shorter of the
    /// two, a texel or so more than they share: their lengths stay while a
    /// panel slides, what they share does not.
    fn cut_to(self, held: Self) -> Self {
        let start = self.start.clamp(held.start, held.end - 1);
        let shares_any = self.start < held.end && self.end > held.start;
        let length = if shares_any {
            (self.end - self.start).min(held.end - held.start)
        } else {
            1
        };
        Self {
            level: self.level,
            start,
            end: start + length,
        }
    }

    /// At most `limit` of these texels, the middle ones.
    fn at_most(self, limit: u32) -> Self {
        let over = (self.end - self.start - i64::from(limit)).max(0);
        let start = self.start + over / 2;
        Self {
            start,
            end: self.end - (over - over / 2),
            ..self
        }
    }

    /// The map `scale * at + origin` from a position on a target of these
    /// texels to the position on a source of `source` over the same place.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        reason = "both spans lie around one blur, so what is left of their starts is a few \
                  thousand texels, exact in f32 with its half; a source further away is one \
                  texel past which every read is of it"
    )]
    fn onto(self, source: Self) -> (f32, f32) {
        let scale = 2.0_f64.powi(self.level as i32 - source.level as i32);
        let origin = self.start as f64 * scale - source.start as f64;
        (scale as f32, origin as f32)
    }
}

/// The texels a pass writes: across, then down.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Texels([Span; 2]);

impl Texels {
    /// The device pixels of `frame`.
    pub(crate) fn of(frame: FilterFrame) -> Self {
        Self([
            Span::pixels(frame.origin.x, frame.dim.0),
            Span::pixels(frame.origin.y, frame.dim.1),
        ])
    }

    /// The texels a blur by `kernel` leaves for its composite, over the pixels of `output`: those its
    /// last doubling would read.
    pub(crate) fn before_the_last_doubling(kernel: BlurKernel, output: FilterFrame) -> Self {
        let Self([across, down]) = Self::of(output);
        let read_for = |span: Span, axis: BlurAxis| match axis.halvings() {
            0 => span,
            _ => span.doubled_from(),
        };
        let [by_across, by_down] = kernel.axes();
        Self([read_for(across, by_across), read_for(down, by_down)])
    }

    /// The size of the texture that holds them.
    pub(crate) fn size(self) -> (u32, u32) {
        (self.0[0].length(), self.0[1].length())
    }

    /// The root pixels on the texture that holds these texels.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a place on a texture is well inside what an f64 holds"
    )]
    pub(crate) fn map(self) -> TexelMap {
        let texel = self.0.map(|span| f64::from(1_u32 << span.level));
        TexelMap {
            corner: [0, 1].map(|axis: usize| self.0[axis].start as f64 * texel[axis]),
            texel,
            first: [0; 2],
            size: self.size(),
        }
    }

    /// The map `scale * at + origin` from a position on these texels'
    /// texture to the position over the same place on `source`'s.
    pub(crate) fn onto(self, source: Self) -> ([f32; 2], [f32; 2]) {
        let [across, down] = [0, 1].map(|axis: usize| self.0[axis].onto(source.0[axis]));
        ([across.0, down.0], [across.1, down.1])
    }
}

impl FilterOp {
    /// The texels its last pass writes: those a blur leaves for the composite to enlarge, or the
    /// pixels of its last frame.
    pub(crate) fn makes(&self) -> Texels {
        match self.passes.last() {
            Some(ImageFilterPass::Blur {
                sigma_x,
                sigma_y,
                correlation,
                ..
            }) => Texels::before_the_last_doubling(
                blur_kernel([*sigma_x, *sigma_y], *correlation),
                self.output_fb(),
            ),
            _ => Texels::of(self.output_fb()),
        }
    }
}

/// What a pass of a blur does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum BlurStep {
    /// Weighs four texels by `[1 3 3 1] / 8` into each along every axis whose
    /// source is a level finer.
    Halve,
    /// The Gaussian across the rows.
    Across,
    /// The Gaussian down the columns.
    Down,
    /// One Gaussian along the oblique line of the blur.
    Along(LineStep),
    /// Reads bilinearly at each texel's centre.
    Double,
}

/// One pass of a blur.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlurPass {
    pub(crate) step: BlurStep,
    /// What the pass reads: the blur's input, or what the pass before wrote.
    pub(crate) source: Texels,
    /// What the pass writes.
    pub(crate) target: Texels,
}

/// The passes of one blur, in order.
///
/// The first addresses the tile mode over the content and writes what it
/// extends to, so every later one reads its source as it is: past an edge it
/// reads the edge texel, which stands for all beyond it.
#[derive(Clone, Debug)]
pub(crate) struct BlurPlan {
    kernel: BlurKernel,
    tile_mode: TileMode,
    content: [f32; 4],
    passes: SmallVec<[BlurPass; MAX_PASSES]>,
}

/// What the passes of a blur write along one axis.
struct AxisSpans {
    /// How often the axis is halved.
    halvings: usize,
    /// What the pass after reads of each level on the way down, the last
    /// level's by the first Gaussian.
    down: [Span; LEVELS],
    /// What each Gaussian writes: the texels the ones after it reach.
    blurred: SmallVec<[Span; MAX_GAUSSIANS]>,
    /// What the pass after reads of each level on the way up, from the last
    /// Gaussian's to the output's.
    up: [Span; LEVELS],
}

impl AxisSpans {
    /// The spans of a blur that halves the axis `halvings` times and whose
    /// Gaussians reach `reaches` texels along it, in order. It shows in
    /// `output`, over an input whose content is `content` and nothing or one
    /// value past it (`None` where the tile mode repeats it), in textures of
    /// at most `limit` texels.
    fn plan(
        halvings: u32,
        reaches: impl ExactSizeIterator<Item = u32> + Clone,
        content: Option<Span>,
        output: Span,
        limit: u32,
    ) -> Self {
        let last = halvings as usize;
        let mut up = [output; LEVELS];
        for level in 1..=last {
            up[level] = up[level - 1].doubled_from();
        }
        // The first texel on each side of the content past which all are
        // alike. A level's texel is one of them once the four it weighs are.
        // An even number that begins on an even texel needs one texel fewer
        // past its end than another, and gets it too.
        let mut held = [output; LEVELS];
        if let Some(content) = content {
            held[0] = content.around(1);
            for level in 1..=last {
                let below = held[level - 1];
                let start = (below.start - 2).div_euclid(2);
                held[level] = Span {
                    level: below.level + 1,
                    start,
                    end: start + (below.end - below.start).div_euclid(2) + 3,
                };
            }
        }
        // Each Gaussian so far moves that first texel out by its reach.
        let shown = |span: Span, level: usize, blurred: u32| {
            match content {
                Some(_) => span.cut_to(held[level].around(blurred)),
                None => span,
            }
            .at_most(limit)
        };
        let total: u32 = reaches.clone().sum();
        let mut down = up;
        down[last] = shown(up[last].around(total), last, 0);
        for level in (1..last).rev() {
            down[level] = shown(down[level + 1].halved_from(), level, 0);
        }
        let mut before = 0;
        let blurred = reaches
            .map(|reach| {
                before += reach;
                if before == total {
                    up[last]
                } else {
                    shown(up[last].around(total - before), last, before)
                }
            })
            .collect();
        Self {
            halvings: last,
            down,
            blurred,
            up,
        }
    }

    /// The level the axis has after `step` halvings of the blur.
    fn level(&self, step: u32) -> usize {
        self.halvings.min(step as usize)
    }
}

/// The Gaussians of `kernel`, in order, each with the texels it reaches along
/// each axis: one at least, as a blur of neither axis still draws its input as
/// the tile mode extends it.
fn gaussians(kernel: BlurKernel) -> SmallVec<[(BlurStep, [u32; 2]); MAX_GAUSSIANS]> {
    let [across, down] = kernel.axes().map(BlurAxis::radius);
    let mut gaussians = SmallVec::new();
    if across > 0 || (down == 0 && kernel.line().is_none()) {
        gaussians.push((BlurStep::Across, [across, 0]));
    }
    if down > 0 {
        gaussians.push((BlurStep::Down, [0, down]));
    }
    if let Some(line) = kernel.line() {
        gaussians.extend(line.steps().map(|step| {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a whole number of texels, at most BlurKernel::reach of BlurAxis::MAX_SIGMA"
            )]
            let reach = line.reach_of(step).map(|texels| texels as u32);
            (BlurStep::Along(step), reach)
        }));
    }
    gaussians
}

impl BlurPlan {
    /// The plan of `pass` over `step`, where it is a blur.
    pub(crate) fn of(pass: &ImageFilterPass, step: &ChainStep, limit: u32) -> Option<Self> {
        let ImageFilterPass::Blur {
            sigma_x,
            sigma_y,
            correlation,
            tile_mode,
        } = pass
        else {
            return None;
        };
        let kernel = blur_kernel([*sigma_x, *sigma_y], *correlation);
        Some(Self::new(kernel, *tile_mode, step, limit))
    }

    /// Plans a blur by `kernel` over `step`, in textures of at most `limit` texels
    /// a side.
    pub(crate) fn new(
        kernel: BlurKernel,
        tile_mode: TileMode,
        step: &ChainStep,
        limit: u32,
    ) -> Self {
        let source = Texels::of(step.input);
        let output = Texels::of(step.output);
        // What a tiled input holds of its period is what the planner's frame
        // holds of it, and one that holds none tiles its frame.
        let frame = step.input.bounds();
        let content = step
            .support
            .intersect(&frame)
            .filter(|content| !content.is_empty())
            .unwrap_or_else(|| {
                if tile_mode == TileMode::Decal {
                    Rect::from_xywh(frame.left(), frame.top(), 0.0, 0.0)
                } else {
                    frame
                }
            });
        let periodic = matches!(tile_mode, TileMode::Repeat | TileMode::Mirror);
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the edges of content cut to a frame the planner bounds"
        )]
        let whole = |start: f64, end: f64| Span {
            level: 0,
            start: start.floor() as i64,
            end: end.ceil() as i64,
        };
        let contents = [
            whole(content.left(), content.right()),
            whole(content.top(), content.bottom()),
        ];
        let gaussians = gaussians(kernel);
        let [across, down] = [0, 1].map(|axis: usize| {
            AxisSpans::plan(
                kernel.axes()[axis].halvings(),
                gaussians.iter().map(|(_, reach)| reach[axis]),
                (!periodic).then_some(contents[axis]),
                output.0[axis],
                limit,
            )
        });

        let mut passes: SmallVec<[BlurPass; MAX_PASSES]> = SmallVec::new();
        let mut read = source;
        let mut push = |step, across, down| {
            let target = Texels([across, down]);
            passes.push(BlurPass {
                step,
                source: read,
                target,
            });
            read = target;
        };
        let halvings = across.halvings.max(down.halvings) as u32;
        for step in 1..=halvings {
            push(
                BlurStep::Halve,
                across.down[across.level(step)],
                down.down[down.level(step)],
            );
        }
        for (index, (step, _)) in gaussians.into_iter().enumerate() {
            push(step, across.blurred[index], down.blurred[index]);
        }
        let shown = match step.terminal {
            BlurTerminal::FullRes => 0,
            BlurTerminal::Reduced => 1,
        };
        for step in (shown..halvings).rev() {
            push(
                BlurStep::Double,
                across.up[across.level(step)],
                down.up[down.level(step)],
            );
        }

        let place = |edge: f64, start: f64| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a coordinate on the input's texture"
            )]
            let texel = (edge - start) as f32;
            texel
        };
        Self {
            kernel,
            tile_mode,
            content: [
                place(content.left(), frame.left()),
                place(content.top(), frame.top()),
                place(content.right(), frame.left()),
                place(content.bottom(), frame.top()),
            ],
            passes,
        }
    }

    /// How its input is halved and blurred.
    pub(crate) fn kernel(&self) -> BlurKernel {
        self.kernel
    }

    /// How the first pass addresses its input past its content.
    pub(crate) fn tile_mode(&self) -> TileMode {
        self.tile_mode
    }

    /// Where the input holds content, in its texels: left, top, right and
    /// bottom.
    pub(crate) fn content(&self) -> [f32; 4] {
        self.content
    }

    /// The passes, in order; at least one.
    pub(crate) fn passes(&self) -> &[BlurPass] {
        &self.passes
    }

    /// What the last pass writes: the output's pixels, or the texels the
    /// composite doubles onto them.
    pub(crate) fn result(&self) -> Texels {
        self.passes
            .last()
            .expect("BUG: a blur has at least one pass")
            .target
    }

    /// The texture fetches the passes make, or `None` where the count
    /// overflows.
    pub(crate) fn fetches(&self) -> Option<usize> {
        self.passes.iter().try_fold(0_usize, |total, pass| {
            let (width, height) = pass.target.size();
            let taps = match pass.step {
                BlurStep::Halve => HALVE_FETCHES,
                BlurStep::Across => gaussian_fetches(self.kernel.axes()[0].radius()),
                BlurStep::Down => gaussian_fetches(self.kernel.axes()[1].radius()),
                BlurStep::Along(step) => 1 + 2 * line_taps(step) as usize,
                BlurStep::Double => 1,
            };
            (width as usize)
                .checked_mul(height as usize)?
                .checked_mul(taps)?
                .checked_add(total)
        })
    }
}

/// The taps on each side of a pass along a line, one for each place it
/// weighs: its places lie between texels, where no fetch weighs two of them.
pub(crate) const fn line_taps(step: LineStep) -> u32 {
    if step.radius > NEAR_TAPS {
        ALL_TAPS
    } else {
        NEAR_TAPS
    }
}

/// The fetches of a Gaussian over neighbouring texels, `radius` on each side.
fn gaussian_fetches(radius: u32) -> usize {
    let taps = if radius > 2 * NEAR_TAPS {
        ALL_TAPS
    } else {
        NEAR_TAPS
    };
    1 + 2 * taps as usize
}

#[cfg(test)]
mod tests {
    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_layer::{BackdropFilterLayer, Closure, ImageFilterLayer, Layer, read_closure};
    use flui_painting::paint::{BlendMode, BlurAxis, FilterLength, ImageFilter, TileMode};

    use super::{BlurPass, BlurPlan, BlurStep, MAX_PASSES, Span, Texels};
    use crate::{
        pixel_space::AttachmentOrigin,
        record::command_ir::{BlurTerminal, ChainStep, FilterFrame, blur_kernel},
    };

    const LIMIT: u32 = 8192;
    const TILE_MODES: [TileMode; 4] = [
        TileMode::Decal,
        TileMode::Clamp,
        TileMode::Repeat,
        TileMode::Mirror,
    ];

    fn frame(x: i64, y: i64, dim: (u32, u32)) -> FilterFrame {
        FilterFrame {
            origin: AttachmentOrigin::new(x, y),
            dim,
        }
    }

    /// The plan of a blur of `sigma` across and down, whose kernel the axes
    /// hold.
    fn along_the_axes(
        sigma: [f32; 2],
        tile_mode: TileMode,
        step: &ChainStep,
        limit: u32,
    ) -> BlurPlan {
        BlurPlan::new(blur_kernel(sigma, 0.0), tile_mode, step, limit)
    }

    /// A blur over an input its content fills.
    fn step(input: FilterFrame, output: FilterFrame, terminal: BlurTerminal) -> ChainStep {
        ChainStep {
            support: input.bounds(),
            input,
            output,
            terminal,
        }
    }

    /// The sizes and steps of a blur's passes, and what they read of an input
    /// tiled without end.
    fn sizes(plan: &BlurPlan) -> Vec<(BlurStep, (u32, u32))> {
        plan.passes()
            .iter()
            .map(|pass| (pass.step, pass.target.size()))
            .collect()
    }

    /// A blur of sigma 100 across and 10 down halves five times across and
    /// twice down, the two axes together while both are halved, and takes one
    /// Gaussian pass an axis. Along an axis that is not blurred it runs no
    /// Gaussian, and a blur of neither axis still draws its input once, as
    /// the tile mode extends it.
    #[test]
    fn each_axis_is_halved_and_blurred_by_its_own_sigma() {
        use BlurStep::{Across, Double, Down, Halve};

        let whole = frame(0, 0, (1280, 720));
        let steps = |sigma, terminal| -> Vec<BlurStep> {
            along_the_axes(sigma, TileMode::Clamp, &step(whole, whole, terminal), LIMIT)
                .passes()
                .iter()
                .map(|pass| pass.step)
                .collect()
        };
        let mut wide = vec![Halve; 5];
        wide.extend([Across, Down]);
        wide.extend([Double; 5]);
        assert_eq!(steps([100.0, 10.0], BlurTerminal::FullRes), wide);
        wide.pop();
        assert_eq!(steps([100.0, 10.0], BlurTerminal::Reduced), wide);
        assert_eq!(steps([2.0, 2.0], BlurTerminal::Reduced), [Across, Down]);
        assert_eq!(steps([2.0, 0.0], BlurTerminal::FullRes), [Across]);
        assert_eq!(steps([0.0, 2.0], BlurTerminal::FullRes), [Down]);
        assert_eq!(steps([0.0, 0.0], BlurTerminal::FullRes), [Across]);
        assert_eq!(
            steps([0.0, 5.0], BlurTerminal::FullRes),
            [Halve, Down, Double]
        );

        let plan = along_the_axes(
            [100.0, 10.0],
            TileMode::Clamp,
            &step(whole, whole, BlurTerminal::Reduced),
            LIMIT,
        );
        let levels: Vec<[u32; 2]> = plan
            .passes()
            .iter()
            .map(|pass| pass.target.0.map(|span| span.level))
            .collect();
        assert_eq!(
            levels,
            [
                [1, 1],
                [2, 2],
                [3, 2],
                [4, 2],
                [5, 2],
                [5, 2],
                [5, 2],
                [4, 2],
                [3, 2],
                [2, 2],
                [1, 1]
            ]
        );
        assert!(plan.result().map().is_reduced());
    }

    /// What a blur weighs of its input lies within its sigma's reach of what
    /// it writes, for every place of the output on the levels' texels, and
    /// for some place it needs all of that reach: the planners, the paint
    /// walk and the damage take the reach for it. The passes hold every texel
    /// it weighs.
    #[test]
    fn a_blur_weighs_its_reach_and_no_more() {
        for sigma in [0.5_f32, 2.0, 3.3, 5.0, 8.0, 13.0, 25.0, 60.0, 100.0] {
            let axis = BlurAxis::of(f64::from(sigma));
            let reach = axis.reach() as i64;
            let mut least = i64::MAX;
            for place in 0..64_i64 {
                for length in [1, 7, 64] {
                    let output = frame(place, 0, (length, 16));
                    let end = place + i64::from(length);
                    // The texels weighed at each level, first and last.
                    let mut weighed = (place, end - 1);
                    for _ in 0..axis.halvings() {
                        weighed = ((weighed.0 - 1).div_euclid(2), (weighed.1 + 1).div_euclid(2));
                    }
                    let radius = i64::from(axis.radius());
                    weighed = (weighed.0 - radius, weighed.1 + radius);
                    for _ in 0..axis.halvings() {
                        weighed = (2 * weighed.0 - 1, 2 * weighed.1 + 2);
                    }
                    let (before, after) = (place - weighed.0, weighed.1 + 1 - end);
                    assert!(
                        before <= reach && after <= reach,
                        "sigma {sigma}: {length} px at {place} weigh {before} and {after} px around, past {reach}"
                    );
                    least = least.min(reach - before.max(after));

                    let plan = along_the_axes(
                        [sigma, 0.0],
                        TileMode::Repeat,
                        &step(frame(0, 0, (512, 16)), output, BlurTerminal::FullRes),
                        LIMIT,
                    );
                    let first = plan.passes()[0];
                    let read = match first.step {
                        BlurStep::Halve => first.target.0[0].halved_from(),
                        _ => first.target.0[0].around(axis.radius()),
                    };
                    assert!(
                        read.start <= weighed.0 && read.end > weighed.1,
                        "sigma {sigma}: {length} px at {place} weigh {weighed:?}, the passes read {read:?}"
                    );
                }
            }
            assert_eq!(least, 0, "sigma {sigma}: no output needs the whole reach");
        }
    }

    /// The passes along a line hold every texel the ones after them weigh, and
    /// what the first reads of its input lies within the kernel's reach, which
    /// the planners, the paint walk and the damage take for it.
    #[test]
    fn a_line_reads_what_its_passes_reach_and_stays_within_the_kernels() {
        let output = frame(37, 11, (120, 33));
        for sigma in [[1.0_f32, 0.8], [9.0, 9.0], [40.0, 3.0], [12.0, 70.0]] {
            for correlation in [-1.0, -0.97, -0.4, 0.05, 0.6, 0.999] {
                let name = format!("sigma {sigma:?}, correlation {correlation}");
                let kernel = blur_kernel(sigma, correlation);
                let plan = BlurPlan::new(
                    kernel,
                    TileMode::Repeat,
                    &step(frame(0, 0, (512, 512)), output, BlurTerminal::FullRes),
                    LIMIT,
                );
                let line = kernel.line().expect("the axes do not hold it");
                let reads = |pass: &BlurPass, axis: usize| {
                    let target = pass.target.0[axis];
                    match pass.step {
                        BlurStep::Halve if target.level > pass.source.0[axis].level => {
                            target.halved_from()
                        }
                        BlurStep::Along(step) => target.around(line.reach_of(step)[axis] as u32),
                        BlurStep::Across if axis == 0 => target.around(kernel.axes()[0].radius()),
                        BlurStep::Down if axis == 1 => target.around(kernel.axes()[1].radius()),
                        _ => target,
                    }
                };
                let passes = plan.passes();
                assert!(passes.len() <= MAX_PASSES, "{name}");
                assert_eq!(plan.result(), Texels::of(output), "{name}");
                for axis in [0, 1] {
                    let first = reads(&passes[0], axis);
                    let reach = kernel.reach()[axis] as u32;
                    let within = Texels::of(output).0[axis].around(reach);
                    assert!(
                        within.start <= first.start && within.end >= first.end,
                        "{name}: axis {axis} reads {first:?}, past {within:?}"
                    );
                    for pass in passes
                        .iter()
                        .filter(|pass| pass.step != BlurStep::Double)
                        .skip(1)
                    {
                        let (read, held) = (reads(pass, axis), pass.source.0[axis]);
                        assert!(
                            held.start <= read.start && held.end >= read.end,
                            "{name}: axis {axis}, {pass:?} reads {read:?} of {held:?}"
                        );
                    }
                }
            }
        }
    }

    /// A blur that slides over its content, or with it, draws into textures of
    /// the same sizes wherever it lies, as the pool that keeps them between
    /// frames matches a size exactly.
    #[test]
    fn a_sliding_blurs_passes_keep_their_sizes() {
        let around = |inner: FilterFrame, reach: i64| FilterFrame {
            origin: AttachmentOrigin::new(inner.origin.x - reach, inner.origin.y - reach),
            dim: (
                inner.dim.0 + 2 * reach as u32,
                inner.dim.1 + 2 * reach as u32,
            ),
        };
        for tile_mode in TILE_MODES {
            for sigma in [2.0_f32, 5.0, 10.0, 30.0, 60.0] {
                let reach = BlurAxis::of(f64::from(sigma)).reach() as i64;
                for dim in [(300, 57), (301, 80), (24, 9)] {
                    let at = |place: i64, is_panel: bool| {
                        let inner = frame(1000 + place, 500 + place, dim);
                        // A panel reads its reach around what it shows, and a
                        // layer shows its content's reach around it.
                        let (input, output) = if is_panel {
                            (around(inner, reach), inner)
                        } else {
                            (inner, around(inner, reach))
                        };
                        sizes(&along_the_axes(
                            [sigma; 2],
                            tile_mode,
                            &step(input, output, BlurTerminal::Reduced),
                            LIMIT,
                        ))
                    };
                    for is_panel in [true, false] {
                        for place in 1..64 {
                            assert_eq!(
                                at(place, is_panel),
                                at(0, is_panel),
                                "{tile_mode:?} sigma {sigma}, {dim:?} moved by {place}, a panel: {is_panel}"
                            );
                        }
                    }
                }
            }
        }
    }

    /// Past a `Decal` or `Clamp` content's edge every texel is alike, so a
    /// pass stops a texel or two past the last that is not, and a texel's clamped
    /// neighbour stands for the rest: a blur that shows far past its content
    /// costs what lies around the content, not what lies around the output.
    #[test]
    fn a_pass_stops_at_the_first_texel_of_nothing_new() {
        let content = Rect::from_xywh(1000.0, 1000.0, 40.0, 40.0);
        let whole = frame(0, 0, (2048, 2048));
        for tile_mode in [TileMode::Decal, TileMode::Clamp] {
            let plan = along_the_axes(
                [40.0, 40.0],
                tile_mode,
                &ChainStep {
                    support: content,
                    ..step(whole, whole, BlurTerminal::FullRes)
                },
                LIMIT,
            );
            // The texels that weigh a pixel of 1000..1040 and one more a side:
            // 498..=521 of two pixels each, 248..=261 of four and one more,
            // which content that begins two pixels later needs, and on.
            let halved: Vec<(u32, u32)> = sizes(&plan)
                .into_iter()
                .filter_map(|(step, size)| (step == BlurStep::Halve).then_some(size))
                .collect();
            assert_eq!(
                halved,
                [(24, 24), (15, 15), (10, 10), (8, 8)],
                "{tile_mode:?}"
            );
        }
        let span = |start, end| Span {
            level: 0,
            start,
            end,
        };
        // A pass that reads nothing but the empty side keeps one texel of it.
        assert_eq!(span(50, 60).cut_to(span(0, 10)), span(9, 10));
        assert_eq!(span(-9, -5).cut_to(span(0, 10)), span(0, 1));
        // A longer pass is as long as what it is cut to, a shorter one keeps
        // its length, wherever either lies.
        for slid in [-2, -1, 0] {
            assert_eq!(span(slid, slid + 12).cut_to(span(0, 10)), span(0, 10));
            assert_eq!(span(slid, slid + 8).cut_to(span(0, 10)), span(0, 8));
            assert_eq!(
                span(4 + slid, 12 + slid).cut_to(span(0, 10)),
                span(4 + slid, 12 + slid)
            );
        }
        // A span past the device's limit keeps its middle.
        assert_eq!(span(-3, 12).at_most(10), span(-1, 9));
        assert_eq!(span(-3, 12).at_most(15), span(-3, 12));
    }

    /// A backdrop that shows in a small rect of a large input costs that
    /// rect and its reach, and past the first halving every blur stays under
    /// eight fetches a pixel of a full-size frame, in at most two passes a
    /// halving and two more.
    #[test]
    fn a_blur_costs_what_it_shows() {
        let whole = frame(0, 0, (1920, 1080));
        for tile_mode in TILE_MODES {
            let mut sigma = 3.25_f32;
            while sigma < 200.0 {
                let plan = along_the_axes(
                    [sigma, sigma],
                    tile_mode,
                    &step(whole, whole, BlurTerminal::FullRes),
                    LIMIT,
                );
                let fetches = plan.fetches().expect("the count fits") as f64 / (1920.0 * 1080.0);
                let halvings = BlurAxis::of(f64::from(sigma)).halvings() as usize;
                assert_eq!(plan.passes().len(), 2 * halvings + 2);
                // A periodic input extends past the frame by the reach.
                let extended = (1920.0 + 10.0 * f64::from(sigma))
                    * (1080.0 + 10.0 * f64::from(sigma))
                    / (1920.0 * 1080.0);
                assert!(
                    fetches < 8.0 * extended,
                    "{tile_mode:?} sigma {sigma}: {fetches} fetches a pixel"
                );
                sigma *= 1.07;
            }
        }
        let bar = step(whole, frame(0, 0, (1920, 56)), BlurTerminal::Reduced);
        let plan = along_the_axes([20.0; 2], TileMode::Clamp, &bar, LIMIT);
        let whole = along_the_axes(
            [20.0; 2],
            TileMode::Clamp,
            &step(whole, whole, BlurTerminal::Reduced),
            LIMIT,
        );
        assert!(
            plan.fetches().expect("fits") * 6 < whole.fetches().expect("fits"),
            "a bar of 56 of 1080 rows costs {:?} of {:?}",
            plan.fetches(),
            whole.fetches()
        );
    }

    /// A streak along any line, however wide, costs a window of 3840 by 2160 at
    /// most half of what a frame samples
    /// (`GpuResources::admit_effect_work`).
    #[test]
    fn a_streak_costs_at_most_half_a_frames_sampling() {
        let window = frame(0, 0, (3840, 2160));
        for turn in 1..18 {
            let (down, across) = (5.0 * f64::from(turn)).to_radians().sin_cos();
            let mut sigma = 1.0_f64;
            while sigma < 1.5 * BlurAxis::MAX_SIGMA {
                let along = [across, down].map(|part| (sigma * part) as f32);
                let plan = BlurPlan::new(
                    blur_kernel(along, 1.0),
                    TileMode::Decal,
                    &step(window, window, BlurTerminal::FullRes),
                    LIMIT,
                );
                let fetches = plan.fetches().expect("the count fits");
                assert!(
                    fetches < 500_000_000,
                    "a streak of {sigma} at {} degrees: {fetches} fetches",
                    5 * turn
                );
                sigma *= 1.04;
            }
        }
    }

    /// A composite reads a result that ends reduced where a doubling would:
    /// the map of its texture coordinates is the one from the output's pixels
    /// to the result's texels.
    #[test]
    fn a_reduced_result_is_read_where_a_doubling_would_read_it() {
        let input = frame(-7, 3, (301, 200));
        let output = frame(5, 9, (120, 33));
        let ends = |terminal| {
            along_the_axes(
                [9.0, 9.0],
                TileMode::Decal,
                &step(input, output, terminal),
                LIMIT,
            )
            .result()
        };
        let reduced = ends(BlurTerminal::Reduced);
        assert_eq!(ends(BlurTerminal::FullRes), Texels::of(output));
        let (scale, origin) = Texels::of(output).onto(reduced);
        let [left, top, right, bottom] = reduced.map().uv(output.bounds());
        let (width, height) = reduced.size();
        let at = |uv: f32, size: u32| uv * size as f32;
        assert!((at(left, width) - origin[0]).abs() < 1e-3);
        assert!((at(top, height) - origin[1]).abs() < 1e-3);
        assert!((at(right, width) - (120.0 * scale[0] + origin[0])).abs() < 1e-3);
        assert!((at(bottom, height) - (33.0 * scale[1] + origin[1])).abs() < 1e-3);
    }

    /// What a caller is told a reduced blur leaves is what its last pass writes.
    #[test]
    fn a_reduced_result_is_foretold_from_the_output_alone() {
        let input = frame(-7, 3, (301, 200));
        for sigma in [[0.0, 0.0], [2.0, 9.0], [9.0, 2.0], [0.0, 5.0], [40.0, 4.0]] {
            for x in 0..4 {
                let output = frame(x, 9 - x, (120 + x as u32, 33));
                let step = step(input, output, BlurTerminal::Reduced);
                let plan = along_the_axes(sigma, TileMode::Decal, &step, LIMIT);
                let foretold = Texels::before_the_last_doubling(blur_kernel(sigma, 0.0), output);
                assert_eq!(plan.result(), foretold, "{sigma:?} at {x}");
            }
        }
    }

    /// A backdrop's closure holds the reach of the device sigma the engine
    /// blurs by, in every tile mode and under every scale, sigmas on the
    /// threshold of a halving included, which the closure and the lowering
    /// map by different arithmetic. A layer's blur that tiles fills its whole
    /// demand and has no bound.
    #[test]
    fn a_blurs_reach_stays_inside_its_read_closure() {
        let bounds = Rect::from_xywh(100.0, 100.0, 50.0, 50.0);
        // The device sigmas at which an axis is halved once more.
        let thresholds: Vec<f64> =
            std::iter::successors(Some(10.5_f64), |variance| Some(4.0 * variance + 1.5))
                .take(6)
                .map(f64::sqrt)
                .collect();
        for tile_mode in TILE_MODES {
            for scale in [0.25, 0.7, 1.0, 1.1, 1.25, 1.5, 2.0, 2.625, 3.0] {
                let plain = [0.5, 1.0, 2.0, 3.3, 8.0, 13.0, 25.0, 100.0];
                for sigma in thresholds.iter().map(|sigma| sigma / scale).chain(plain) {
                    let layer = Layer::from(BackdropFilterLayer::new(
                        ImageFilter::blur_with_tile_mode(
                            FilterLength::new(sigma),
                            FilterLength::new(sigma),
                            tile_mode,
                        ),
                        BlendMode::SrcOver,
                        bounds,
                    ));
                    let ctm = Matrix4::scaling(scale, scale, 1.0);
                    let Closure::Bounded { reads, writes } = read_closure(&layer, &ctm, Rect::ZERO)
                    else {
                        panic!("a {tile_mode:?} backdrop blur under a scale has a bounded closure");
                    };
                    // As `record::filter_chain` maps a sigma to the device.
                    let device = (scale * scale * sigma * sigma).sqrt();
                    let reach = BlurAxis::of(device).reach();
                    assert!(
                        reads.contains_rect(&writes.expand(reach)),
                        "{tile_mode:?} sigma {sigma}, scale {scale}: reads {reads:?} miss {reach} around {writes:?}"
                    );
                }
            }
        }

        // A turn between two scales whose covariance stays on the axes: what
        // the outer scale stretches, no column of the map holds whole.
        let ctm =
            Matrix4::scaling(3.0, 1.0, 1.0) * Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
        let layer = Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(8.0)),
            BlendMode::SrcOver,
            bounds,
        ));
        let Closure::Bounded { reads, writes } = read_closure(&layer, &ctm, Rect::ZERO) else {
            panic!("a backdrop blur under a stretched turn has a bounded closure");
        };
        let reach = BlurAxis::of(3.0 * 8.0).reach();
        assert!(
            reads.contains_rect(&writes.expand(reach)),
            "a stretched turn: reads {reads:?} miss {reach} around {writes:?}"
        );

        for tile_mode in [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror] {
            let layer = Layer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
                FilterLength::new(6.0),
                FilterLength::new(6.0),
                tile_mode,
            )));
            assert_eq!(
                read_closure(&layer, &Matrix4::IDENTITY, bounds),
                Closure::Unbounded,
                "a layer's {tile_mode:?} blur fills outside its content and is Unbounded"
            );
        }
    }
}
