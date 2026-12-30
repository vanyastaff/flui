//! The passes of a Gaussian blur over an offscreen (ADR-0506).
//!
//! `record::blur_plan` decides what each pass reads and writes, and
//! `flui_painting::paint::BlurAxis` how often an axis is halved and what
//! sigma is left. Here each pass gets its weights and is encoded into the
//! target the frame graph bound to it, for a layer's filter and a backdrop
//! alike (ADR-0429).

use bytemuck::cast_slice;
use flui_painting::paint::{BlurAxis, LineStep, TileMode};
use smallvec::SmallVec;

pub(crate) use pipeline::BlurPipeline;

use crate::{
    filters::pass::{
        SingleSourceFilterPass, encode_single_source_filter, single_source_bind_group,
    },
    graph::{
        FrameGraph, PassTarget,
        frame::{BlurStage, StageId},
    },
    pixel_space::TexelRect,
    record::blur_plan::{ALL_TAPS, BlurPass, BlurPlan, BlurStep, NEAR_TAPS, Texels, line_taps},
    resources::uniform_pool::UniformPool,
};

mod generated;
mod pipeline;

use generated::blur;

/// Where a halving reads from the middle of the two texels it covers, as the
/// shader's `HALVE_OFFSET`.
const HALVE_OFFSET: f32 = 0.75;

/// The shader's `u.tile_mode` of `tile_mode`.
const fn encode_tile_mode(tile_mode: TileMode) -> u32 {
    match tile_mode {
        TileMode::Decal => 0,
        TileMode::Clamp => 1,
        TileMode::Repeat => 2,
        TileMode::Mirror => 3,
    }
}

/// The taps of a Gaussian pass: its middle place, and those on each side.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kernel {
    centre: f32,
    /// How far from the middle a tap reads, and what it weighs. A tap past
    /// the kernel weighs nothing.
    taps: [[f32; 2]; ALL_TAPS as usize],
    /// Whether it has more than [`NEAR_TAPS`] taps a side.
    is_far: bool,
}

impl Kernel {
    /// The one that weighs its middle place alone.
    const NONE: Self = Self {
        centre: 1.0,
        taps: [[0.0; 2]; ALL_TAPS as usize],
        is_far: false,
    };

    /// The Gaussian of `sigma` texels over the `radius` on each side, a
    /// bilinear fetch for every two.
    fn paired(sigma: f64, radius: u32) -> Self {
        let share = shares(sigma, radius);
        let mut kernel = Self {
            #[expect(clippy::cast_possible_truncation, reason = "the shader takes an f32")]
            centre: share(0) as f32,
            is_far: radius > 2 * NEAR_TAPS,
            ..Self::NONE
        };
        for (tap, near) in kernel.taps.iter_mut().zip((1..=radius).step_by(2)) {
            let (one, two) = (share(near), share(near + 1));
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the shader takes them as f32"
            )]
            {
                *tap = [
                    (f64::from(near) + two / (one + two)) as f32,
                    (one + two) as f32,
                ];
            }
        }
        kernel
    }

    /// The Gaussian of `step`, a fetch for each place it weighs.
    fn along(step: LineStep) -> Self {
        let share = shares(step.sigma, step.radius);
        let mut kernel = Self {
            #[expect(clippy::cast_possible_truncation, reason = "the shader takes an f32")]
            centre: share(0) as f32,
            is_far: line_taps(step) > NEAR_TAPS,
            ..Self::NONE
        };
        for (tap, place) in kernel.taps.iter_mut().zip(1..=step.radius) {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "the shader takes them as f32"
            )]
            {
                *tap = [(f64::from(place) * step.stride) as f32, share(place) as f32];
            }
        }
        kernel
    }
}

