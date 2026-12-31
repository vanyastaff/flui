//! Filtered pictures that share their passes look as those that take passes of their own.

use super::{
    among_occluders::{Draw, HALF_SEEN, TEXTURE, kinds},
    clip_frames::Stage,
    frame_graph::lowered_onto,
    held_draws::{farthest, pixels_apart},
    shown_contents::{blurred, frame},
    *,
};
use crate::{
    record::{
        command_ir::{DrawItem, ImageFilterPass, ImageFilterSpec, MorphOp},
        filter_sheet::SheetInput,
        resample::ResampleFilter,
    },
    tests::support::Numbers,
};
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect};
use flui_layer::TransformLayer;
use flui_painting::{
    paint::{
        BlendMode, Clip, ColorLut, ColorMatrix, CubicResampler, FilterAmount, Image, ImageShader,
        Paint, Path, Shader, TileMode,
    },
    styling::{Color, ColorRamp},
};
use smallvec::{SmallVec, smallvec};

const WINDOW: (u32, u32) = (640, 480);

/// The card `at` of a page of rows of six.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
    Rect::from_xywh(12.0 + column * 104.0, 12.0 + row * 104.0, 80.0, 80.0)
}

fn fill(painter: &mut FramePainter, area: Rect<f64>, color: Color) {
    painter.draw_rrect(RRect::from_rect_circular(area, 9.0), &Paint::fill(color));
}

/// Pages of pictures side by side and on each other, blurred by any sigma along either axis or a line
/// between them, under every tile mode, under clips and at the edge of the frame, are drawn alike by both
/// routes and in fewer passes.
///
/// Red-check: leave a part of `filters::blur::uniforms` out for a shared pass (the interior,
/// where the source or the target begins), or join inputs that meet
/// (`FilterOp::take_input_of`), which hold the pictures that a hard shape keeps in their places.
///
/// ```diff
/// src/filters/blur.rs
/// -let interior = if index == 0 || shared.is_some() {
/// +let interior = if index == 0 {
/// ```
///
/// ```diff
/// src/filters/blur.rs
/// -origin[axis] +=
/// -shared.source_at[axis] as f32 - shared.target_at[axis] as f32 * scale[axis];
/// ```
///
/// ```diff
/// src/record/filter_sheet.rs
/// -.any(|other| parts.iter().any(|one| one.is_drawn_on_by(*other)))
/// +.any(|_| false)
/// ```
#[test]
fn blurs_in_one_sheet_look_as_in_their_own() {
    const SIZE: (u32, u32) = (200, 150);
    let mut stage = Stage::new(SIZE);
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=60 {
        let draw = |painter: &mut FramePainter| {
            let mut random = Numbers::new(seed);
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 150.0, 90.0),
                &Paint::fill(Color::rgb(40, 120, 220)),
            );
            for _ in 0..9 {
                let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
                let (left, top) = (place(200) - 12.0, place(150) - 12.0);
                let area = Rect::from_xywh(left, top, 10.0 + place(30), 10.0 + place(30));
                let sigma = |random: &mut Numbers| {
                    [0.0, 0.4, 1.7, 3.0, 6.0, 14.0][random.below(6) as usize]
                };
                let (sigma_x, sigma_y) = (sigma(&mut random), sigma(&mut random));
                let leans = random.below(4) == 0;
                let tile_mode = [
                    TileMode::Decal,
                    TileMode::Decal,
                    TileMode::Clamp,
                    TileMode::Repeat,
                    TileMode::Mirror,
                ][random.below(5) as usize];
                painter.save();
                match random.below(4) {
                    0 => painter.clip_rect(area.inflate(3.0, 5.0), Clip::AntiAlias),
                    1 => {
                        let round = RRect::from_rect_circular(area.inflate(4.0, 4.0), 6.0);
                        painter.clip_rrect(round, Clip::AntiAlias);
                    }
                    _ => {}
                }
                painter.save_layer_with_image_filter(ImageFilterSpec::Blur {
                    sigma_x,
                    sigma_y,
                    correlation: if leans { 0.6 } else { 0.0 },
                    tile_mode,
                });
                let byte = random.below(256) as u8;
                let alpha = [255, 140][random.below(2) as usize];
                let color = Color::rgba(byte, 230, 60, alpha);
                if random.below(3) == 0 {
                    kept_fill(painter, area, color);
                } else {
                    fill(painter, area, color);
                }
                if random.below(3) == 0 {
                    let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
                    painter.save_layer(Some(area), &paint);
                    fill(painter, area.inflate(-3.0, -3.0), Color::rgb(230, 20, byte));
                    fill(painter, area.inflate(-5.0, -5.0), Color::WHITE);
                    painter.restore_layer();
                }
                painter.restore_layer();
                painter.restore();
            }
        };
        let (own, shared) = (
            frame(&mut stage, true, draw),
            frame(&mut stage, false, draw),
        );
        let worst = farthest(&own.pixels, &shared.pixels);
        // The two passes of a blur round apart, each by a level: WARP and an Adreno do.
        assert!(worst.0 <= 2, "seed {seed}: {worst:?} levels off, x, y");
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(
        shared_passes * 3 < own_passes * 2,
        "{shared_passes} passes in place of {own_passes}"
    );
}

