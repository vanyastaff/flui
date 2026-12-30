//! A path's solid fill drawn as tiles at one sample (ADR-0512): the area a
//! pixel holds against a supersampled oracle, one set of tiles for every
//! transform of a scale, which fills take the route and what the others
//! fall back to, and the bytes the pages hold.

use std::sync::Arc;

use flui_foundation::{
    MemoryHolderKind,
    geometry::{Matrix4, Offset, Point, Rect},
};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Paint, Path, PathFillType},
    styling::Color,
};

use crate::{
    device::encoder::{FrameEncoder, GpuWork},
    painter::FramePainter,
    tests::support::{readback_pixels, try_test_device_and_queue},
};

pub(super) const SIZE: u32 = 128;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The samples along each side of a pixel the oracle counts.
const ORACLE: u32 = 16;

/// One painter and the target its frames are read back from.
pub(super) struct Bench {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    pub(super) painter: FramePainter,
    texture: wgpu::Texture,
    size: u32,
}

impl Bench {
    pub(super) fn new(label: &str) -> Option<Self> {
        Self::of_size(label, SIZE)
    }

    /// A bench whose target is `size` pixels a side.
    pub(super) fn of_size(label: &str, size: u32) -> Option<Self> {
        let (device, queue) = try_test_device_and_queue(label)?;
        let (texture, _view) =
            crate::tests::support::create_sampleable_target(&device, label, size, size, FORMAT);
        let painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            FORMAT,
            (size, size),
        );
        Some(Self {
            device,
            queue,
            painter,
            texture,
            size,
        })
    }

    /// One frame over a clear target: its work and its pixels, or why it was
    /// refused.
    pub(super) fn try_frame(
        &mut self,
        record: impl FnOnce(&mut FramePainter),
    ) -> crate::error::Result<(GpuWork, Vec<[u8; 4]>)> {
        self.painter.begin_frame().expect("frame begins");
        record(&mut self.painter);
        let view = self
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = FrameEncoder::new(&self.device, Some("path tiles frame"));
        let rendered = self.painter.render_with_load(
            crate::device::RenderTarget::sampleable(&view, &self.texture),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            &mut encoder,
        );
        let work = encoder.work();
        let _ = self.queue.submit(encoder.finish());
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        self.painter.finish_frame();
        rendered?;
        let pixels = readback_pixels(
            &self.device,
            &self.queue,
            &self.texture,
            self.size,
            self.size,
        );
        Ok((work, pixels))
    }

    pub(super) fn frame(
        &mut self,
        record: impl FnOnce(&mut FramePainter),
    ) -> (GpuWork, Vec<[u8; 4]>) {
        self.try_frame(record).expect("the frame is drawn")
    }

    /// The bytes the path cache holds, pages on the GPU among them.
    fn path_bytes(&mut self) -> u64 {
        self.painter
            .memory_snapshot()
            .holder(MemoryHolderKind::Paths)
    }
}

/// A closed polygon through `points`.
pub(super) fn polygon(points: &[(f64, f64)], fill_type: PathFillType) -> Path {
    let mut path = Path::with_fill_type(fill_type);
    add_polygon(&mut path, points);
    path
}

fn add_polygon(path: &mut Path, points: &[(f64, f64)]) {
    for (index, &(x, y)) in points.iter().enumerate() {
        if index == 0 {
            path.move_to(Point::new(x, y));
        } else {
            path.line_to(Point::new(x, y));
        }
    }
    path.close();
}

/// How many times the polygon through `points` winds around `(x, y)`.
pub(super) fn winding(points: &[(f64, f64)], x: f64, y: f64) -> i32 {
    let mut winding = 0;
    for (index, &(x0, y0)) in points.iter().enumerate() {
        let (x1, y1) = points[(index + 1) % points.len()];
        if (y0 <= y) == (y1 <= y) {
            continue;
        }
        let crossing = x0 + (y - y0) / (y1 - y0) * (x1 - x0);
        if crossing > x {
            winding += if y1 > y0 { 1 } else { -1 };
        }
    }
    winding
}

/// The corners of a five-pointed star drawn in one stroke, which crosses
/// itself around a pentagon the contour winds around twice.
pub(super) fn pentagram(cx: f64, cy: f64, radius: f64) -> Vec<(f64, f64)> {
    [0, 2, 4, 1, 3]
        .map(|corner| {
            let angle =
                -std::f64::consts::FRAC_PI_2 + f64::from(corner) * std::f64::consts::TAU / 5.0;
            (cx + radius * angle.cos(), cy + radius * angle.sin())
        })
        .to_vec()
}

/// A circle of four conic arcs, which no draw takes for the shape of a circle
/// with a contour of its own beside it.
fn circle_and_hole(cx: f64, cy: f64, radius: f64, hole: &[(f64, f64)]) -> Path {
    let mut path = Path::with_fill_type(PathFillType::EvenOdd);
    let weight = std::f64::consts::FRAC_1_SQRT_2;
    path.move_to(Point::new(cx + radius, cy));
    for (corner, end) in [
        ((1.0, 1.0), (0.0, 1.0)),
        ((-1.0, 1.0), (-1.0, 0.0)),
        ((-1.0, -1.0), (0.0, -1.0)),
        ((1.0, -1.0), (1.0, 0.0)),
    ] {
        path.conic_to(
            Point::new(cx + radius * corner.0, cy + radius * corner.1),
            Point::new(cx + radius * end.0, cy + radius * end.1),
            weight,
        );
    }
    path.close();
    add_polygon(&mut path, hole);
    path
}

