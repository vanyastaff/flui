//! What a grid of cards costs the GPU: the draw calls of a warm frame and the
//! calls into lyon, and the paint order kept where runs of one family draw out
//! of their recorded order (ADR-0427 §1, ADR-0510).

use flui_foundation::TextDirection;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, RRect, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    Canvas, TextPainter,
    paint::Paint,
    styling::{
        Border, BorderRadius, BorderRadiusExt, BorderSide, BorderStyle, BoxDecoration, BoxShadow,
        Color, DecorationPaintOptions,
    },
    typography::{TextSpan, TextStyle},
};

const COLUMNS: u32 = 10;
const ROWS: u32 = 10;
const CARD_WIDTH: f64 = 56.0;
const CARD_HEIGHT: f64 = 40.0;
/// The space between two cards, wider than an elevation-1 shadow reaches.
const GAP: f64 = 16.0;

/// The decoration of a Material card at elevation 1 with an outline: one
/// shadow, a white rounded background and a 1 px uniform border.
fn card_decoration() -> BoxDecoration {
    BoxDecoration::with_color(Color::WHITE)
        .set_border_radius(Some(BorderRadius::circular(8.0)))
        .set_border(Some(Border::all(BorderSide::new(
            Color::rgb(0xC4, 0xC7, 0xC5),
            1.0,
            BorderStyle::Solid,
        ))))
        .set_box_shadow(Some(vec![BoxShadow::new(
            Color::rgba(0, 0, 0, 0x33),
            Offset::new(0.0, 1.0),
            3.0,
            0.0,
        )]))
}

/// The viewport of the grid, in device pixels.
fn grid_size() -> (u32, u32) {
    let side = |count: u32, extent: f64| (f64::from(count) * (extent + GAP) + GAP) as u32;
    (side(COLUMNS, CARD_WIDTH), side(ROWS, CARD_HEIGHT))
}

/// A page of `COLUMNS * ROWS` cards, each a decoration and a title, on an
/// opaque background. With `clip_titles` each title is painted inside a
/// `ClipRRect` of its card, as a card that clips its content paints it.
fn card_grid(clip_titles: bool) -> Scene {
    let (width, height) = grid_size();
    let decoration = card_decoration();
    let mut title = TextPainter::new()
        .with_text(
            TextSpan::new("Title").with_style(
                TextStyle::new()
                    .with_font_size(12.0)
                    .with_color(Color::rgb(0x1D, 0x1B, 0x20)),
            ),
        )
        .with_text_direction(TextDirection::Ltr);
    title
        .layout(
            &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
            0.0,
            CARD_WIDTH,
        )
        .expect("the title has valid layout inputs");

    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(width), f64::from(height)),
        &Paint::fill(Color::rgb(0xF7, 0xF2, 0xFA)),
    );
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let card = Rect::from_xywh(
                GAP + f64::from(column) * (CARD_WIDTH + GAP),
                GAP + f64::from(row) * (CARD_HEIGHT + GAP),
                CARD_WIDTH,
                CARD_HEIGHT,
            );
            decoration.paint(
                &mut canvas,
                card,
                DevicePixelRatio::ONE,
                DecorationPaintOptions::default(),
            );
            let origin = Offset::new(card.min.x + 8.0, card.min.y + 8.0);
            if clip_titles {
                canvas.save();
                canvas.clip_rrect(RRect::from_rect_circular(card, 8.0));
                title.paint(&mut canvas, origin);
                canvas.restore();
            } else {
                title.paint(&mut canvas, origin);
            }
        }
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// The draw calls of a warm frame of `scene` and the lyon calls of every
/// frame of it.
fn warm_frame_cost(scene: &Scene) -> Option<(u64, u64)> {
    let renderer = crate::tests::support::renderer_or_skip()?;
    let mut capture = renderer
        .retained_capture(grid_size())
        .expect("a capture of the grid's size is allocated");
    for reason in [FullReason::FirstFrame, FullReason::DamageOff] {
        capture.apply_damage(DamageRegion::Full(reason));
        capture.render_scene(scene).expect("the grid renders");
    }
    Some((capture.counters().gpu.draws, capture.tessellator_calls()))
}

