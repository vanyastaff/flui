//! The passes of a Gaussian blur over an offscreen (ADR-0504).
//!
//! `record::blur_plan` decides what each pass reads and writes, and
//! `flui_painting::paint::BlurAxis` how often an axis is halved and what
//! sigma is left. Here each pass gets its weights and is encoded into the
//! target the frame graph bound to it, for a layer's filter and a backdrop
//! alike (ADR-0429).

use bytemuck::cast_slice;
use flui_painting::paint::{BlurAxis, TileMode};

pub(crate) use pipeline::BlurPipeline;

use crate::{
    filters::pass::{SingleSourceFilterPass, encode_single_source_filter},
    graph::PassTarget,
    record::blur_plan::{ALL_TAPS, BlurPlan, BlurStep, NEAR_TAPS, Texels},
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

/// The taps of a Gaussian pass: its middle texel, and on each side a
/// bilinear fetch for every two texels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Kernel {
    centre: f32,
    /// How far from the middle a tap reads, and what it weighs. A tap past
    /// the kernel weighs nothing.
    taps: [[f32; 2]; ALL_TAPS as usize],
}

impl Kernel {
    /// The kernel that adds the variance of `axis`'s sigma: a Gaussian over
    /// the texels of its radius, wider than that sigma by what cutting it
    /// there and summing it over whole texels takes from its variance, so
    /// that the blur draws the sigma asked for (ADR-0504 §2).
    fn of(axis: BlurAxis) -> Self {
        let mut kernel = Self {
            centre: 1.0,
            taps: [[0.0; 2]; ALL_TAPS as usize],
        };
        if axis.radius() == 0 {
            return kernel;
        }
        let radius = axis.radius();
        let weight = |texel: u32, fall: f64| (-0.5 * f64::from(texel * texel) * fall).exp();
        // `fall` is the inverse of the Gaussian's variance, and Newton's step
        // is on the logarithm of the variance it draws, which is close to a
        // line at both ends of the range: seven steps reach f32 precision for
        // every sigma an axis leaves.
        let wanted = axis.sigma() * axis.sigma();
        let mut fall = 1.0 / wanted;
        for _ in 0..7 {
            let (mut total, mut second, mut fourth) = (1.0, 0.0, 0.0);
            for texel in 1..=radius {
                let square = f64::from(texel * texel);
                let both = 2.0 * weight(texel, fall);
                total += both;
                second += both * square;
                fourth += both * square * square;
            }
            let drawn = second / total;
            let slope = -0.5 * (fourth / second - drawn);
            fall -= (drawn / wanted).ln() / slope;
        }
        let total = 1.0 + 2.0 * (1..=radius).map(|texel| weight(texel, fall)).sum::<f64>();
        let share = |texel: u32| {
            if texel <= radius {
                weight(texel, fall) / total
            } else {
                0.0
            }
        };
        #[expect(
            clippy::cast_possible_truncation,
            reason = "weights and offsets the shader takes as f32"
        )]
        {
            kernel.centre = (1.0 / total) as f32;
            for (tap, near) in kernel.taps.iter_mut().zip((1..=radius).step_by(2)) {
                let (one, two) = (share(near), share(near + 1));
                *tap = [
                    (f64::from(near) + two / (one + two)) as f32,
                    (one + two) as f32,
                ];
            }
        }
        kernel
    }
}

/// The GPU borrows one blur's passes encode through.
pub(crate) struct BlurEncoder<'a> {
    pub(crate) pipeline: &'a BlurPipeline,
    pub(crate) uniform_pool: &'a mut UniformPool,
    pub(crate) profiler: &'a mut crate::device::timestamps::PassScopeSeat,
    pub(crate) device: &'a wgpu::Device,
    pub(crate) encoder: &'a mut crate::device::encoder::FrameEncoder,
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
        profiler,
        device,
        encoder,
    } = gpu;
    let axes = plan.axes();

    uniform_pool.begin_batch();
    let mut read = source;
    for (index, (pass, target)) in plan.passes().iter().zip(targets).enumerate() {
        let unblurred = Kernel::of(BlurAxis::of(0.0));
        let (label, pipeline_of_step, kernel, direction, radius) = match pass.step {
            BlurStep::Halve => ("Blur Halve", &pipeline.halve, unblurred, [0.0; 2], 0),
            BlurStep::Across => (
                "Blur Across",
                &pipeline.gauss,
                Kernel::of(axes[0]),
                [1.0, 0.0],
                axes[0].radius(),
            ),
            BlurStep::Down => (
                "Blur Down",
                &pipeline.gauss,
                Kernel::of(axes[1]),
                [0.0, 1.0],
                axes[1].radius(),
            ),
            BlurStep::Double => ("Blur Double", &pipeline.double, unblurred, [0.0; 2], 0),
        };
        let (scale, origin) = pass.target.onto(pass.source);
        // Only the first pass reads the input, whose content the tile mode
        // extends; the rest find every place on their source.
        let interior = if index == 0 {
            let reach = [0, 1].map(|axis: usize| match pass.step {
                BlurStep::Halve if scale[axis] > 1.0 => HALVE_OFFSET,
                BlurStep::Halve | BlurStep::Double => 0.0,
                #[expect(clippy::cast_precision_loss, reason = "at most ten texels")]
                BlurStep::Across | BlurStep::Down => direction[axis] * radius as f32,
            });
            let [left, top, right, bottom] = plan.content();
            [
                left + 0.5 + reach[0],
                top + 0.5 + reach[1],
                right - 0.5 - reach[0],
                bottom - 0.5 - reach[1],
            ]
        } else {
            [f32::MIN, f32::MIN, f32::MAX, f32::MAX]
        };
        let (width, height) = pass.source.size();
        #[expect(
            clippy::cast_precision_loss,
            reason = "a texture's side is far under 2^24 texels"
        )]
        let texel = [1.0 / width as f32, 1.0 / height as f32];
        let uniform = blur::BlurUniforms::new(
            scale,
            origin,
            plan.content(),
            interior,
            texel,
            direction,
            encode_tile_mode(plan.tile_mode()),
            u32::from(radius > 2 * NEAR_TAPS),
            kernel.centre,
            0.0,
            kernel
                .taps
                .map(|[offset, weight]| [offset, weight, 0.0, 0.0]),
        );
        encode_single_source_filter(
            SingleSourceFilterPass {
                label,
                pipeline: pipeline_of_step,
                bind_group_layout: &pipeline.bind_group_layout,
                sampler: &pipeline.sampler,
                uniform_bytes: cast_slice(&[uniform]),
                source: read,
                target,
                timestamp_writes: profiler.pass_writes(label),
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
        for constant in [
            format!("const NEAR_TAPS: i32 = {NEAR_TAPS};"),
            format!("const ALL_TAPS: i32 = {ALL_TAPS};"),
            format!("const HALVE_OFFSET: f32 = {HALVE_OFFSET};"),
        ] {
            assert!(crate::shaders::BLUR.contains(&constant), "{constant}");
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
            let weights = texels(&Kernel::of(axis));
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
