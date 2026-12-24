//! Which way the fills of a frame are drawn (ADR-0515): all as tiles while
//! their pieces cost less than a four-sample pass, all from triangles past
//! that, and the image of the triangles is the one a fill recorded as a mesh
//! gives.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{Layer, LayerTree, OpacityLayer, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{Clip, Paint, Path, PathFillType},
    styling::Color,
};

use super::path_tiles_readback::{Bench, polygon};
use crate::painter::FramePainter;

/// Copies whose tiles list more than any frame of this size may.
const MANY: u32 = 100;
/// Copies whose tiles list less.
const FEW: u32 = 6;

/// A star of `points` points around `(cx, cy)`: it starts away from the origin
/// of its space.
fn star(points: u32, cx: f64, cy: f64, radius: f64) -> Path {
    let corners: Vec<(f64, f64)> = (0..2 * points)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::PI / f64::from(points);
            let radius = if corner % 2 == 0 {
                radius
            } else {
                radius * 0.6
            };
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .collect();
    polygon(&corners, PathFillType::NonZero)
}

fn place(copy: u32) -> Offset<f64> {
    Offset::new(
        f64::from(copy % 10) * 11.3,
        f64::from(copy / 10 % 10) * 10.7,
    )
}

/// `copies` of a star of 40 points in turn with a wedge, turned and scaled.
fn draw(painter: &mut FramePainter, copies: u32, shares_edges: bool) {
    let shapes = [
        star(40, 9.5, 21.25, 6.0),
        polygon(
            &[(3.5, 15.0), (14.0, 18.5), (6.0, 26.0)],
            PathFillType::NonZero,
        ),
    ];
    for copy in 0..copies {
        painter.save();
        painter.translate(place(copy));
        painter.rotate(0.35);
        painter.scale(1.25, 0.9);
        painter.draw_path(
            &shapes[usize::from(copy % 5 == 4)],
            &Paint::fill(Color::rgba(40 + copy as u8, 200, 90, 180))
                .with_shared_edges(shares_edges),
        );
        painter.restore();
    }
}

/// The largest difference of a channel, and how many pixels differ.
fn difference(one: &[[u8; 4]], other: &[[u8; 4]]) -> (u8, usize) {
    let most = |a: &[u8; 4], b: &[u8; 4]| (0..4).map(|at| a[at].abs_diff(b[at])).max();
    let worst = one.iter().zip(other).map(|(a, b)| most(a, b).unwrap_or(0));
    (
        worst.clone().max().unwrap_or(0),
        worst.filter(|&by| by > 0).count(),
    )
}

/// A few fills are tiles in one sample. Past the bound every fill of the
/// frame comes from triangles, the wedge too, which lists three pieces; the
/// image is that of fills recorded as meshes. The next frame decides anew.
#[test]
fn a_frame_draws_its_fills_one_way() {
    let Some(mut bench) = Bench::new("fills of a frame") else {
        return;
    };
    let (work, few) = bench.frame(|painter| draw(painter, FEW, false));
    assert_eq!(work.multisample_passes, 0, "{work:?}");

    let (work, many) = bench.frame(|painter| draw(painter, MANY, false));
    assert_eq!(work.multisample_passes, 1, "{work:?}");
    let (meshes, expected) = bench.frame(|painter| draw(painter, MANY, true));
    assert_eq!(meshes.multisample_passes, 1);
    let (by, pixels) = difference(&many, &expected);
    assert!(by <= 1, "{pixels} pixels differ, by up to {by}");

    let (work, again) = bench.frame(|painter| draw(painter, FEW, false));
    assert_eq!(work.multisample_passes, 0, "{work:?}");
    assert!(again == few, "the frame after draws its tiles as before");
}

/// A copy the scissor cuts away costs nothing, and does not count.
#[test]
fn a_fill_the_scissor_hides_does_not_count() {
    let Some(mut bench) = Bench::new("hidden fills of a frame") else {
        return;
    };
    let (work, _) = bench.frame(|painter| {
        painter.save();
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 24.0, 24.0), Clip::HardEdge);
        draw(painter, MANY, false);
        painter.restore();
    });
    assert_eq!(work.multisample_passes, 0, "{work:?}");
}