/// A hundred outlined Material cards (shadow, background, border, title)
/// draw in at most four calls on a warm frame: the opaque page, one batch of
/// shadows, one batch of rounded fills and their borders, one batch of
/// glyphs. The borders are analytic bands, so nothing reaches lyon. Titles
/// clipped to their cards take one clip-table entry each, and a table has room
/// for all of them.
#[test]
fn hundred_material_cards_draw_in_four_calls_without_tessellation() {
    for clip_titles in [false, true] {
        let Some((draws, tessellations)) = warm_frame_cost(&card_grid(clip_titles)) else {
            return;
        };
        assert_eq!(
            tessellations, 0,
            "100 cards (titles clipped: {clip_titles}) reached lyon"
        );
        assert!(
            draws <= 4,
            "100 cards (titles clipped: {clip_titles}) took {draws} draw calls"
        );
    }
}

/// A run that overlaps a run of a family batched after its own keeps the
/// recorded order: a blue rounded rect painted over a green box with elliptical corners that sits
/// over a red rounded rect stays on top: rounded rects must draw both before
/// and after the green one, so no order of one batch per family keeps it.
#[test]
fn interleaved_families_that_overlap_keep_paint_order() {
    const SIDE: u32 = 48;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(4.0, 4.0, 40.0, 40.0), 4.0),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    canvas.draw_rrect(
        RRect::from_rect_xy(Rect::from_xywh(8.0, 8.0, 32.0, 32.0), 8.0, 4.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(16.0, 16.0, 16.0, 16.0), 4.0),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), (SIDE, SIDE))
        .expect("the scene renders");
    let at = |x: u32, y: u32| {
        let index = ((y * SIDE + x) * 4) as usize;
        [pixels[index], pixels[index + 1], pixels[index + 2]]
    };
    assert_eq!(at(24, 24), [0, 0, 255], "the last rounded rect is on top");
    assert_eq!(
        at(24, 11),
        [0, 255, 0],
        "the elliptical box covers the first one"
    );
    assert_eq!(
        at(6, 24),
        [255, 0, 0],
        "the first rounded rect shows outside"
    );
}

/// Rounded rects and boxes with elliptical corners that do not overlap each other's later family
/// batch into one call each, whatever order they were recorded in, and a circle is a rounded
/// rect (ADR-0427 §1).
#[test]
fn interleaved_families_apart_batch_once_each() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    for index in 0..8 {
        let x = 4.0 + f64::from(index) * 24.0;
        canvas.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(x, 4.0, 16.0, 16.0), 4.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        canvas.draw_circle(
            Point::new(x + 8.0, 36.0),
            8.0,
            &Paint::fill(Color::rgb(0, 0, 255)),
        );
        canvas.draw_rrect(
            RRect::from_rect_xy(Rect::from_xywh(x, 48.0, 16.0, 16.0), 6.0, 3.0),
            &Paint::fill(Color::rgb(0, 128, 0)),
        );
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer
        .retained_capture((200, 72))
        .expect("a capture is allocated");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("the scene renders");
    assert_eq!(capture.counters().gpu.draws, 2);
}

/// A family that first appears above nothing but is later painted over a run
/// of another family batches after that family: a box with elliptical corners drawn first, apart,
/// and a second one drawn over a rounded rect put their batch after
/// the rounded rects', in two calls with the second one on top.
#[test]
fn a_family_batches_after_the_family_it_is_painted_over() {
    const WIDTH: u32 = 96;
    const HEIGHT: u32 = 48;
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_rrect(
        RRect::from_rect_xy(Rect::from_xywh(4.0, 4.0, 16.0, 16.0), 6.0, 3.0),
        &Paint::fill(Color::rgb(0, 0, 255)),
    );
    canvas.draw_rrect(
        RRect::from_rect_circular(Rect::from_xywh(40.0, 8.0, 32.0, 32.0), 4.0),
        &Paint::fill(Color::rgb(255, 0, 0)),
    );
    canvas.draw_rrect(
        RRect::from_rect_xy(Rect::from_xywh(48.0, 16.0, 16.0, 16.0), 6.0, 3.0),
        &Paint::fill(Color::rgb(0, 255, 0)),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let mut capture = renderer
        .retained_capture((WIDTH, HEIGHT))
        .expect("a capture is allocated");
    capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
    capture
        .render_scene(&builder.build())
        .expect("the scene renders");
    assert_eq!(capture.counters().gpu.draws, 2);
    let pixels = capture.read_rgba().expect("the surface reads back");
    let at = |x: u32, y: u32| {
        let index = ((y * WIDTH + x) * 4) as usize;
        [pixels[index], pixels[index + 1], pixels[index + 2]]
    };
    assert_eq!(
        at(56, 24),
        [0, 255, 0],
        "the elliptical box over the rounded rect is on top"
    );
    assert_eq!(at(44, 12), [255, 0, 0], "the rounded rect shows around it");
}
