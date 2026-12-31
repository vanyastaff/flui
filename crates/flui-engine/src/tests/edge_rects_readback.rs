//! A pass whose tessellated edges draw at four samples over the rects that
//! hold them gives the pixels of one that draws at four over its whole target
//! (ADR-0482).

use std::sync::Arc;

use flui_foundation::GpuWork;
use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::{Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{BlendMode, Clip, Paint, Path, Shader, TileMode},
    styling::Color,
};

use crate::{
    device::encoder::FrameEncoder,
    painter::FramePainter,
    replay::edge_rects::{EdgePolicy, EdgeRects, EdgeShape, RectCost},
    tests::support::{create_sampleable_target, readback_pixels, try_test_device_and_queue},
};

const SIZE: u32 = 512;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

struct Bench {
    painter: FramePainter,
    texture: wgpu::Texture,
}

impl Bench {
    fn new(reason: &str) -> Option<Self> {
        let (device, queue) = try_test_device_and_queue(reason)?;
        let (texture, _view) =
            create_sampleable_target(&device, "edge rects target", SIZE, SIZE, FORMAT);
        Some(Self {
            painter: FramePainter::with_shared_device(device, queue, FORMAT, (SIZE, SIZE)),
            texture,
        })
    }

    /// Draws `draw` three times in `shape`, so a path large enough is drawn
    /// from its resident mesh by the last, and answers the last frame.
    fn draw(
        &mut self,
        shape: EdgeShape,
        draw: &dyn Fn(&mut FramePainter),
    ) -> (GpuWork, Vec<[u8; 4]>) {
        *self.painter.edge_policy_mut() = pinned(shape);
        let mut work = GpuWork::default();
        for _ in 0..3 {
            work = self.frame(wgpu::LoadOp::Clear(wgpu::Color::WHITE), draw);
        }
        (work, self.pixels())
    }

    fn frame(
        &mut self,
        load: wgpu::LoadOp<wgpu::Color>,
        draw: &dyn Fn(&mut FramePainter),
    ) -> GpuWork {
        let device = Arc::clone(self.painter.device());
        self.painter.begin_frame().expect("the frame begins");
        draw(&mut self.painter);
        let mut encoder = FrameEncoder::new(&device, None);
        self.painter
            .render_to_texture_with_load(&self.texture, load, &mut encoder)
            .expect("the frame renders");
        let work = encoder.work();
        self.painter
            .submit_encoder(encoder)
            .expect("the frame submits");
        self.painter.finish_frame();
        work
    }

    fn pixels(&self) -> Vec<[u8; 4]> {
        readback_pixels(
            self.painter.device(),
            self.painter.queue(),
            &self.texture,
            SIZE,
            SIZE,
        )
    }
}

/// A sloped triangle, so its edges hold fractional coverage.
fn wedge(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(area.left(), area.top()));
    path.line_to(Point::new(area.right(), area.top() + 9.0));
    path.line_to(Point::new(area.left() + 13.0, area.bottom()));
    path.close();
    path
}

fn wedge_at(painter: &mut FramePainter, x: f64, y: f64, paint: &Paint) {
    painter.draw_path(&wedge(Rect::from_xywh(x, y, 40.0, 40.0)), paint);
}

/// A circle about the origin; from 256 corners on, a path drawn again is
/// drawn from its resident mesh.
fn many_sided(corners: u32) -> Path {
    let mut path = Path::new();
    for corner in 0..corners {
        let turn = std::f64::consts::TAU * f64::from(corner) / f64::from(corners);
        let at = Point::new(40.0 * turn.cos(), 40.0 * turn.sin());
        if corner == 0 {
            path.move_to(at);
        } else {
            path.line_to(at);
        }
    }
    path.close();
    path
}

/// A grid of `side` by `side` squares from (-40, -40) on, each 0.75 wide and 1.25 from the next.
/// Its corners are at quarter pixels, an eighth of a pixel from every sample, so no rounding of a
/// vertex moves a sample across an edge.
fn grid_of_squares(side: u16) -> Path {
    let mut path = Path::new();
    for row in 0..side {
        for column in 0..side {
            let left = f64::from(column) * 1.25 - 40.0;
            let top = f64::from(row) * 1.25 - 40.0;
            path.move_to(Point::new(left, top));
            path.line_to(Point::new(left + 0.75, top));
            path.line_to(Point::new(left + 0.75, top + 0.75));
            path.line_to(Point::new(left, top + 0.75));
            path.close();
        }
    }
    path
}

