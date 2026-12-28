//! Which way the fills of a frame are drawn (ADR-0515): all as tiles while
//! their pieces cost less than a four-sample pass, all from triangles past
//! that, and the image of the triangles is the one a fill recorded as a mesh
//! gives.

use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{Layer, LayerTree, OpacityLayer, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{Clip, Paint, Path, PathFillType, Shader, TileMode},
    styling::Color,
};

use super::path_tiles_readback::{Bench, polygon};
use crate::{painter::FramePainter, record::batches::FillRoute};

/// Copies whose tiles list more than any frame of this size may.
const MANY: u32 = 200;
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

/// Asserts that two images of the same triangles, placed by transforms that
/// round apart, are the same but for a sample here and there.
fn assert_same_triangles(one: &[[u8; 4]], other: &[[u8; 4]], what: &str) {
    let differ: Vec<u8> = one
        .iter()
        .zip(other)
        .map(|(a, b)| (0..4).map(|at| a[at].abs_diff(b[at])).max().unwrap_or(0))
        .filter(|&by| by > 1)
        .collect();
    assert!(
        differ.len() <= 4 && differ.iter().all(|&by| by <= 64),
        "{what}: pixels differ by {differ:?}"
    );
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
    assert_same_triangles(&many, &expected, "past the bound");

    let (work, again) = bench.frame(|painter| draw(painter, FEW, false));
    assert_eq!(work.multisample_passes, 0, "{work:?}");
    assert!(again == few, "the frame after draws its tiles as before");
}

/// Past the bound the copies of a shape are instances of one mesh on the GPU,
/// and small shapes drawn once are one draw together: a warm frame of 256 stars
/// and 40 wedges, no two alike, is two draws, and uploads no star again.
#[test]
fn fills_from_triangles_are_few_draws() {
    let Some(mut bench) = Bench::new("draws of fills from triangles") else {
        return;
    };
    let star = star(40, 4.0, 4.0, 3.4);
    let frame = |painter: &mut FramePainter| {
        let paint = Paint::fill(Color::WHITE);
        for at in 0..256 {
            painter.save();
            painter.translate(Offset::new(
                f64::from(at % 16) * 8.0,
                f64::from(at / 16) * 7.0,
            ));
            painter.draw_path(&star, &paint);
            painter.restore();
        }
        for at in 0..40 {
            let x = f64::from(at) * 3.0;
            painter.draw_path(
                &polygon(
                    &[
                        (x, 114.0),
                        (x + 2.5, 116.0),
                        (x, 118.0 + f64::from(at) * 0.2),
                    ],
                    PathFillType::NonZero,
                ),
                &paint,
            );
        }
    };
    let _ = bench.frame(frame);
    let (work, _) = bench.frame(frame);
    assert_eq!((work.multisample_passes, work.draws), (1, 2), "{work:?}");
    assert_eq!(bench.painter.batcher.path_cache.resident_count(), 1);
    // 296 instances of 40 bytes, 120 vertices of 32 and 120 indices.
    assert_eq!(work.uploaded_bytes, 296 * 40 + 120 * 32 + 120 * 4);
}

/// Shapes drawn once each are placed on the CPU in the frame that cuts them and
/// kept on the GPU from the next: a warm frame uploads its instances and no
/// vertex, and its image is the first frame's.
#[test]
fn shapes_drawn_again_come_from_the_gpu() {
    let Some(mut bench) = Bench::new("shapes drawn again from triangles") else {
        return;
    };
    let stars: Vec<Path> = (0..MANY)
        .map(|copy| star(20 + copy % 7, 9.5, 21.25, 4.0 + f64::from(copy) * 0.01))
        .collect();
    let draw = |painter: &mut FramePainter| {
        painter.follow_fills(Some(FillRoute::Triangles));
        for (copy, star) in (0..).zip(&stars) {
            painter.save();
            painter.translate(place(copy));
            painter.draw_path(
                star,
                &Paint::fill(Color::rgba(40 + copy as u8, 200, 90, 180)),
            );
            painter.restore();
        }
    };
    let (cold, first) = bench.frame(draw);
    assert_eq!(cold.draws, 1, "{cold:?}");
    assert_eq!(bench.painter.batcher.path_cache.resident_count(), 0);

    let (placed, second) = bench.frame(draw);
    assert_eq!(
        bench.painter.batcher.path_cache.resident_count(),
        MANY as usize
    );
    let (warm, third) = bench.frame(draw);
    let instances = u64::from(MANY) * 40;
    assert!(placed.uploaded_bytes > instances, "{placed:?}");
    assert_eq!(warm.uploaded_bytes, instances, "{warm:?}");
    assert_eq!(warm.draws, u64::from(MANY), "{warm:?}");
    assert_same_triangles(&second, &first, "the frame that places them");
    assert!(third == second, "a warm frame draws what the last one did");
}

