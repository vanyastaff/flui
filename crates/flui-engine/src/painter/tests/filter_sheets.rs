//! Filtered pictures that share their passes look as those that take passes of their own.

use super::{
    clip_frames::Stage,
    frame_graph::lowered_onto,
    held_draws::farthest,
    shown_contents::{blurred, frame},
    *,
};
use crate::{
    record::{
        command_ir::{DrawItem, ImageFilterPass, ImageFilterSpec},
        filter_sheet::SheetInput,
        resample::ResampleFilter,
    },
    tests::support::Numbers,
};
use flui_foundation::geometry::{Matrix4, RRect};
use flui_layer::TransformLayer;
use flui_painting::{
    paint::{Clip, CubicResampler, Paint, TileMode},
    styling::Color,
};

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
/// (`FilterOp::take_input_of`).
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
                fill(painter, area, Color::rgba(byte, 230, 60, alpha));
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
            SheetInput::Of(_) => Some(None),
        },
        _ => None,
    };
    items.iter().filter_map(input_of).collect()
}

/// Pictures that lie on each other are drawn in inputs of their own, and one apart from both joins the
/// latest.
#[test]
fn pictures_on_each_other_have_inputs_of_their_own() {
    let inputs = inputs_of(|painter| {
        for area in [card(0), card(0).inflate(-20.0, -20.0), card(1)] {
            blurred(painter, 5.0, |painter| fill(painter, area, Color::BLUE));
        }
    });
    assert_eq!(inputs, [Some(1), Some(2), None]);
}

/// A picture of which a clip shows a part is drawn whole over its input: one that lies on the rest of it
/// takes an input of its own.
///
/// Red-check: leave the ink out of `InputPart::is_drawn_on_by`.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -self.own.meets(other.ink) || self.ink.meets(other.own)
/// +self.own.meets(other.own)
/// ```
#[test]
fn a_picture_under_the_rest_of_a_cut_one_has_an_input_of_its_own() {
    let wide = Rect::from_xywh(20.0, 20.0, 400.0, 100.0);
    let page = |painter: &mut FramePainter| {
        painter.save();
        painter.clip_rect(Rect::from_xywh(0.0, 0.0, 80.0, 200.0), Clip::HardEdge);
        blurred(painter, 3.0, |painter| fill(painter, wide, Color::BLUE));
        painter.restore();
        let beside = Rect::from_xywh(110.0, 30.0, 60.0, 60.0);
        blurred(painter, 3.0, |painter| {
            fill(painter, beside, Color::rgba(230, 60, 20, 140));
        });
    };
    assert_eq!(inputs_of(page), [Some(1), Some(1)]);
    let mut stage = Stage::new(WINDOW);
    let (own, shared) = (
        frame(&mut stage, true, page),
        frame(&mut stage, false, page),
    );
    assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
}

/// What the pictures of one sheet hold is no more texels than the attachment has: those past that begin a
/// sheet of their own, and one segment shows both.
///
/// Red-check: leave the room out of `OpenSheet::join`.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -if texels > room {
/// -// It keeps what it holds for the sheet it begins.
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

/// An input grows by the empty texels between its pictures too: pairs of small ones far apart, each pair on
/// the one before, hold no more than the attachment together.
///
/// Red-check: count what a picture blurs in `OpenSheet::join` in place of what its input grows by.
///
/// ```diff
/// src/record/filter_sheet.rs
/// -let texels = taken.map_or_else(|| op.held_texels(), |(grown, _)| grown);
/// +let texels = op.held_texels();
/// ```
#[test]
fn an_input_counts_the_texels_between_its_pictures() {
    let small = |at: f64| Rect::from_xywh(at, at, 40.0, 40.0);
    let page = |painter: &mut FramePainter| {
        for _ in 0..12 {
            for area in [small(0.0), small(320.0)] {
                blurred(painter, 3.0, |painter| fill(painter, area, Color::BLUE));
            }
        }
    };
    let (mut painter, items) = lowered_onto(WINDOW, page);
    painter.release_frame_graph_for_test();
    let mut held = 0;
    let mut inputs = 0;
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
        assert!(held <= WINDOW.0 * WINDOW.1, "{held} texels at once");
    }
    assert!(
        (12..24).contains(&inputs),
        "{inputs}: pairs join while there is room"
    );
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
/// state none are drawn twice as large, and as many fill more than one of the size of the window.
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
    for (states_boxes, passes) in [(false, 12), (true, 3)] {
        let (own, shared) = (
            frame(&mut stage, true, page(states_boxes)),
            frame(&mut stage, false, page(states_boxes)),
        );
        assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
        assert_eq!(own.work.render_passes, 72);
        assert_eq!(shared.work.render_passes, passes, "boxes: {states_boxes}");
    }
}
