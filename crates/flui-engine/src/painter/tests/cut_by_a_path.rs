//! What a mask cuts is drawn by the segment around it, and looks as when it is composited on its own.

use super::{
    clip_frames::Stage,
    held_draws::{SIZE, farthest},
    shown_contents::blurred,
    *,
};
use crate::{
    record::{clip_chain::ClipOp, command_ir::LayerFilter},
    tests::support::Numbers,
};
use flui_foundation::geometry::{Matrix4, Point, RRect};
use flui_painting::{
    paint::{BlendMode, Clip, ColorMatrix, Paint, Path},
    styling::Color,
};

/// A path of five sides in `area`, whose corner at the top left is cut off.
fn ticket(area: Rect<f64>) -> Path {
    let notch = area.width().min(area.height()) / 3.0;
    let mut path = Path::new();
    path.move_to(Point::new(area.left() + notch, area.top()));
    path.line_to(Point::new(area.right(), area.top()));
    path.line_to(Point::new(area.right(), area.bottom()));
    path.line_to(Point::new(area.left(), area.bottom()));
    path.line_to(Point::new(area.left(), area.top() + notch));
    path.close();
    path
}

fn cut_to_ticket(painter: &mut FramePainter, area: Rect<f64>, edge: Clip) {
    painter.clip_path_operation(&ticket(area), edge, ClipOp::Intersect);
}

/// A layer that fades by `paint`, with draws on each other that reach past the clip around it.
fn layer(painter: &mut FramePainter, area: Rect<f64>, paint: &Paint, color: Color) {
    painter.save_layer(Some(area), paint);
    content(painter, area, color);
    painter.restore_layer();
}

fn content(painter: &mut FramePainter, area: Rect<f64>, color: Color) {
    painter.draw_rect(area, &Paint::fill(color));
    painter.draw_circle(area.center(), 9.0, &Paint::fill(Color::rgb(30, 60, 220)));
}

/// Pages of layers, blurs and path shadows, cut by paths, by several shapes and by what a shape leaves out, are drawn
/// alike by both routes and in fewer passes.
///
/// Red-check: draw the quad without its mask, or let runs cut by two chains be one.
/// ```diff
/// src/record/command_ir/external.rs
/// -let form = slot.map_or(ClipForm::Mask, |_| ClipForm::Slot);
/// +let form = slot.map_or(ClipForm::Scissor, |_| ClipForm::Slot);
/// ```
/// ```diff
/// src/record/run_order.rs
/// -[true, true] => last.clip == next.clip,
/// +[true, true] => true,
/// ```
/// Or let the blender fold the part of a pixel a mask leaves into a mode that needs it apart.
/// ```diff
/// src/record/command_ir/external.rs
/// -let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
/// -let is_cut_smoothly = is_cut && chain.is_some_and(ClipChain::has_antialias);
/// +let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
/// +let is_cut_smoothly = form == ClipForm::Slot && chain.is_some_and(ClipChain::has_antialias);
/// ```
#[test]
fn contents_cut_by_a_mask_look_as_on_their_own() {
    let stages = [true, false].map(|two| Stage::with_two_blend_sources(two, SIZE));
    for mut stage in stages.into_iter().flatten() {
        let (mut own_passes, mut shared_passes) = (0, 0);
        for seed in 1..=40 {
            let mut frame = |apart: bool| {
                let mut random = Numbers::new(seed);
                let frame = stage.frame(|painter| {
                    let graph = painter.replay_resources.frame_graph_mut();
                    graph.keeps_composites_apart = apart;
                    painter.draw_rect(
                        Rect::from_xywh(0.0, 0.0, 110.0, 70.0),
                        &Paint::fill(Color::rgb(40, 120, 220)),
                    );
                    for at in 0..9 {
                        let (column, row) = (f64::from(at % 3), f64::from(at / 3));
                        let side = 26.0 + f64::from(random.below(16));
                        let area =
                            Rect::from_xywh(column * 36.0 - 5.0, row * 30.0 - 4.7, side, side);
                        let cut = area.inflate(-2.6, -2.3);
                        painter.save();
                        let edge = [Clip::AntiAlias, Clip::HardEdge][random.below(4) as usize / 3];
                        match random.below(7) {
                            0 | 1 => cut_to_ticket(painter, cut, edge),
                            2 => {
                                let round =
                                    |by| RRect::from_rect_circular(cut.inflate(by, by), 7.0);
                                painter.clip_rrect(round(0.0), Clip::AntiAlias);
                                painter.rotate(0.03);
                                painter.clip_rrect(round(1.0), Clip::AntiAlias);
                            }
                            3 => {
                                cut_to_ticket(painter, cut, edge);
                                painter.clip_rrect(
                                    RRect::from_rect_circular(cut, 9.0),
                                    Clip::AntiAlias,
                                );
                            }
                            4 => painter
                                .clip_rrect(RRect::from_rect_circular(cut, 7.0), Clip::AntiAlias),
                            5 => {
                                let hole = ticket(cut.inflate(-6.0, -6.0));
                                painter.clip_path_operation(&hole, edge, ClipOp::Difference);
                            }
                            _ => {}
                        }
                        for _ in 0..=random.below(2) {
                            let color = Color::rgba(random.below(256) as u8, 90, 40, 220);
                            match random.below(8) {
                                0 => blurred(painter, 2.0, |painter| {
                                    painter.draw_rect(cut, &Paint::fill(color));
                                }),
                                1 => painter.draw_shadow(
                                    &ticket(cut.inflate(-5.0, -5.0)),
                                    color,
                                    3.0,
                                ),
                                2 => {
                                    let gray = LayerFilter::ColorMatrix(ColorMatrix::grayscale());
                                    let stages = smallvec::smallvec![gray];
                                    painter.save_layer_with_filter_stages(Some(area), stages);
                                    content(painter, area, color);
                                    painter.restore_layer();
                                }
                                3 => content(painter, area, color),
                                kind => {
                                    let mode = match (kind, random.below(4)) {
                                        (4, 0) => BlendMode::Overlay,
                                        (4, 1) => BlendMode::Multiply,
                                        (4, 2) => BlendMode::Plus,
                                        (4, _) => BlendMode::DstIn,
                                        _ => BlendMode::SrcOver,
                                    };
                                    let paint = Paint::fill(Color::BLACK)
                                        .with_opacity(0.6)
                                        .with_blend_mode(mode);
                                    layer(painter, area, &paint, color);
                                }
                            }
                        }
                        painter.restore();
                    }
                });
                frame.expect("the frame renders")
            };
            let (own, shared) = (frame(true), frame(false));
            let worst = farthest(&own.pixels, &shared.pixels);
            // Two contents under one clip each round what the mask, told in steps of 1/64, leaves of them.
            assert!(worst.0 <= 4, "seed {seed}: {worst:?} levels off, x, y");
            own_passes += own.work.render_passes;
            shared_passes += shared.work.render_passes;
        }
        assert!(
            shared_passes * 20 < own_passes * 11,
            "{shared_passes} passes where {own_passes} were"
        );
    }
}

