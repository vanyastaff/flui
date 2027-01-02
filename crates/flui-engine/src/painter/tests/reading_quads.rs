//! Layers and shadows under a mode that reads what is under them share one copy of it and the passes of
//! the page (ADR-0429 §4).

use super::{
    clip_frames::{Rendered, Stage},
    held_draws::farthest,
    *,
};
use crate::record::command_ir::LayerFilter;
use flui_foundation::geometry::{Offset, Point, RRect};
use flui_painting::{
    paint::{
        BlendMode, BlurStyle, Clip, ColorMatrix, Image, ImageShader, MaskFilter, Paint, Path,
        Shader, TileMode,
    },
    styling::{Color, ColorRamp},
};

const SIZE: (u32, u32) = (200, 140);
const PAGE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 140.0);

/// The place of card `at` of 24, none of which meet.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
    Rect::from_xywh(4.0 + column * 32.0, 4.0 + row * 34.0, 28.0, 30.0)
}

/// Two boxes on each other in a layer of `mode` over `area`, a pixel inside it, as a layer whose draws
/// reach its edges shares no target.
fn layer(painter: &mut FramePainter, area: Rect<f64>, mode: BlendMode) {
    let paint = Paint::fill(Color::BLACK).with_blend_mode(mode);
    painter.save_layer(Some(area), &paint.with_opacity(0.9));
    let outer = area.inflate(-1.0, -1.0);
    painter.draw_rect(outer, &Paint::fill(Color::rgb(200, 90, 40)));
    let inner = RRect::from_rect_circular(area.inflate(-5.0, -5.0), 6.0);
    painter.draw_rrect(inner, &Paint::fill(Color::rgba(30, 60, 220, 180)));
    painter.restore_layer();
}

/// The ground of card `at`.
fn ground(painter: &mut FramePainter, at: u32) {
    let ground = RRect::from_rect_circular(card(at), 5.0);
    painter.draw_rrect(ground, &Paint::fill(Color::rgb(90, 160, 10 * at as u8)));
}

/// `record` drawn with each layer composited apart, and in the passes of the page.
fn both(stage: &mut Stage, record: impl Fn(&mut FramePainter)) -> [Rendered; 2] {
    [true, false].map(|apart| {
        let mut frame = || {
            stage.frame(|painter| {
                painter
                    .replay_resources
                    .frame_graph_mut()
                    .keeps_composites_apart = apart;
                record(painter);
            })
        };
        frame().expect("the frame renders")
    })
}

/// A page of cards, each a ground, a layer over it and a label over that, takes a pass for the layers,
/// one for all that lies under them, a copy, and one for the layers and what lies over them, whatever
/// their modes, colour filters and clips are, and whether what comes between them is mixed by the
/// blender.
///
/// Red-check: leave `CopyLevels::order` out of `RunOrder::join`.
///
/// ```diff
/// src/record/run_order.rs
/// -        self.levels.order(segment);
/// ```
#[test]
fn a_page_of_layers_that_read_it_takes_one_copy() {
    let mut stage = Stage::new(SIZE);
    let modes = [
        BlendMode::Overlay,
        BlendMode::SrcOver,
        BlendMode::Luminosity,
        BlendMode::SoftLight,
        BlendMode::Multiply,
    ];
    // The layers share a target whether the grounds are drawn first or one before each.
    for grounds_first in [true, false] {
        let page = |painter: &mut FramePainter| {
            painter.draw_rect(PAGE, &Paint::fill(Color::rgb(240, 240, 235)));
            for at in (0..24).filter(|_| grounds_first) {
                ground(painter, at);
            }
            for at in 0..24 {
                let area = card(at);
                if !grounds_first {
                    ground(painter, at);
                }
                painter.save();
                if at % 3 == 0 {
                    let round = RRect::from_rect_circular(area, 9.0);
                    painter.clip_rrect(round, Clip::AntiAlias);
                }
                layer(painter, area, modes[at as usize % modes.len()]);
                painter.restore();
                let label = Rect::from_xywh(area.left() + 3.0, area.top() + 12.0, 14.0, 4.0);
                painter.draw_rect(label, &Paint::fill(Color::rgba(0, 0, 0, 160)));
            }
        };
        let [apart, shared] = both(&mut stage, page);
        let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
        // Apart, the round clips are masks, which tell the share of a cut pixel in steps of 1/64.
        assert!(worst <= 4, "{worst} levels off");
        let work = shared.work;
        assert_eq!(
            (work.render_passes, work.texture_copies),
            (3, 1),
            "{work:?}"
        );
        let [_, again] = both(&mut stage, page);
        assert_eq!(again.work.texture_creations, 0, "the copy is lent again");
    }
}

