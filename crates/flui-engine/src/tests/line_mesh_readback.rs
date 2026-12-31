//! The lines of a mesh against their definition: a pixel has the part of the colour that its
//! distance to the nearest segment leaves, whatever the lines are cut into, in the width the draw
//! asks for under the transform it is under; and what a mesh costs the frames after the first.

use flui_foundation::{
    MemoryHolderKind,
    geometry::{Matrix4, Offset, Point, RRect, Rect},
};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas, LineMesh, LineMeshBuilder, LineWidth, WidthStops,
    paint::{Clip, Image, ImageShader, Paint, Path, Shader, TileMode},
    styling::Color,
};

use super::path_tiles_readback::{Bench, SIZE};
use crate::{
    layers::{dispatcher::LayerDispatcher, recorder::record_scene},
    painter::FramePainter,
    record::cache::CachePolicy,
    resources::memory::{DrawTick, MemoryClass, MemoryHolder as _},
};

/// Half covered, so what is blended twice is darker.
const VEIL: Color = Color::rgba(255, 255, 255, 128);

fn mesh(add: impl FnOnce(&mut LineMeshBuilder)) -> LineMesh {
    let mut builder = LineMesh::builder();
    add(&mut builder);
    builder.finish().expect("points within reach")
}

/// `points` with each step between two of them cut into `cuts`.
fn cut(points: &[[f32; 2]], cuts: u16) -> Vec<[f32; 2]> {
    let mut finer = Vec::new();
    for pair in points.windows(2) {
        let ([x0, y0], [x1, y1]) = (pair[0], pair[1]);
        finer.extend((0..cuts).map(|at| {
            let share = f32::from(at) / f32::from(cuts);
            [x0 + (x1 - x0) * share, y0 + (y1 - y0) * share]
        }));
    }
    finer.extend(points.last());
    finer
}

fn arc(steps: u16) -> Vec<[f32; 2]> {
    (0..=steps)
        .map(|at| {
            let turn = 0.4 + f32::from(at) / f32::from(steps) * 4.1;
            [60.3 + 41.0 * turn.cos(), 66.1 + 41.0 * turn.sin()]
        })
        .collect()
}

/// How far `(x, y)` is from the nearest of `points` in a row, under `map`.
pub(super) fn distance(points: &[[f32; 2]], map: &Matrix4, x: f64, y: f64) -> f64 {
    let placed: Vec<glam::DVec2> = points
        .iter()
        .map(|&[x, y]| {
            let at = glam::DMat4::from_cols_array(&map.m)
                * glam::dvec4(f64::from(x), f64::from(y), 0.0, 1.0);
            glam::dvec2(at.x, at.y)
        })
        .collect();
    let pixel = glam::dvec2(x, y);
    let segments = placed.windows(2).map(|ends| {
        let way = ends[1] - ends[0];
        let share = (pixel - ends[0]).dot(way) / way.length_squared().max(1e-300);
        (pixel - (ends[0] + way * share.clamp(0.0, 1.0))).length()
    });
    segments.fold(f64::MAX, f64::min)
}

/// The worst difference of the alpha of `drawn` from that of [`VEIL`] over a line through `points`
/// that is `width` device pixels wide, and how many pixels the line reaches.
fn worst(drawn: &[[u8; 4]], points: &[[f32; 2]], map: &Matrix4, width: f64) -> (f64, usize) {
    let half = (width / 2.0).max(0.5);
    let mut worst = 0.0_f64;
    let mut reached = 0;
    for (at, pixel) in drawn.iter().enumerate() {
        let (x, y) = (at % SIZE as usize, at / SIZE as usize);
        let away = distance(points, map, x as f64 + 0.5, y as f64 + 0.5);
        let covered = (half + 0.5 - away).clamp(0.0, 1.0) * width.min(1.0);
        reached += usize::from(covered > 0.0);
        worst = worst.max((f64::from(pixel[3]) - 128.0 * covered).abs());
    }
    (worst, reached)
}

