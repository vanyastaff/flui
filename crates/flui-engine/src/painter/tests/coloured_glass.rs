//! Panes whose backdrop is blurred and then coloured, and panes a mask cuts, are drawn by the pass of the page.

use super::{
    clip_frames::{Rendered, Stage},
    held_draws::{SIZE, farthest},
    *,
};
use crate::record::clip_chain::ClipOp;
use flui_foundation::geometry::{Point, RRect};
use flui_painting::{
    paint::{
        BlendMode, Clip, ColorLut, ColorMatrix, FilterAmount, FilterLength, ImageFilter, Paint,
        Path,
    },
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

/// A table that changes no colour. No quad applies one, so what stands before it is drawn by passes.
fn unchanged() -> ImageFilter {
    let table = std::array::from_fn(|at| (at / 4) as u8);
    ImageFilter::ColorLut(ColorLut::try_from_1d_rgba8(table).expect("a table"))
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
                let mut shown = |filter: &ImageFilter| -> Rendered {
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
                        pane(painter, area, filter, blend);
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
                for matrices in [&[vivid()][..], &[vivid(), ColorMatrix::grayscale()]] {
                    let filter = frosted(4.0, matrices);
                    let quad = shown(&filter);
                    let passes = shown(&ImageFilter::Compose(vec![filter, unchanged()]));
                    let case = format!("clip {clip}, followed {is_followed}, {blend:?}");
                    let worst = farthest(&quad.pixels, &passes.pixels);
                    assert!(worst.0 <= 2, "{case}, {matrices:?}: {worst:?} apart");
                }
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
    let thrice = passes(frosted(3.0, &[vivid(), vivid(), vivid()]), false);
    assert_eq!([plain, coloured, cut, both, thrice], [4, 4, 5, 5, 4]);
}

/// The quad of a pane whose filter is matrices of colours alone applies them to the copy of the backdrop as a pass between
/// them did, at an edge of the window too, on a layer that is transparent under the pane, and where the matrix
/// colours transparency.
///
/// Red-check: leave the matrix out of the quad.
/// ```diff
/// src/record/image_source.rs
/// -let coloring = Self::through_matrices(passes, past_one);
/// -passes.clear();
/// +let coloring = Some(Self::PLAIN);
/// +passes.clear();
/// ```
#[test]
fn a_pane_of_matrices_colours_the_copy_as_passes_did() {
    let mut stage = Stage::new(SIZE);
    // Half of what is under it, and half a red of its own wherever that is.
    let mut veil = *ColorMatrix::identity().values();
    for (channel, value) in [
        (0, 0.5),
        (6, 0.5),
        (12, 0.5),
        (18, 0.5),
        (4, 0.5),
        (19, 0.5),
    ] {
        veil[channel] = value;
    }
    let veil = ColorMatrix::new(veil);
    assert!(veil.modifies_transparent_black());
    for (left, is_in_a_layer) in [(14.3, false), (-20.0, false), (14.3, true), (-20.0, true)] {
        let area = Rect::from_xywh(left, 11.0, 56.0, 40.5);
        for matrix in [vivid(), veil] {
            let mut shown = |filters: Vec<ImageFilter>| -> Rendered {
                let filter = ImageFilter::Compose(filters);
                let frame = stage.frame(|painter| {
                    ground(painter, SIZE);
                    if is_in_a_layer {
                        painter.save_layer(None, &Paint::fill(Color::rgba(0, 0, 0, 160)));
                        painter.draw_rect(
                            Rect::from_xywh(0.0, 0.0, 40.0, 30.0),
                            &Paint::fill(Color::rgba(90, 200, 40, 200)),
                        );
                    }
                    painter.save();
                    let round = RRect::from_rect_circular(area.inflate(-3.0, -3.0), 12.0);
                    painter.clip_rrect(round, Clip::AntiAlias);
                    pane(painter, area, &filter, BlendMode::SrcOver);
                    painter.restore();
                    if is_in_a_layer {
                        painter.restore();
                    }
                });
                frame.expect("the frame renders")
            };
            for after in [None, Some(ColorMatrix::grayscale())] {
                let filters = std::iter::once(matrix).chain(after);
                let filters: Vec<_> = filters.map(ImageFilter::matrix).collect();
                let steps = filters.len() as u64 + 1;
                let quad = shown(filters.clone());
                let passes = shown(filters.into_iter().chain([unchanged()]).collect());
                let case =
                    format!("from {left}, in a layer {is_in_a_layer}, {matrix:?}, {after:?}");
                assert_eq!(
                    quad.work.render_passes + steps,
                    passes.work.render_passes,
                    "{case}"
                );
                let worst = farthest(&quad.pixels, &passes.pixels);
                assert!(worst.0 <= 2, "{case}: {worst:?} apart");
            }
        }
    }
}

/// 24 panes that each colour the page in a way of their own copy it once and take no pass between it and theirs.
#[test]
fn panes_of_24_matrices_read_one_copy() {
    let window = (640, 480);
    let mut stage = Stage::new(window);
    let frame = stage.frame(|painter| {
        ground(painter, window);
        for at in 0..24 {
            let (column, row) = (f64::from(at % 6), f64::from(at / 6));
            let area = Rect::from_xywh(column * 104.0 + 2.0, row * 116.0 + 2.0, 90.0, 100.0);
            let matrix = ColorMatrix::saturation(FilterAmount::new(f32::from(at as u8) / 10.0));
            pane(
                painter,
                area,
                &ImageFilter::matrix(matrix),
                BlendMode::SrcOver,
            );
        }
    });
    let work = frame.expect("the frame renders").work;
    assert_eq!(work.render_passes, 2);
}

/// Panes apart from each other, whose filters are of different kinds, share the passes of the longest and look
/// as each does alone in its frame. One of a matrix alone takes none of them.
///
/// Red-check: the colour steps read their texture from its first texel
/// ```diff
/// src/filters/color_matrix.rs
/// -shift: between.map_or([0; 2], Between::shift),
/// +shift: [0; 2],
/// ```
#[test]
fn panes_of_unlike_filters_share_their_passes() {
    let window = (640, 480);
    let mut stage = Stage::new(window);
    let radius = FilterLength::new(3.0);
    let inverting = ColorLut::try_from_1d_rgba8(std::array::from_fn(|at| {
        let level = (at / 4) as u8;
        if at % 4 == 3 { level } else { 255 - level }
    }))
    .expect("a table");
    let filters = [
        ImageFilter::blur(FilterLength::new(2.0)),
        ImageFilter::dilate(radius),
        ImageFilter::erode(radius),
        ImageFilter::Compose(vec![
            ImageFilter::matrix(vivid()),
            ImageFilter::erode(radius),
        ]),
        ImageFilter::ColorLut(inverting),
        ImageFilter::matrix(vivid()),
    ];
    let place = |at: usize| Rect::from_xywh(at as f64 * 105.0 + 6.0, 30.0, 90.0, 100.0);
    let mut shown = |panes: &[usize]| {
        let frame = stage.frame(|painter| {
            ground(painter, window);
            for &at in panes {
                pane(painter, place(at), &filters[at], BlendMode::SrcOver);
            }
        });
        frame.expect("the frame renders")
    };
    let together = shown(&[0, 1, 2, 3, 4, 5]);
    assert_eq!(together.work.render_passes, 5);
    for at in 0..filters.len() {
        let alone = shown(&[at]);
        let area = place(at);
        for y in area.top() as usize..area.bottom() as usize {
            for x in area.left() as usize..area.right() as usize {
                let texel = (y * window.0 as usize + x) * 4;
                let texel = texel..texel + 4;
                let (one, other) = (&alone.pixels[texel.clone()], &together.pixels[texel]);
                let apart = one
                    .iter()
                    .zip(other)
                    .map(|(one, other)| one.abs_diff(*other));
                assert!(
                    apart.max() <= Some(1),
                    "filter {at} at {x}, {y}: {one:?}, {other:?}"
                );
            }
        }
    }
}