/// The draw number `at` over `area`, under a mode that reads what is under it: a box, a gradient, a path, an image
/// or a rounded box.
fn mixed_draw(painter: &mut FramePainter, at: u32, area: Rect<f64>, mode: BlendMode) {
    let paint = Paint::fill(Color::rgba(200, 90, 40, 220)).with_blend_mode(mode);
    match at % 5 {
        0 => painter.draw_rect(area, &paint),
        1 => {
            let across = Shader::LinearGradient {
                from: Offset::new(area.left(), 0.0),
                to: Offset::new(area.right(), 0.0),
                ramp: ColorRamp::from([Color::RED, Color::BLUE]),
                tile_mode: TileMode::Clamp,
            };
            painter.draw_rect(area, &paint.with_shader(across));
        }
        2 => {
            let mut leaf = Path::new();
            leaf.move_to(area.top_left());
            leaf.quadratic_bezier_to(area.top_right(), area.bottom_right());
            leaf.quadratic_bezier_to(area.bottom_left(), area.top_left());
            leaf.close();
            painter.draw_path(&leaf, &paint);
        }
        3 => {
            let image = Image::from_rgba8(4, 4, [200, 90, 10, 255, 10, 60, 220, 128].repeat(8));
            painter.draw_image(&image, area, mode);
        }
        _ => painter.draw_rrect(RRect::from_rect_circular(area, 8.0), &paint),
    }
}

/// A page of cards that each hold one draw under a mode that reads what is under it costs what a page of layers
/// under such modes does: a pass for the draws, one for all that lies under them, a copy, and one for the rest.
///
/// Red-check: mix the layer of a draw by `SrcOver`.
///
/// ```diff
/// src/painter/layer.rs
/// -            GroupComposite::new(1.0, mode),
/// +            GroupComposite::new(1.0, BlendMode::SrcOver),
/// ```
#[test]
fn a_page_of_draws_that_read_it_takes_one_copy() {
    let mut stage = Stage::new(SIZE);
    let modes = [
        BlendMode::Overlay,
        BlendMode::Luminosity,
        BlendMode::Darken,
        BlendMode::SoftLight,
    ];
    let page = |painter: &mut FramePainter, in_layers: bool| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(240, 240, 235)));
        for at in 0..24 {
            ground(painter, at);
            let mode = modes[at as usize % modes.len()];
            let area = card(at).inflate(-2.4, -3.3);
            if in_layers {
                painter.save_layer(None, &Paint::fill(Color::BLACK).with_blend_mode(mode));
                mixed_draw(painter, at, area, BlendMode::SrcOver);
                painter.restore_layer();
            } else {
                mixed_draw(painter, at, area, mode);
            }
        }
    };
    let [apart, shared] = both(&mut stage, |painter| page(painter, false));
    let [layers, _] = both(&mut stage, |painter| page(painter, true));
    for one in [&apart, &shared] {
        let (worst, ..) = farthest(&layers.pixels, &one.pixels);
        assert!(worst <= 1, "{worst} levels off");
    }
    let work = shared.work;
    let costs = (work.render_passes, work.texture_copies);
    assert_eq!(costs, (3, 1), "{:?} apart", apart.work);
}

