//! Panes whose backdrop is blurred and then coloured, and panes a mask cuts, are drawn by the pass of the page.

use super::{
    clip_frames::{Rendered, Stage},
    held_draws::{SIZE, farthest},
    *,
};
use crate::record::clip_chain::ClipOp;
use flui_foundation::geometry::{Point, RRect};
use flui_painting::{
    paint::{BlendMode, Clip, ColorMatrix, FilterAmount, FilterLength, ImageFilter, Paint, Path},
    styling::Color,
};

/// Blurs the backdrop and then runs `matrices` on it.
fn frosted(sigma: f64, matrices: &[ColorMatrix]) -> ImageFilter {
    let blur = ImageFilter::blur(FilterLength::new(sigma));
    let matrices = matrices.iter().copied().map(ImageFilter::matrix);
    ImageFilter::Compose(std::iter::once(blur).chain(matrices).collect())
}

fn vivid() -> ColorMatrix {
    ColorMatrix::saturation(FilterAmount::new(1.8))
}

fn pane(painter: &mut FramePainter, area: Rect<f64>, filter: &ImageFilter, blend: BlendMode) {
    painter
        .record_backdrop_filter(area, filter, blend, None, None)
        .expect("the backdrop records");
}

fn below_the_diagonal(area: Rect<f64>) -> Path {
    Path::polygon(&[area.top_left(), area.bottom_right(), area.bottom_left()])
}

fn ground(painter: &mut FramePainter, (width, height): (u32, u32)) {
    let page = Rect::from_xywh(0.0, 0.0, width.into(), height.into());
    painter.draw_rect(page, &Paint::fill(Color::rgb(40, 120, 220)));
    for at in 0..12 {
        let x = f64::from(at) * f64::from(width) / 12.0;
        let color = Color::rgb(250, 20 * at as u8, 60);
        painter.draw_circle(Point::new(x, 20.0 + x / 2.0), 9.0, &Paint::fill(color));
    }
}

/// The quad of a pane colours what the blur left as a pass between them did, under every kind of clip, with a draw
/// after the pane and with none, and leaves that pass out.
///
/// Red-check: leave the colouring out of the quad.
/// ```diff
/// src/record/command_ir/external.rs
/// -(self.coloring.as_deref())
/// +(self.coloring.as_deref().filter(|_| false))
/// ```
#[test]
fn a_pane_colours_its_backdrop_as_a_pass_did() {
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(14.3, 11.0, 56.0, 40.5);
    for clip in 0..4 {
        for is_followed in [true, false] {
            for blend in [BlendMode::SrcOver, BlendMode::Multiply] {
                let mut shown = |matrices: &[ColorMatrix]| -> Rendered {
                    let frame = stage.frame(|painter| {
                        ground(painter, SIZE);
                        painter.save();
                        let inner = area.inflate(-3.0, -3.0);
                        let round = RRect::from_rect_circular(inner, 12.0);
                        match clip {
                            1 => painter.clip_rrect(round, Clip::AntiAlias),
                            2 => {
                                painter.clip_rrect(round, Clip::AntiAlias);
                                painter.rotate(0.05);
                                painter.clip_rect(inner, Clip::AntiAlias);
                            }
                            3 => painter.clip_path_operation(
                                &below_the_diagonal(inner),
                                Clip::AntiAlias,
                                ClipOp::Intersect,
                            ),
                            _ => {}
                        }
                        pane(painter, area, &frosted(4.0, matrices), blend);
                        painter.restore();
                        if is_followed {
                            painter.draw_rect(
                                area.inflate(-16.0, -14.0),
                                &Paint::fill(Color::rgba(255, 255, 255, 120)),
                            );
                        }
                    });
                    frame.expect("the frame renders")
                };
                let quad = shown(&[vivid()]);
                let passes = shown(&[vivid(), ColorMatrix::identity()]);
                let case = format!("clip {clip}, followed {is_followed}, {blend:?}");
                let worst = farthest(&quad.pixels, &passes.pixels);
                assert!(worst.0 <= 2, "{case}: {worst:?} apart");
            }
        }
    }
}

/// A page of 24 cards of frosted glass takes the passes of one card, and as many where the glass also saturates; a path
/// that cuts each card adds the pass of the masks.
///
/// Red-check: leave the panes a mask cuts to passes of their own.
/// ```diff
/// src/record/command_ir/external.rs
/// -if op.blend != BlendMode::SrcOver {
/// +if op.blend != BlendMode::SrcOver || op.clip.chain.cut_over(shown.output).0 == ClipForm::Mask {
/// ```
#[test]
fn a_page_of_coloured_panes_costs_the_passes_of_one() {
    let window = (640, 480);
    let mut stage = Stage::new(window);
    let mut passes = |filter: ImageFilter, clip: bool| {
        let frame = stage.frame(|painter| {
            ground(painter, window);
            for at in 0..24 {
                let (column, row) = (f64::from(at % 6), f64::from(at / 6));
                let area = Rect::from_xywh(column * 104.0 + 2.0, row * 116.0 + 2.0, 90.0, 100.0);
                painter.save();
                if clip {
                    let half = below_the_diagonal(area);
                    painter.clip_path_operation(&half, Clip::AntiAlias, ClipOp::Intersect);
                }
                pane(painter, area, &filter, BlendMode::SrcOver);
                painter.restore();
                let label = area.inflate(-30.0, -40.0);
                painter.draw_rect(label, &Paint::fill(Color::WHITE));
            }
        });
        frame.expect("the frame renders").work.render_passes
    };
    let plain = passes(frosted(3.0, &[]), false);
    let coloured = passes(frosted(3.0, &[vivid()]), false);
    let cut = passes(frosted(3.0, &[]), true);
    let both = passes(frosted(3.0, &[vivid()]), true);
    assert_eq!([plain, coloured, cut, both], [4, 4, 5, 5]);
}