/// The first pixel that is not the same in `a` and `b`, with both.
pub(super) fn first_difference(a: &[[u8; 4]], b: &[[u8; 4]]) -> Option<(usize, [u8; 4], [u8; 4])> {
    assert_eq!(a.len(), b.len());
    let mut pairs = a.iter().zip(b).enumerate();
    pairs.find_map(|(at, (a, b))| (a != b).then_some((at, *a, *b)))
}

/// A line is what its distance says, half covered once, through joins as sharp as a turn back, and it
/// is the same whether it is drawn in a few segments or in hundreds. A line that comes back over
/// itself past more than one joint is not cut finer here: its pixels there are drawn twice.
///
/// Red-check: draw every segment over its neighbours, and joins are blended twice.
/// ```diff
/// src/shaders/line_mesh.wgsl
/// -    return ShadedFragment(pen.color, select(0.0, covered, is_nearest) * clip_alpha);
/// +    return ShadedFragment(pen.color, covered * clip_alpha);
/// ```
#[test]
fn a_line_is_its_distance_whatever_it_is_cut_into() {
    let Some(mut bench) = Bench::new("line mesh") else {
        return;
    };
    let lines = [
        (
            "slanted",
            vec![[12.3, 20.8], [110.7, 71.2]],
            &[1, 9, 200][..],
        ),
        (
            "along an axis",
            vec![[12.0, 40.0], [100.0, 40.0]],
            &[1, 9, 200],
        ),
        ("arc", arc(24), &[1, 9]),
        (
            "bent",
            vec![[10.0, 100.0], [60.0, 20.0], [70.0, 104.0], [120.0, 64.5]],
            &[1],
        ),
        (
            "turned back",
            vec![[20.0, 30.0], [100.0, 60.0], [20.0, 30.0]],
            &[1],
        ),
    ];
    let turned = Matrix4::translation(64.0, 64.0, 0.0)
        * Matrix4::rotation_z(0.6)
        * Matrix4::scaling(0.8, 0.8, 1.0)
        * Matrix4::translation(-64.0, -64.0, 0.0);
    for (name, points, finer) in &lines {
        for &cuts in *finer {
            let points = cut(points, cuts);
            let drawn = mesh(|lines| _ = lines.line(points.iter().copied()));
            for map in [Matrix4::IDENTITY, turned] {
                for width in [0.4, 1.0, 6.0] {
                    let (_, pixels) = bench.frame(|painter| {
                        painter.save();
                        painter.transform(&map);
                        painter.draw_line_mesh(&drawn, &LineWidth::Physical(width).into(), VEIL);
                        painter.restore();
                    });
                    let what = format!("{name} in {cuts}, {width} wide");
                    let (worst, reached) = worst(&pixels, &points, &map, width);
                    assert!(reached > 90, "{what}: {reached} pixels");
                    // A step of the target, and the 1/1024 px two distances are told apart by.
                    assert!(worst <= 1.3, "{what}: {worst} steps away");
                }
            }
        }
    }
}

/// A ring is closed, and one narrower than its line has no hole where all its segments are as far
/// from a pixel: one of them is before the others in an order of all points.
///
/// Red-check: give a pixel as far from two segments to neither.
/// ```diff
/// src/shaders/line_mesh.wgsl
/// -        select(NOTHING_THERE, select(1.0, 0.0, isBefore(before, start)), has_before),
/// +        select(NOTHING_THERE, 0.0, has_before),
/// ```
#[test]
fn a_ring_has_neither_a_gap_nor_a_hole() {
    let Some(mut bench) = Bench::new("line mesh rings") else {
        return;
    };
    let around = |radius: f32, corners: u16| -> Vec<[f32; 2]> {
        (0..corners)
            .map(|at| {
                let turn = f32::from(at) / f32::from(corners) * std::f32::consts::TAU;
                [64.5 + radius * turn.cos(), 64.5 + radius * turn.sin()]
            })
            .collect()
    };
    for (radius, corners, width) in [(40.0, 5, 6.0), (2.0, 6, 9.0), (0.5, 12, 9.0)] {
        let open = around(radius, corners);
        let ring = mesh(|lines| _ = lines.ring(open.iter().copied()));
        let (_, pixels) = bench.frame(|painter| {
            painter.draw_line_mesh(&ring, &LineWidth::Local(width).into(), VEIL);
        });
        let mut closed = open.clone();
        closed.push(open[0]);
        let what = format!("a ring of {radius}");
        let (worst, reached) = worst(&pixels, &closed, &Matrix4::IDENTITY, width);
        assert!(reached > 60, "{what}: {reached} pixels");
        assert!(worst <= 1.3, "{what}: {worst} steps away");
    }
}