/// A page of blurred cards costs a pass for what they hold, those of one blur and the one of the page,
/// whatever the sigma of each.
#[test]
fn a_page_of_blurred_cards_costs_the_passes_of_one() {
    let mut stage = Stage::new(WINDOW);
    let page = |painter: &mut FramePainter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 640.0, 240.0),
            &Paint::fill(Color::rgb(90, 160, 220)),
        );
        for at in 0..24 {
            let sigma = 4.0 + f64::from(at) / 12.0;
            blurred(painter, sigma, |painter| {
                fill(painter, card(at), Color::rgb(200, 90, 40));
            });
        }
    };
    let (own, shared) = (
        frame(&mut stage, true, page),
        frame(&mut stage, false, page),
    );
    assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
    assert_eq!(shared.work.render_passes, 5);
}

/// Cards of unlike blurs, as those of a list that comes into focus one after another, cost the passes of
/// the one that takes most.
#[test]
fn unlike_blurs_cost_the_passes_of_the_longest() {
    let mut stage = Stage::new(WINDOW);
    let mut passes_of = |sigmas: &[f64], alone: bool| {
        let drawn = frame(&mut stage, alone, |painter| {
            for (at, &sigma) in (0..).zip(sigmas) {
                blurred(painter, sigma, |painter| {
                    fill(painter, card(at), Color::rgb(200, 90, 40));
                });
            }
        });
        (drawn.work.render_passes, drawn.pixels)
    };
    let (short, _) = passes_of(&[1.0], false);
    let (long, _) = passes_of(&[24.0], false);
    assert!(short < long, "{short} passes and {long}");
    let sigmas = [24.0, 1.0, 9.0, 3.0, 24.0, 1.0];
    let ((_, own), (shared, together)) = (passes_of(&sigmas, true), passes_of(&sigmas, false));
    assert_eq!(shared, long);
    assert!(farthest(&own, &together).0 <= 1);
}

/// The filters of a lowered page in their order: how many pictures an input holds, or none where it is
/// that of an earlier one.
fn inputs_of(draw: impl FnOnce(&mut FramePainter)) -> Vec<Option<usize>> {
    let (mut painter, items) = lowered_onto(WINDOW, draw);
    painter.release_frame_graph_for_test();
    let input_of = |item: &DrawItem| match item {
        DrawItem::Filter(op) => match &op.shared.as_ref()?.input {
            SheetInput::Holds { parts, .. } => Some(Some(parts.len())),
            SheetInput::Of { .. } | SheetInput::Waits(_) => Some(None),
        },
        _ => None,
    };
    items.iter().filter_map(input_of).collect()
}

/// Fills `area` under a hard round shape that cuts its corners, so that the draw keeps its place.
fn kept_fill(painter: &mut FramePainter, area: Rect<f64>, color: Color) {
    painter.save();
    painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::HardEdge);
    painter.draw_rect(area, &Paint::fill(color));
    painter.restore();
}

type Fill = fn(&mut FramePainter, Rect<f64>, Color);

/// Pictures that lie on each other move beside each other in one input. Those that have to keep their places are
/// drawn in inputs of their own, and one apart from both joins the latest.
#[test]
fn pictures_on_each_other_share_an_input_where_they_can_move() {
    let inputs = |fill: Fill| {
        inputs_of(|painter| {
            for area in [card(0), card(0).inflate(-20.0, -20.0), card(1)] {
                blurred(painter, 5.0, |painter| fill(painter, area, Color::BLUE));
            }
        })
    };
    assert_eq!(inputs(fill), [Some(0), None, None]);
    assert_eq!(inputs(kept_fill), [Some(1), Some(2), None]);
}