/// The share of pixel `(x, y)` that `inside` holds, by [`ORACLE`] samples a
/// side.
fn share(inside: impl Fn(f64, f64) -> bool, x: u32, y: u32) -> f64 {
    let at =
        |pixel: u32, sample: u32| f64::from(pixel) + (f64::from(sample) + 0.5) / f64::from(ORACLE);
    let mut covered = 0_u32;
    for row in 0..ORACLE {
        for column in 0..ORACLE {
            covered += u32::from(inside(at(x, column), at(y, row)));
        }
    }
    f64::from(covered) / f64::from(ORACLE * ORACLE)
}

/// How far the red of white-on-clear pixels lies from the share of each
/// pixel a shape holds.
#[derive(Debug)]
pub(super) struct EdgeError {
    /// The pixels the shape holds a part of.
    pub(super) edge_pixels: u32,
    /// The mean over those.
    pub(super) mean: f64,
    /// The largest of all pixels, and where.
    pub(super) worst: f64,
    at: (u32, u32),
    /// The pixels farther off than the bound asked about.
    pub(super) past: u32,
}

pub(super) fn edge_error(
    pixels: &[[u8; 4]],
    inside: impl Fn(f64, f64) -> bool,
    bound: f64,
) -> EdgeError {
    let mut error = EdgeError {
        edge_pixels: 0,
        mean: 0.0,
        worst: 0.0,
        at: (0, 0),
        past: 0,
    };
    for y in 0..SIZE {
        for x in 0..SIZE {
            let share = share(&inside, x, y);
            let drawn = f64::from(pixels[(y * SIZE + x) as usize][0]) / 255.0;
            let off = (drawn - share).abs();
            if share > 0.0 && share < 1.0 {
                error.edge_pixels += 1;
                error.mean += off;
            }
            if off > error.worst {
                (error.worst, error.at) = (off, (x, y));
            }
            error.past += u32::from(off > bound);
        }
    }
    error.mean /= f64::from(error.edge_pixels.max(1));
    error
}

/// A level edge between two rows of the oracle's samples is off by half a
/// step of the oracle, and eight bits round twice on the way to the target.
pub(super) const EXACT: f64 = 0.5 / ORACLE as f64 + 2.0 / 255.0;

/// A fill drawn as tiles gives each pixel the share of it the fill covers,
/// under both fill rules, for straight and curved contours and a contour
/// inside another: to the oracle's own step along an edge, and a sixty-fourth
/// in the mean, an arc lying within a sixteenth of a pixel of its edges. It
/// opens no four-sample pass and takes one draw.
///
/// A star that crosses itself is exact but for the pixels its contour
/// crosses itself in, where the areas of the two edges are summed before the
/// fill rule is applied (ADR-0512 §2): five pixels at most, one a crossing.
#[test]
fn a_fill_holds_the_share_of_each_pixel_it_covers() {
    let Some(mut bench) = Bench::new("path tiles area") else {
        return;
    };
    let triangle = [(10.3, 12.7), (101.6, 40.2), (38.9, 110.4)];
    let star = pentagram(64.0, 64.0, 52.0);
    let hole = [(52.5, 50.25), (80.75, 55.5), (70.0, 84.5), (49.0, 78.0)];
    let in_ring =
        |x: f64, y: f64| ((x - 64.2).hypot(y - 63.6) < 47.3) != (winding(&hole, x, y) != 0);
    type Inside<'a> = &'a dyn Fn(f64, f64) -> bool;
    let shapes: [(&str, Path, Inside<'_>, u32); 4] = [
        (
            "a triangle off the grid",
            polygon(&triangle, PathFillType::NonZero),
            &|x, y| winding(&triangle, x, y) != 0,
            0,
        ),
        (
            "a star by the non-zero rule",
            polygon(&star, PathFillType::NonZero),
            &|x, y| winding(&star, x, y) != 0,
            5,
        ),
        (
            "a star by the even-odd rule",
            polygon(&star, PathFillType::EvenOdd),
            &|x, y| winding(&star, x, y) % 2 != 0,
            5,
        ),
        (
            "a circle with a hole",
            circle_and_hole(64.2, 63.6, 47.3, &hole),
            &in_ring,
            0,
        ),
    ];
    for (name, path, inside, crossings) in &shapes {
        let (work, pixels) = bench.frame(|painter| {
            painter.draw_path(path, &Paint::fill(Color::WHITE));
        });
        assert_eq!(work.multisample_passes, 0, "{name}: one sample");
        assert_eq!(work.draws, 1, "{name}");
        let error = edge_error(&pixels, inside, EXACT);
        assert!(
            error.edge_pixels > 100 && error.past <= *crossings && error.mean <= 1.0 / 64.0,
            "{name}: {error:?}"
        );
    }
}

/// Under a turn and an uneven scale a pixel's box is taken along the axes of
/// the path, so a pixel is off by a part of its edge's slant (ADR-0512 §2):
/// by less than the eighth a fill at four samples may be off by, and by a
/// thirty-second in the mean. The fill drawn from triangles at four samples
/// is the same shape to within a quarter, the sum of the two, but for the
/// pixels a corner or a crossing of the contour lies in.
#[test]
fn a_turned_and_stretched_fill_stays_within_an_eighth_of_its_share() {
    let Some(mut bench) = Bench::new("path tiles under a transform") else {
        return;
    };
    let star = pentagram(0.0, 0.0, 40.0);
    let hexagon: Vec<(f64, f64)> = (0..6)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::TAU / 6.0 + 0.2;
            (36.0 * angle.cos(), 36.0 * angle.sin())
        })
        .collect();
    let transforms: [(&str, f32, (f32, f32)); 4] = [
        ("turned 30 degrees", std::f32::consts::FRAC_PI_6, (1.0, 1.0)),
        ("turned 45 degrees", std::f32::consts::FRAC_PI_4, (1.3, 1.3)),
        ("stretched", 0.0, (1.5, 0.6)),
        ("turned and stretched", 0.43, (1.35, 0.65)),
    ];
    for (shape, points) in [("a star", &star), ("a hexagon", &hexagon)] {
        let path = polygon(points, PathFillType::EvenOdd);
        for (place, angle, (sx, sy)) in transforms {
            let name = format!("{shape}, {place}");
            let draw = |shares_edges: bool| {
                let path = &path;
                move |painter: &mut FramePainter| {
                    painter.save();
                    painter.translate(Offset::new(64.3, 63.6));
                    painter.rotate(angle);
                    painter.scale(sx, sy);
                    painter.draw_path(
                        path,
                        &Paint::fill(Color::WHITE).with_shared_edges(shares_edges),
                    );
                    painter.restore();
                }
            };
            let (sin, cos) = f64::from(angle).sin_cos();
            let inside = |x: f64, y: f64| {
                let (dx, dy) = (x - 64.3, y - 63.6);
                let (px, py) = (dx * cos + dy * sin, dy * cos - dx * sin);
                winding(points, px / f64::from(sx), py / f64::from(sy)) % 2 != 0
            };
            let (work, tiles) = bench.frame(draw(false));
            assert_eq!(work.multisample_passes, 0, "{name}: one sample");
            let error = edge_error(&tiles, inside, 1.0 / 8.0);
            let crossings = if points.len() == 5 { 5 } else { 0 };
            assert!(
                error.edge_pixels > 100 && error.past <= crossings && error.mean <= 1.0 / 32.0,
                "{name}: {error:?}"
            );

            let (work, mesh) = bench.frame(draw(true));
            assert_eq!(work.multisample_passes, 1, "{name}: the other route");
            let apart = tiles
                .iter()
                .zip(&mesh)
                .filter(|(tile, mesh)| tile[0].abs_diff(mesh[0]) > 64)
                .count();
            assert!(
                apart <= crossings as usize + points.len(),
                "{name}: {apart} pixels of the two routes lie more than a quarter apart, \
                 where each corner and crossing may put one"
            );
        }
    }
}