/// The fills of a layer count and are settled with the rest, and a recording
/// kept between frames, which holds tiles, is drawn from triangles in every
/// frame past the bound: with the mesh on the GPU, as a star of 300 corners
/// has it from its second frame on, and without.
#[test]
fn a_kept_recording_in_a_layer_is_settled_in_every_frame() {
    let Some(mut bench) = Bench::new("kept fills of a layer") else {
        return;
    };
    let scene = |points: u32, copies: u32, shares_edges: bool| {
        let star = star(points, 9.5, 21.25, 6.0);
        let mut canvas = Canvas::new();
        for copy in 0..copies {
            canvas.save();
            let Offset { dx, dy } = place(copy);
            canvas.translate(dx, dy);
            canvas.draw_path(
                &star,
                &Paint::fill(Color::rgb(230, 40, 60)).with_shared_edges(shares_edges),
            );
            canvas.restore();
        }
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let root = tree.root();
        let layer = tree.push_child(root, Layer::from(OpacityLayer::new(0.5)));
        tree.push_child(layer, Layer::from(PictureLayer::new(canvas.finish())));
        Scene::new(tree)
    };
    let frame = |bench: &mut Bench, scene: &Scene| {
        let mut hits = 0;
        let (work, pixels) = bench.frame(|painter| {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
            hits = crate::layers::walk::record_scene(
                scene.version(),
                None,
                crate::record::cache::CachePolicy::Enabled,
                &mut dispatcher,
            )
            .expect("scene records")
            .recording_cache_hits;
        });
        (work, pixels, hits)
    };
    for points in [40, 150] {
        let (work, ..) = frame(&mut bench, &scene(points, 2, false));
        assert_eq!(work.multisample_passes, 0, "{points} points: {work:?}");
        let (_, expected, _) = frame(&mut bench, &scene(points, MANY, true));
        let kept = scene(points, MANY, false);
        let mut hit = false;
        for at in 0..5 {
            let (work, pixels, hits) = frame(&mut bench, &kept);
            hit |= hits > 0;
            assert!(work.multisample_passes > 0, "{points} points, frame {at}");
            let (by, count) = difference(&pixels, &expected);
            assert!(
                by <= 1,
                "{points} points, frame {at}: {count} pixels differ, by up to {by}"
            );
        }
        assert!(hit, "{points} points: the recording is kept");
    }
}

/// A partial frame weighs only what it redraws, so it draws its fills as the
/// frame that drew the whole image did: a scene redrawn in part keeps every
/// pixel, on either route.
#[test]
fn a_partial_frame_draws_its_fills_as_the_image_was_drawn() {
    use crate::frame::damage::FramePlan;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    for copies in [FEW, MANY] {
        let star = star(40, 9.5, 21.25, 6.0);
        let mut canvas = Canvas::new();
        for copy in 0..copies {
            canvas.save();
            let Offset { dx, dy } = place(copy);
            canvas.translate(dx, dy);
            canvas.draw_path(&star, &Paint::fill(Color::rgb(230, 40, 60)));
            canvas.restore();
        }
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let root = tree.root();
        tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
        let scene = Scene::new(tree);

        let mut capture = renderer.retained_capture((128, 128)).expect("capture");
        // The second frame is the first drawn into the retained image.
        for _ in 0..2 {
            capture.mark_dirty(Rect::from_ltrb(0.0, 0.0, 1.0, 1.0));
            capture.render_scene(&scene).expect("a whole frame renders");
        }
        assert_eq!(capture.last_plan(), Some(FramePlan::RetainedFull));
        let whole = capture.read_rgba().expect("readback");
        let passes = capture.counters().gpu.multisample_passes;
        assert_eq!(passes > 0, copies == MANY, "{copies} copies");

        capture.mark_dirty(Rect::from_ltrb(4.0, 16.0, 40.0, 40.0));
        capture
            .render_scene(&scene)
            .expect("a partial frame renders");
        assert!(
            matches!(capture.last_plan(), Some(FramePlan::RetainedPartial(_))),
            "{:?}",
            capture.last_plan()
        );
        let after = capture.read_rgba().expect("readback");
        assert!(after == whole, "{copies} copies: the redrawn part changed");
    }
}