/// A picture of which a clip shows a part is drawn whole over its input where it keeps its place: one that lies on
/// the rest of it takes an input of its own. One that moves is cut to its tile, beside which another lies.
///
/// Red-check: leave the ink out of `InputPart::is_drawn_on_by`, or either picture whole as it moves.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -self.own.meets(other.ink) || self.ink.meets(other.own)
/// +self.own.meets(other.own)
/// ```
///
/// ```diff
/// src/record/filter_sheet.rs
/// -holder.input.cut_to(packed.own, PixelBox::EVERYWHERE);
/// ```
///
/// ```diff
/// src/record/filter_sheet.rs
/// -op.input.cut_to(tile.own, PixelBox::EVERYWHERE);
/// ```
#[test]
fn the_rest_of_a_cut_picture_shows_in_no_other() {
    let mut stage = Stage::new(WINDOW);
    for (fill, inputs) in [
        (fill as Fill, [Some(0), None]),
        (kept_fill, [Some(1), Some(1)]),
    ] {
        for is_cut_first in [true, false] {
            let page = |painter: &mut FramePainter| {
                for is_cut in [is_cut_first, !is_cut_first] {
                    if is_cut {
                        // Over the tile beside its own, wherever that lies.
                        let wide = Rect::from_xywh(20.0, 20.0, 400.0, 400.0);
                        painter.save();
                        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 80.0, 120.0), Clip::HardEdge);
                        blurred(painter, 3.0, |painter| fill(painter, wide, Color::BLUE));
                        painter.restore();
                    } else {
                        let beside = Rect::from_xywh(110.0, 30.0, 60.0, 60.0);
                        blurred(painter, 3.0, |painter| {
                            fill(painter, beside, Color::rgba(230, 60, 20, 140));
                        });
                    }
                }
            };
            assert_eq!(inputs_of(page), inputs);
            let (own, shared) = (
                frame(&mut stage, true, page),
                frame(&mut stage, false, page),
            );
            let worst = farthest(&own.pixels, &shared.pixels);
            assert!(
                worst.0 <= 1,
                "{inputs:?}, cut first {is_cut_first}: {worst:?}"
            );
        }
    }
}