/// `shape` with one GPU's weights, so a case takes the same rects on each.
fn pinned(shape: EdgeShape) -> EdgePolicy {
    EdgePolicy {
        shape,
        cost: RectCost::SHARED_MEMORY,
    }
}

/// A path in `shader` drawn from triangles: one that says its edges are shared
/// is not drawn as tiles.
fn shaded(shader: Shader) -> Paint {
    Paint::fill(Color::BLACK)
        .with_shader(shader)
        .with_shared_edges(true)
}

/// Translucent analytic shapes under and over the whole page, so a rect that
/// blended them twice, or drew over the wrong seed, shows.
fn page(painter: &mut FramePainter) {
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, 512.0, 512.0),
        &Paint::fill(Color::rgba(30, 90, 200, 90)),
    );
    for step in 0..8_u32 {
        let at = f64::from(step) * 61.0 + 5.3;
        painter.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(at, at, 70.5, 50.25), 9.0),
            &Paint::fill(Color::rgba(200, 40, 60, 120)),
        );
    }
}

fn translucent() -> Paint {
    Paint::fill(Color::rgba(20, 140, 60, 170)).with_shared_edges(true)
}

#[track_caller]
fn assert_same(name: &str, whole: &[[u8; 4]], rects: &[[u8; 4]]) {
    for (at, (whole, rects)) in whole.iter().zip(rects).enumerate() {
        let far = whole.iter().zip(rects).any(|(a, b)| a.abs_diff(*b) > 1);
        assert!(
            !far,
            "{name}: ({}, {}) is {rects:?} in the rects and {whole:?} over the whole target",
            at % SIZE as usize,
            at / SIZE as usize,
        );
    }
}