/// A page of 24 cards cut by a path costs what one of plain cards does and the pass that draws their mask, whatever is
/// in them.
///
/// Red-check: leave what a mask cuts to a pass of its own.
/// ```diff
/// src/record/command_ir/external.rs
/// -let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
/// +if form == ClipForm::Mask {
/// +return None;
/// +}
/// +let is_cut = matches!(form, ClipForm::Slot | ClipForm::Mask);
/// ```
#[test]
fn a_page_of_cards_cut_by_a_path_costs_one_pass_more() {
    let mut stage = Stage::new((640, 480));
    let mut passes = |draw: fn(&mut FramePainter, Rect<f64>)| {
        [true, false].map(|apart| {
            let frame = stage.frame(|painter| {
                let graph = painter.replay_resources.frame_graph_mut();
                graph.keeps_composites_apart = apart;
                for at in 0..24 {
                    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
                    let area = Rect::from_xywh(column * 104.0, row * 116.0, 96.0, 108.0);
                    painter.draw_rect(area, &Paint::fill(Color::WHITE));
                    painter.save();
                    cut_to_ticket(painter, area, Clip::AntiAlias);
                    draw(painter, area);
                    painter.restore();
                }
            });
            let work = frame.expect("the frame renders").work;
            (work.render_passes, work.texture_copies)
        })
    };
    let fading = passes(|painter, area| {
        let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
        layer(painter, area, &paint, Color::rgb(200, 90, 40));
    });
    let reading = passes(|painter, area| {
        let paint = Paint::fill(Color::BLACK).with_blend_mode(BlendMode::Overlay);
        layer(painter, area, &paint, Color::rgb(200, 90, 40));
    });
    let blurs = passes(|painter, area| {
        blurred(painter, 3.0, |painter| {
            painter.draw_rect(
                area.inflate(-20.0, -20.0),
                &Paint::fill(Color::rgb(200, 90, 40)),
            );
        });
    });
    let shadows = passes(|painter, area| {
        painter.draw_shadow(&ticket(area.inflate(-14.0, -14.0)), Color::BLACK, 4.0);
    });
    assert_eq!(fading, [(73, 0), (3, 0)]);
    assert_eq!(reading, [(73, 24), (4, 1)]);
    assert_eq!([blurs, shadows], [[(121, 0), (5, 0)]; 2]);
}

/// A layer whose clip has no finite bounds refuses the frame, also where others beside it share a target.
///
/// Red-check: leave `placed_quads` out of `layer_share::may_share`.
/// ```diff
/// src/record/layer_share.rs
/// -layer.placed_quads(on).is_some()
/// +true
/// ```
#[test]
fn a_layer_under_a_refused_clip_refuses_the_frame() {
    let mut stage = Stage::new(SIZE);
    let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
    let color = Color::rgb(200, 90, 40);
    let frame = stage.frame(|painter| {
        layer(
            painter,
            Rect::from_xywh(4.0, 4.0, 30.0, 30.0),
            &paint,
            color,
        );
        painter.save();
        painter.transform(&Matrix4::scaling(1e200, 1e200, 1.0));
        cut_to_ticket(
            painter,
            Rect::from_xywh(-1e200, -1e200, 2e200, 2e200),
            Clip::AntiAlias,
        );
        let area = Rect::from_xywh(50e-200, 4e-200, 30e-200, 30e-200);
        painter.save_layer(Some(area), &paint);
        let inner = area.inflate(-1e-200, -1e-200);
        painter.draw_rect(inner, &Paint::fill(color));
        painter.draw_rect(inner, &Paint::fill(color));
        painter.restore_layer();
        painter.restore();
    });
    let error = frame.err().map(|error| format!("{error:?}"));
    let refused = "InvalidGeometry(NonFinite { context: \"clip point\" })";
    assert_eq!(error.as_deref(), Some(refused));
}