/// A transform that leans the path's axes from a right angle, a shear or a
/// turn under an uneven scale, gives a pixel a box wider than itself. Up to
/// a lean of 30 degrees a pixel stays within an eighth of its share; past it the
/// tiles lean with the path, so it does under any lean
/// (`contours::MAX_LEAN`, `contours::Lean`).
///
/// Red-check: cut the tiles of every path in its own space.
/// ```diff
/// src/record/path_tiles/contours.rs
/// -            Self::leaned_by(Lean::of(dvec2(xx, xy), dvec2(yx, yy)), linear)
/// +            Self::leaned_by(Lean::None, [xx, xy, yx, yy])
/// ```
#[test]
fn a_leaned_fill_stays_within_an_eighth_of_its_share() {
    let Some(mut bench) = Bench::new("path tiles under a lean") else {
        return;
    };
    let hexagon: Vec<(f64, f64)> = (0..6)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::TAU / 6.0 + 0.2;
            (30.0 * angle.cos(), 30.0 * angle.sin())
        })
        .collect();
    // A square whose sides lie along the device's axes once turned back: the
    // edges a leaned box is widest across.
    let turned_square: Vec<(f64, f64)> = [(-1.0, 0.0), (0.0, -1.0), (1.0, 0.0), (0.0, 1.0)]
        .map(|(x, y): (f64, f64)| (x * 30.3, y * 30.3))
        .to_vec();
    let half = std::f64::consts::FRAC_1_SQRT_2;
    // `[xx, xy, yx, yy]`: the images of the path's x and y.
    let leans: [(&str, [f64; 4]); 8] = [
        ("sheared by 0.57", [1.0, 0.0, 0.57, 1.0]),
        (
            "turned 45 degrees under a scale of 1.7 by 1",
            [1.7 * half, half, -1.7 * half, half],
        ),
        ("sheared up by 0.5", [1.0, 0.5, 0.0, 1.2]),
        ("sheared by 0.8", [1.0, 0.0, 0.8, 1.0]),
        ("sheared back by 1.9", [0.9, 0.0, -1.9, 1.0]),
        ("sheared up by 1.3 and mirrored", [-1.0, 1.3, 0.0, 1.0]),
        (
            "turned 30 degrees under a scale of 1 by 4",
            [0.4 * 0.866, 0.8, -0.2, 1.6 * 0.866],
        ),
        (
            "turned 45 degrees under a scale of 2 by 1",
            [2.0 * half, half, -2.0 * half, half],
        ),
    ];
    for (shape, points) in [("a hexagon", &hexagon), ("a square", &turned_square)] {
        let path = polygon(points, PathFillType::NonZero);
        for (lean, [xx, xy, yx, yy]) in leans {
            let name = format!("{shape}, {lean}");
            let draw = |painter: &mut FramePainter| {
                painter.save();
                painter.translate(Offset::new(64.3, 63.6));
                painter.transform(&Matrix4::new(
                    xx, xy, 0.0, 0.0, yx, yy, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
                ));
                painter.draw_path(&path, &Paint::fill(Color::WHITE));
                painter.restore();
            };
            let (work, pixels) = bench.frame(draw);
            assert_eq!(work.multisample_passes, 0, "{name}: the route");
            let det = xx * yy - yx * xy;
            let inside = |x: f64, y: f64| {
                let (dx, dy) = (x - 64.3, y - 63.6);
                winding(points, (yy * dx - yx * dy) / det, (xx * dy - xy * dx) / det) != 0
            };
            let error = edge_error(&pixels, inside, 1.0 / 8.0 + EXACT);
            assert!(
                error.edge_pixels > 100 && error.past == 0 && error.mean <= 1.0 / 12.0,
                "{name}: {error:?}"
            );
            // Its triangles lie in the space of its tiles, and lean with it.
            bench
                .painter
                .follow_fills(Some(crate::record::batches::FillRoute::Triangles));
            let (_, pixels) = bench.frame(draw);
            assert_eq!(
                bench.painter.fills_drawn(),
                crate::record::batches::FillRoute::Triangles,
                "{name}"
            );
            bench.painter.follow_fills(None);
            let error = edge_error(&pixels, inside, 0.3);
            assert!(
                error.past <= 4 && error.mean <= 0.125,
                "{name}, from triangles: {error:?}"
            );
        }
    }
}