/// Triangles that are on the GPU already are drawn whatever the budget has
/// become since: the frame asks for no memory.
#[test]
fn kept_triangles_are_drawn_past_the_limit() {
    let Some(mut bench) = Bench::new("kept triangles past the limit") else {
        return;
    };
    let warm = |painter: &mut FramePainter| {
        painter.follow_fills(Some(FillRoute::Triangles));
        draw(painter, MANY, false);
    };
    let _ = bench.frame(warm);
    let (_, before) = bench.frame(warm);
    let (work, after) = bench.frame(|painter| {
        warm(painter);
        painter.memory_mut().set_explicit_budget(Some(1024));
    });
    assert_eq!(work.multisample_passes, 1, "{work:?}");
    assert!(after == before, "the image is the one before");
}

/// A shape of fewer than 16 vertices, all its copies counted, joins the draw of
/// its neighbours in every frame; one of 16 is kept on the GPU once it is drawn
/// again.
#[test]
fn a_shape_is_kept_on_the_gpu_from_sixteen_vertices_on() {
    for (corners, copies, kept) in [(15, 1, 0), (16, 1, 1), (7, 2, 0), (8, 2, 1)] {
        let Some(mut bench) = Bench::new("the bound of a kept shape") else {
            return;
        };
        let points: Vec<(f64, f64)> = (0..corners)
            .map(|corner| f64::from(corner) * std::f64::consts::TAU / f64::from(corners))
            .map(|turn| (16.0 + 12.0 * turn.cos(), 16.0 + 12.0 * turn.sin()))
            .collect();
        let shape = polygon(&points, PathFillType::NonZero);
        for frame in 0..3 {
            let _ = bench.frame(|painter| {
                painter.follow_fills(Some(FillRoute::Triangles));
                for copy in 0..copies {
                    painter.save();
                    painter.translate(Offset::new(f64::from(copy) * 30.0, 0.0));
                    painter.draw_path(&shape, &Paint::fill(Color::WHITE));
                    painter.restore();
                }
            });
            let on_gpu = bench.painter.batcher.path_cache.resident_count();
            let expected = if frame == 0 { 0 } else { kept };
            assert_eq!(
                on_gpu, expected,
                "{copies} of {corners} corners, frame {frame}"
            );
        }
    }
}

/// The copies of a shape are counted together though something drawn between
/// them keeps them in two draws, and one of them in a gradient, which only a
/// mesh on the GPU can show, has them all there from the first frame.
#[test]
fn copies_apart_are_counted_together() {
    let shape = polygon(
        &[(4.0, 4.0), (28.0, 6.0), (30.0, 28.0), (12.0, 22.0)],
        PathFillType::NonZero,
    );
    let wide = polygon(
        &[(0.0, 0.0), (120.0, 0.0), (120.0, 100.0), (0.0, 100.0)],
        PathFillType::NonZero,
    );
    let gradient = Shader::linear_gradient(
        Offset::new(4.0, 4.0),
        Offset::new(30.0, 28.0),
        [Color::RED, Color::BLUE],
        TileMode::Clamp,
    );
    let plain = Paint::fill(Color::WHITE);
    let shaded = Paint::fill(Color::WHITE).with_shader(gradient);
    for (what, paints, kept) in [
        ("four copies", [&plain; 4], [0, 1]),
        (
            "a gradient first",
            [&shaded, &plain, &plain, &plain],
            [1, 1],
        ),
        ("a gradient last", [&plain, &plain, &plain, &shaded], [1, 1]),
    ] {
        let Some(mut bench) = Bench::new("copies of a shape apart") else {
            return;
        };
        for (frame, kept) in kept.into_iter().enumerate() {
            let _ = bench.frame(|painter| {
                painter.follow_fills(Some(FillRoute::Triangles));
                // Three copies of the wide one are twelve vertices.
                for (copy, paint) in paints.into_iter().enumerate() {
                    if copy > 0 {
                        painter.draw_path(&wide, &Paint::fill(Color::rgba(0, 90, 0, 90)));
                    }
                    painter.draw_path(&shape, paint);
                }
            });
            let on_gpu = bench.painter.batcher.path_cache.resident_count();
            assert_eq!(on_gpu, kept, "{what}, frame {frame}");
        }
    }
}

