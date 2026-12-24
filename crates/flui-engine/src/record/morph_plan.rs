//! The passes that dilate or erode a picture.
//!
//! The extreme of a window of texels is the extreme of the extremes of windows
//! that cover it, however they overlap. So a pass takes a few samples a window
//! of the pass before it apart, and its own window is as many times wider: an
//! axis costs the logarithm of its radius in samples, where one pass over the
//! whole window costs twice the radius. The Gaussian of a blur has no such
//! split, and takes [`BlurPlan`](super::blur_plan::BlurPlan)'s.

use flui_painting::paint::MAX_MORPHOLOGY_RADIUS;
use smallvec::SmallVec;

/// The most samples a pass takes. One pass serves a radius of up to 5, two up
/// to 60 and three up to the greatest, whose window of 1025 texels three passes
/// of ten samples fall short of.
const MAX_SAMPLES: u32 = 11;

/// The passes an axis takes at the greatest radius.
const AXIS_PASSES: u32 = 3;

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "MAX_MORPHOLOGY_RADIUS is a small whole number"
)]
const WIDEST: u32 = 2 * MAX_MORPHOLOGY_RADIUS as u32 + 1;

const _: () = assert!(MAX_SAMPLES.pow(AXIS_PASSES) >= WIDEST);

/// One pass: the extreme of samples along an axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MorphPass {
    /// Along x, or down.
    pub(crate) down: bool,
    /// The first sample's place, in texels from the one written.
    pub(crate) first: i32,
    /// From each sample to the next, but to the last.
    pub(crate) apart: i32,
    /// The last sample's place, `apart` from the one before it or less.
    pub(crate) last: i32,
    /// How many samples it takes, one at least.
    pub(crate) samples: u32,
}

/// The passes of a morphology of one radius along each axis.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MorphPlan {
    passes: SmallVec<[MorphPass; 2 * AXIS_PASSES as usize]>,
}

impl MorphPlan {
    /// The passes of a kernel of `radius` device pixels across and down, each
    /// rounded up to whole texels and cut at [`MAX_MORPHOLOGY_RADIUS`]. An
    /// axis with no radius takes no pass, and a kernel of one texel the one
    /// that copies it.
    pub(crate) fn new(radius: [f32; 2]) -> Self {
        let mut passes = SmallVec::new();
        for (down, radius) in [(false, radius[0]), (true, radius[1])] {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a whole number from zero to MAX_MORPHOLOGY_RADIUS"
            )]
            let radius = f64::from(radius).ceil().clamp(0.0, MAX_MORPHOLOGY_RADIUS) as u32;
            along(down, 2 * radius + 1, &mut passes);
        }
        if passes.is_empty() {
            passes.push(MorphPass {
                down: false,
                first: 0,
                apart: 0,
                last: 0,
                samples: 1,
            });
        }
        Self { passes }
    }

    pub(crate) fn passes(&self) -> &[MorphPass] {
        &self.passes
    }

    /// The samples of all its passes for one texel of the result.
    pub(crate) fn samples(&self) -> usize {
        self.passes.iter().map(|pass| pass.samples as usize).sum()
    }
}

/// Adds the passes whose window along one axis is `whole` texels around the
/// one written, an odd number of them.
fn along(down: bool, whole: u32, passes: &mut SmallVec<[MorphPass; 2 * AXIS_PASSES as usize]>) {
    // The window so far, and its texels before the one written.
    let (mut width, mut before) = (1_u32, 0_u32);
    while width < whole {
        let times = whole.div_ceil(width);
        let samples = even_share(times);
        let wider = (width * samples).min(whole);
        let wider_before = (wider - 1) / 2;
        let offset = |texels: u32| i32::try_from(texels).expect("BUG: a window is at most WIDEST");
        let first = offset(before) - offset(wider_before);
        passes.push(MorphPass {
            down,
            first,
            apart: offset(width),
            last: first + offset(wider - width),
            samples,
        });
        (width, before) = (wider, wider_before);
    }
}

/// The samples of the next pass of a window still to grow `times` as wide:
/// the least that let the fewest passes finish it, each taking as many.
fn even_share(times: u32) -> u32 {
    let left = (1..=AXIS_PASSES)
        .find(|&passes| MAX_SAMPLES.pow(passes) >= times)
        .expect("BUG: AXIS_PASSES passes cover the widest window");
    (2..MAX_SAMPLES)
        .find(|samples| samples.pow(left) >= times)
        .unwrap_or(MAX_SAMPLES)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The texels one axis' passes read for the texel at zero, by place.
    fn window(plan: &MorphPlan, down: bool) -> Vec<i32> {
        let mut read = vec![0];
        for pass in plan.passes().iter().filter(|pass| pass.down == down) {
            let samples = pass.samples.cast_signed();
            let places = (0..samples).map(|at| (pass.first + at * pass.apart).min(pass.last));
            read = places
                .flat_map(|place| read.iter().map(move |texel| texel + place))
                .collect();
            read.sort_unstable();
            read.dedup();
        }
        read
    }

    /// Every radius reads each texel of its window and none past it, in the
    /// fewest passes of eleven samples.
    #[test]
    fn a_plan_reads_its_window_and_no_more() {
        for radius in 0..=512_u16 {
            let plan = MorphPlan::new([f32::from(radius), f32::from(512 - radius)]);
            for (down, radius) in [(false, radius), (true, 512 - radius)] {
                let reach = i32::from(radius);
                assert_eq!(
                    window(&plan, down),
                    (-reach..=reach).collect::<Vec<_>>(),
                    "radius {radius}, down: {down}"
                );
                let along = plan.passes().iter().filter(|pass| pass.down == down);
                let fewest = match radius {
                    0 => 0,
                    1..=5 => 1,
                    6..=60 => 2,
                    _ => 3,
                };
                assert_eq!(along.clone().count(), fewest, "radius {radius}");
                for pass in along {
                    assert!(
                        (2..=11).contains(&pass.samples),
                        "radius {radius}: {pass:?}"
                    );
                }
            }
        }
    }

    /// What a plan costs a texel, against `2r + 1` samples an axis, and what a
    /// radius past the greatest, a fraction and none come to.
    #[test]
    fn a_plan_costs_the_logarithm_of_its_radius() {
        let samples = |radius: f32| MorphPlan::new([radius, radius]).samples();
        assert_eq!(
            [1.0, 5.0, 10.0, 60.0, 120.0, 512.0].map(samples),
            [6, 22, 20, 44, 38, 62]
        );
        assert_eq!(MorphPlan::new([1e9, 0.0]), MorphPlan::new([512.0, 0.0]));
        assert_eq!(MorphPlan::new([9.2, 0.0]), MorphPlan::new([10.0, 0.0]));
        let still = MorphPlan::new([0.0, 0.0]);
        assert_eq!((still.passes().len(), still.samples()), (1, 1));
    }
}
