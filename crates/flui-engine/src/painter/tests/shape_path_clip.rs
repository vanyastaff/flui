//! A clip to a path made as one shape is the clip of that shape.

use super::*;
use crate::record::{clip_chain::ClipOp, clip_geometry::PathShape};
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{Clip, Paint, Path, PathCommand},
    styling::Color,
};

/// What one frame cost and what it left in its target.
struct Rendered {
    work: crate::frame::encoder::GpuWork,
    /// The clip membership work the frame admitted (`GpuResources::admit_clip_work`).
    clip_work: usize,
    pixels: Vec<u8>,
}

/// One painter and its target, for the frames of one test.
struct Stage {
    device: Arc<wgpu::Device>,
    queue: Arc<wgpu::Queue>,
    painter: FramePainter,
    target: wgpu::Texture,
    view: wgpu::TextureView,
    size: (u32, u32),
}

impl Stage {
    fn new(size: (u32, u32)) -> Self {
        let (device, queue) = test_device_and_queue();
        let (target, view) = crate::tests::support::create_target(
            &device,
            "shape path clip",
            size.0,
            size.1,
            READBACK_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        );
        let painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            READBACK_FORMAT,
            size,
        );
        Self {
            device,
            queue,
            painter,
            target,
            view,
            size,
        }
    }

    /// One frame over a black target.
    fn frame(&mut self, draw: impl FnOnce(&mut FramePainter)) -> crate::error::Result<Rendered> {
        let mut encoder = crate::frame::encoder::FrameEncoder::new(&self.device, None);
        {
            let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    resolve_target: None,
                    depth_slice: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
        }
        self.painter.begin_frame()?;
        draw(&mut self.painter);
        let rendered = self.painter.render_to_view(&self.view, &mut encoder);
        let work = encoder.work();
        let clip_work = self.painter.resources.frame_clip_work();
        let submitted = rendered.and_then(|()| self.painter.submit_encoder(encoder).map(drop));
        self.painter.finish_frame();
        submitted?;
        Ok(Rendered {
            work,
            clip_work,
            pixels: crate::tests::support::readback_bytes(
                &self.device,
                &self.queue,
                &self.target,
                self.size.0,
                self.size.1,
            ),
        })
    }
}

impl Rendered {
    fn pixel(&self, width: u32, x: u32, y: u32) -> [u8; 4] {
        let at = (y as usize * width as usize + x as usize) * 4;
        [
            self.pixels[at],
            self.pixels[at + 1],
            self.pixels[at + 2],
            self.pixels[at + 3],
        ]
    }
}

const SIZE: u32 = 96;
const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// Bounds on whole device pixels: a rectangle's clip, rounded or not, fits
/// its bounds to the grid (ADR-0425 §4) and a contour's does not, so only
/// there do the two cut at one edge.
const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);

fn four_corners() -> [Radius<f64>; 4] {
    [
        Radius::circular(4.0),
        Radius::elliptical(20.0, 9.0),
        Radius::ZERO,
        Radius::circular(14.0),
    ]
}

/// The curves of `path` in a path that is no shape: what a clip to `path`
/// cuts at when it walks the contour.
fn contour_of(path: &Path) -> Path {
    let mut contour = Path::new();
    for command in path.commands() {
        match command {
            PathCommand::MoveTo(point) => contour.move_to(point),
            PathCommand::LineTo(point) => contour.line_to(point),
            PathCommand::QuadraticTo(control, end) => contour.quadratic_bezier_to(control, end),
            PathCommand::CubicTo(first, second, end) => contour.cubic_to(first, second, end),
            PathCommand::Close => contour.close(),
        }
    }
    assert_eq!(PathShape::of(&contour), None, "a contour is no shape");
    contour
}

fn turned(painter: &mut FramePainter) {
    let centre = Offset::new(f64::from(SIZE) / 2.0, f64::from(SIZE) / 2.0);
    painter.translate(centre);
    painter.rotate(0.35);
    painter.translate(Offset::new(-centre.dx, -centre.dy));
}