/// One frame each: what it draws, and the four-sample passes its rects take.
type Case = (&'static str, u64, fn(&mut FramePainter));

const CASES: [Case; 14] = [
    // The fill's tiles have no edge of triangles: they are drawn at one
    // sample outside the wedge's rect and at four inside it. Its corners
    // and the sides of its tiles lie on whole pixels, where one sample and
    // four give the same.
    (
        "a fill's tiles under a path and away from it",
        1,
        |painter| {
            page(painter);
            let mut piece = Path::new();
            piece.move_to(Point::new(20.0, 20.0));
            for (x, y) in [
                (300.0, 20.0),
                (300.0, 120.0),
                (120.0, 120.0),
                (120.0, 300.0),
                (20.0, 300.0),
            ] {
                piece.line_to(Point::new(x, y));
            }
            piece.close();
            painter.draw_path(&piece, &Paint::fill(Color::rgba(90, 20, 160, 200)));
            wedge_at(painter, 40.0, 30.0, &translucent());
        },
    ),
    ("a path over a page", 1, |painter| {
        page(painter);
        wedge_at(painter, 40.0, 30.0, &translucent());
    }),
    ("paths in opposite corners", 2, |painter| {
        page(painter);
        wedge_at(painter, 4.5, 4.25, &translucent());
        wedge_at(painter, 460.5, 460.75, &translucent());
        painter.draw_rect(
            Rect::from_xywh(20.5, 20.5, 470.0, 470.0),
            &Paint::fill(Color::rgba(250, 200, 0, 60)),
        );
    }),
    ("a resident mesh, scaled and turned", 1, |painter| {
        page(painter);
        painter.save();
        painter.translate(Offset::new(300.0, 200.0));
        painter.rotate(0.43);
        painter.scale(1.35, 0.65);
        painter.draw_path(&many_sided(300), &translucent());
        painter.restore();
    }),
    ("a gradient path", 1, |painter| {
        page(painter);
        painter.draw_path(
            &wedge(Rect::from_xywh(300.0, 60.0, 90.0, 70.0)),
            &shaded(Shader::linear_gradient(
                Offset::new(300.0, 60.0),
                Offset::new(390.0, 130.0),
                [Color::RED, Color::BLUE],
                TileMode::Clamp,
            )),
        );
    }),
    ("a radial gradient path", 1, |painter| {
        page(painter);
        painter.draw_path(
            &wedge(Rect::from_xywh(300.0, 60.0, 90.0, 70.0)),
            &shaded(Shader::radial_gradient(
                Offset::new(330.0, 80.0),
                50.0,
                [Color::RED, Color::BLUE],
                TileMode::Clamp,
                None,
                None,
            )),
        );
    }),
    ("a sweep gradient path", 1, |painter| {
        page(painter);
        painter.draw_path(
            &wedge(Rect::from_xywh(300.0, 60.0, 90.0, 70.0)),
            &shaded(Shader::sweep_gradient(
                Offset::new(330.0, 80.0),
                [Color::RED, Color::BLUE],
                TileMode::Clamp,
                0.0,
                std::f64::consts::TAU,
            )),
        );
    }),
    ("a path at the corner of a far group", 1, |painter| {
        page(painter);
        painter.save_layer(
            Some(Rect::from_xywh(330.0, 340.0, 140.0, 140.0)),
            &Paint::fill(Color::rgba(0, 0, 0, 128)),
        );
        painter.draw_rect(
            Rect::from_xywh(330.0, 340.0, 140.0, 140.0),
            &Paint::fill(Color::rgba(250, 200, 0, 160)),
        );
        wedge_at(painter, 331.5, 341.25, &translucent());
        painter.restore_layer();
    }),
    ("a translucent stroke that crosses itself", 1, |painter| {
        page(painter);
        let mut path = Path::new();
        path.move_to(Point::new(100.0, 300.0));
        path.line_to(Point::new(180.0, 380.0));
        path.line_to(Point::new(180.0, 300.0));
        path.line_to(Point::new(100.0, 380.0));
        painter.draw_path(
            &path,
            &Paint::stroke(Color::rgba(0, 0, 0, 120), 9.0).with_shared_edges(true),
        );
    }),
    ("clipped runs", 1, |painter| {
        page(painter);
        painter.save();
        painter.clip_rrect(
            RRect::from_rect_circular(Rect::from_xywh(210.5, 210.5, 60.0, 60.0), 20.0),
            Clip::AntiAlias,
        );
        wedge_at(painter, 215.0, 212.0, &translucent());
        painter.draw_rect(
            Rect::from_xywh(200.0, 240.0, 100.0, 20.0),
            &Paint::fill(Color::rgba(0, 0, 0, 90)),
        );
        painter.restore();
        painter.draw_rect(
            Rect::from_xywh(205.0, 205.0, 80.0, 10.0),
            &Paint::fill(Color::rgba(0, 0, 0, 90)),
        );
    }),
    // A mode a blend state expresses draws in the pass of what is around it.
    ("a blend a pass's target weighs", 1, |painter| {
        page(painter);
        wedge_at(
            painter,
            330.0,
            330.0,
            &translucent().with_blend_mode(BlendMode::Xor),
        );
        wedge_at(
            painter,
            340.0,
            330.0,
            &translucent().with_blend_mode(BlendMode::Plus),
        );
    }),
    // A shape under an advanced blend is a quad that reads a copy, at one sample as the box on whole pixels it
    // is, and ends the segment, so the second path's pass loads.
    ("a pass that loads", 2, |painter| {
        page(painter);
        wedge_at(painter, 40.0, 40.0, &translucent());
        painter.draw_rect(
            Rect::from_xywh(120.0, 120.0, 8.0, 8.0),
            &Paint::fill(Color::rgb(200, 120, 40)).with_blend_mode(BlendMode::Overlay),
        );
        page(painter);
        wedge_at(painter, 400.0, 40.0, &translucent());
    }),
    // Their triangles have no edge between pixels, so they ask for no rect (`TessEdges`): one
    // that held them would be the page.
    ("tints of the whole page around a path", 1, |painter| {
        let tint = |mode| Paint::fill(Color::rgba(200, 120, 40, 90)).with_blend_mode(mode);
        page(painter);
        let whole = Rect::from_xywh(0.0, 0.0, 512.0, 512.0);
        painter.draw_rect(whole, &tint(BlendMode::SrcAtop));
        wedge_at(painter, 40.0, 40.0, &translucent());
        painter.draw_rect(whole, &tint(BlendMode::Screen));
    }),
    // The layer's texture starts at its region, not at the window's corner.
    ("a group's own target", 1, |painter| {
        page(painter);
        painter.save_layer(
            Some(Rect::from_xywh(130.0, 90.0, 330.0, 330.0)),
            &Paint::fill(Color::rgba(0, 0, 0, 128)),
        );
        painter.draw_rect(
            Rect::from_xywh(140.0, 100.0, 300.0, 300.0),
            &Paint::fill(Color::rgba(250, 200, 0, 160)),
        );
        wedge_at(painter, 380.5, 340.25, &translucent());
        painter.restore_layer();
    }),
];

/// Every kind of tessellated run, the runs around it, clips, a loading pass
/// and an offscreen's origin give the pixels of a whole-target pass, within
/// the 1/255 a resolve rounds by, and resolve fewer bytes.
#[test]
fn edge_rects_give_the_pixels_of_a_whole_target_pass() {
    let Some(mut bench) = Bench::new("edge rects against a whole target") else {
        return;
    };
    let (_, page_alone) = bench.draw(EdgeShape::Whole, &page);
    for (name, passes, draw) in CASES {
        let (whole_work, whole) = bench.draw(EdgeShape::Whole, &draw);
        let (work, rects) = bench.draw(EdgeShape::Rects, &draw);
        assert_ne!(whole, page_alone, "{name}: precondition: the case draws");
        assert_same(name, &whole, &rects);
        assert_eq!(work.multisample_passes, passes, "{name}: {work:?}");
        assert_eq!(work.sample_downgrades, 0, "{name}");
        assert_eq!(
            work.texture_creations, 0,
            "{name}: a warm frame creates no texture"
        );
        assert!(
            work.resolved_bytes < whole_work.resolved_bytes / 4,
            "{name}: {} bytes resolved in rects, {} over the whole target",
            work.resolved_bytes,
            whole_work.resolved_bytes
        );
    }
}

/// A frame that loads its root blends a rect's runs once, over what the root
/// held.
#[test]
fn edge_rects_of_a_loaded_root_keep_what_it_held() {
    let Some(mut bench) = Bench::new("edge rects over a loaded root") else {
        return;
    };
    let mut over = |shape| {
        *bench.painter.edge_policy_mut() = pinned(shape);
        bench.frame(wgpu::LoadOp::Clear(wgpu::Color::WHITE), &page);
        bench.frame(wgpu::LoadOp::Load, &|painter| {
            wedge_at(painter, 60.0, 60.0, &translucent());
            painter.draw_rect(
                Rect::from_xywh(50.0, 50.0, 80.0, 30.0),
                &Paint::fill(Color::rgba(0, 0, 0, 90)),
            );
        });
        bench.pixels()
    };
    let whole = over(EdgeShape::Whole);
    let rects = over(EdgeShape::Rects);
    assert_same("a loaded root", &whole, &rects);
}

/// Paths over the whole page take no more rects than a pass is bounded to,
/// and give the same pixels.
#[test]
fn paths_all_over_a_page_take_at_most_the_rects_a_pass_may_have() {
    let Some(mut bench) = Bench::new("edge rects of a spread page") else {
        return;
    };
    let draw = |painter: &mut FramePainter| {
        page(painter);
        for at in 0..25_u32 {
            let (x, y) = (f64::from(at % 5) * 100.0, f64::from(at / 5) * 100.0);
            wedge_at(painter, x + 4.5, y + 4.5, &translucent());
        }
    };
    let (_, whole) = bench.draw(EdgeShape::Whole, &draw);
    let (work, rects) = bench.draw(EdgeShape::Rects, &draw);
    assert_same("a spread page", &whole, &rects);
    assert!(work.multisample_passes <= EdgeRects::MAX as u64, "{work:?}");
}

/// A pass whose edges are all clipped away draws the rest of its runs at one
/// sample.
#[test]
fn edges_outside_the_target_open_no_four_sample_pass() {
    let Some(mut bench) = Bench::new("edges off the page") else {
        return;
    };
    let draw = |painter: &mut FramePainter| {
        page(painter);
        painter.save();
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 100.0, 100.0), Clip::HardEdge);
        wedge_at(painter, 200.0, 200.0, &translucent());
        painter.restore();
    };
    let (_, whole) = bench.draw(EdgeShape::Whole, &draw);
    let (work, rects) = bench.draw(EdgeShape::Rects, &draw);
    assert_same("no edge in view", &whole, &rects);
    assert_eq!(work.multisample_passes, 0);
    assert_eq!(work.sample_downgrades, 0);
}