/// Every kind of draw moves with its picture, with the scissor and the shape that cut it, and looks as where it was
/// drawn. What a mask or a hard shape cuts, and what begins far from the window, stays there in an input of its own.
///
/// Red-check: leave a draw, its scissor or its shape where it was, or move what may not, as what is mixed by a mask.
///
/// ```diff
/// src/record/command_ir/append.rs
/// -if !run.is_cut_smoothly() {
/// +if true {
/// ```
///
/// ```diff
/// src/record/command_ir/append.rs
/// -by.map_or(clip, |by| clip.shifted(by))
/// +let _ = by;
/// +clip
/// ```
///
/// ```diff
/// src/record/command_ir/append.rs
/// -scissor.map(|scissor| by.map_or(scissor, |by| by.of_rect(scissor)))
/// +let _ = by;
/// +scissor
/// ```
///
/// ```diff
/// src/record/command_ir/append.rs
/// -translate: moved(fill.translate, by),
/// ```
///
/// ```diff
/// src/record/command_ir/append.rs
/// -extend(&mut self.vertices, &other.vertices, |one| moved(one, by));
/// +extend(&mut self.vertices, &other.vertices, |one| one);
/// ```
///
/// ```diff
/// src/record/command_ir/append.rs
/// -&& self.farthest_position() < NEAR / 2.0
/// ```
#[test]
fn every_kind_of_draw_moves_with_its_picture() {
    const SIZE: (u32, u32) = (256, 192);
    let area = Rect::from_ltrb(0.0, 0.0, 60.0, 40.0);
    let solid = |painter: &mut FramePainter| {
        painter.draw_rect(
            Rect::from_ltrb(-9.0, -9.0, 80.0, 60.0),
            &Paint::fill(Color::rgb(20, 90, 200)),
        );
    };
    let more: Vec<(&'static str, Draw)> = vec![
        (
            "a box in a clip",
            Box::new(move |painter| {
                painter.clip_rect(area, Clip::AntiAlias);
                solid(painter);
            }),
        ),
        (
            "a box in a turned round clip",
            Box::new(move |painter| {
                painter.rotate(0.3);
                painter.clip_rrect(RRect::from_rect_circular(area, 12.0), Clip::AntiAlias);
                solid(painter);
            }),
        ),
        (
            "a shader in a round clip",
            Box::new(move |painter| {
                painter.clip_rrect(RRect::from_rect_circular(area, 12.0), Clip::AntiAlias);
                let shader = Shader::Image(ImageShader::from_image(
                    Image::from_rgba8(8, 8, [30, 140, 90, 255, 250, 250, 40, 255].repeat(32)),
                    TileMode::Repeat,
                    TileMode::Mirror,
                ));
                let whole = Rect::from_ltrb(-9.0, -9.0, 80.0, 60.0);
                painter.draw_rect(whole, &Paint::default().with_shader(shader));
            }),
        ),
        (
            "a box in a hard round clip",
            Box::new(move |painter| {
                painter.clip_rrect(RRect::from_rect_circular(area, 12.0), Clip::HardEdge);
                solid(painter);
            }),
        ),
        (
            "a box from far away",
            Box::new(|painter| {
                let far = Rect::from_ltrb(-20_000_001.0, 0.0, 41.0, 40.0);
                painter.draw_rect(far, &Paint::fill(Color::rgb(20, 90, 200)));
            }),
        ),
    ];
    let ramp = || ColorRamp::from([Color::rgba(200, 0, 40, 255), Color::rgba(0, 40, 200, 90)]);
    let linear = Shader::LinearGradient {
        from: Offset::new(0.0, 0.0),
        to: Offset::new(60.0, 0.0),
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
    };
    let in_a_round_clip = |draw: Draw| -> Draw {
        Box::new(move |painter| {
            painter.clip_rrect(RRect::from_rect_circular(area, 12.0), Clip::AntiAlias);
            draw(painter);
        })
    };
    let whole = Rect::from_ltrb(-9.0, -9.0, 80.0, 60.0);
    let picture = || Image::from_rgba8(8, 8, [30, 140, 90, 255, 250, 250, 40, 255].repeat(32));
    let leaf = || {
        let mut path = Path::new();
        path.move_to(Point::new(-5.0, 20.0));
        path.quadratic_bezier_to(Point::new(30.0, -14.0), Point::new(70.0, 20.0));
        path.quadratic_bezier_to(Point::new(30.0, 54.0), Point::new(-5.0, 20.0));
        path.close();
        path
    };
    let blue = |mode: BlendMode| Paint::fill(Color::rgb(20, 90, 200)).with_blend_mode(mode);
    let mut more = more;
    more.extend([
        (
            "a path without smooth edges",
            Box::new(move |painter: &mut FramePainter| {
                painter.draw_path(&leaf(), &blue(BlendMode::SrcOver).with_anti_alias(false));
            }) as Draw,
        ),
        (
            "a path that adds",
            Box::new(move |painter| painter.draw_path(&leaf(), &blue(BlendMode::Plus))),
        ),
        (
            "a path that adds in a round clip",
            in_a_round_clip(Box::new(move |painter| {
                painter.draw_path(&leaf(), &blue(BlendMode::Plus));
            })),
        ),
        (
            "an image that adds in a round clip",
            in_a_round_clip(Box::new(move |painter| {
                painter.draw_image(&picture(), whole, BlendMode::Plus);
            })),
        ),
        (
            "a gradient that adds in a round clip",
            in_a_round_clip(Box::new(move |painter| {
                let paint = Paint::default().with_shader(linear.clone());
                painter.draw_rect(whole, &paint.with_blend_mode(BlendMode::Plus));
            })),
        ),
    ]);
    let stays = [
        "a path that adds in a round clip",
        "an image that adds in a round clip",
        "a gradient that adds in a round clip",
        "an image a mask cuts",
        "a box in a hard round clip",
        "a box from far away",
    ];
    for (what, draw) in kinds().into_iter().chain(more) {
        let mut stage = Stage::new(SIZE);
        stage.lend(TEXTURE, HALF_SEEN);
        let page = |painter: &mut FramePainter| {
            let dilated = |painter: &mut FramePainter, left: f64, top: f64| {
                painter.save_layer_with_image_filter(ImageFilterSpec::Chain(smallvec![
                    ImageFilterPass::Morph {
                        radius: [1.0, 0.0],
                        op: MorphOp::Dilate,
                    }
                ]));
                painter.save();
                painter.translate(Offset::new(left, top));
                draw(painter);
                painter.restore();
                painter.restore_layer();
            };
            dilated(painter, 60.25, 70.5);
            // On the first.
            dilated(painter, 71.0, 79.0);
            dilated(painter, 150.75, 30.0);
        };
        let (own, shared) = (
            frame(&mut stage, true, page),
            frame(&mut stage, false, page),
        );
        let worst = farthest(&own.pixels, &shared.pixels);
        // The edge of an upright letter in a gradient reads its page at ties, which round by where it stands on
        // the target, moved or not.
        let (levels, pixels) = if what == "text in a gradient" {
            (20, 16)
        } else {
            (1, 0)
        };
        assert!(worst.0 <= levels, "{what}: {worst:?} levels off");
        let apart = pixels_apart(&own.pixels, &shared.pixels, 1);
        assert!(apart <= pixels, "{what}: {apart} pixels are apart");
        let moves = if what == "an application's texture" {
            // Only the stage has one lent: what they hold, the dilation and the page.
            shared.work.render_passes == 3
        } else {
            inputs_of(page) == [Some(0), None, None]
        };
        assert_eq!(moves, !stays.contains(&what), "{what}");
    }
}