/// A clip to a path made as a rectangle, a rounded rectangle or a rounded
/// superellipse leaves what the clip of that shape leaves: the same links in
/// the chain, bounds fitted to the grid included, the same scissor and the
/// same per-draw slot, hard or antialiased, intersected or cut out, on the
/// grid, off it, scaled and turned.
#[test]
fn a_path_made_as_one_shape_records_the_clip_of_its_shape() {
    type Direct = fn(&mut FramePainter, Clip, ClipOp);
    type Transform = fn(&mut FramePainter);
    let [tl, tr, br, bl] = four_corners();
    let shapes: [(&str, Path, Direct); 4] = [
        ("rectangle", Path::rectangle(BOUNDS), |painter, clip, op| {
            painter.clip_rect_operation(BOUNDS, clip, op);
        }),
        (
            "rounded rectangle with no rounding",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 0.0)),
            |painter, clip, op| painter.clip_rect_operation(BOUNDS, clip, op),
        ),
        (
            "rounded rectangle",
            Path::from_rrect(RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
            |painter, clip, op| {
                let [tl, tr, br, bl] = four_corners();
                painter.clip_rrect_operation(
                    RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl),
                    clip,
                    op,
                );
            },
        ),
        (
            "rounded superellipse",
            Path::from_rsuperellipse(RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
            |painter, clip, op| {
                let [tl, tr, br, bl] = four_corners();
                painter.clip_rsuperellipse_operation(
                    RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl),
                    clip,
                    op,
                );
            },
        ),
    ];
    let transforms: [(&str, Transform); 4] = [
        ("on the grid", |_| {}),
        ("off the grid", |painter| {
            painter.translate(Offset::new(0.3, 0.6));
        }),
        ("scaled, off the grid", |painter| {
            painter.scale(2.0, 1.5);
            painter.translate(Offset::new(0.2, 0.4));
        }),
        ("turned", turned),
    ];
    let (device, queue) = test_device_and_queue();
    let mut painter = FramePainter::with_shared_device(device, queue, READBACK_FORMAT, (256, 256));
    painter.begin_frame().expect("the frame begins");
    let mut recorded = |transform: Transform, clip: &mut dyn FnMut(&mut FramePainter)| {
        painter.save();
        transform(&mut painter);
        clip(&mut painter);
        let left = format!(
            "{} scissor {:?} slot {:?}",
            painter.captured_group_clip().chain.describe(),
            painter.state.current_scissor(),
            painter.state.active_clip(),
        );
        painter.restore();
        left
    };
    for (shape, path, direct) in &shapes {
        for (place, transform) in transforms {
            for clip in [Clip::HardEdge, Clip::AntiAlias] {
                for op in [ClipOp::Intersect, ClipOp::Difference] {
                    let what = format!("{shape}, {place}, {clip:?}, {op:?}");
                    let of_path = recorded(transform, &mut |painter| {
                        painter.clip_path_operation(path, clip, op);
                    });
                    let of_shape = recorded(transform, &mut |painter| direct(painter, clip, op));
                    assert_eq!(of_path, of_shape, "{what}");
                    assert!(!of_path.contains("Path("), "{what}: {of_path}");
                }
            }
        }
    }
    let contour = contour_of(&shapes[2].1);
    let of_contour = recorded(transforms[0].1, &mut |painter| {
        painter.clip_path_operation(&contour, Clip::AntiAlias, ClipOp::Intersect);
    });
    assert!(
        of_contour.contains("Path("),
        "a path that is no shape keeps the path's link: {of_contour}"
    );
    painter.finish_frame();
}

/// How far a pixel's coverage moves between a curve and its contour: a clip
/// flattens a contour to within 0.1 device pixels of the curve
/// (`record::clip_chain::flatten_path`), and an edge that crosses a pixel
/// along its diagonal moves the pixel's coverage by that times the square
/// root of 2.
const FLATTENED: u8 = 40;