/// A rect the ledger refuses leaves its edges aliased and counts a downgrade;
/// the frame is drawn.
#[test]
fn a_refused_rect_draws_its_edges_at_one_sample() {
    let Some(mut bench) = Bench::new("a refused edge rect") else {
        return;
    };
    // A 64x64 attachment is 65,536 B at four samples, past the hard limit of
    // four 8 KiB budgets.
    bench
        .painter
        .memory_mut()
        .set_explicit_budget(Some(8 * 1024));
    *bench.painter.edge_policy_mut() = pinned(EdgeShape::Rects);
    let work = bench.frame(wgpu::LoadOp::Clear(wgpu::Color::WHITE), &|painter| {
        wedge_at(
            painter,
            8.0,
            8.0,
            &Paint::fill(Color::BLUE).with_shared_edges(true),
        );
    });
    assert_eq!(work.sample_downgrades, 1);
    assert_eq!(work.multisample_passes, 0);
    let pixels = bench.pixels();
    let blue = [0, 0, 255, 255];
    assert_eq!(pixels[(24 * SIZE + 20) as usize], blue, "the path is drawn");
    assert!(
        pixels
            .iter()
            .all(|pixel| *pixel == blue || *pixel == [255; 4]),
        "one sample gives no edge a fraction"
    );
}