/// What the pictures of one sheet hold is no more texels than the attachment has: those past that begin a
/// sheet of their own, and one segment shows both.
///
/// Red-check: leave the room out of `OpenSheet::join`.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -if texels > room {
/// -return false;
/// -}
/// ```
#[test]
fn blurs_of_many_texels_take_a_sheet_after_another() {
    let half = Rect::from_xywh(0.0, 0.0, 640.0, 200.0);
    let page = |painter: &mut FramePainter| {
        for _ in 0..4 {
            blurred(painter, 20.0, |painter| fill(painter, half, Color::BLUE));
        }
    };
    let (mut painter, items) = lowered_onto(WINDOW, page);
    painter.release_frame_graph_for_test();
    let members_of = |item: &DrawItem| match item {
        DrawItem::Filter(op) => Some(op.shared.as_ref()?.members),
        _ => None,
    };
    let members: Vec<u32> = items.iter().filter_map(members_of).collect();
    assert_eq!(members, [2, 0, 2, 0]);
    assert_eq!(items.len(), 4 + 1, "a segment shows them");
}

/// An input of pictures that keep their places grows by the empty texels between them too: pairs of small ones far
/// apart, each pair on the one before, hold no more than the attachment together. Those that move lie in one input
/// that holds little else.
///
/// Red-check: count what a picture blurs in `OpenSheet::join` in place of what its input grows by, or leave the pictures
/// where they are.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -let texels = taken.map_or_else(|| input.texels(), |(grown, _)| grown);
/// +let texels = texels_of(op.fb_dim);
/// ```
///
/// ```diff
/// src/record/filter_sheet.rs
/// -if width.max(height) <= longest {
/// +if width > longest && height > longest {
/// ```
#[test]
fn an_input_counts_the_texels_between_its_pictures() {
    let small = |at: f64| Rect::from_xywh(at, at, 40.0, 40.0);
    // How many inputs the pictures take, and the most texels that those of one sheet hold.
    let inputs_with = |fill: Fill| {
        let (mut painter, items) = lowered_onto(WINDOW, |painter| {
            for _ in 0..12 {
                for area in [small(0.0), small(320.0)] {
                    blurred(painter, 3.0, |painter| fill(painter, area, Color::BLUE));
                }
            }
        });
        painter.release_frame_graph_for_test();
        let (mut held, mut most, mut inputs) = (0, 0, 0);
        for item in &items {
            let DrawItem::Filter(op) = item else { continue };
            let shared = op.shared.as_ref().expect("each shares its passes");
            if shared.members > 0 {
                held = 0;
            }
            if let SheetInput::Holds { frame, .. } = &shared.input {
                held += frame.dim.0 * frame.dim.1;
                inputs += 1;
            }
            most = most.max(held);
        }
        (inputs, most)
    };
    let (inputs, most) = inputs_with(kept_fill);
    assert!(
        (12..24).contains(&inputs),
        "{inputs}: pairs join while there is room"
    );
    assert!(most <= WINDOW.0 * WINDOW.1, "{most} texels at once");
    let (inputs, most) = inputs_with(fill);
    assert_eq!(inputs, 1);
    // Each is blurred from 58 texels a side at the most, and the rows are not all full.
    assert!(most <= 24 * 58 * 58 * 3 / 2, "{most} texels at once");
}

/// Pictures past what one segment has room for, here of the shapes that cut them, lie in another input together.
///
/// Red-check: leave those that were refused to themselves.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -layout.refused.push(tile);
/// +let _ = tile;
/// ```
#[test]
fn pictures_past_the_table_of_clips_share_another_input() {
    let mut stage = Stage::new(WINDOW);
    let page = |painter: &mut FramePainter| {
        for at in 0..400 {
            let place = [f64::from(at % 25) * 25.0, f64::from(at / 25) * 25.0];
            let area = Rect::from_xywh(place[0] + 4.0, place[1] + 4.0, 16.0, 16.0);
            blurred(painter, 0.6, |painter| {
                painter.save();
                painter.clip_rrect(RRect::from_rect_circular(area, 5.0), Clip::AntiAlias);
                let byte = (at % 256) as u8;
                painter.draw_rect(area, &Paint::fill(Color::rgb(byte, 230, 60)));
                painter.restore();
            });
        }
    };
    let inputs = inputs_of(page);
    let held = inputs.iter().filter(|input| input.is_some()).count();
    assert!((2..=4).contains(&held), "{held} inputs of {}", inputs.len());
    let (own, shared) = (
        frame(&mut stage, true, page),
        frame(&mut stage, false, page),
    );
    let worst = farthest(&own.pixels, &shared.pixels);
    assert!(worst.0 <= 1, "{worst:?} levels off");
}