/// A fill by an image shader has one blend source on every device. Under `Multiply` a page of them costs what a page
/// of layers does: a pass for the fills and one for the page, which mixes them with no copy on a device with two.
///
/// Red-check: ask the blend sources of the device alone.
/// ```diff
/// src/painter/layer.rs
/// -let sources = if is_shaded {
/// +let is_shaded = false;
/// +let sources = if is_shaded {
/// ```
#[test]
fn shaded_fills_under_multiply_share_the_passes_of_the_page() {
    let pattern = [
        [200, 90, 10, 255],
        [10, 60, 220, 128],
        [90, 200, 40, 255],
        [250, 250, 250, 60],
    ];
    let image = Image::from_rgba8(2, 2, pattern.concat());
    let shader = Shader::image(ImageShader::from_image(
        image,
        TileMode::Repeat,
        TileMode::Repeat,
    ));
    let fill = Paint::fill(Color::WHITE).with_shader(shader);
    let page = |painter: &mut FramePainter, in_layers: bool| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(240, 240, 235)));
        for at in 0..24 {
            ground(painter, at);
            let area = RRect::from_rect_circular(card(at).inflate(-2.4, -3.3), 6.0);
            let multiply = Paint::fill(Color::BLACK).with_blend_mode(BlendMode::Multiply);
            if in_layers {
                painter.save_layer(None, &multiply);
                painter.draw_rrect(area, &fill);
                painter.restore_layer();
            } else {
                painter.draw_rrect(area, &fill.clone().with_blend_mode(BlendMode::Multiply));
            }
        }
    };
    for two in [false, true] {
        let Some(mut stage) = Stage::with_two_blend_sources(two, SIZE) else {
            continue;
        };
        let [_, layers] = both(&mut stage, |painter| page(painter, true));
        let [_, fills] = both(&mut stage, |painter| page(painter, false));
        let (worst, ..) = farthest(&layers.pixels, &fills.pixels);
        assert_eq!(worst, 0, "{worst} levels off");
        let costs = |work: flui_foundation::GpuWork| (work.render_passes, work.texture_copies);
        assert_eq!(costs(fills.work), costs(layers.work));
        let expected = if two { (2, 0) } else { (3, 1) };
        assert_eq!(costs(fills.work), expected);
    }
}

/// Layers that lie on each other each read what the one before left, and what is drawn between two of
/// them is under the second alone.
///
/// Red-check: have `CopyLevels` give a quad that reads the level of what is under it.
///
/// ```diff
/// src/record/run_order/copy_levels.rs
/// -            let level = self.copy_waiters.level_under(ink) + usize::from(reads);
/// +            let level = self.copy_waiters.level_under(ink);
/// ```
#[test]
fn layers_on_each_other_read_one_another() {
    let mut stage = Stage::new(SIZE);
    let stack = |painter: &mut FramePainter| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(60, 130, 90)));
        for at in 0..5 {
            let step = 14.0 * f64::from(at);
            layer(
                painter,
                Rect::from_xywh(6.0 + step, 6.0 + step, 60.0, 50.0),
                [BlendMode::Overlay, BlendMode::Difference][at as usize % 2],
            );
            let between = Rect::from_xywh(40.0 + step, 30.0 + step, 30.0, 12.0);
            painter.draw_rect(between, &Paint::fill(Color::rgba(240, 220, 30, 150)));
        }
    };
    let [apart, shared] = both(&mut stage, stack);
    let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
    assert!(worst <= 1, "{worst} levels off");
    assert_eq!(shared.work.texture_copies, 5);
}

