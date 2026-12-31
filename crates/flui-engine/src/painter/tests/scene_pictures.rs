//! The pictures of 3D scenes a segment shows look as those that are composited on their own.

use std::sync::Arc;

use super::{
    clip_frames::Stage,
    held_draws::farthest,
    shown_contents::{blurred, frame},
    *,
};
use crate::{
    painter::scene3d::record_spatial_draw, record::clip_chain::ClipOp, tests::support::Numbers,
};
use flui_foundation::geometry::{Matrix4, Offset, RRect};
use flui_painting::{
    SpatialPlacement,
    paint::{Clip, Image, Paint, Path},
    scene3d::{
        Camera3d, Card3d, CardScene3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial,
        Scene3d,
    },
    styling::Color,
};

/// A board of cells of two colours that leaves a rim of the view to `ground`.
fn board(color: Color, ground: Color) -> SpatialPlacement {
    let texels = (0..64_u8).flat_map(|at| {
        let is_dark = (at / 8 + at % 8) % 2 == 0;
        if is_dark {
            [20, 40, 90, 255]
        } else {
            [240, 220, 90, 255]
        }
    });
    let camera = Camera3d::orthographic([0.0, 0.0, 2.5], [0.0, 0.0, 0.0], 1.0);
    let material = PbrMaterial::from_color(color, 0.9).base_color_image(Image::from_rgba8(
        8,
        8,
        texels.collect(),
    ));
    let light = DirectionalLight3d::new([0.0, 0.0, -1.0], [1.0, 1.0, 1.0], 2.0);
    let scene = Scene3d::new(camera.with_clip_planes(0.1, 10.0))
        .with_msaa_samples(1)
        .with_clear_color(ground)
        .with_lights(vec![light])
        .with_instance(MeshInstance3d::new(
            Mesh3d::quad(1.5, 1.5),
            material,
            Matrix4::IDENTITY,
        ));
    SpatialPlacement::Scene3d(Arc::new(scene))
}

/// Two cards of one colour on each other, whose picture no cache keeps.
fn cards(color: [u8; 4], angle: f64) -> SpatialPlacement {
    let image = Image::from_rgba8(1, 1, color.to_vec());
    let card = |side: f64, map: Matrix4| Card3d::from_image(image.clone(), side, side, map);
    let group = CardScene3d::new()
        .with_card(card(30.0, Matrix4::rotation_y(angle)))
        .with_card(card(12.0, Matrix4::translation(4.0, 0.0, 1.0)));
    SpatialPlacement::CardScene3d(Arc::new(group))
}

/// The half of `area` under one of its diagonals, which only a mask cuts out.
fn corner_off(area: Rect<f64>) -> Path {
    Path::polygon(&[area.top_left(), area.bottom_right(), area.bottom_left()])
}

fn draw_board(painter: &mut FramePainter, area: Rect<f64>, board: &SpatialPlacement) {
    record_spatial_draw(painter, area, board, |_, _| {});
}