/// The matrix of a card of `area`, turned about its middle by `about_y` and `about_x` radians under a camera 400
/// pixels away.
fn turn(area: Rect<f64>, [about_y, about_x]: [f64; 2]) -> Matrix4 {
    let mut camera = Matrix4::identity();
    camera.m[11] = -1.0 / 400.0;
    let (width, height) = (area.width() / 2.0, area.height() / 2.0);
    Matrix4::translation(area.left() + width, area.top() + height, 0.0)
        * camera
        * Matrix4::rotation_y(about_y)
        * Matrix4::rotation_x(about_x)
        * Matrix4::translation(-width, -height, 0.0)
}

/// Draws a card of `area` by `draw`, turned by the `angles` of [`turn`].
pub(super) fn turned(
    painter: &mut FramePainter,
    area: Rect<f64>,
    angles: [f64; 2],
    draw: impl FnOnce(&mut FramePainter),
) {
    let scope = painter.open_transform_layer(&TransformLayer::at_rest(turn(area, angles)));
    draw(painter);
    painter.close_transform_layer(scope);
}

/// Pages of pictures side by side and on each other, turned under a camera, mapped by a matrix through every
/// sampling, and blurred, under clips and past the edges of the frame, are drawn alike by both routes and in
/// fewer passes.
///
/// Red-check: leave the place of the source or of the target out of `ResamplePlan::between`, or the size of the
/// shared texture.
///
/// ```diff
/// src/record/resample.rs
/// -map: glam::DMat3::from_translation(source_at)
/// -* self.map
/// +map: self.map
/// ```
///
/// ```diff
/// src/record/resample.rs
/// -moved(self.decal, source_at)
/// +self.decal
/// ```
///
/// ```diff
/// src/record/resample.rs
/// -* self.map
/// -* glam::DMat3::from_translation(-target_at),
/// +* self.map,
/// @@
/// -let target_at = glam::DVec2::from(target_at.map(f64::from));
/// +let _ = target_at;
/// ```
///
/// ```diff
/// src/record/resample.rs
/// -source_size,
/// +source_size: self.source_size,
///  ..self
/// ```
#[test]
fn mapped_pictures_in_one_sheet_look_as_in_their_own() {
    const SIZE: (u32, u32) = (240, 180);
    let mut stage = Stage::new(SIZE);
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=80 {
        let draw = |painter: &mut FramePainter| {
            let mut random = Numbers::new(seed);
            for _ in 0..9 {
                let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
                let (left, top) = (place(230) - 10.0, place(170) - 10.0);
                let area = Rect::from_xywh(left, top, 12.0 + place(30), 12.0 + place(30));
                let byte = random.below(256) as u8;
                let color = Color::rgba(byte, 230, 60, [255, 140][random.below(2) as usize]);
                let holds_a_group = random.below(4) == 0;
                let content = |painter: &mut FramePainter, area: Rect<f64>| {
                    // One with square sides has texels of its colour up to the edge.
                    if byte.is_multiple_of(2) {
                        painter.draw_rect(area, &Paint::fill(color));
                    } else {
                        fill(painter, area, color);
                    }
                    if holds_a_group {
                        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
                        fill(painter, area.inflate(-3.0, -3.0), Color::rgb(230, 20, byte));
                        fill(painter, area.inflate(-5.0, -5.0), Color::WHITE);
                        painter.restore_layer();
                    }
                };
                painter.save();
                if random.below(3) == 0 {
                    painter.clip_rect(area.inflate(2.0, -3.0), Clip::AntiAlias);
                }
                let mut angle = || (f64::from(random.below(25)) - 12.0) / 10.0;
                let angles = [angle(), angle()];
                match random.below(4) {
                    0 | 1 => turned(painter, area, angles, |painter| {
                        let own = Rect::from_xywh(0.0, 0.0, area.width(), area.height());
                        content(painter, own);
                    }),
                    2 => {
                        let middle = glam::DVec2::new(left + 10.0, top + 10.0);
                        let map = glam::DAffine2::from_translation(middle)
                            * glam::DAffine2::from_scale_angle_translation(
                                glam::DVec2::new(0.6 + angles[1].abs(), 0.9),
                                angles[0],
                                glam::DVec2::new(1.3, -2.0),
                            )
                            * glam::DAffine2::from_translation(-middle);
                        let filter = [
                            ResampleFilter::Nearest,
                            ResampleFilter::Linear,
                            ResampleFilter::Cubic(CubicResampler::CATMULL_ROM),
                        ][random.below(3) as usize];
                        painter.save_layer_with_image_filter(ImageFilterSpec::Chain(
                            smallvec::smallvec![ImageFilterPass::Resample { map, filter }],
                        ));
                        content(painter, area);
                        painter.restore_layer();
                    }
                    _ => blurred(painter, 2.5, |painter| content(painter, area)),
                }
                painter.restore();
            }
        };
        let (own, shared) = (
            frame(&mut stage, true, draw),
            frame(&mut stage, false, draw),
        );
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 2, "seed {seed}: {worst:?} levels off, x, y");
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(
        shared_passes * 3 < own_passes * 2,
        "{shared_passes} passes in place of {own_passes}"
    );
}