/// A clip to a path made as one shape covers the pixels the contour of that
/// path covers: every antialiased pixel within what flattening moves, and a
/// hard clip keeps each pixel the contour covers and none it leaves. Four
/// independent corners, one of them square and one elliptical, radii past
/// the sides, an oval, an oval off the grid (its clip keeps its bounds,
/// ADR-0425 §4: fitted to the grid its edge pixels would move by 76), and a
/// superellipse; intersected and cut out; on the axes and turned.
#[test]
fn a_path_made_as_one_shape_clips_the_pixels_its_contour_covers() {
    let [tl, tr, br, bl] = four_corners();
    let off_the_grid = BOUNDS.translate_offset(Offset::new(0.3, 0.3));
    let shapes: [(&str, Path); 7] = [
        ("rectangle", Path::rectangle(BOUNDS)),
        (
            "rounded rectangle, four corners",
            Path::from_rrect(RRect::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
        ),
        (
            "rounded rectangle whose radii pass its sides",
            Path::from_rrect(RRect::from_rect_circular(BOUNDS, 80.0)),
        ),
        ("oval", Path::oval(BOUNDS)),
        ("oval off the grid", Path::oval(off_the_grid)),
        ("circle", Path::circle(Point::new(42.0, 40.0), 22.0)),
        (
            "rounded superellipse, four corners",
            Path::from_rsuperellipse(RSuperellipse::from_rect_and_corners(BOUNDS, tl, tr, br, bl)),
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, path) in shapes {
        let contour = contour_of(&path);
        for (place, op, is_turned) in [
            ("on the axes", ClipOp::Intersect, false),
            ("turned", ClipOp::Intersect, true),
            ("cut out", ClipOp::Difference, false),
        ] {
            let mut clipped = |path: &Path, clip: Clip| {
                stage
                    .frame(|painter| {
                        if is_turned {
                            turned(painter);
                        }
                        painter.clip_path_operation(path, clip, op);
                        painter.draw_rect(Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0), &fill);
                    })
                    .expect("the clipped frame renders")
            };
            let reference = clipped(&contour, Clip::AntiAlias);
            let soft = clipped(&path, Clip::AntiAlias);
            let hard = clipped(&path, Clip::HardEdge);
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE * SIZE) as usize {
                let (x, y) = (at % SIZE as usize, at / SIZE as usize);
                let what = format!("{name}, {place}, pixel ({x}, {y})");
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= FLATTENED,
                    "{what}: antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - FLATTENED {
                    assert_eq!(coverage(&hard, at), 255, "{what}: hard, covered");
                    covered += 1;
                }
                if expected <= FLATTENED {
                    assert_eq!(coverage(&hard, at), 0, "{what}: hard, left");
                    left += 1;
                }
            }
            assert!(
                covered > 1000 && left > 1000,
                "{name}, {place}: the clip covers a part of the target and leaves a part: \
                 {covered} covered, {left} left"
            );
        }
    }
}

/// The clip of a `Material`, a path made from its rounded rectangle, cuts
/// where the fill of that path ends when the two stand off the grid: both
/// fit their bounds to it (ADR-0425 §4). The fill runs from 12.3 to 72.3 by
/// 10.6 to 54.6 and fits to 12, 72, 11 and 55. A clip left at the contour
/// keeps 76 of the fill's red in column 12, where it covers seven tenths of
/// the pixel, and lays 76 of the content's green over column 72, past the
/// fill.
#[test]
fn a_shape_path_clips_where_its_fill_ends_off_the_grid() {
    let path = Path::from_rrect(RRect::from_rect_circular(BOUNDS, 9.5));
    let mut stage = Stage::new((SIZE, SIZE));
    let frame = stage
        .frame(|painter| {
            painter.translate(Offset::new(0.3, 0.6));
            painter.draw_path(&path, &Paint::fill(Color::RED));
            painter.clip_path_operation(&path, Clip::AntiAlias, ClipOp::Intersect);
            painter.draw_rect(
                Rect::from_ltrb(-100.0, -100.0, 200.0, 200.0),
                &Paint::fill(Color::GREEN),
            );
        })
        .expect("the frame renders");
    // Clear of the corners: their curves end 9.5 from each side.
    for y in 25..40 {
        assert_eq!(frame.pixel(SIZE, 11, y), BLACK, "left of the fill, row {y}");
        assert_eq!(frame.pixel(SIZE, 12, y), GREEN, "first column, row {y}");
        assert_eq!(frame.pixel(SIZE, 71, y), GREEN, "last column, row {y}");
        assert_eq!(
            frame.pixel(SIZE, 72, y),
            BLACK,
            "right of the fill, row {y}"
        );
    }
    for x in 30..55 {
        assert_eq!(
            frame.pixel(SIZE, x, 10),
            BLACK,
            "above the fill, column {x}"
        );
        assert_eq!(frame.pixel(SIZE, x, 11), GREEN, "first row, column {x}");
        assert_eq!(frame.pixel(SIZE, x, 54), GREEN, "last row, column {x}");
        assert_eq!(
            frame.pixel(SIZE, x, 55),
            BLACK,
            "below the fill, column {x}"
        );
    }
}