/// What a Gaussian over the places up to `radius` on each side of its middle
/// weighs each by, for it to add the variance of `sigma`: it is wider than
/// that sigma by what cutting it there and summing it over whole places takes
/// from its variance, so that the blur draws the sigma asked for (ADR-0506
/// §2).
fn shares(sigma: f64, radius: u32) -> impl Fn(u32) -> f64 {
    let weight = |place: u32, fall: f64| (-0.5 * f64::from(place * place) * fall).exp();
    let wanted = sigma * sigma;
    // `fall` is the inverse of the Gaussian's variance, and Newton's step is
    // on the logarithm of the variance it draws, which is close to a line at
    // both ends of the range: seven steps reach f32 precision for every sigma
    // an axis leaves. A radius of zero leaves the middle place alone.
    let mut fall = 1.0 / wanted;
    let steps = if radius == 0 { 0 } else { 7 };
    for _ in 0..steps {
        let (mut total, mut second, mut fourth) = (1.0, 0.0, 0.0);
        for place in 1..=radius {
            let square = f64::from(place * place);
            let both = 2.0 * weight(place, fall);
            total += both;
            second += both * square;
            fourth += both * square * square;
        }
        let drawn = second / total;
        let slope = -0.5 * (fourth / second - drawn);
        fall -= (drawn / wanted).ln() / slope;
    }
    let total = 1.0 + 2.0 * (1..=radius).map(|place| weight(place, fall)).sum::<f64>();
    move |place| match place {
        0 => 1.0 / total,
        _ if place <= radius => weight(place, fall) / total,
        _ => 0.0,
    }
}

/// What a pass gives the shader beside its map.
struct Drawn<'a> {
    label: &'static str,
    pipeline: &'a wgpu::RenderPipeline,
    kernel: Kernel,
    direction: [f32; 2],
    /// The texels of its source it reads past its own along each axis.
    reach: [f32; 2],
}

impl<'a> Drawn<'a> {
    /// `pass` of `plan`.
    fn of(pass: &BlurPass, plan: &BlurPlan, pipeline: &'a BlurPipeline) -> Self {
        let resized = |label, pipeline, reach| Self {
            label,
            pipeline,
            kernel: Kernel::NONE,
            direction: [0.0; 2],
            reach,
        };
        let gaussian = |label, kernel, direction: [f64; 2], reach: [f64; 2]| {
            #[expect(
                clippy::cast_possible_truncation,
                reason = "a step of at most a texel, and a few thousand texels"
            )]
            let [direction, reach] =
                [direction, reach].map(|along| along.map(|along| along as f32));
            Self {
                label,
                pipeline: &pipeline.gauss,
                kernel,
                direction,
                reach,
            }
        };
        let along = |axis: BlurAxis| Kernel::paired(axis.sigma(), axis.radius());
        let [across, down] = plan.kernel().axes();
        match pass.step {
            BlurStep::Halve => {
                let (scale, _) = pass.target.onto(pass.source);
                let reach = scale.map(|scale| if scale > 1.0 { HALVE_OFFSET } else { 0.0 });
                resized("Blur Halve", &pipeline.halve, reach)
            }
            BlurStep::Double => resized("Blur Double", &pipeline.double, [0.0; 2]),
            BlurStep::Across => gaussian(
                "Blur Across",
                along(across),
                [1.0, 0.0],
                [f64::from(across.radius()), 0.0],
            ),
            BlurStep::Down => gaussian(
                "Blur Down",
                along(down),
                [0.0, 1.0],
                [0.0, f64::from(down.radius())],
            ),
            BlurStep::Along(step) => {
                let line = (plan.kernel().line())
                    .expect("BUG: a pass along a line is planned from the kernel's line");
                gaussian(
                    "Blur Along",
                    Kernel::along(step),
                    line.direction(),
                    line.reach_of(step),
                )
            }
        }
    }
}

/// The GPU borrows one blur's passes encode through.
pub(crate) struct BlurEncoder<'a> {
    pub(crate) pipeline: &'a BlurPipeline,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) encoder: &'a mut crate::device::encoder::FrameEncoder,
}

/// Where a pass reads and writes in textures that other blurs share.
#[derive(Clone, Copy)]
struct Shared {
    /// Where its source begins, and the size of the texture around it.
    source_at: [u32; 2],
    source_size: (u32, u32),
    /// Where its target begins.
    target_at: [u32; 2],
}