/// Quads far from each other are copied one by one, and lie in their places in the copy.
#[test]
fn layers_far_apart_copy_their_own_pixels() {
    let mut stage = Stage::new(SIZE);
    let corners = |painter: &mut FramePainter| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(60, 130, 90)));
        let stripe = Rect::from_xywh(0.0, 5.0, 200.0, 7.0);
        painter.draw_rect(stripe, &Paint::fill(Color::rgb(240, 200, 20)));
        for (x, y) in [(3.0, 2.0), (170.0, 3.0), (90.0, 115.0)] {
            let area = Rect::from_xywh(x, y, 24.0, 22.0);
            layer(painter, area, BlendMode::ColorBurn);
        }
    };
    let [apart, shared] = both(&mut stage, corners);
    let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
    assert!(worst <= 1, "{worst} levels off");
    assert_eq!(shared.work.texture_copies, 3);
}

/// What such a layer holds may be a filter of colours, which its quad applies, or a layer of its own of
/// the kind; a path's shadow is mixed the same way.
#[test]
fn filters_nested_layers_and_shadows_read_what_is_under_them() {
    let mut stage = Stage::new(SIZE);
    let page = |painter: &mut FramePainter| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(60, 130, 90)));
        let stripe = Rect::from_xywh(0.0, 30.0, 200.0, 40.0);
        painter.draw_rect(stripe, &Paint::fill(Color::rgb(240, 200, 20)));
        let gray = LayerFilter::ColorMatrix(ColorMatrix::grayscale());
        let paint = Paint::fill(Color::BLACK).with_blend_mode(BlendMode::HardLight);
        let first = Rect::from_xywh(6.0, 10.0, 50.0, 60.0);
        painter.save_layer(Some(first), &paint);
        painter.save_layer_with_filter_stages(Some(first), smallvec::smallvec![gray]);
        layer(painter, first.inflate(-4.0, -4.0), BlendMode::SrcOver);
        painter.restore_layer();
        painter.restore_layer();
        let second = Rect::from_xywh(70.0, 10.0, 50.0, 60.0);
        painter.save_layer(Some(second), &paint);
        painter.draw_rect(second, &Paint::fill(Color::rgb(70, 90, 210)));
        layer(painter, second.inflate(-9.0, -9.0), BlendMode::Exclusion);
        painter.restore_layer();
        let mut path = Path::new();
        path.move_to(Point::new(140.0, 20.0));
        path.line_to(Point::new(190.0, 40.0));
        path.line_to(Point::new(150.0, 80.0));
        path.close();
        painter.save();
        painter.translate(Offset::new(0.0, 10.0));
        let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a finite sigma");
        let soft = Paint::fill(Color::rgba(200, 40, 90, 200)).with_blend_mode(BlendMode::Overlay);
        painter.draw_path(&path, &soft.with_mask_filter(blur));
        painter.restore();
    };
    let [apart, shared] = both(&mut stage, page);
    let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
    assert!(worst <= 1, "{worst} levels off");
    assert!(shared.work.render_passes < apart.work.render_passes);
}

/// Two shapes that share an edge between pixels leave no seam where a layer that reads what is under
/// it lies under one of them alone: one pass smooths both.
///
/// Red-check: have `CopyLevels` order such draws by what is under them, as the others, or have
/// `are_smoothed` answer `false`.
///
/// ```diff
/// src/record/run_order/copy_levels.rs
/// -        if segment.run_draws_tessellated_edges(&run.kind) {
/// +        if false && segment.run_draws_tessellated_edges(&run.kind) {
/// ```
///
/// ```diff
/// src/record/run_order.rs
/// -    (runs.iter()).any(|run| segment.run_draws_tessellated_edges(&run.kind))
/// +    let _ = (segment, runs);
/// +    false
/// ```
#[test]
fn shapes_that_share_an_edge_stay_in_one_pass() {
    let mut stage = Stage::new(SIZE);
    let page = |painter: &mut FramePainter| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(20, 30, 40)));
        let shape = |painter: &mut FramePainter, corners: [(f64, f64); 4]| {
            let path = Path::polygon(&corners.map(|(x, y)| Point::new(x, y)));
            let paint = Paint::fill(Color::rgb(250, 240, 230)).with_shared_edges(true);
            painter.draw_path(&path, &paint);
        };
        shape(
            painter,
            [(150.0, 5.0), (190.0, 8.0), (188.0, 30.0), (152.0, 28.0)],
        );
        layer(
            painter,
            Rect::from_xywh(104.0, 20.0, 60.0, 60.0),
            BlendMode::Overlay,
        );
        shape(
            painter,
            [(20.0, 30.0), (100.4, 30.0), (102.7, 100.0), (20.0, 100.0)],
        );
        // A draw of another kind, so that the two are recorded in runs of their own.
        let mark = Rect::from_xywh(10.0, 110.0, 20.0, 20.0);
        painter.draw_rect(mark, &Paint::fill(Color::rgb(200, 90, 40)));
        shape(
            painter,
            [(100.4, 30.0), (180.0, 30.0), (180.0, 100.0), (102.7, 100.0)],
        );
    };
    let [apart, shared] = both(&mut stage, page);
    let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
    assert!(worst <= 1, "{worst} levels off");
}