/// A rect whose attachment fits the ledger without its scratch takes neither, and
/// draws its edges aliased, not the frame an error.
#[test]
fn a_refused_scratch_draws_its_edges_at_one_sample() {
    let Some(mut bench) = Bench::new("a refused edge rect scratch") else {
        return;
    };
    // Four budgets hold the 65,536 B of a 64x64 attachment at four samples and
    // not the 16,384 B of its scratch beside it.
    bench
        .painter
        .memory_mut()
        .set_explicit_budget(Some(19 * 1024));
    *bench.painter.edge_policy_mut() = pinned(EdgeShape::Rects);
    let work = bench.frame(wgpu::LoadOp::Clear(wgpu::Color::WHITE), &|painter| {
        wedge_at(
            painter,
            8.0,
            8.0,
            &Paint::fill(Color::BLUE).with_shared_edges(true),
        );
    });
    assert_eq!(work.texture_creations, 0, "the attachment is not made");
    assert_eq!(work.sample_downgrades, 1);
    assert_eq!(work.multisample_passes, 0);
    assert_eq!(
        bench.pixels()[(24 * SIZE + 20) as usize],
        [0, 0, 255, 255],
        "the path is drawn"
    );
}

/// A rect that loads needs two scratches, one it is seeded from and one it
/// resolves into. A limit that holds its attachment and one of them grants
/// neither, and the edges are drawn aliased over the image.
#[test]
fn a_loading_rect_is_granted_both_its_scratches_or_none() {
    // The 65,536 B attachment of a 64x64 rect and 16,384 B a scratch: four
    // budgets hold one scratch beside it, then both.
    for (budget, granted) in [(22 * 1024, false), (24 * 1024, true)] {
        let Some(mut bench) = Bench::new("the scratches of a loading edge rect") else {
            return;
        };
        *bench.painter.edge_policy_mut() = pinned(EdgeShape::Rects);
        bench.painter.memory_mut().set_explicit_budget(Some(budget));
        let work = bench.frame(wgpu::LoadOp::Load, &|painter| {
            wedge_at(
                painter,
                8.0,
                8.0,
                &Paint::fill(Color::BLUE).with_shared_edges(true),
            );
        });
        assert_eq!(
            (
                work.multisample_passes,
                work.sample_downgrades,
                work.texture_creations
            ),
            if granted { (1, 0, 3) } else { (0, 1, 0) },
            "a budget of {budget}"
        );
        let pixels = bench.pixels();
        assert_eq!(pixels[(24 * SIZE + 20) as usize], [0, 0, 255, 255]);
        assert_eq!(
            pixels[(220 * SIZE + 220) as usize],
            [0; 4],
            "the image it loads, which nothing has drawn into"
        );
    }
}