/// A fill whose grid would have too many cells at the scale it is drawn at is cut into wider
/// tiles, and its edge holds the same share of each pixel: nine million cells here, and one in
/// sixteen of them.
///
/// Red-check: cut at the scale of the draw alone.
/// ```diff
/// src/record/path_cache.rs
/// -const MAX_COARSER: u32 = 4;
/// +const MAX_COARSER: u32 = 0;
/// ```
#[test]
fn a_fill_of_twelve_thousand_pixels_keeps_its_smooth_edge() {
    let Some(mut bench) = Bench::new("path tiles of a large fill") else {
        return;
    };
    let corner = |at: f64| {
        let angle = at * std::f64::consts::TAU / 6.0 + 0.2;
        (6000.0 * angle.cos(), 6000.0 * angle.sin())
    };
    let hexagon: Vec<(f64, f64)> = (0..6).map(|at| corner(f64::from(at))).collect();
    let path = polygon(&hexagon, PathFillType::NonZero);
    let ((x0, y0), (x1, y1)) = (hexagon[0], hexagon[1]);
    let across = 64.3 - f64::midpoint(x0, x1);
    let down = 63.6 - f64::midpoint(y0, y1);
    let (work, pixels) = bench.frame(|painter| {
        painter.save();
        painter.translate(Offset::new(across, down));
        painter.draw_path(&path, &Paint::fill(Color::WHITE));
        painter.restore();
    });
    assert_eq!(work.multisample_passes, 0, "the route");
    let inside = |x: f64, y: f64| winding(&hexagon, x - across, y - down) != 0;
    let error = edge_error(&pixels, inside, 1.0 / 64.0 + EXACT);
    assert!(error.edge_pixels > 100 && error.past == 0, "{error:?}");
}

/// In a pass at four samples a tile draws the pixels its sides split for
/// the samples it covers, and the tile without the pixel's centre gives them
/// the box of its own nearest point (`include/path_coverage.wgsl`). A pixel a pixel or
/// more inside the fill is whole there, where a box that ran past the reach
/// would lose the part of it no piece is listed for. A pixel beside the
/// contour is within a fifth of its share: that tile has at most half the
/// samples, and its point lies at most 0.4 of a pixel from the centre. The
/// sides of the tiles lie at 0.3 of a pixel here, two of them along the
/// fill's own edges.
#[test]
fn a_fill_in_a_four_sample_pass_keeps_its_share_across_the_sides_of_its_tiles() {
    let Some(mut bench) = Bench::new("path tiles at four samples") else {
        return;
    };
    *bench.painter.edge_policy_mut() = crate::replay::edge_rects::EdgePolicy {
        shape: crate::replay::edge_rects::EdgeShape::Whole,
        cost: crate::replay::edge_rects::RectCost::SHARED_MEMORY,
    };
    let house = [
        (20.3, 20.3),
        (100.6, 20.3),
        (100.6, 90.7),
        (60.0, 110.2),
        (20.3, 90.7),
    ];
    let path = polygon(&house, PathFillType::NonZero);
    // A stroke with no red in it, which makes the pass one of four samples.
    let stroke = polygon(
        &[(114.0, 114.0), (124.0, 114.0), (119.0, 124.0)],
        PathFillType::NonZero,
    );
    let (work, pixels) = bench.frame(|painter| {
        painter.draw_path(&path, &Paint::fill(Color::WHITE));
        painter.draw_path(
            &stroke,
            &Paint::stroke(Color::rgb(0, 255, 0), 1.5).with_shared_edges(true),
        );
    });
    assert_eq!(work.multisample_passes, 1, "{work:?}");
    let inside = |x: f64, y: f64| winding(&house, x, y) != 0;
    for y in 0..SIZE {
        for x in 0..SIZE {
            let held = share(inside, x, y);
            let red = pixels[(y * SIZE + x) as usize][0];
            let around = |dx: u32, dy: u32| {
                share(
                    inside,
                    (x + dx).saturating_sub(1),
                    (y + dy).saturating_sub(1),
                )
            };
            if (0..3).all(|dx| (0..3).all(|dy| around(dx, dy) == 1.0)) {
                assert!(
                    red >= 254,
                    "({x}, {y}) is well inside the fill and reads {red}"
                );
            }
            assert!(
                (f64::from(red) / 255.0 - held).abs() <= 0.2 + EXACT,
                "({x}, {y}) holds {held} of the fill and reads {red}"
            );
        }
    }
}