/// The triangles of a shape are cut from where its contour starts, as its tiles
/// are: a copy near the origin keeps its shape though the first copy drawn, the
/// one the cache holds, lies where `f32` steps by eight.
#[test]
fn a_copy_near_the_origin_is_not_drawn_from_a_far_ones_rounding() {
    let Some(mut bench) = Bench::new("fills of far and near copies") else {
        return;
    };
    let far = 100_000_000.0;
    let draw = |painter: &mut FramePainter, shares_edges: bool| {
        let paint = Paint::fill(Color::WHITE).with_shared_edges(shares_edges);
        if !shares_edges {
            painter.draw_path(&star(40, far, far, 6.0), &paint);
        }
        for copy in 0..MANY {
            painter.save();
            painter.translate(place(copy));
            painter.draw_path(&star(40, 8.0, 8.0, 6.0), &paint);
            painter.restore();
        }
    };
    let (work, near) = bench.frame(|painter| draw(painter, false));
    assert_eq!(work.multisample_passes, 1, "{work:?}");
    let (_, expected) = bench.frame(|painter| draw(painter, true));
    assert_same_triangles(&near, &expected, "the near copies");
}

/// A copy the scissor or the side of the target cuts away costs nothing, and
/// does not count.
#[test]
fn a_fill_out_of_sight_does_not_count() {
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
    let (work, _) = bench.frame(|painter| {
        painter.save();
        painter.translate(Offset::new(-96.0, 0.0));
        draw(painter, MANY, false);
        painter.restore();
    });
    assert_eq!(work.multisample_passes, 0, "{work:?}");
}

/// The fills of a layer count and are settled with the rest, and a recording
/// kept between frames, which holds tiles, is drawn from triangles in every
/// frame past the bound.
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
            hits = crate::layers::recorder::record_scene(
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
            assert_same_triangles(&pixels, &expected, &format!("{points} points, frame {at}"));
        }
        assert!(hit, "{points} points: the recording is kept");
        assert!(bench.painter.batcher.path_cache.resident_count() > 0);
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

/// A layer opens passes on a target of its own, so the fills of two layers
/// are weighed against two passes: what is past the bound for one is not for
/// both.
#[test]
fn the_fills_of_each_layer_are_priced_by_a_pass_of_its_own() {
    const STARS: u32 = 100;
    let Some(mut bench) = Bench::of_size("fills priced by layer", 1024) else {
        return;
    };
    bench.painter.edge_policy_mut().shape = crate::replay::edge_rects::EdgeShape::Whole;
    let star = star(40, 16.0, 16.0, 14.0);
    let half = |painter: &mut FramePainter, left: f64| {
        for at in 0..STARS {
            painter.save();
            painter.translate(Offset::new(
                left + f64::from(at % 10) * 100.0,
                f64::from(at / 10) * 100.0,
            ));
            painter.draw_path(&star, &Paint::fill(Color::WHITE));
            painter.restore();
        }
    };
    let (together, _) = bench.frame(|painter| {
        half(painter, 0.0);
        half(painter, 50.0);
    });
    assert_eq!(together.multisample_passes, 1, "{together:?}");
    let (apart, _) = bench.frame(|painter| {
        for left in [0.0, 50.0] {
            painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 128)));
            half(painter, left);
            painter.restore_layer();
        }
    });
    assert_eq!(apart.multisample_passes, 0, "{apart:?}");
}

/// A frame past the bound whose triangles the ledger has no room for draws its
/// tiles, and does not place every copy on the CPU.
#[test]
fn triangles_there_is_no_memory_for_leave_the_frame_its_tiles() {
    let Some(mut bench) = Bench::new("triangles refused by the ledger") else {
        return;
    };
    // The sheets of the tiles are on the GPU after this frame.
    let _ = bench.frame(|painter| draw(painter, FEW, false));
    let (work, _) = bench.frame(|painter| {
        draw(painter, MANY, false);
        painter.memory_mut().set_explicit_budget(Some(1024));
    });
    assert_eq!(work.multisample_passes, 0, "{work:?}");
    assert_eq!(work.uploaded_bytes, u64::from(MANY) * 40);
    assert_eq!(bench.painter.batcher.path_cache.resident_count(), 0);

    // Room for the page of the positions and not for that of the indices is
    // not taken: the tiles may need it.
    let two = [star(40, 9.5, 21.25, 6.0), star(41, 9.5, 21.25, 6.0)];
    let (work, _) = bench.frame(|painter| {
        for copy in 0..MANY {
            painter.save();
            painter.translate(place(copy));
            painter.draw_path(&two[(copy % 2) as usize], &Paint::fill(Color::WHITE));
            painter.restore();
        }
        let ledger = painter.memory_mut();
        let mut budget = 0;
        while !ledger.has_room(40_000) {
            budget += 64;
            ledger.set_explicit_budget(Some(budget));
        }
    });
    assert_eq!(work.multisample_passes, 0, "{work:?}");
    assert_eq!(bench.painter.batcher.path_cache.resident_count(), 0);

    bench.painter.memory_mut().set_explicit_budget(None);
    let (work, _) = bench.frame(|painter| draw(painter, MANY, false));
    assert_eq!(work.multisample_passes, 1, "{work:?}");
}