/// Pages of scenes between other draws, on each other, under clips and past the edges, are drawn alike by both routes
/// and in fewer passes.
///
/// Red-check: leave the clip of the picture out, or give its texture back to the
/// pool before the segment is drawn.
///
/// ```diff
/// src/record/command_ir/external.rs
/// -let over = Mixed::by(BlendMode::SrcOver, self.clip.as_ref());
/// +let over = Mixed::by(BlendMode::SrcOver, None);
/// ```
///
/// ```diff
/// src/replay/flush/external_images.rs
///  self.scenes.push(ScenePicture {
///  content,
/// -image,
/// +image: ResolvedImage::Kept(image.view().clone()),
/// ```
#[test]
fn scenes_shown_by_a_segment_look_as_on_their_own() {
    let mut stage = Stage::new((160, 120));
    let boards = [
        board(Color::WHITE, Color::rgb(30, 30, 30)),
        board(Color::rgb(90, 255, 160), Color::rgba(200, 0, 0, 90)),
        cards([200, 40, 90, 255], 0.0),
        cards([30, 160, 60, 120], 0.4),
    ];
    let (mut own_passes, mut shown_passes) = (0, 0);
    for seed in 1..=30 {
        let draw = |painter: &mut FramePainter| {
            let mut random = Numbers::new(seed);
            let ground = Rect::from_xywh(0.0, 0.0, 110.0, 70.0);
            painter.draw_rect(ground, &Paint::fill(Color::rgb(40, 120, 220)));
            for _ in 0..8 {
                let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
                let (left, top) = (place(150) - 10.0, place(110) - 10.0);
                // Of a few sizes, so that a texture fits another scene.
                let (width, height) = [(24.0, 24.0), (40.0, 28.0)][random.below(2) as usize];
                let area = Rect::from_xywh(left, top, width, height);
                let color = Color::rgba(random.below(256) as u8, 60, 200, 150);
                painter.save();
                match random.below(7) {
                    0 => painter.clip_rect(area.inflate(-1.5, 3.0), Clip::AntiAlias),
                    1 | 2 => {
                        painter.clip_rrect(RRect::from_rect_circular(area, 6.0), Clip::AntiAlias);
                    }
                    3 => painter.rotate(0.05),
                    4 => painter.clip_path_operation(
                        &corner_off(area),
                        Clip::AntiAlias,
                        ClipOp::Intersect,
                    ),
                    _ => {}
                }
                let board = &boards[random.below(4) as usize];
                match random.below(4) {
                    0 => blurred(painter, 2.0, |painter| draw_board(painter, area, board)),
                    1 => {
                        let fades = Paint::fill(Color::BLACK).with_opacity(0.5);
                        painter.save_layer(Some(area), &fades);
                        draw_board(painter, area, board);
                        painter.restore_layer();
                    }
                    _ => draw_board(painter, area, board),
                }
                painter.draw_rect(area.inflate(-7.0, -7.0), &Paint::fill(color));
                painter.restore();
            }
        };
        // First by the segment: a scene drawn in the frame before is one whose picture is kept. Those of cards are
        // lent by the pool in every frame.
        let shown = frame(&mut stage, false, draw);
        let own = frame(&mut stage, true, draw);
        let worst = farthest(&own.pixels, &shown.pixels);
        assert!(worst.0 <= 1, "seed {seed}: {worst:?} levels off, x, y");
        own_passes += own.work.render_passes;
        shown_passes += shown.work.render_passes;
    }
    assert!(
        shown_passes * 4 < own_passes * 3,
        "{shown_passes} passes where {own_passes} were"
    );
}

/// Still scenes, whose pictures are kept, cost a page no pass beside its own.
///
/// Red-check: leave each scene a pass of its own.
/// ```diff
/// src/record/content_place.rs
/// -DrawItem::Spatial(op) => order.spatial(op),
/// +DrawItem::Spatial(op) => order.apart(DrawItem::Spatial(op)),
/// ```
#[test]
fn a_page_of_still_scenes_costs_one_pass() {
    let mut stage = Stage::new((640, 480));
    let board = board(Color::WHITE, Color::TRANSPARENT);
    let mut draw = |apart: bool| {
        let drawn = frame(&mut stage, apart, |painter| {
            for at in 0..6 {
                let left = 4.0 + 100.0 * f64::from(at);
                let area = Rect::from_xywh(left, 4.0, 90.0, 90.0);
                painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
                draw_board(painter, area, &board);
                painter.draw_rect(area.inflate(-30.0, -30.0), &Paint::fill(Color::BLACK));
            }
        });
        drawn.work.render_passes
    };
    // The third frame of a still scene is the first that shows what an earlier one drew.
    let mut passes = |apart: bool| (0..3).map(|_| draw(apart)).last();
    assert_eq!((passes(true), passes(false)), (Some(13), Some(1)));
}

/// A scene of which a clip leaves no pixel is not drawn, turned or not.
///
/// Red-check: draw the picture that nothing shows.
/// ```diff
/// src/record/content_place.rs
/// -self.pool.recycle_draw_items([DrawItem::Spatial(op)]);
/// +self.apart(DrawItem::Spatial(op));
/// ```
#[test]
fn a_scene_out_of_sight_costs_no_pass() {
    let mut stage = Stage::new((160, 120));
    for scene in [
        board(Color::WHITE, Color::BLACK),
        cards([9, 9, 200, 255], 0.0),
    ] {
        for angle in [0.0, 0.2] {
            let drawn = frame(&mut stage, false, |painter| {
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 90.0, 90.0),
                    &Paint::fill(Color::rgb(200, 90, 40)),
                );
                painter.save();
                painter.clip_rect(Rect::from_xywh(0.0, 0.0, 20.0, 20.0), Clip::HardEdge);
                painter.rotate(angle);
                draw_board(painter, Rect::from_xywh(40.0, 40.0, 60.0, 60.0), &scene);
                painter.restore();
            });
            assert_eq!(drawn.work.render_passes, 1, "turned by {angle}");
        }
    }
}