/// A fill has one set of tiles for every place, turn and zoom inside a scale
/// of two: the frames after the first upload its instance of 40 bytes and
/// nothing of the path. At twice the size it is cut again, once.
#[test]
fn one_set_of_tiles_serves_a_fill_moved_turned_and_zoomed() {
    let Some(mut bench) = Bench::new("path tiles reuse") else {
        return;
    };
    let path = polygon(&pentagram(0.0, 0.0, 24.0), PathFillType::NonZero);
    let paint = Paint::fill(Color::rgb(220, 60, 40));
    let frame = |bench: &mut Bench, at: f64, angle: f32, zoom: f32| {
        bench
            .frame(|painter| {
                painter.save();
                painter.translate(Offset::new(40.0 + at, 44.0));
                painter.rotate(angle);
                painter.scale(zoom, zoom);
                painter.draw_path(&path, &paint);
                painter.restore();
            })
            .0
    };
    let first = frame(&mut bench, 0.0, 0.0, 1.0);
    assert!(first.uploaded_bytes > 40, "the tiles are uploaded once");
    assert_eq!(bench.painter.batcher.path_cache.len(), 1);
    for (at, angle, zoom) in [
        (7.5, 0.0, 1.0),
        (3.0, 0.7, 1.0),
        (12.0, 2.1, 1.9),
        (0.0, -0.4, 1.4),
    ] {
        let work = frame(&mut bench, at, angle, zoom);
        assert_eq!(
            work.uploaded_bytes, 40,
            "moved by {at}, turned by {angle}, zoomed by {zoom}"
        );
        assert_eq!(work.multisample_passes, 0);
    }
    assert_eq!(bench.painter.batcher.path_cache.len(), 1);

    let larger = frame(&mut bench, 0.0, 0.0, 2.0);
    assert!(larger.uploaded_bytes > 40, "twice the size is cut anew");
    assert_eq!(bench.painter.batcher.path_cache.len(), 2);
    assert_eq!(frame(&mut bench, 5.0, 1.0, 3.7).uploaded_bytes, 40);
    assert_eq!(bench.painter.batcher.path_cache.len(), 2);
}

/// On a device with one blend source a fill is drawn as tiles under the modes
/// that leave a pixel the fill does not cover as it was, into the page or, where the
/// mode reads what is under it, onto a texture of its own; and from triangles at
/// four samples under the others (ADR-0512 §4, ADR-0527 §4).
/// `every_blend_mode_covers_a_path_edge` reads back the pixels of each.
#[test]
fn a_fill_is_tiles_under_the_modes_that_keep_what_it_does_not_cover() {
    let Some(mut bench) = Bench::new("path tiles blend modes") else {
        return;
    };
    let path = polygon(
        &[(20.3, 18.6), (104.2, 44.9), (48.7, 108.1)],
        PathFillType::NonZero,
    );
    let routes = [
        (BlendMode::SrcOver, true),
        (BlendMode::DstOver, true),
        (BlendMode::SrcAtop, true),
        (BlendMode::DstOut, true),
        (BlendMode::Xor, true),
        (BlendMode::Screen, true),
        (BlendMode::Multiply, true),
        (BlendMode::Overlay, true),
        (BlendMode::Darken, true),
        (BlendMode::Hue, true),
        (BlendMode::Plus, false),
        (BlendMode::Src, false),
        (BlendMode::SrcIn, false),
        (BlendMode::DstIn, false),
        (BlendMode::Modulate, false),
    ];
    for (mode, tiles) in routes {
        let (work, pixels) = bench.frame(|painter| {
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 128.0, 64.0),
                &Paint::fill(Color::rgba(30, 90, 200, 180)),
            );
            painter.draw_path(
                &path,
                &Paint::fill(Color::rgba(230, 120, 20, 200)).with_blend_mode(mode),
            );
        });
        assert_eq!(
            work.multisample_passes == 0,
            tiles,
            "{mode:?}: {} four-sample passes",
            work.multisample_passes
        );
        assert!(
            pixels.iter().any(|pixel| *pixel != pixels[0]),
            "{mode:?}: the frame draws"
        );
    }
}

/// What the tiles do not take is drawn from triangles at four samples: a
/// stroke or a fill whose paint says it shares edges, and a fill of more
/// pieces than a sheet holds. The refusal is kept, so the next frame cuts nothing
/// again.
#[test]
fn a_path_the_tiles_refuse_is_drawn_from_triangles() {
    let Some(mut bench) = Bench::new("path tiles fallback") else {
        return;
    };
    let wedge = polygon(
        &[(20.3, 18.6), (104.2, 44.9), (48.7, 108.1)],
        PathFillType::NonZero,
    );
    // A comb of teeth narrower than a pixel, each of whose sides crosses 25
    // tiles or more.
    let comb: Vec<(f64, f64)> = (0..12_000)
        .map(|tooth| {
            let across = 10.0 + f64::from(tooth) * 0.009;
            (across, if tooth % 2 == 0 { 10.0 } else { 118.0 })
        })
        .chain([(118.0, 120.0), (10.0, 120.0)])
        .collect();
    let comb = polygon(&comb, PathFillType::NonZero);
    let draws: [(&str, &Path, Paint); 3] = [
        (
            "a stroke that shares edges",
            &wedge,
            Paint::stroke(Color::WHITE, 3.0).with_shared_edges(true),
        ),
        (
            "a fill that shares edges",
            &wedge,
            Paint::fill(Color::WHITE).with_shared_edges(true),
        ),
        ("a fill past a sheet", &comb, Paint::fill(Color::WHITE)),
    ];
    for (name, path, paint) in &draws {
        for frame in 0..2 {
            let (work, pixels) = bench.frame(|painter| painter.draw_path(path, paint));
            assert_eq!(work.multisample_passes, 1, "{name}, frame {frame}");
            assert!(
                pixels.iter().any(|pixel| pixel[3] == 255),
                "{name}, frame {frame}: drawn"
            );
        }
    }
    // The wedge's mesh for its stroke and for its fill, and the comb's
    // refusal beside its mesh.
    assert_eq!(bench.painter.batcher.path_cache.len(), 4);
}