/// A partial frame whose rect the ledger refuses four samples is drawn at one,
/// over the background its damage is cleared to.
#[test]
fn a_partial_frame_refused_its_samples_is_drawn_at_one() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIZE, SIZE)).expect("a capture");
    capture.require_intermediate();
    *capture.edge_policy_mut() = pinned(EdgeShape::Whole);
    capture
        .render_scene(&window_scene(Color::BLACK))
        .expect("a full frame");
    capture.memory_mut().set_explicit_budget(Some(64 * 1024));
    capture.mark_dirty(Rect::from_xywh(64.0, 64.0, 430.0, 430.0));
    capture
        .render_scene(&window_scene(Color::BLUE))
        .expect("a partial frame is drawn, short of memory or not");
    assert!(matches!(
        capture.last_plan(),
        Some(crate::frame::damage::FramePlan::RetainedPartial(_))
    ));
    let work = capture.counters().gpu;
    assert_eq!((work.multisample_passes, work.sample_downgrades), (0, 1));
    let rgba = capture.read_rgba().expect("a readback");
    let pixels = rgba.as_chunks::<4>().0;
    assert_eq!(pixels[(430 * SIZE + 432) as usize], [0, 0, 255, 255]);
    assert_eq!(pixels[(200 * SIZE + 200) as usize], [240, 240, 240, 255]);
}

/// A pass of more triangles than are worth searching draws whole, until the
/// path is drawn from its resident mesh, whose box is known.
#[test]
fn a_dense_path_is_bounded_once_its_mesh_is_resident() {
    let Some(mut bench) = Bench::new("edge rects of a dense path") else {
        return;
    };
    let path = grid_of_squares(65);
    let draw = |painter: &mut FramePainter| {
        painter.save();
        painter.translate(Offset::new(100.0, 100.0));
        painter.draw_path(&path, &translucent());
        painter.restore();
    };
    *bench.painter.edge_policy_mut() = pinned(EdgeShape::Rects);
    let clear = wgpu::LoadOp::Clear(wgpu::Color::WHITE);
    let baked = bench.frame(clear, &draw);
    let baked_pixels = bench.pixels();
    bench.frame(clear, &draw);
    let resident = bench.frame(clear, &draw);
    assert_eq!(baked.resolved_bytes, u64::from(SIZE * SIZE * 4));
    assert_eq!(resident.resolved_bytes, 128 * 128 * 4);
    assert_same("a dense path", &baked_pixels, &bench.pixels());
}

/// The caret of a partial frame that repaints most of its window.
fn window_scene(caret: Color) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 512.0, 512.0),
        &Paint::fill(Color::rgb(240, 240, 240)),
    );
    canvas.draw_path(
        &wedge(Rect::from_xywh(420.0, 400.0, 40.0, 40.0)),
        &Paint::fill(caret).with_shared_edges(true),
    );
    canvas.draw_rect(
        Rect::from_xywh(100.0, 380.0, 400.0, 40.0),
        &Paint::fill(Color::rgba(0, 90, 200, 80)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A partial frame bounds its four samples to the edges inside its damage, and
/// leaves the pixels a full frame leaves.
#[test]
fn a_partial_frame_bounds_its_samples_to_the_edges_in_its_damage() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((SIZE, SIZE)).expect("a capture");
    capture.require_intermediate();
    let mut partial = |shape| {
        *capture.edge_policy_mut() = pinned(shape);
        capture.mark_full_repaint();
        capture
            .render_scene(&window_scene(Color::BLACK))
            .expect("a full frame");
        capture.mark_dirty(Rect::from_xywh(64.0, 64.0, 430.0, 430.0));
        capture
            .render_scene(&window_scene(Color::BLUE))
            .expect("a partial frame");
        assert!(matches!(
            capture.last_plan(),
            Some(crate::frame::damage::FramePlan::RetainedPartial(_))
        ));
        (
            capture.counters().gpu,
            capture.read_rgba().expect("a readback"),
        )
    };
    let (whole_work, whole) = partial(EdgeShape::Whole);
    let (work, rects) = partial(EdgeShape::Rects);
    assert_eq!(whole_work.resolved_bytes, 448 * 448 * 4);
    assert_eq!(work.resolved_bytes, 64 * 64 * 4);
    assert_eq!(work.multisample_passes, 1);
    assert_same(
        "a partial frame",
        whole.as_chunks::<4>().0,
        rects.as_chunks::<4>().0,
    );
}
