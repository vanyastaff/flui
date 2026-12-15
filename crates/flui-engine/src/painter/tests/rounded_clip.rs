//! A rounded clip cuts at its own corners on every route a frame takes.

use super::*;
use flui_foundation::geometry::{RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{Clip, Paint, Path, PathCommand},
    styling::Color,
};

/// What one frame cost and what it left in its target.
struct Rendered {
    work: crate::frame::encoder::GpuWork,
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
            "rounded clip",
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
        let submitted = rendered.and_then(|()| self.painter.submit_encoder(encoder).map(drop));
        self.painter.finish_frame();
        submitted?;
        Ok(Rendered {
            work,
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

/// The curves of `path` in a path rebuilt command by command, which a clip
/// resolves edge by edge whatever shape made them.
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
    contour
}

/// How far a pixel's coverage moves between a curve and its contour: a clip
/// flattens a contour to within 0.1 device pixels of the curve
/// (`record::clip_chain::flatten_path`), and an edge that crosses a pixel
/// along its diagonal moves the pixel's coverage by that times the square
/// root of 2.
const FLATTENED: u8 = 40;

/// Three cards in one frame, each under its own rounded clip, are cut at the
/// corners their contours have, at a ratio of 1 and of 2, antialiased and
/// hard. Their runs do not overlap, so the frame takes the early-Z path
/// (ADR-0427 §3), where a run under one rounded link is clipped by the slot
/// its instances name and reads no mask. The slot holds one radius a corner,
/// no wider than half the shorter side: a clip with such corners keeps that
/// route, and a clip with an elliptical corner or a wider one reads its mask.
///
/// Red-check: with a slot laid out for every rounded rectangle, an elliptical
/// corner as a circle of its longer radius, the elliptical rows are cut as
/// that circle: pixel (23, 5) of the first is 0 where the contour has 52.
#[test]
fn several_rounded_clips_in_a_frame_cut_at_their_own_corners() {
    const CARDS: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 5.0, 95.0, 65.0),
        Rect::from_ltrb(100.0, 5.0, 190.0, 65.0),
        Rect::from_ltrb(5.0, 75.0, 95.0, 135.0),
    ];
    const SIZE: (u32, u32) = (400, 300);
    let all = |corner: Radius<f64>| [corner; 4];
    // The corners, and whether the slot holds them.
    let rows: [(&str, [Radius<f64>; 4], bool); 6] = [
        ("circular corners", all(Radius::circular(14.0)), true),
        (
            "four circular corners up to half the shorter side",
            [
                Radius::circular(4.0),
                Radius::circular(20.0),
                Radius::ZERO,
                Radius::circular(30.0),
            ],
            true,
        ),
        ("radii past the sides", all(Radius::circular(80.0)), true),
        (
            "elliptical corners",
            all(Radius::elliptical(30.0, 10.0)),
            false,
        ),
        (
            "one elliptical corner",
            [
                Radius::circular(14.0),
                Radius::elliptical(20.0, 9.0),
                Radius::circular(14.0),
                Radius::circular(14.0),
            ],
            false,
        ),
        (
            "one corner wider than half the shorter side",
            [
                Radius::circular(40.0),
                Radius::ZERO,
                Radius::ZERO,
                Radius::ZERO,
            ],
            false,
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for (name, [tl, tr, br, bl], held) in rows {
        let rrect = |card: Rect<f64>| RRect::from_rect_and_corners(card, tl, tr, br, bl);
        for ratio in [1.0_f32, 2.0] {
            let mut cards = |clip: &dyn Fn(&mut FramePainter, Rect<f64>)| {
                stage
                    .frame(|painter| {
                        painter.scale(ratio, ratio);
                        for card in CARDS {
                            painter.save();
                            clip(painter, card);
                            painter.draw_rect(card, &fill);
                            painter.restore();
                        }
                    })
                    .expect("the frame of cards renders")
            };
            let reference = cards(&|painter, card| {
                painter.clip_path_operation(
                    &contour_of(&Path::from_rrect(rrect(card))),
                    Clip::AntiAlias,
                    crate::record::clip_chain::ClipOp::Intersect,
                );
            });
            let soft = cards(&|painter, card| painter.clip_rrect(rrect(card), Clip::AntiAlias));
            let hard = cards(&|painter, card| painter.clip_rrect(rrect(card), Clip::HardEdge));
            let what = format!("{name} at a ratio of {ratio}");
            let coverage = |frame: &Rendered, at: usize| frame.pixels[at * 4];
            let (mut covered, mut left) = (0, 0);
            for at in 0..(SIZE.0 * SIZE.1) as usize {
                let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                let expected = coverage(&reference, at);
                assert!(
                    coverage(&soft, at).abs_diff(expected) <= FLATTENED,
                    "{what}, pixel ({x}, {y}): antialiased {} for the contour's {expected}",
                    coverage(&soft, at),
                );
                if expected >= 255 - FLATTENED {
                    assert_eq!(coverage(&hard, at), 255, "{what}, pixel ({x}, {y}): hard");
                    covered += 1;
                }
                if expected <= FLATTENED {
                    assert_eq!(coverage(&hard, at), 0, "{what}, pixel ({x}, {y}): hard");
                    left += 1;
                }
                assert!(
                    matches!(coverage(&hard, at), 0 | 255),
                    "{what}, pixel ({x}, {y}): a hard clip covers a pixel whole or not at all"
                );
            }
            assert!(
                covered > 5000 && left > 5000,
                "{what}: the cards cover a part of the target and leave a part: \
                 {covered} covered, {left} left"
            );
            // The route each took: the slot alone where it holds the shape.
            for (frame, kind) in [(&soft, "antialiased"), (&hard, "hard")] {
                assert_eq!(
                    frame.work.clip_masks,
                    if held { 0 } else { CARDS.len() as u64 },
                    "{what}, {kind}: {:?}",
                    frame.work
                );
            }
        }
    }
}

/// A draw a rounded clip contains whole keeps every pixel: no mask is
/// resolved for it (`replay::clip::contains_its_draws`), and no slot cuts it
/// at a corner the shape does not have. The draw is cut by a hard rectangle
/// that lies beside a corner, outside the corner's own box and inside the
/// box a circular corner of the longer radius would have, where a slot with
/// one radius a corner would cut it.
///
/// Red-check: with a slot laid out for every shape, an elliptical corner as
/// a circle of its longer radius, the first row fails at pixel (12, 18).
#[test]
fn a_draw_a_rounded_clip_contains_keeps_every_pixel() {
    const SIZE: u32 = 96;
    const BOUNDS: Rect<f64> = Rect::from_ltrb(12.0, 10.0, 72.0, 54.0);
    type ClipTo = fn(&mut FramePainter, Clip);
    // The clip, and the hard rectangle beside its top left corner.
    let rows: [(&str, ClipTo, Rect<f64>); 2] = [
        (
            "rounded rectangle with corners of 18 by 7",
            |painter, clip| {
                painter.clip_rrect(RRect::from_rect_elliptical(BOUNDS, 18.0, 7.0), clip);
            },
            Rect::from_ltrb(12.0, 18.0, 16.0, 24.0),
        ),
        (
            "rounded superellipse with corners of 30 by 2",
            |painter, clip| {
                let corner = Radius::elliptical(30.0, 2.0);
                painter.clip_rsuperellipse(
                    RSuperellipse::from_rect_and_corners(BOUNDS, corner, corner, corner, corner),
                    clip,
                );
            },
            Rect::from_ltrb(12.0, 12.0, 14.0, 14.0),
        ),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new((SIZE, SIZE));
    for (name, clip_to, inside) in rows {
        for clip in [Clip::AntiAlias, Clip::HardEdge] {
            let frame = stage
                .frame(|painter| {
                    clip_to(painter, clip);
                    painter.clip_rect(inside, Clip::HardEdge);
                    painter.draw_rect(BOUNDS, &fill);
                })
                .expect("the frame renders");
            let what = format!("{name}, {clip:?}");
            assert_eq!(
                frame.work.clip_masks, 0,
                "{what}: the clip contains its draw: {:?}",
                frame.work
            );
            for y in 0..SIZE {
                for x in 0..SIZE {
                    let within = (inside.left()..inside.right()).contains(&f64::from(x))
                        && (inside.top()..inside.bottom()).contains(&f64::from(y));
                    assert_eq!(
                        pixel_at(&frame.pixels, SIZE, x, y),
                        if within {
                            [255, 0, 0, 255]
                        } else {
                            [0, 0, 0, 255]
                        },
                        "{what}: pixel ({x}, {y})"
                    );
                }
            }
        }
    }
}

/// A rounded clip without area leaves nothing of its draw, alone in its
/// frame and beside two more: a box without area has no slot, so its run
/// reads the chain's mask, which is empty. The clip's scissor still covers
/// the row of pixels its edge lies in, and a slot the shader reads as no clip
/// would leave that row filled.
///
/// Red-check: with a box without area laid out as a slot, the frame of three
/// keeps a row of each draw.
#[test]
fn a_rounded_clip_without_area_leaves_nothing_of_its_draw() {
    const SIZE: (u32, u32) = (200, 150);
    // Each on the middle of a pixel row, where its scissor is that row.
    const EDGES: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 20.5, 95.0, 20.5),
        Rect::from_ltrb(100.0, 20.5, 190.0, 20.5),
        Rect::from_ltrb(5.0, 90.5, 95.0, 90.5),
    ];
    let fill = Paint::fill(Color::RED);
    let mut stage = Stage::new(SIZE);
    for corner in [Radius::ZERO, Radius::circular(8.0)] {
        for clip in [Clip::AntiAlias, Clip::HardEdge] {
            for count in [1, EDGES.len()] {
                let frame = stage
                    .frame(|painter| {
                        for edge in &EDGES[..count] {
                            painter.save();
                            painter.clip_rrect(
                                RRect::from_rect_and_corners(*edge, corner, corner, corner, corner),
                                clip,
                            );
                            painter.draw_rect(edge.inflate(0.0, 12.0), &fill);
                            painter.restore();
                        }
                    })
                    .expect("the frame renders");
                let lit = frame
                    .pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .filter(|pixel| pixel[0] != 0)
                    .count();
                assert_eq!(
                    lit, 0,
                    "corners of {corner:?}, {clip:?}, {count} in the frame: {:?}",
                    frame.work
                );
            }
        }
    }
}

/// A draw of any kind under a rounded clip that has no slot is cut at the
/// clip's contour, at rest and turned, alone in its frame and beside two
/// more clips: on the route each kind takes it reads the chain's mask, so no
/// kind is left with the clip's bounds alone.
///
/// A turned frame fits nothing to the device grid, and at rest the cards lie
/// on it, so the contour stands where the clip does (ADR-0425 §4).
///
/// What this holds is that no kind depended on a slot the shape no longer
/// installs, not the corners a slot got wrong: off early-Z a bound mask
/// replaces the slot, so most rows read their mask with or without one.
/// Red-check: with a slot laid out for every rounded rectangle, the
/// rectangle at rest with three in the frame takes early-Z and reads no mask.
#[test]
fn a_draw_of_any_kind_is_cut_at_the_contour_of_a_rounded_clip_without_a_slot() {
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::paint::{BlendMode, Image, Shader, TileMode};

    const SIZE: (u32, u32) = (400, 300);
    const CARDS: [Rect<f64>; 3] = [
        Rect::from_ltrb(5.0, 5.0, 95.0, 65.0),
        Rect::from_ltrb(100.0, 5.0, 190.0, 65.0),
        Rect::from_ltrb(5.0, 75.0, 95.0, 135.0),
    ];
    const CORNER: Radius<f64> = Radius::elliptical(30.0, 10.0);
    let image = Image::from_rgba8(32, 32, [255, 0, 0, 255].repeat(32 * 32));
    let mut stage = Stage::new(SIZE);
    // A word tall enough that a stem of it is solid ink for a corner to cut,
    // and where the first such block lies from the paragraph's origin.
    const SOLID: usize = 12;
    let word = super::glyph_route::paragraph(160.0);
    let alone = stage
        .frame(|painter| painter.draw_paragraph(&word, Point::new(0.0, 0.0), Color::RED))
        .expect("the frame of the word renders");
    let width = SIZE.0 as usize;
    let stem = (0..(SIZE.1 as usize - SOLID) * width)
        .filter(|at| at % width <= width - SOLID)
        .find(|at| {
            (0..SOLID * SOLID)
                .all(|cell| alone.pixels[(at + cell / SOLID * width + cell % SOLID) * 4] == 255)
        })
        .map(|at| ((at % width) as f64, (at / width) as f64))
        .expect("the word has a stem of solid ink");
    type Draw<'a> = Box<dyn Fn(&mut FramePainter, Rect<f64>) + 'a>;
    let draws: [(&str, Draw<'_>); 8] = [
        (
            "a rectangle",
            Box::new(|painter, card| painter.draw_rect(card, &Paint::fill(Color::RED))),
        ),
        (
            "a filled path",
            Box::new(|painter, card| {
                let mut path = Path::new();
                path.move_to(Point::new(card.left(), card.top()));
                path.line_to(Point::new(card.right(), card.top()));
                path.line_to(Point::new(card.right(), card.bottom()));
                path.line_to(Point::new(card.left(), card.bottom()));
                path.close();
                painter.draw_path(&path, &Paint::fill(Color::RED));
            }),
        ),
        (
            "a gradient",
            Box::new(|painter, card| {
                let across = Shader::linear_gradient(
                    Offset::new(card.left(), card.top()),
                    Offset::new(card.right(), card.top()),
                    vec![Color::RED, Color::RED],
                    None,
                    TileMode::Clamp,
                );
                painter.draw_rect(card, &Paint::fill(Color::RED).with_shader(across));
            }),
        ),
        (
            "an image",
            Box::new(|painter, card| painter.draw_image(&image, card, BlendMode::SrcOver)),
        ),
        (
            "a rectangle blended in its own pass",
            Box::new(|painter, card| {
                painter.draw_rect(
                    card,
                    &Paint::fill(Color::RED).with_blend_mode(BlendMode::Screen),
                );
            }),
        ),
        (
            "a stroke",
            Box::new(|painter, card| painter.draw_rect(card, &Paint::stroke(Color::RED, 40.0))),
        ),
        (
            "an oval past the clip",
            Box::new(|painter, card| {
                painter.draw_oval(card.inflate(30.0, 30.0), &Paint::fill(Color::RED));
            }),
        ),
        (
            "a word",
            Box::new(|painter, card| {
                painter.draw_paragraph(
                    &word,
                    Point::new(card.left() - stem.0, card.top() - stem.1),
                    Color::RED,
                );
            }),
        ),
    ];
    type Placed = fn(&mut FramePainter);
    let placements: [(&str, Placed); 2] = [
        ("at rest", |_| {}),
        ("turned and stretched", |painter| {
            painter.translate(Offset::new(60.0, 4.0));
            painter.rotate(0.2);
            painter.scale(1.5, 1.2);
        }),
    ];
    let rrect = |card| RRect::from_rect_and_corners(card, CORNER, CORNER, CORNER, CORNER);
    let squircle =
        |card| RSuperellipse::from_rect_and_corners(card, CORNER, CORNER, CORNER, CORNER);
    type ClipTo<'a> = &'a dyn Fn(&mut FramePainter, Rect<f64>);
    let contour: fn(&mut FramePainter, Path) = |painter, path| {
        painter.clip_path_operation(
            &contour_of(&path),
            Clip::AntiAlias,
            crate::record::clip_chain::ClipOp::Intersect,
        );
    };
    // The clip, and the contour it is to cut at.
    let clips: [(&str, ClipTo<'_>, ClipTo<'_>); 2] = [
        (
            "a rounded rectangle",
            &|painter, card| painter.clip_rrect(rrect(card), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rrect(rrect(card))),
        ),
        (
            "a rounded superellipse",
            &|painter, card| painter.clip_rsuperellipse(squircle(card), Clip::AntiAlias),
            &|painter, card| contour(painter, Path::from_rsuperellipse(squircle(card))),
        ),
    ];
    for (kind, draw) in &draws {
        for (placement, place) in placements {
            for count in [1, CARDS.len()] {
                let mut cards = |clip: ClipTo<'_>| {
                    stage
                        .frame(|painter| {
                            place(painter);
                            for card in &CARDS[..count] {
                                painter.save();
                                clip(painter, *card);
                                draw(painter, *card);
                                painter.restore();
                            }
                        })
                        .expect("the frame of cards renders")
                };
                let bounds = cards(&|painter, card| painter.clip_rect(card, Clip::AntiAlias));
                for (shape, clip, at_its_contour) in clips {
                    let what = format!("{kind} under {shape}, {placement}, {count} in the frame");
                    let reference = cards(at_its_contour);
                    let clipped = cards(clip);
                    assert_eq!(
                        clipped.work.clip_masks, count as u64,
                        "{what}: {:?}",
                        clipped.work
                    );
                    let mut cut = 0;
                    for at in 0..(SIZE.0 * SIZE.1) as usize {
                        let (x, y) = (at % SIZE.0 as usize, at / SIZE.0 as usize);
                        let expected = reference.pixels[at * 4];
                        assert!(
                            clipped.pixels[at * 4].abs_diff(expected) <= FLATTENED,
                            "{what}, pixel ({x}, {y}): {} for the contour's {expected}",
                            clipped.pixels[at * 4],
                        );
                        cut += usize::from(bounds.pixels[at * 4].abs_diff(expected) > 128);
                    }
                    assert!(
                        cut >= 30 * count,
                        "{what}: the corners cut {cut} pixels of the draw its bounds keep"
                    );
                }
            }
        }
    }
}