/// The pages a fill's tiles lie in are charged to the path cache while a
/// fill lies in them and given back when the last one leaves; the fill is
/// then cut again and reads back as before.
#[test]
fn the_pages_of_tiles_are_charged_while_a_fill_lies_in_them() {
    let Some(mut bench) = Bench::new("path tiles memory") else {
        return;
    };
    let path = polygon(&pentagram(64.0, 64.0, 50.0), PathFillType::EvenOdd);
    let paint = Paint::fill(Color::WHITE);
    assert_eq!(bench.path_bytes(), 0);
    let (_, before) = bench.frame(|painter| painter.draw_path(&path, &paint));
    // The first page of pieces, of vertices and of indices.
    let pages = (2048 + 4096) * 16 + 8192 * 4;
    let held = bench.path_bytes();
    assert!(
        held >= pages && held < 2 * pages,
        "the cache holds its entry and three pages: {held}"
    );
    let (_, _) = bench.frame(|painter| painter.draw_path(&path, &paint));
    assert_eq!(bench.path_bytes(), held, "a second draw holds no more");

    use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};
    let freed = bench.painter.batcher.path_cache.evict_oldest(
        MemoryClass::Cache,
        DrawTick::from_count(u64::MAX),
        u64::MAX,
    );
    assert_eq!(freed.bytes, held, "eviction frees what the cache reported");
    assert_eq!(bench.path_bytes(), 0);

    let (work, after) = bench.frame(|painter| painter.draw_path(&path, &paint));
    assert!(
        work.uploaded_bytes > 40,
        "the fill is cut and uploaded again"
    );
    assert_eq!(bench.path_bytes(), held);
    assert_eq!(before, after, "and reads back as before");
}

/// A budget too small for the first pages of tiles refuses the frame with
/// the bytes it asked for, and the frame after a larger budget is drawn: the
/// refusal leaves nothing half placed.
#[test]
fn a_refused_page_of_tiles_refuses_the_frame_and_the_next_one_draws() {
    let Some(mut bench) = Bench::new("path tiles refused") else {
        return;
    };
    let path = polygon(&pentagram(64.0, 64.0, 50.0), PathFillType::NonZero);
    let paint = Paint::fill(Color::WHITE);
    let (_, drawn) = bench.frame(|painter| painter.draw_path(&path, &paint));

    let mut refused = Bench::new("path tiles refused").expect("the device was there");
    // Four budgets of 8 KiB are the hard limit: less than a page of pieces.
    refused
        .painter
        .memory_mut()
        .set_explicit_budget(Some(8 * 1024));
    let result = refused.try_frame(|painter| painter.draw_path(&path, &paint));
    assert!(
        matches!(
            result,
            Err(crate::error::Error::PreparedResourceLimit {
                resource: "path tile page bytes",
                ..
            })
        ),
        "the frame is refused: {:?}",
        result.map(|(work, _)| work)
    );
    refused.painter.memory_mut().set_explicit_budget(None);
    let (work, pixels) = refused.frame(|painter| painter.draw_path(&path, &paint));
    assert_eq!(work.multisample_passes, 0);
    assert!(
        pixels == drawn,
        "the frame after the refusal is the whole fill"
    );
}

/// A recording kept between frames draws its fills as tiles again, and a
/// fill evicted under it is missed at the splice and recorded anew.
#[test]
fn a_kept_recording_draws_its_fills_as_tiles_until_one_is_evicted() {
    let Some(mut bench) = Bench::new("path tiles in a kept recording") else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_path(
        &polygon(&pentagram(64.0, 64.0, 50.0), PathFillType::EvenOdd),
        &Paint::fill(Color::rgb(60, 190, 90)),
    );
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    let scene = Scene::new(tree);

    let frame = |bench: &mut Bench| {
        let mut hits = 0;
        let mut recorded = 0;
        let (work, pixels) = bench.frame(|painter| {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
            let walk = crate::layers::recorder::record_scene(
                scene.version(),
                None,
                crate::record::cache::CachePolicy::Enabled,
                &mut dispatcher,
            )
            .expect("scene records");
            (hits, recorded) = (walk.recording_cache_hits, walk.chunks_recorded);
        });
        (work, pixels, hits, recorded)
    };
    let (_, first, ..) = frame(&mut bench);
    let _ = frame(&mut bench);
    let _ = frame(&mut bench);
    let (work, kept, hits, _) = frame(&mut bench);
    assert!(hits > 0, "the recording is kept");
    assert_eq!(work.multisample_passes, 0);
    assert_eq!(work.uploaded_bytes, 40, "a kept fill uploads its instance");
    assert_eq!(kept, first);

    use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};
    let _ = bench.painter.batcher.path_cache.evict_oldest(
        MemoryClass::Cache,
        DrawTick::from_count(u64::MAX),
        u64::MAX,
    );
    let (_, again, hits, recorded) = frame(&mut bench);
    assert_eq!(hits, 0, "an evicted fill is missed at the splice");
    assert!(recorded > 0, "and its chunk is recorded again");
    assert_eq!(again, first);
}