/// A phone screen of cards, each clipped as a `Material` clips, antialiased
/// to the path of its rounded rectangle, renders within the clip membership
/// work a frame admits (`GpuResources::admit_clip_work`, 1 000 000 000): 780
/// by 1600 device pixels at a ratio of 2, twelve cards of 340 by 240 device
/// pixels with corners of 56.
///
/// A mask that reads the shape samples only the four corner boxes of a card:
/// 12 544 pixels at 64 samples and the other 69 056 once, 871 872 a card. A
/// mask that walks the contour takes 64 samples of every edge for each of
/// the card's 81 600 pixels, and the frame is refused at its third card.
#[test]
fn a_phone_screen_of_material_clips_fits_the_clip_work_of_a_frame() {
    const SCREEN: (u32, u32) = (780, 1600);
    const CARDS: usize = 12;
    /// A fiftieth of what a frame admits.
    const WORK: usize = 20_000_000;
    let cards: Vec<Rect<f64>> = (0..CARDS)
        .map(|card| {
            let (column, row) = ((card % 2) as f64, (card / 2) as f64);
            Rect::from_xywh(15.0 + column * 190.0, 10.0 + row * 130.0, 170.0, 120.0)
        })
        .collect();
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SCREEN);
    let frame = stage
        .frame(|painter| {
            painter.scale(2.0, 2.0);
            for card in &cards {
                painter.save();
                painter.clip_path_operation(
                    &Path::from_rrect(RRect::from_rect_circular(*card, 28.0)),
                    Clip::AntiAlias,
                    ClipOp::Intersect,
                );
                painter.draw_rect(*card, &fill);
                painter.restore();
            }
        })
        .expect("a screen of clipped cards fits the frame's clip work");
    assert_eq!(
        frame.work.clip_masks, CARDS as u64,
        "one mask a card: {:?}",
        frame.work
    );
    assert_eq!(
        frame.clip_work,
        CARDS * (4 * 56 * 56 * 64 + (340 * 240 - 4 * 56 * 56)),
        "64 samples in the corner boxes and one for each other pixel"
    );
    assert!(frame.clip_work <= WORK, "{} of {WORK}", frame.clip_work);
    for (index, card) in cards.iter().enumerate() {
        let device = |logical: f64| (logical * 2.0) as u32;
        let (left, top) = (device(card.left()), device(card.top()));
        let (right, bottom) = (device(card.right()), device(card.bottom()));
        let at = |x: u32, y: u32| frame.pixel(SCREEN.0, x, y);
        assert_eq!(at(left + 170, top + 120), RED, "card {index}: its centre");
        assert_eq!(at(left, top + 120), RED, "card {index}: its first column");
        assert_eq!(
            at(right - 1, top + 120),
            RED,
            "card {index}: its last column"
        );
        assert_eq!(
            at(left + 170, bottom - 1),
            RED,
            "card {index}: its last row"
        );
        assert_eq!(at(left - 1, top + 120), BLACK, "card {index}: left of it");
        assert_eq!(at(right, top + 120), BLACK, "card {index}: right of it");
        for (x, y) in [
            (left + 4, top + 4),
            (right - 5, top + 4),
            (left + 4, bottom - 5),
            (right - 5, bottom - 5),
        ] {
            assert_eq!(
                at(x, y),
                BLACK,
                "card {index}: past the curve at ({x}, {y})"
            );
        }
    }
}