/// Scenes that turn, grow or lie between the pixels cost a page no pass beside their own either, each under a clip
/// and in its place among the other draws.
///
/// Red-check: leave each scene a pass of its own.
/// ```diff
/// src/record/content_place.rs
/// -DrawItem::Spatial(op) => order.spatial(op),
/// +DrawItem::Spatial(op) => order.apart(DrawItem::Spatial(op)),
/// ```
#[test]
fn a_page_of_turned_scenes_costs_one_pass() {
    let mut stage = Stage::new((640, 480));
    let board = board(Color::WHITE, Color::BLACK);
    let mut draw = || {
        let drawn = frame(&mut stage, false, |painter| {
            for at in 0..6_u8 {
                let left = 20.0 + 100.0 * f64::from(at);
                let area = Rect::from_xywh(left, 40.0, 70.0, 70.0);
                let middle = Offset::new(area.center().x, area.center().y);
                painter.save();
                painter.translate(middle);
                painter.rotate(0.2 * f32::from(at) + 0.1);
                painter.translate(-middle);
                painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::AntiAlias);
                draw_board(painter, area, &board);
                painter.draw_rect(area.inflate(-30.0, -30.0), &Paint::fill(Color::WHITE));
                painter.restore();
            }
        });
        drawn.work.render_passes
    };
    assert_eq!((0..3).map(|_| draw()).last(), Some(1));
}

/// The side of a turned scene covers the pixels it crosses in part, and one that ends within a pixel by the part it
/// fills.
///
/// Red-check: draw the picture with hard sides.
/// ```diff
/// src/painter/scene3d/quad.rs
/// -let quad = ImageQuad::try_new(matrix, dst, between, SmoothSides::ALL)?;
/// +let quad = ImageQuad::try_new(matrix, dst, between, SmoothSides::NONE)?;
/// ```
#[test]
fn a_scene_between_pixels_has_smooth_sides() {
    let size = (80, 80);
    let mut stage = Stage::new(size);
    // Its picture is white to its sides.
    let white = SpatialPlacement::Scene3d(Arc::new(
        Scene3d::new(Camera3d::orthographic(
            [0.0, 0.0, 2.5],
            [0.0, 0.0, 0.0],
            1.0,
        ))
        .with_clear_color(Color::WHITE),
    ));
    let mut shown = |angle: f32| {
        let drawn = frame(&mut stage, false, |painter| {
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 80.0, 80.0),
                &Paint::fill(Color::BLACK),
            );
            painter.translate(Offset::new(40.0, 40.0));
            painter.rotate(angle);
            draw_board(painter, Rect::from_xywh(-20.0, -20.0, 40.0, 40.0), &white);
        });
        drawn.pixels
    };
    for angle in [0.1, 0.5, 0.785, 1.3] {
        let pixels = shown(angle);
        // What the square covers of the page, in whole pixels, and those its sides cross. Along a diagonal side the
        // coverage is a sixteenth of a pixel short.
        let light: f64 = pixels.chunks(4).map(|px| f64::from(px[0]) / 255.0).sum();
        let crossed = pixels.chunks(4).filter(|px| (1..255).contains(&px[0]));
        assert!((light - 1600.0).abs() < 11.0, "{angle}: {light} pixels");
        assert!(crossed.count() > 100, "{angle}: the sides are hard");
    }
}

/// The picture of a scene is shown from its first texel: a square in the middle of the view is in the middle of the
/// pixels.
///
/// Red-check: show it from another.
/// ```diff
/// src/replay/scene3d.rs
/// -corner: [pixels.left(), pixels.top()],
/// +corner: [pixels.left() + 1.0, pixels.top()],
/// ```
#[test]
fn a_scene_is_shown_from_its_first_texel() {
    let mut stage = Stage::new((60, 60));
    let board = board(Color::WHITE, Color::BLACK);
    let drawn = frame(&mut stage, false, |painter| {
        draw_board(painter, Rect::from_xywh(10.0, 10.0, 40.0, 40.0), &board);
    });
    let row = &drawn.pixels[30 * 60 * 4..31 * 60 * 4];
    let lit: Vec<usize> = (row.chunks(4).enumerate())
        .filter(|(_, px)| px[..3] != [0; 3])
        .map(|(x, _)| x)
        .collect();
    let (first, last) = (lit[0], lit[lit.len() - 1]);
    assert_eq!(first + last, 59, "the square lies at {first}..={last}");
}