/// Draws of one run that lie by turns on such a layer and beside it are not drawn one by one.
///
/// Red-check: raise `MAX_PIECES` of `copy_levels` past 40.
///
/// ```diff
/// src/record/run_order/copy_levels.rs
/// -const MAX_PIECES: usize = 8;
/// +const MAX_PIECES: usize = 64;
/// ```
#[test]
fn a_run_is_cut_into_few_pieces() {
    let mut stage = Stage::new(SIZE);
    let page = |painter: &mut FramePainter| {
        painter.draw_rect(PAGE, &Paint::fill(Color::rgb(60, 130, 90)));
        layer(
            painter,
            Rect::from_xywh(4.0, 4.0, 80.0, 120.0),
            BlendMode::Overlay,
        );
        for at in 0..40 {
            let (column, row) = (f64::from(at % 2), f64::from(at / 2));
            let dot = Rect::from_xywh(20.0 + column * 100.0, 10.0 + row * 5.0, 30.0, 3.0);
            painter.draw_rect(dot, &Paint::fill(Color::rgba(250, 250, 250, 180)));
        }
    };
    let [apart, shared] = both(&mut stage, page);
    let (worst, ..) = farthest(&apart.pixels, &shared.pixels);
    assert!(worst <= 1, "{worst} levels off");
    assert_eq!(shared.work.draws, apart.work.draws, "{:?}", shared.work);
}

/// Opaque boxes go on hiding what lies under them on a page with such a layer.
///
/// Red-check: ask `is_drawn_among_occluders` of every run of the segment.
///
/// ```diff
/// src/replay/flush/early_z.rs
/// -            && (runs.iter()).all(|run| is_drawn_among_occluders(device, segment, run));
/// +            && (segment.runs.iter()).all(|run| is_drawn_among_occluders(device, segment, run));
/// ```
#[test]
fn opaque_boxes_hide_the_page_under_a_layer_that_reads_it() {
    let mut stage = Stage::new(SIZE);
    let mut hidden = |mode: BlendMode| {
        let page = stage.frame(|painter| {
            painter.draw_rect(PAGE, &Paint::fill(Color::rgb(60, 130, 90)));
            for at in 0..6 {
                let (column, row) = (f64::from(at % 3), f64::from(at / 3));
                let area = Rect::from_xywh(4.0 + column * 64.0, 4.0 + row * 68.0, 60.0, 62.0);
                let ground = RRect::from_rect_circular(area, 5.0);
                painter.draw_rrect(ground, &Paint::fill(Color::rgb(90, 160, 220)));
            }
            layer(painter, card(3), mode);
        });
        page.expect("the frame renders").early_z_passes
    };
    assert_eq!(hidden(BlendMode::SrcOver), 1);
    assert_eq!(hidden(BlendMode::Overlay), 1);
}