/// A mesh holds lines that know nothing of each other, dots among them, and one of no line draws
/// nothing.
#[test]
fn lines_of_one_mesh_do_not_meet() {
    let Some(mut bench) = Bench::new("line mesh breaks") else {
        return;
    };
    let ring = [[80.0, 80.0], [110.0, 80.0], [95.0, 110.0]];
    let several = mesh(|lines| {
        lines
            .line([[10.0, 10.0], [50.0, 14.0]])
            .line([[30.0, 60.0]])
            .ring(ring)
            .line([[70.0, 20.0], [110.0, 50.0]]);
    });
    let (_, pixels) = bench.frame(|painter| {
        painter.draw_line_mesh(&several, &LineWidth::Physical(5.0).into(), VEIL);
    });
    let apart: [&[[f32; 2]]; 4] = [
        &[[10.0, 10.0], [50.0, 14.0]],
        &[[30.0, 60.0], [30.0, 60.0]],
        &[ring[0], ring[1], ring[2], ring[0]],
        &[[70.0, 20.0], [110.0, 50.0]],
    ];
    for (at, pixel) in pixels.iter().enumerate() {
        let (x, y) = (at % SIZE as usize, at / SIZE as usize);
        let away = apart
            .iter()
            .map(|line| distance(line, &Matrix4::IDENTITY, x as f64 + 0.5, y as f64 + 0.5))
            .fold(f64::MAX, f64::min);
        let expected = 128.0 * (3.0 - away).clamp(0.0, 1.0);
        let alpha = f64::from(pixel[3]);
        assert!(
            (alpha - expected).abs() <= 1.3,
            "{alpha} for {expected} at {x}, {y}"
        );
    }
    let (work, _) = bench.frame(|painter| {
        painter.draw_line_mesh(&mesh(|_| ()), &LineWidth::Physical(5.0).into(), VEIL);
        painter.draw_line_mesh(&several, &LineWidth::Physical(0.0).into(), VEIL);
        painter.draw_line_mesh(
            &several,
            &LineWidth::Physical(5.0).into(),
            Color::TRANSPARENT,
        );
    });
    assert_eq!(work.draws, 0, "{work:?}");
}

/// The width is the one asked for: of the canvas, of the screen, or of the scale; and by the lesser
/// scale where the axes have two, which keeps the line within the box its width of the canvas makes.
///
/// Red-check: take the greater of the two scales.
/// ```diff
/// src/record/batches/line_meshes.rs
/// -        area / longer
/// +        longer
/// ```
#[test]
fn a_width_is_of_the_canvas_or_of_the_screen() {
    let Some(mut bench) = Bench::new("line mesh widths") else {
        return;
    };
    let points = [[10.0, 20.0], [30.0, 31.0]];
    let line = mesh(|lines| _ = lines.line(points));
    let stops = WidthStops::try_new([(0.5, 1.0), (2.0, 7.0)]).expect("rising stops");
    let even = |scale: f64| Matrix4::scaling(scale, scale, 1.0);
    let uneven = Matrix4::scaling(3.0, 1.5, 1.0);
    for (width, map, expected) in [
        (LineWidth::Local(3.0), even(1.0), 3.0),
        (LineWidth::Local(3.0), even(3.0), 9.0),
        (LineWidth::Local(3.0), uneven, 4.5),
        (LineWidth::Physical(3.0), even(3.0), 3.0),
        (LineWidth::Physical(3.0), uneven, 3.0),
        (LineWidth::PhysicalByScale(stops.clone()), even(1.0), 4.0),
        (LineWidth::PhysicalByScale(stops), even(3.0), 7.0),
    ] {
        let (_, pixels) = bench.frame(|painter| {
            painter.save();
            painter.transform(&map);
            painter.draw_line_mesh(&line, &width.clone().into(), VEIL);
            painter.restore();
        });
        let (worst, reached) = worst(&pixels, &points, &map, expected);
        assert!(reached > 40, "{width:?}: {reached} pixels");
        assert!(worst <= 1.3, "{width:?} under {map:?}: {worst} steps away");
    }
}