/// Cards turned under a camera share the textures that hold what they show and the passes that turn them. Those
/// that state their boxes are drawn no larger than they show, and all of these fit one sheet; those that
/// state none are drawn twice as large, and as many hold more texels than the window, so they take a second sheet.
///
/// Red-check: leave the input where its parent draws it in `FramePainter::open_projection`, or leave the
/// extent out there.
///
/// ```diff
/// src/painter/projective.rs
/// -let origin = pivot + 2.0 * ((shown - pivot) / 2.0).round();
/// +let _ = shown;
/// +let origin = pivot;
/// ```
///
/// ```diff
/// src/painter/projective.rs
/// -PlaneMap::Projective(plane) => self.open_projection(plane, layer.extent()),
/// +PlaneMap::Projective(plane) => self.open_projection(plane, None),
/// ```
#[test]
fn turned_cards_share_their_textures_and_passes() {
    let mut stage = Stage::new(WINDOW);
    let page = |states_boxes: bool| {
        move |painter: &mut FramePainter| {
            for at in 0..24 {
                let angle = 0.1 + f64::from(at) / 40.0;
                let own = Rect::from_xywh(0.0, 0.0, 80.0, 80.0);
                let mut layer = TransformLayer::at_rest(turn(card(at), [angle, 0.0]));
                if states_boxes {
                    layer = layer.holding(own);
                }
                let scope = painter.open_transform_layer(&layer);
                fill(painter, own, Color::rgb(200, 90, 40));
                painter.close_transform_layer(scope);
            }
        }
    };
    for (states_boxes, passes) in [(false, 5), (true, 3)] {
        let (own, shared) = (
            frame(&mut stage, true, page(states_boxes)),
            frame(&mut stage, false, page(states_boxes)),
        );
        assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
        assert_eq!(own.work.render_passes, 72);
        assert_eq!(shared.work.render_passes, passes, "boxes: {states_boxes}");
    }
}

/// A chain of up to three steps of every kind that may share its passes.
fn any_chain(random: &mut Numbers) -> SmallVec<[ImageFilterPass; 4]> {
    // Half of what it filters, and a quarter of a red of its own wherever that is.
    let mut veil = [0.0; 20];
    for channel in [0, 6, 12, 18] {
        veil[channel] = 0.5;
    }
    (veil[4], veil[19]) = (0.25, 0.25);
    let mut steps = SmallVec::new();
    for at in 0..=random.below(3) {
        let radius = [0.0, 1.0, 2.6, 7.0, 13.0];
        let mut length = || radius[random.below(5) as usize];
        let (across, down) = (length(), length());
        let kinds = if at == 0 { 8 } else { 7 };
        steps.push(match random.below(kinds) {
            0 | 1 => ImageFilterPass::Morph {
                radius: [across, down],
                op: [MorphOp::Dilate, MorphOp::Erode][random.below(2) as usize],
            },
            2 => ImageFilterPass::Blur {
                sigma_x: across,
                sigma_y: down,
                correlation: 0.0,
                tile_mode: [TileMode::Decal, TileMode::Clamp][random.below(2) as usize],
            },
            3 => ImageFilterPass::ColorMatrix(ColorMatrix::hue_rotate(FilterAmount::new(70.0))),
            4 => ImageFilterPass::ColorMatrix(ColorMatrix::new(veil)),
            5 => {
                let turned = std::array::from_fn(|at| {
                    let level = (at / 4) as u8;
                    if at % 4 == 3 { level } else { 255 - level }
                });
                ImageFilterPass::Lut(ColorLut::try_from_1d_rgba8(turned).expect("a table"))
            }
            6 => {
                let corners = (0..8_u8).flat_map(|at| {
                    let level = |bit: u8| if at >> bit & 1 == 1 { 230 } else { 20 };
                    [level(1), level(2), level(0), 255]
                });
                let cube = ColorLut::try_from_3d_rgba8(2, corners.collect());
                ImageFilterPass::Lut(cube.expect("a cube"))
            }
            _ => ImageFilterPass::Resample {
                map: glam::DAffine2::from_scale_angle_translation(
                    glam::DVec2::new(1.2, 0.9),
                    0.3,
                    glam::DVec2::new(3.0, -4.0),
                ),
                filter: ResampleFilter::Linear,
            },
        });
    }
    steps
}

