//! Panes of glass that draw in the pass of the segment after them, with that segment going on past
//! panes it does not meet, look as panes drawn where they stand.

use super::{
    clip_frames::Stage,
    held_draws::{Contents, KINDS, SIZE, draw, farthest},
    *,
};
use crate::{record::command_ir::DrawItem, tests::support::Numbers};
use flui_foundation::geometry::{Point, RRect};
use flui_layer::BackdropGroupKey;
use flui_painting::{
    paint::{BlendMode, Clip, FilterLength, ImageFilter, Paint, Path},
    styling::Color,
};

/// Opens the clip `kind` names over `area`.
fn clip_to(painter: &mut FramePainter, kind: u32, area: Rect<f64>) {
    match kind {
        0 => {}
        1 => painter.clip_rect(area, Clip::AntiAlias),
        2 => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.top()));
            path.line_to(Point::new(area.right(), area.center().y));
            path.line_to(Point::new(area.left(), area.bottom()));
            path.close();
            painter.clip_path(&path);
        }
        _ => painter.clip_rrect(RRect::from_rect_circular(area, 8.0), Clip::AntiAlias),
    }
}

/// Frames of panes of two groups and of none, under clips of every form and in layers, with draws of
/// every kind on them and between them.
///
/// Red-check: let a pane stand under an open segment that it meets (`DrawSegment::is_apart_from`), or
/// let panes go past one that captures (`FrameGraphBuilder::show_beneath`).
#[test]
fn panes_in_the_pass_of_a_segment_look_as_in_their_own() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let groups = [BackdropGroupKey::new(), BackdropGroupKey::new()];
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=30 {
        let mut frame = |apart: bool| {
            let mut random = Numbers::new(seed);
            stage
                .frame(|painter| {
                    painter.replay_resources.frame_graph_mut().keeps_panes_apart = apart;
                    let ground = Rect::from_xywh(0.0, 0.0, 160.0, 70.0);
                    painter.draw_rect(ground, &Paint::fill(Color::rgb(40, 120, 220)));
                    for _ in 0..10 {
                        let mut place = |bound: u32| f64::from(random.below(bound * 2)) / 2.0;
                        let area = Rect::from_xywh(
                            place(130),
                            place(90),
                            9.0 + place(40),
                            9.0 + place(30),
                        );
                        let in_a_layer = random.below(6) == 0;
                        if in_a_layer {
                            let paint = Paint::fill(Color::BLACK).with_opacity(0.6);
                            painter.save_layer(Some(area.inflate(6.0, 6.0)), &paint);
                        }
                        for _ in 0..=random.below(2) {
                            painter.save();
                            clip_to(painter, random.below(5), area);
                            let sigma = [1.0, 4.0][random.below(2) as usize];
                            let modes = [BlendMode::SrcOver, BlendMode::Multiply];
                            let mode = modes[usize::from(random.below(6) == 0)];
                            painter
                                .record_backdrop_filter(
                                    area,
                                    &ImageFilter::blur(FilterLength::new(sigma)),
                                    mode,
                                    groups.get(random.below(3) as usize),
                                )
                                .expect("the backdrop records");
                            if random.below(4) != 0 {
                                let grown = [-4.0, -2.0, 3.0][random.below(3) as usize];
                                let alpha = [255, 140][random.below(2) as usize];
                                let color = Color::rgba(random.below(256) as u8, 90, 20, alpha);
                                let within = area.inflate(grown, grown);
                                draw(painter, random.below(KINDS), within, color, &contents);
                            }
                            painter.restore();
                        }
                        if in_a_layer {
                            painter.restore_layer();
                        }
                    }
                })
                .expect("the frame renders")
        };
        let (own, shared) = (frame(true), frame(false));
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 1, "seed {seed}: {worst:?} levels off, x, y");
        assert!(
            shared.work.render_passes <= own.work.render_passes,
            "seed {seed}"
        );
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(
        shared_passes * 10 < own_passes * 9,
        "{shared_passes} passes where {own_passes} were"
    );
}

/// The kinds of the items a page of `count` cards of one group records, each card a pane, a plate on
/// it and a mark `reach` wide.
fn page_of(count: u32, reach: f64) -> Vec<&'static str> {
    let group = BackdropGroupKey::new();
    let (mut painter, items) = super::frame_graph::lowered_onto((640, 480), |painter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 640.0, 480.0),
            &Paint::fill(Color::rgb(40, 120, 220)),
        );
        for at in 0..count {
            let (column, row) = (f64::from(at % 6), f64::from(at / 6));
            let card = Rect::from_xywh(4.0 + column * 100.0, 4.0 + row * 100.0, 90.0, 90.0);
            painter
                .record_backdrop_filter(
                    card,
                    &ImageFilter::blur(FilterLength::new(4.0)),
                    BlendMode::SrcOver,
                    Some(&group),
                )
                .expect("the backdrop records");
            let mark = Rect::from_xywh(card.left() + 8.0, card.top() + 8.0, reach, 12.0);
            painter.draw_rect(mark, &Paint::fill(Color::rgba(255, 255, 255, 120)));
        }
    });
    painter.release_frame_graph_for_test();
    let kind = |item: &DrawItem| match item {
        DrawItem::Segment(_) => "segment",
        DrawItem::Backdrop(_) => "pane",
        _ => "other",
    };
    items.iter().map(kind).collect()
}

/// What lies on the cards of a page is one segment after its panes; a mark that reaches under the next
/// card has that card drawn over it.
#[test]
fn a_page_of_cards_is_its_panes_and_one_segment() {
    let page = page_of(24, 60.0);
    assert_eq!(page.iter().filter(|kind| **kind == "pane").count(), 24);
    assert_eq!((page[0], page[25]), ("segment", "segment"));
    assert_eq!(page.len(), 26);
    let reaching = page_of(3, 110.0);
    let each = [
        "segment", "pane", "segment", "pane", "segment", "pane", "segment",
    ];
    assert_eq!(reaching, each);
}