/// What the shader reads for pass `index` of `plan`, drawn as `drawn`. Where it is `shared`, no read
/// leaves its own part of the source.
fn uniforms(
    plan: &BlurPlan,
    index: usize,
    drawn: &Drawn<'_>,
    shared: Option<Shared>,
) -> blur::BlurUniforms {
    let pass = &plan.passes()[index];
    let (scale, mut origin) = pass.target.onto(pass.source);
    let (width, height) = pass.source.size();
    let interior_of = |[left, top, right, bottom]: [f32; 4]| {
        let reach = drawn.reach;
        [
            left + 0.5 + reach[0],
            top + 0.5 + reach[1],
            right - 0.5 - reach[0],
            bottom - 0.5 - reach[1],
        ]
    };
    // Only the first pass reads the input, whose content the tile mode extends. The rest find every
    // place on their source, past whose edge its last texel stands for all beyond it: the sampler
    // clamps to the edge of a texture, and the shader to that of a part of one.
    let mut content = plan.content();
    let mut tile_mode = plan.tile_mode();
    let size = shared.map_or((width, height), |shared| shared.source_size);
    if let Some(shared) = shared {
        let [across, down] = shared.source_at.map(|at| at as f32);
        if index == 0 {
            let [left, top, right, bottom] = content;
            content = [left + across, top + down, right + across, bottom + down];
        } else {
            content = [across, down, across + width as f32, down + height as f32];
            tile_mode = TileMode::Clamp;
        }
        for axis in 0..2 {
            origin[axis] +=
                shared.source_at[axis] as f32 - shared.target_at[axis] as f32 * scale[axis];
        }
    }
    let interior = if index == 0 || shared.is_some() {
        interior_of(content)
    } else {
        [f32::MIN, f32::MIN, f32::MAX, f32::MAX]
    };
    blur::BlurUniforms::new(
        scale,
        origin,
        content,
        interior,
        [1.0 / size.0 as f32, 1.0 / size.1 as f32],
        drawn.direction,
        encode_tile_mode(tile_mode),
        u32::from(drawn.kernel.is_far),
        drawn.kernel.centre,
        0.0,
        drawn
            .kernel
            .taps
            .map(|[offset, weight]| [offset, weight, 0.0, 0.0]),
    )
}

/// Encodes the passes of `plan` over `source` into `targets`, one a pass in
/// its order, and returns what the last one holds.
pub(crate) fn apply_blur(
    plan: &BlurPlan,
    source: &wgpu::TextureView,
    targets: &[PassTarget],
    gpu: BlurEncoder<'_>,
) -> Texels {
    assert_eq!(
        targets.len(),
        plan.passes().len(),
        "BUG: a blur's caller binds one target per pass of its plan"
    );
    let BlurEncoder {
        pipeline,
        uniform_pool,
        device,
        encoder,
    } = gpu;
    uniform_pool.begin_batch();
    let mut read = source;
    for (index, (pass, target)) in plan.passes().iter().zip(targets).enumerate() {
        let drawn = Drawn::of(pass, plan, pipeline);
        let uniform = uniforms(plan, index, &drawn, None);
        encode_single_source_filter(
            SingleSourceFilterPass {
                label: drawn.label,
                pipeline: drawn.pipeline,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: read,
                target,
            },
            uniform_pool,
            device,
            encoder,
        );
        read = &target.view;
    }
    uniform_pool.end_batch();
    plan.result()
}