/// Chains of dilations, erosions, blurs, matrices and tables of colours, up to three steps long and one of
/// them a map where it comes first, are drawn alike by both routes and in fewer passes.
///
/// Red-check: read past the tile of a morphology, past its content, or leave out where a tile begins.
///
/// ```diff
/// src/filters/morphology.rs
/// -at[0] + width.cast_signed() - 1,
/// -at[1] + height.cast_signed() - 1,
/// +i32::MAX,
/// +i32::MAX,
/// ```
///
/// ```diff
/// src/filters/morphology.rs
/// -.map(|place| [0, 1].map(|axis: usize| place[axis].saturating_add(at[axis])));
/// +.map(|place| place);
/// ```
///
/// ```diff
/// src/filters/morphology.rs
/// -between.map_or([0; 2], Between::shift),
/// +[0; 2],
/// ```
///
/// ```diff
/// src/filters/color_matrix.rs
/// -shift: between.map_or([0; 2], Between::shift),
/// +shift: [0; 2],
/// ```
///
/// ```diff
/// src/filters/lut.rs
/// -let shift = between.map_or([0; 2], Between::shift);
/// +let shift = [0; 2];
/// ```
///
/// A map before a blur that carries the edge of its input on stands by itself: the layer ends with its texture
/// there, so that the blur carries on a whole colour, and in a tile it would fade.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -if carries_an_edge_on || rest.iter().any(ImageFilterPass::moves_its_input) {
/// +if rest.iter().any(ImageFilterPass::moves_its_input) {
/// ```
#[test]
fn chains_in_one_sheet_look_as_in_their_own() {
    const SIZE: (u32, u32) = (200, 150);
    let mut stage = Stage::new(SIZE);
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=60 {
        let draw = |painter: &mut FramePainter| {
            let mut random = Numbers::new(seed);
            painter.draw_rect(
                Rect::from_xywh(0.0, 0.0, 150.0, 90.0),
                &Paint::fill(Color::rgb(40, 120, 220)),
            );
            for _ in 0..8 {
                let mut place = |bound: u32| f64::from(random.below(bound * 4)) / 4.0;
                let (left, top) = (place(200) - 12.0, place(150) - 12.0);
                let area = Rect::from_xywh(left, top, 10.0 + place(24), 10.0 + place(24));
                painter.save();
                // One that colours transparency covers all it is not cut to.
                painter.clip_rect(area.inflate(12.0, 12.0), Clip::HardEdge);
                painter
                    .save_layer_with_image_filter(ImageFilterSpec::Chain(any_chain(&mut random)));
                let byte = random.below(256) as u8;
                let alpha = [255, 140][random.below(2) as usize];
                fill(painter, area, Color::rgba(byte, 230, 60, alpha));
                fill(painter, area.inflate(-4.0, -4.0), Color::rgb(20, byte, 200));
                painter.restore_layer();
                painter.restore();
            }
        };
        let (own, shared) = (
            frame(&mut stage, true, draw),
            frame(&mut stage, false, draw),
        );
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 2, "seed {seed}: {worst:?} levels off, x, y");
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(
        shared_passes * 3 < own_passes * 2,
        "{shared_passes} passes in place of {own_passes}"
    );
}

/// A page of cards, a third of them blurred, a third dilated and a third eroded and then coloured by a table,
/// costs a pass for what they hold, those of the longest chain and the one of the page.
#[test]
fn unlike_filters_cost_the_passes_of_the_longest() {
    let mut stage = Stage::new(WINDOW);
    let morph = |op| ImageFilterPass::Morph {
        radius: [3.0; 2],
        op,
    };
    let table = std::array::from_fn(|at| (at / 4) as u8);
    let table = ColorLut::try_from_1d_rgba8(table).expect("a table");
    let page = frame(&mut stage, false, |painter| {
        for at in 0..24 {
            let chain: SmallVec<[ImageFilterPass; 4]> = match at % 3 {
                0 => smallvec![ImageFilterPass::Blur {
                    sigma_x: 2.0,
                    sigma_y: 2.0,
                    correlation: 0.0,
                    tile_mode: TileMode::Decal,
                }],
                1 => smallvec![morph(MorphOp::Dilate)],
                _ => smallvec![morph(MorphOp::Erode), ImageFilterPass::Lut(table.clone())],
            };
            painter.save_layer_with_image_filter(ImageFilterSpec::Chain(chain));
            fill(painter, card(at), Color::rgb(200, 90, 40));
            painter.restore_layer();
        }
    });
    assert_eq!(page.work.render_passes, 5);
}
