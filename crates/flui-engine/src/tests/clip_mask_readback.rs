//! The coverage `clip_mask.wgsl` resolves, read back beside the count of the
//! samples that pass.

use std::sync::Arc;

use super::{
    clip_tape::{Sequence, Tape, points, tape_passes},
    support::{readback_texels, try_test_device_and_queue},
};
use crate::{
    device::{domain::DeviceDomain, encoder::FrameEncoder, pipeline_device::PipelineSource},
    replay::clip_mask::ClipMaskPipeline,
    resources::GpuResources,
};

/// The most a mask pixel read back may differ from its count, of 255: two of
/// its 64 samples. The shader steps from sample to sample and multiplies by
/// one over a radius where the count maps each sample and divides, and a
/// device may fuse products, so a sample within a rounding of an edge may fall
/// either way.
const ROUNDED: f32 = 8.5;

/// What an exact mask may differ by: the rounding of one share to a byte.
const EXACT: f32 = 0.51;

/// Resolves each tape and compares each pixel with the count of its samples,
/// and answers how many pixels an edge crosses.
fn compare(tapes: impl Iterator<Item = Tape>, most: f32) -> Option<usize> {
    let (device, queue) = try_test_device_and_queue("clip mask coverage")?;
    let pipeline = ClipMaskPipeline::new(&device);
    let domain = DeviceDomain::new(Arc::clone(&device), Arc::clone(&queue));
    let mut partial = 0;
    for (case, tape) in tapes.enumerate() {
        let mut resources = GpuResources::new(Arc::clone(&domain));
        let mut encoder = FrameEncoder::new(&device, None);
        let mask = pipeline
            .prepare(
                PipelineSource::default().ahead(&device),
                &mut resources,
                &mut encoder,
                &tape.nodes,
                &tape.edges,
                tape.mapping,
                usize::MAX,
            )
            .expect("a small mask is admitted");
        resources.uniform_pool_mut().flush();
        queue.submit(encoder.finish());
        let [width, height, ..] = tape.mapping.extent_counts;
        let read = readback_texels(&device, &queue, mask.texture.texture(), width, height, 1);
        for (index, read) in read.into_iter().enumerate() {
            let (x, y) = (index as u32 % width, index as u32 / width);
            let points = points(&tape, x, y);
            let passed = points.iter().filter(|at| tape_passes(&tape, **at)).count();
            let expected = passed as f32 / points.len() as f32 * 255.0;
            assert!(
                (f32::from(read) - expected).abs() <= most,
                "case {case}, pixel ({x}, {y}): {read} for {passed} samples of {}",
                points.len()
            );
            partial += usize::from(read > 0 && read < 255);
        }
    }
    Some(partial)
}

/// Every pixel of a mask holds the share of its samples that every node
/// passes, whatever the shader answers for the pixel as a whole: over random
/// tapes of rectangles, rounded rectangles, superellipses and paths of either
/// fill rule, hard and antialiased, intersected and subtracted, each turned,
/// sheared or scaled in its own space, over a mask that is itself mapped.
///
/// Red-check: with a pixel whose centre is inside a curve taken for a pixel
/// inside it, with the box of its samples half as wide, with the samples of
/// one node not cut by those of the next, with a corner picked by the quarter
/// of the box a point lies in, with the second word of nodes left out, or with
/// an edge tested against the height of the box alone, some pixel differs.
#[test]
fn a_pixel_of_a_mask_holds_the_share_of_its_samples_that_pass() {
    let mut next = Sequence(0x9e37_79b9_7f4a_7c15);
    let Some(partial) = compare((0..300).map(|case| next.tape(case)), ROUNDED) else {
        return;
    };
    assert!(partial > 2000, "{partial} pixels an edge crosses");
}

/// A sample that lies on an edge or a vertex counts for one side of it: the
/// left and top edges of a rectangle hold it and the right and bottom do not,
/// and a contour's edge holds its upper end and not its lower.
///
/// Red-check: with either end of an edge's height closed the other way, or
/// with a rectangle closed at its right and bottom, some pixel differs.
#[test]
fn a_sample_on_an_edge_counts_for_one_side_of_it() {
    let mut next = Sequence(0x2545_f491_4f6c_dd1d);
    let Some(partial) = compare((0..80).map(|_| next.tape_on_samples()), EXACT) else {
        return;
    };
    assert!(partial > 2000, "{partial} pixels an edge crosses");
}