/// Encodes the passes of the blurs `graph` lowered as `stage`, each into its texture with a tile for
/// every blur that has a part in it.
pub(crate) fn apply_blurs(graph: &FrameGraph, stage: Option<StageId>, gpu: BlurEncoder<'_>) {
    let BlurEncoder {
        pipeline,
        uniform_pool,
        device,
        encoder,
    } = gpu;
    let BlurStage {
        inputs,
        tiles,
        sheets,
    } = graph.blurs(stage);
    uniform_pool.begin_batch();
    let first_of = |pass: u32| sheets.partition_point(|sheet| sheet.pass < pass);
    for (at, sheet) in sheets.iter().enumerate() {
        let index = sheet.pass as usize;
        let number = (at - first_of(sheet.pass)) as u32;
        let mut draws = SmallVec::<[_; 4]>::new();
        for tile in tiles
            .iter()
            .filter(|tile| (tile.places.get(index)).is_some_and(|place| place.sheet == number))
        {
            let (source, source_at) = match sheet.pass.checked_sub(1) {
                None => (inputs[tile.input as usize], tile.input_at),
                Some(before) => {
                    let place = tile.places[index - 1];
                    let sheet = &sheets[first_of(before) + place.sheet as usize];
                    (sheet.step(), place.at)
                }
            };
            let source = graph.target(source);
            let pass = &tile.plan.passes()[index];
            let drawn = Drawn::of(pass, &tile.plan, pipeline);
            let size = source.texture.size();
            let shared = Shared {
                source_at,
                source_size: (size.width, size.height),
                target_at: tile.places[index].at,
            };
            let uniform = uniforms(&tile.plan, index, &drawn, Some(shared));
            let bind_group = single_source_bind_group(
                device,
                drawn.label,
                &pipeline.bind_group_layout,
                &uniform_pool.alloc(cast_slice(&[uniform])),
                &source.view,
                &pipeline.sampler,
            );
            let [left, top] = shared.target_at;
            let (width, height) = pass.target.size();
            let written = TexelRect::try_new(left, top, width, height)
                .expect("BUG: a pass of a blur writes a texel at least");
            draws.push((drawn.label, drawn.pipeline, bind_group, written));
        }
        let Some(&(label, ..)) = draws.first() else {
            continue;
        };
        encoder.count_bind_group_creations(draws.len() as u64);
        let target = graph.target(sheet.step());
        let mut pass = encoder.begin_named_pass(
            label,
            &wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: target.ops,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            },
        );
        // The triangle over all of clip space covers its tile and no more.
        for (_, pipeline, bind_group, written) in &draws {
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind_group, &[]);
            pass.set_viewport_rect(*written);
            pass.set_scissor(*written);
            pass.draw(0..3, 0..1);
        }
    }
    uniform_pool.end_batch();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The weights of a kernel texel by texel, from its middle outward.
    fn texels(kernel: &Kernel) -> Vec<f64> {
        let mut weights = vec![f64::from(kernel.centre)];
        for [offset, weight] in kernel.taps {
            let (offset, weight) = (f64::from(offset), f64::from(weight));
            let share = offset.fract();
            weights.extend([weight * (1.0 - share), weight * share]);
        }
        weights
    }

    /// The shader's own copies of the numbers a pass is planned and weighed
    /// by.
    #[test]
    fn the_shader_reads_the_taps_the_plan_counts() {
        let shader = crate::shaders::BLUR.wgsl();
        for constant in [
            format!("const NEAR_TAPS: i32 = {NEAR_TAPS};"),
            format!("const ALL_TAPS: i32 = {ALL_TAPS};"),
            format!("const HALVE_OFFSET: f32 = {HALVE_OFFSET};"),
        ] {
            assert!(shader.contains(&constant), "{constant}");
        }
    }

    /// The kernel of every sigma sums to one, falls from its middle outward
    /// and has the variance the axis asks of it: cut at three sigma and not
    /// widened, it would have 97% of it.
    #[test]
    fn a_kernel_has_the_variance_its_axis_asks_for() {
        let mut sigma = 0.07_f64;
        while sigma < BlurAxis::MAX_SIGMA {
            let axis = BlurAxis::of(sigma);
            let weights = texels(&Kernel::paired(axis.sigma(), axis.radius()));
            let total = weights[0] + 2.0 * weights[1..].iter().sum::<f64>();
            let variance = 2.0
                * weights
                    .iter()
                    .enumerate()
                    .map(|(texel, weight)| weight * (texel * texel) as f64)
                    .sum::<f64>();
            assert!((total - 1.0).abs() < 1e-6, "sigma {sigma}: sums to {total}");
            assert!(
                weights.windows(2).all(|pair| pair[0] >= pair[1] - 1e-9),
                "sigma {sigma}: {weights:?}"
            );
            assert!(
                (variance.sqrt() / axis.sigma() - 1.0).abs() < 1e-4,
                "sigma {sigma}: {axis:?} draws {}",
                variance.sqrt()
            );
            sigma *= 1.003;
        }
    }
}