/// Fills that differ by where they start are one set of tiles and one draw,
/// whatever part of a pixel each starts at (ADR-0512 §1), and each holds the
/// share of every pixel it covers there. A fill of another shape is a set and
/// a draw of its own.
#[test]
fn fills_that_differ_by_their_place_are_one_set_of_tiles_and_one_draw() {
    let Some(mut bench) = Bench::new("path tiles placed") else {
        return;
    };
    let places = [
        (6.0, 5.0),
        (47.3, 9.61),
        (88.77, 4.2),
        (20.5, 70.25),
        (71.125, 66.9),
    ];
    let wedge = |(x, y): (f64, f64)| [(x, y), (x + 31.4, y + 7.3), (x + 9.2, y + 43.6)];
    let draw = |painter: &mut FramePainter| {
        for place in places {
            painter.draw_path(
                &polygon(&wedge(place), PathFillType::NonZero),
                &Paint::fill(Color::WHITE),
            );
        }
    };
    let (work, pixels) = bench.frame(draw);
    assert_eq!(
        bench.painter.batcher.path_cache.len(),
        1,
        "one set of tiles"
    );
    assert_eq!(work.draws, 1, "one draw of five instances");
    assert_eq!(work.multisample_passes, 0);
    let inside = |x: f64, y: f64| {
        places
            .iter()
            .any(|&place| winding(&wedge(place), x, y) != 0)
    };
    let error = edge_error(&pixels, inside, EXACT);
    assert!(
        error.edge_pixels > 200 && error.past == 0 && error.mean <= 1.0 / 64.0,
        "{error:?}"
    );
    let (warm, _) = bench.frame(draw);
    assert_eq!(
        warm.uploaded_bytes,
        5 * 40,
        "a warm frame uploads the instances"
    );

    let (work, _) = bench.frame(|painter| {
        draw(painter);
        painter.draw_path(
            &polygon(
                &[(100.0, 90.0), (120.0, 96.0), (104.0, 120.0), (96.0, 100.0)],
                PathFillType::NonZero,
            ),
            &Paint::fill(Color::WHITE),
        );
    });
    assert_eq!(bench.painter.batcher.path_cache.len(), 2);
    assert_eq!(work.draws, 2);
}

/// Fills of two shapes in one frame each draw their own tiles: the indices
/// of the second count from where its vertices lie in the page, since no
/// draw adds a base vertex (WebGL2 has none).
#[test]
fn fills_of_two_shapes_each_draw_their_own_tiles() {
    let Some(mut bench) = Bench::new("path tiles of two shapes") else {
        return;
    };
    let triangle = [(10.3, 12.6), (58.2, 20.1), (22.7, 55.4)];
    let hexagon: Vec<(f64, f64)> = (0..6)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::TAU / 6.0 + 0.2;
            (88.4 + 30.0 * angle.cos(), 84.7 + 30.0 * angle.sin())
        })
        .collect();
    let paths = [
        polygon(&triangle, PathFillType::NonZero),
        polygon(&hexagon, PathFillType::NonZero),
    ];
    let (work, pixels) = bench.frame(|painter| {
        for path in &paths {
            painter.draw_path(path, &Paint::fill(Color::WHITE));
        }
    });
    assert_eq!((work.multisample_passes, work.draws), (0, 2), "{work:?}");
    let inside = |x: f64, y: f64| winding(&triangle, x, y) != 0 || winding(&hexagon, x, y) != 0;
    let error = edge_error(&pixels, inside, EXACT);
    assert!(error.edge_pixels > 150 && error.past == 0, "{error:?}");
}

/// Icons drawn in turn, row after row, come to a draw a shape, and the frame
/// is the one that draws each shape's copies together. A copy that meets the
/// shape between it and the last of its own stays over it.
#[test]
fn icons_drawn_in_turn_are_a_draw_a_shape() {
    let Some(mut bench) = Bench::new("path tiles of icons in turn") else {
        return;
    };
    let shapes = [
        polygon(&pentagram(0.0, 0.0, 8.0), PathFillType::EvenOdd),
        polygon(
            &[(-7.0, -6.0), (8.0, 0.5), (-5.5, 7.0)],
            PathFillType::NonZero,
        ),
        polygon(
            &[(0.0, -8.0), (6.5, 0.0), (0.0, 8.0), (-6.5, 0.0)],
            PathFillType::NonZero,
        ),
    ];
    // Six rows of three icons, each copy in a colour of its own.
    let copies: Vec<(usize, f64, f64, Color)> = (0..18)
        .map(|at| {
            let (row, shape) = (at / 3, at % 3);
            let (x, y) = (14.3 + shape as f64 * 30.0, 11.6 + row as f64 * 20.4);
            let color = Color::rgba(250 - 9 * at as u8, 40 + 11 * at as u8, 90, 200);
            (shape, x, y, color)
        })
        .collect();
    let mut draw = |copies: &[(usize, f64, f64, Color)]| {
        bench.frame(|painter| {
            for &(shape, x, y, color) in copies {
                painter.save();
                painter.translate(Offset::new(x, y));
                painter.draw_path(&shapes[shape], &Paint::fill(color));
                painter.restore();
            }
        })
    };
    let (work, in_turn) = draw(&copies);
    assert_eq!((work.multisample_passes, work.draws), (0, 3), "{work:?}");
    let mut together = copies.clone();
    together.sort_by_key(|copy| copy.0);
    let (work, by_shape) = draw(&together);
    assert_eq!(work.draws, 3, "{work:?}");
    assert!(in_turn == by_shape, "the order changed the image");

    // The second shape again, over the third one's first copy: it may not
    // join the draw under it.
    let over = [copies.clone(), vec![(1, 74.3, 11.6, Color::WHITE)]].concat();
    let (work, pixels) = draw(&over);
    assert_eq!(work.draws, 4, "{work:?}");
    let centre = pixels[11 * SIZE as usize + 73];
    assert_eq!(centre, [255; 4], "the last icon is on top");
}

