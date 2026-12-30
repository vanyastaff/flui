//! A transform layer with a perspective row records one image-filter group
//! whose projective pass the frame graph lowers (ADR-0437).
use super::*;
use flui_foundation::geometry::Matrix4;
use flui_layer::TransformLayer;
use flui_painting::{paint::Paint, styling::Color};

use crate::{
    painter::TransformScope,
    pixel_space::AttachmentOrigin,
    record::command_ir::{DrawItem, ImageFilterPass},
};

const SIZE: (u32, u32) = (400, 300);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// A 200 x 100 card turned 55 degrees about Y under a camera 800 px away,
/// its centre at (200, 150).
fn turned_card() -> Matrix4 {
    let mut camera = Matrix4::identity();
    camera.m[11] = -1.0 / 800.0;
    Matrix4::translation(200.0, 150.0, 0.0)
        * camera
        * Matrix4::rotation_y(55.0_f64.to_radians())
        * Matrix4::translation(-100.0, -50.0, 0.0)
}

#[test]
fn a_projective_layer_records_a_supersampled_group_bounded_by_its_projected_corners() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Projective layer");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
    let matrix = turned_card();
    let scope = painter.open_transform_layer(&TransformLayer::at_rest(matrix));
    assert_eq!(scope, TransformScope::Projected);
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
        &Paint::fill(Color::RED),
    );
    painter.close_transform_layer(scope);
    painter.recording_result().expect("the frame records");
    painter.finish_current_segment();
    let mut items = std::mem::take(&mut painter.draw_order);
    let [DrawItem::Filter(op)] = items.as_mut_slice() else {
        panic!("one image-filter group is recorded");
    };
    let [ImageFilterPass::Projective(_)] = op.passes.as_slice() else {
        panic!("the group's one pass is projective");
    };

    let corners = [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (0.0, 100.0)]
        .map(|(x, y)| matrix.project_plane_point(x, y).expect("in front"));
    let low = corners.iter().fold((f64::INFINITY, f64::INFINITY), |l, c| {
        (l.0.min(c.0), l.1.min(c.1))
    });
    let high = corners
        .iter()
        .fold((f64::NEG_INFINITY, f64::NEG_INFINITY), |h, c| {
            (h.0.max(c.0), h.1.max(c.1))
        });
    let bounds = op.output_support;
    // The content's antialias fringe and the sampler's reach widen the box a little.
    for (edge, expected, outward) in [
        (bounds.left(), low.0, -1.0),
        (bounds.top(), low.1, -1.0),
        (bounds.right(), high.0, 1.0),
        (bounds.bottom(), high.1, 1.0),
    ] {
        let grown = (edge - expected) * outward;
        assert!(
            (0.0..=6.0).contains(&grown),
            "output {bounds:?} against the projected box {low:?}..{high:?}"
        );
    }
    // The near edge is magnified about 1.11 times, so the input is drawn
    // larger than the card's 200 x 100 device pixels.
    assert!(
        op.fb_dim.0 > 215 && op.fb_dim.1 > 107,
        "the input is supersampled: {:?}",
        op.fb_dim
    );

    painter
        .lower_frame_for_test(
            &mut items,
            crate::graph::frame::FrameAttachment {
                origin: AttachmentOrigin::ROOT,
                size: SIZE,
                backing: Some(SIZE),
            },
            FORMAT,
            8192,
        )
        .expect("the frame graph lowers the projective group");
    let [DrawItem::Filter(op)] = items.as_slice() else {
        panic!("the lowering keeps the group");
    };
    assert!(
        op.stage.is_some(),
        "the group is a stage of the frame graph"
    );
    painter.release_frame_graph_for_test();
}