/// A clip cuts lines as it cuts a box of their colour.
#[test]
fn a_clip_cuts_lines() {
    let Some(mut bench) = Bench::new("clipped line mesh") else {
        return;
    };
    let area = Rect::from_xywh(20.0, 16.0, 80.0, 90.0);
    let line = mesh(|lines| _ = lines.line([[0.0, 64.0], [128.0, 64.0]]));
    let mut clipped = |draw: &dyn Fn(&mut FramePainter)| {
        let (_, pixels) = bench.frame(|painter| {
            painter.save();
            painter.clip_rrect(RRect::from_rect_circular(area, 30.0), Clip::AntiAlias);
            draw(painter);
            painter.restore();
        });
        pixels
    };
    let everywhere = clipped(&|painter| {
        painter.draw_line_mesh(&line, &LineWidth::Physical(400.0).into(), Color::WHITE);
    });
    let boxed = clipped(&|painter| {
        let all = Rect::from_xywh(0.0, 0.0, 128.0, 128.0);
        painter.draw_rect(all, &Paint::fill(Color::WHITE));
    });
    assert!(everywhere.iter().any(|pixel| pixel[3] == 255));
    assert_eq!(first_difference(&everywhere, &boxed), None);
}

/// The points go to the GPU once: a frame in another width, another colour and under another
/// transform sends nothing of them, two draws of one mesh have one copy, and a mesh that is
/// dropped leaves no byte behind.
///
/// Red-check: forget the place of a mesh.
/// ```diff
/// src/record/line_cache.rs
/// -        self.by_address.insert(address, slot);
/// ```
/// Red-check: keep a mesh nobody holds.
/// ```diff
/// src/record/line_cache.rs
/// -        let gone: SmallVec<[EntryId; 8]> = (self.by_address.values().copied())
/// +        let gone: SmallVec<[EntryId; 8]> = (self.recency.oldest().into_iter())
/// ```
#[test]
fn points_go_to_the_gpu_once() {
    let Some(mut bench) = Bench::new("resident line mesh") else {
        return;
    };
    let streets = mesh(|lines| {
        for street in 0..1800_u16 {
            let at = f32::from(street % 128);
            lines.line([[at, 0.0], [at + 3.0, 60.0], [at, 128.0]]);
        }
    });
    let mut frame = |mesh: &LineMesh, width: f64, scale: f64| {
        let (work, _) = bench.frame(|painter| {
            painter.save();
            painter.scale(scale as f32, scale as f32);
            painter.draw_line_mesh(mesh, &LineWidth::Physical(width + 2.0).into(), Color::BLACK);
            painter.draw_line_mesh(mesh, &LineWidth::Physical(width).into(), VEIL);
            painter.restore();
        });
        let memory = bench.painter.memory_snapshot();
        (
            work.uploaded_bytes,
            memory.holder(MemoryHolderKind::LineMeshes),
        )
    };
    let bytes = streets.size_bytes() as u64;
    // Held and drawn no more, it stays older than all the others.
    let small = mesh(|lines| _ = lines.line([[0.0, 0.0], [9.0, 9.0]]));
    let (_, alone) = frame(&small, 1.0, 1.0);
    let (first, held) = frame(&streets, 2.0, 1.0);
    assert!(first >= bytes && first < bytes + 4096, "{first} of {bytes}");
    // Too many for the page the small one lies in, they take a page of their own.
    assert!(held >= alone + bytes, "{alone} and then {held}");
    let (later, still_held) = frame(&streets, 5.0, 1.7);
    assert!(later < 4096, "{later} bytes for another width");
    assert_eq!(still_held, held);
    drop(streets);
    let other = mesh(|lines| _ = lines.line([[0.0, 9.0], [9.0, 0.0]]));
    let _ = frame(&other, 1.0, 1.0);
    let (_, after) = frame(&other, 1.0, 1.0);
    assert!(
        after < alone + 4096,
        "{after} with a mesh that is gone, {alone} before it"
    );
}