/// Fills of one shape are one draw only under one scissor and one clip:
/// under two of either, each is cut by its own.
#[test]
fn fills_of_one_shape_under_different_scissors_are_separate_draws() {
    let Some(mut bench) = Bench::new("path tiles under scissors") else {
        return;
    };
    let path = polygon(&pentagram(32.0, 32.0, 24.0), PathFillType::NonZero);
    let paint = Paint::fill(Color::rgb(180, 50, 210));
    let (work, pixels) = bench.frame(|painter| {
        painter.save();
        painter.clip_rect(
            Rect::from_xywh(0.0, 0.0, 30.0, 128.0),
            flui_painting::paint::Clip::HardEdge,
        );
        painter.draw_path(&path, &paint);
        painter.restore();

        painter.save();
        painter.clip_rect(
            Rect::from_xywh(82.0, 0.0, 46.0, 128.0),
            flui_painting::paint::Clip::HardEdge,
        );
        painter.translate(Offset::new(48.0, 0.0));
        painter.draw_path(&path, &paint);
        painter.restore();
    });
    assert_eq!(work.draws, 2, "{work:?}");
    assert_eq!(bench.painter.batcher.path_cache.len(), 1);
    let at = |x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    // The star's middle is at (32, 32) and at (80, 32).
    assert_eq!(at(28, 32), [180, 50, 210, 255], "inside the first scissor");
    assert_eq!(at(34, 32), [0; 4], "the first star past its scissor");
    assert_eq!(at(78, 32), [0; 4], "the second star before its scissor");
    assert_eq!(at(84, 32), [180, 50, 210, 255], "inside the second scissor");

    // A quad drawn twice in one place under two rounded clips of one box,
    // so of one scissor: the first cuts the pixel in its corner, the
    // second, of a smaller radius, draws it.
    let quad = polygon(
        &[(8.0, 8.0), (56.0, 10.0), (54.0, 56.0), (10.0, 54.0)],
        PathFillType::NonZero,
    );
    let (work, pixels) = bench.frame(|painter| {
        for radius in [20.0, 4.0] {
            painter.save();
            painter.clip_rrect(
                flui_foundation::geometry::RRect::from_rect_circular(
                    Rect::from_xywh(12.0, 12.0, 40.0, 40.0),
                    radius,
                ),
                flui_painting::paint::Clip::AntiAlias,
            );
            painter.draw_path(&quad, &paint);
            painter.restore();
        }
    });
    assert_eq!((work.multisample_passes, work.draws), (0, 2), "{work:?}");
    let at = |x: u32, y: u32| pixels[(y * SIZE + x) as usize];
    assert_eq!(
        at(15, 15),
        [180, 50, 210, 255],
        "the corner the first clip cuts and the second keeps"
    );
    assert_eq!(at(12, 12), [0; 4], "the corner both cut");
}

/// A layer's offscreen target covers the fills drawn into it as tiles: an
/// instance is all the segment holds of one, and a layer sized without its
/// box crops the fill or drops it.
#[test]
fn a_layer_is_sized_to_the_fills_drawn_into_it_as_tiles() {
    let Some(mut bench) = Bench::new("path tiles in a layer") else {
        return;
    };
    let path = polygon(&pentagram(64.0, 64.0, 44.0), PathFillType::NonZero);
    let layers = [
        ("opacity", Layer::from(flui_layer::OpacityLayer::new(0.5))),
        (
            "blur",
            Layer::from(flui_layer::ImageFilterLayer::new(
                flui_painting::paint::ImageFilter::blur(flui_painting::paint::FilterLength::new(
                    1.0,
                )),
            )),
        ),
    ];
    for (name, layer) in layers {
        let mut canvas = Canvas::new();
        canvas.draw_path(&path, &Paint::fill(Color::RED));
        let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
        let root = tree.root();
        let node = tree.push_child(root, layer);
        tree.push_child(node, Layer::from(PictureLayer::new(canvas.finish())));
        let scene = Scene::new(tree);
        let (work, pixels) = bench.frame(|painter| {
            let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
            crate::layers::recorder::record_scene(
                scene.version(),
                None,
                crate::record::cache::CachePolicy::Bypass,
                &mut dispatcher,
            )
            .expect("scene records");
        });
        assert_eq!(work.multisample_passes, 0, "{name}: the fill is tiles");
        // The star's middle and the inside of each of its five points.
        let points = (0..5).map(|corner| {
            let angle =
                -std::f64::consts::FRAC_PI_2 + f64::from(corner) * std::f64::consts::TAU / 5.0;
            (64.0 + 36.0 * angle.cos(), 64.0 + 36.0 * angle.sin())
        });
        for (x, y) in points.chain([(64.0, 64.0)]) {
            let red = pixels[(y as u32 * SIZE + x as u32) as usize];
            assert!(
                red[3] >= 120,
                "{name}: the fill at ({x:.0}, {y:.0}) reads {red:?}"
            );
        }
    }
}

/// A fill that says it shares its edges is drawn from triangles whatever
/// its path is made as: a path made as a rectangle is not the analytic
/// rectangle then, whose edge is covered at one sample as a tile's is.
#[test]
fn a_shape_that_shares_its_edges_is_drawn_from_triangles() {
    let Some(mut bench) = Bench::new("a shape that shares its edges") else {
        return;
    };
    let shape = Path::rectangle(Rect::from_xywh(20.3, 20.3, 60.0, 40.0));
    for (shares_edges, passes) in [(false, 0), (true, 1)] {
        let (work, pixels) = bench.frame(|painter| {
            painter.save();
            painter.translate(Offset::new(64.0, 64.0));
            painter.rotate(0.3);
            painter.translate(Offset::new(-64.0, -64.0));
            painter.draw_path(
                &shape,
                &Paint::fill(Color::WHITE).with_shared_edges(shares_edges),
            );
            painter.restore();
        });
        assert_eq!(
            work.multisample_passes, passes,
            "shares its edges: {shares_edges}"
        );
        assert_eq!(pixels[(40 * SIZE + 50) as usize], [255; 4]);
    }
}