/// A projected layer is drawn at one scale whatever part of it a clip or the damage of a partial
/// frame leaves: a patch at another scale would stand out of the picture around it.
///
/// Red-check: judge the magnification over `FramePainter::clip_bounds`.
///
/// ```diff
/// src/painter/projective.rs
/// -.largest_scale(viewport)
/// +.largest_scale(self.clip_bounds())
/// ```
#[test]
fn a_projective_layers_scale_does_not_follow_its_clip() {
    let map_under = |clip: Rect<f64>| {
        let (device, queue) = crate::tests::support::test_device_and_queue("Projective scale");
        let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
        painter.clip_rect(clip, flui_painting::paint::Clip::HardEdge);
        let scope = painter.open_transform_layer(&TransformLayer::at_rest(turned_card()));
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
            &Paint::fill(Color::RED),
        );
        painter.close_transform_layer(scope);
        painter.recording_result().expect("the frame records");
        painter.finish_current_segment();
        let [DrawItem::Filter(op)] = painter.draw_order.as_slice() else {
            panic!("one image-filter group is recorded under {clip:?}");
        };
        let [ImageFilterPass::Projective(pass)] = op.passes.as_slice() else {
            panic!("the group's one pass is projective");
        };
        pass.map
    };
    let whole = map_under(Rect::from_xywh(0.0, 0.0, 400.0, 300.0));
    // About the far edge, where the card is shown smaller than it is.
    let part = map_under(Rect::from_xywh(235.0, 140.0, 10.0, 10.0));
    assert_eq!(part, whole);
}

#[test]
fn a_layer_seen_edge_on_records_nothing_and_fails_nothing() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Edge-on layer");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
    // A camera over a plane whose x column is zero: every point lands on one line.
    let mut matrix = Matrix4::identity();
    matrix.m[0] = 0.0;
    matrix.m[3] = 0.001;
    let scope = painter.open_transform_layer(&TransformLayer::at_rest(matrix));
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
        &Paint::fill(Color::RED),
    );
    painter.close_transform_layer(scope);
    painter.recording_result().expect("the frame records");
    painter.finish_current_segment();
    assert!(
        painter.draw_order.is_empty(),
        "nothing is drawn for a plane folded onto a line"
    );
}

/// A canvas refuses every op under a perspective row (ADR-0465 §2), so a
/// command matrix that has one is a recording defect: a debug build stops on
/// it, and a release build draws nothing under it and records the frame.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "a command matrix has a perspective row")]
fn a_command_matrix_with_a_perspective_row_stops_a_debug_build() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Perspective command");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
    painter.save();
    painter.transform(&turned_card());
}

/// What a release build runs for a command matrix with a perspective row,
/// reached in every profile: `transform` is its debug check and then
/// `concat_command`.
#[test]
fn a_command_matrix_with_a_perspective_row_draws_nothing_past_the_debug_check() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Perspective command");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
    painter.save();
    painter.concat_command(&turned_card());
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 200.0, 100.0),
        &Paint::fill(Color::RED),
    );
    painter.restore();
    painter.recording_result().expect("the frame records");
    painter.finish_current_segment();
    assert!(
        painter.draw_order.is_empty(),
        "nothing is drawn under the collapsed transform"
    );
}

/// What a turned layer holds is drawn an even number of pixels off where its parent would draw it: a shader takes
/// its derivatives over the same quads of pixels, wherever the layer shows.
///
/// Red-check: round the move to whole pixels in `FramePainter::open_projection`.
///
/// ```diff
/// src/painter/projective.rs
/// -let origin = pivot + 2.0 * ((shown - pivot) / 2.0).round();
/// +let origin = pivot + (shown - pivot).round();
/// ```
#[test]
fn a_projective_layers_input_moves_by_an_even_number_of_pixels() {
    let (device, queue) = crate::tests::support::test_device_and_queue("Projective move");
    let mut painter = FramePainter::with_shared_device(device, queue, FORMAT, SIZE);
    for step in 0..8 {
        let place = Matrix4::translation(f64::from(step), f64::from(2 * step), 0.0);
        let layer = TransformLayer::at_rest(place * turned_card());
        let scope = painter.open_transform_layer(&layer);
        let origin = painter
            .state
            .current_transform_matrix()
            .transform_point(0.0, 0.0);
        painter.close_transform_layer(scope);
        assert_ne!(origin, (0.0, 0.0), "step {step}: the layer shows elsewhere");
        for along in <[f64; 2]>::from(origin) {
            let off = along / 2.0;
            assert!((off - off.round()).abs() < 1e-6, "step {step}: {origin:?}");
        }
    }
}