/// A recording kept between frames names the place of its lines: once they are evicted it is
/// recorded again, and draws what it drew.
///
/// Red-check: splice a recording whatever became of its lines.
/// ```diff
/// src/painter/chunk_scope.rs
/// -                && self.batcher.line_cache.retain(recording.line_placements())
/// ```
#[test]
fn a_kept_recording_of_lines_is_recorded_again_once_they_are_evicted() {
    let Some(mut bench) = Bench::new("kept line mesh") else {
        return;
    };
    let line = mesh(|lines| _ = lines.line(arc(24)));
    let mut canvas = Canvas::new();
    canvas.draw_line_mesh(&line, LineWidth::Physical(4.0), VEIL);
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    let scene = Scene::new(tree);
    let kept_frame = |bench: &mut Bench| {
        let mut hits = 0;
        let (_, pixels) = bench.frame(|painter| {
            let mut dispatcher = LayerDispatcher::new(painter);
            hits = record_scene(scene.version(), None, CachePolicy::Enabled, &mut dispatcher)
                .expect("the scene records")
                .recording_cache_hits;
        });
        (hits, pixels)
    };
    let mut kept = (0, Vec::new());
    for _ in 0..4 {
        kept = kept_frame(&mut bench);
    }
    assert!(kept.0 > 0, "the recording is kept");
    assert!(kept.1.iter().any(|pixel| pixel[3] == 128));
    let cache = &mut bench.painter.batcher.line_cache;
    let _ = cache.evict_oldest(MemoryClass::Cache, DrawTick::from_count(u64::MAX), u64::MAX);
    let (hits, pixels) = kept_frame(&mut bench);
    assert_eq!(hits, 0, "a recording of lines that are gone is no use");
    assert_eq!(first_difference(&pixels, &kept.1), None);
}

/// A device without room for the points refuses the frame, and the lines are drawn once there is.
#[test]
fn lines_past_the_hard_limit_refuse_the_frame() {
    let Some(mut bench) = Bench::new("refused line mesh") else {
        return;
    };
    let line = mesh(|lines| _ = lines.line([[4.0, 4.0], [120.0, 90.0]]));
    let draw = |painter: &mut FramePainter| {
        painter.translate(Offset::ZERO);
        painter.draw_line_mesh(&line, &LineWidth::Physical(4.0).into(), VEIL);
    };
    // What a frame holds anyway, so that the points alone are too much for the hard limit, which
    // is four times the budget.
    let _ = bench.frame(|_| ());
    let held = bench.painter.memory_snapshot().total();
    let budget = Some(held / 4 + 1);
    bench.painter.memory_mut().set_explicit_budget(budget);
    let refused = bench.try_frame(draw).err();
    let named = matches!(
        refused,
        Some(crate::error::Error::PreparedResourceLimit { resource, .. })
            if resource == "line mesh page bytes"
    );
    assert!(named, "{refused:?}");
    bench.painter.memory_mut().set_explicit_budget(None);
    let (_, pixels) = bench.frame(draw);
    assert!(pixels.iter().any(|pixel| pixel[3] == 128));
}

