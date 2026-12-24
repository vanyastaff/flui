//! A draw that its clip holds whole asks nothing of it, and looks as one that asks.

use super::{clip_frames::Stage, *};
use crate::tests::support::Numbers;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Radius};
use flui_painting::{
    paint::{BlendMode, Clip, Image, ImageShader, Paint, Path, Shader, TileMode},
    styling::Color,
};

const SIZE: (u32, u32) = (160, 120);

/// One draw at random of any kind that names a slot, within the frame or across its clip.
fn draw_any(painter: &mut FramePainter, random: &mut Numbers, image: &Image) {
    let byte = |random: &mut Numbers| random.below(256) as u8;
    let color = Color::rgba(
        byte(random),
        byte(random),
        byte(random),
        [255, 140][random.below(2) as usize],
    );
    let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
    let area = Rect::from_xywh(place(130), place(90), 3.0 + place(60), 3.0 + place(50));
    let fill = Paint::fill(color);
    match random.below(12) {
        0 => painter.draw_rect(area, &fill),
        1 => painter.draw_rrect(RRect::from_rect_circular(area, 5.0), &fill),
        2 => painter.draw_rrect(RRect::from_rect_elliptical(area, 2.0, 1.0), &fill),
        3 => painter.draw_circle(area.center(), (area.width() / 2.0) as f32, &fill),
        4 => painter.draw_rect(area, &Paint::stroke(color, 3.0)),
        5 => painter.draw_image(image, area, BlendMode::SrcOver),
        6 => {
            let across = Shader::linear_gradient(
                Offset::new(area.left(), area.top()),
                Offset::new(area.right(), area.bottom()),
                [color, Color::WHITE],
                TileMode::Clamp,
            );
            painter.draw_rect(area, &fill.with_shader(across));
        }
        7 => {
            let tiled =
                ImageShader::from_image(image.clone(), TileMode::Repeat, TileMode::Repeat);
            painter.draw_rect(area, &fill.with_shader(Shader::image(tiled)));
        }
        8 => painter.draw_rect(area, &fill.with_blend_mode(BlendMode::Screen)),
        9 => painter.draw_rect(area, &fill.with_blend_mode(BlendMode::Src)),
        10 => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.bottom()));
            path.line_to(area.center());
            path.line_to(Point::new(area.right(), area.top()));
            path.close();
            painter.draw_path(&path, &fill);
        }
        _ => {
            painter.save_layer(None, &Paint::fill(Color::rgba(255, 255, 255, 200)));
            painter.draw_rect(area, &fill);
            painter.restore_layer();
        }
    }
}

/// Frames of draws of every kind at random under rounded clips are the same whether the draws
/// their clip holds name it or not.
///
/// Red-check: have `ClipSlot::holds` answer for the box of the shape alone, without its corners,
/// and draws keep the corners the clip cuts.
#[test]
fn a_draw_its_clip_holds_looks_as_one_that_asks_for_the_clip() {
    let mut stage = Stage::new(SIZE);
    let image = Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8));
    for seed in 1..=40 {
        let mut frame = |asks: bool| {
            let mut random = Numbers::new(seed);
            stage
                .frame(|painter| {
                    painter.segment_pool.keep_every_slot(asks);
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 160.0, 120.0),
                        &Paint::fill(Color::rgba(40, 90, 70, 255)),
                    );
                    for _ in 0..2 {
                        let corner = f64::from(random.below(96)) / 4.0;
                        let hard = random.below(3) == 0;
                        let clip = if hard { Clip::HardEdge } else { Clip::AntiAlias };
                        let turn = [0.0, 0.0, 0.3, -0.8][random.below(4) as usize];
                        let half = Rect::from_ltrb(-70.0, -50.0, 70.25, 50.5);
                        painter.save();
                        painter.translate(Offset::new(80.0, 60.0));
                        painter.rotate(turn);
                        if random.below(3) == 0 {
                            let corner = Radius::circular(corner);
                            let shape = RSuperellipse::from_rect_and_corners(
                                half, corner, corner, corner, corner,
                            );
                            painter.clip_rsuperellipse(shape, clip);
                        } else {
                            painter.clip_rrect(RRect::from_rect_circular(half, corner), clip);
                        }
                        painter.rotate(-turn);
                        painter.translate(Offset::new(-80.0, -60.0));
                        for _ in 0..8 {
                            draw_any(painter, &mut random, &image);
                        }
                        painter.restore();
                    }
                })
                .expect("the frame renders")
        };
        let (asked, held) = (frame(true), frame(false));
        let worst = asked
            .pixels
            .iter()
            .zip(&held.pixels)
            .enumerate()
            .map(|(at, (a, b))| (a.abs_diff(*b), at / 4 % SIZE.0 as usize, at / 4 / SIZE.0 as usize))
            .max();
        assert!(
            worst.is_some_and(|(off, ..)| off <= 2),
            "seed {seed}: {worst:?} levels off, x, y"
        );
        assert!(
            held.work.clip_masks <= asked.work.clip_masks,
            "seed {seed}: {} masks where {} were cut",
            held.work.clip_masks,
            asked.work.clip_masks
        );
    }
}