/// Each of two meshes that stand in one page draws its own points, in any order of the draws, and the
/// paths filled by an image around them draw what they do without them.
///
/// Red-check: begin the points of each mesh where the page begins.
/// ```diff
/// src/replay/flush/shader_fills.rs
/// -            bytes: u64::from(points.start) * LINE_POINT_BYTES
/// +            bytes: 0
/// ```
/// Red-check: take the vertices bound before the lines for those bound after.
/// ```diff
/// src/replay/flush/shader_fills.rs
///                      points.bind(pass);
/// -                    bound_vertices = None;
/// ```
#[test]
fn meshes_and_paths_of_one_pass_draw_their_own_points() {
    let Some(mut bench) = Bench::new("two line meshes") else {
        return;
    };
    let lines = [
        vec![[10.0, 10.0], [50.0, 24.0]],
        vec![[70.0, 20.0], [90.0, 50.0], [110.0, 20.0]],
    ];
    let meshes = [0, 1].map(|at: usize| mesh(|mesh| _ = mesh.line(lines[at].iter().copied())));
    let width = LineWidth::Physical(5.0);
    for order in [[0, 1], [1, 0]] {
        let (_, pixels) = bench.frame(|painter| {
            for at in order {
                painter.draw_line_mesh(&meshes[at], &width.clone().into(), VEIL);
            }
        });
        for (at, pixel) in pixels.iter().enumerate() {
            let (x, y) = (at % SIZE as usize, at / SIZE as usize);
            let away = |line: &[[f32; 2]]| {
                distance(line, &Matrix4::IDENTITY, x as f64 + 0.5, y as f64 + 0.5)
            };
            let nearest = away(&lines[0]).min(away(&lines[1]));
            let expected = 128.0 * (3.0 - nearest).clamp(0.0, 1.0);
            let alpha = f64::from(pixel[3]);
            assert!(
                (alpha - expected).abs() <= 1.3,
                "{alpha} for {expected} at {x}, {y}, {order:?}"
            );
        }
    }

    let image = Image::from_rgba8(2, 2, [200, 40, 90, 255].repeat(4));
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::image(ImageShader::from_image(
        image,
        TileMode::Repeat,
        TileMode::Repeat,
    )));
    let leaf = |left: f64| {
        let mut path = Path::new();
        path.move_to(Point::new(left, 70.0));
        path.quadratic_bezier_to(
            Point::new(left + 50.0, 80.0),
            Point::new(left + 40.0, 120.0),
        );
        path.close();
        path
    };
    let mut leaves = |between: &dyn Fn(&mut FramePainter)| {
        let (_, pixels) = bench.frame(|painter| {
            painter.draw_path(&leaf(5.0), &paint);
            between(painter);
            painter.draw_path(&leaf(65.0), &paint);
        });
        pixels[60 * SIZE as usize..].to_vec()
    };
    let alone = leaves(&|_| ());
    assert!(alone.iter().filter(|pixel| pixel[3] == 255).count() > 500);
    let with_lines =
        leaves(&|painter| painter.draw_line_mesh(&meshes[1], &width.clone().into(), VEIL));
    assert_eq!(first_difference(&with_lines, &alone), None);
}

/// A mesh seen edge-on has no side to show, in whatever width, as a path has not.
#[test]
fn a_mesh_under_a_scale_of_nothing_is_not_drawn() {
    let Some(mut bench) = Bench::new("flat line mesh") else {
        return;
    };
    let line = mesh(|lines| _ = lines.line([[10.0, 20.0], [90.0, 71.0]]));
    let (work, _) = bench.frame(|painter| {
        for (across, down) in [(0.0, 1.0), (1.0, 0.0), (0.0, 0.0)] {
            painter.save();
            painter.scale(across, down);
            painter.draw_line_mesh(&line, &LineWidth::Physical(5.0).into(), VEIL);
            painter.restore();
        }
    });
    assert_eq!(work.draws, 0, "{work:?}");
}
