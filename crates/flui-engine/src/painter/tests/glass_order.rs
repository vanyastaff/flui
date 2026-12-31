//! Panes of glass that draw in the pass of the segment after them, with that segment going on past
//! panes it does not meet, look as panes drawn where they stand.

use super::{
    clip_frames::Stage,
    frame_graph::{lower_onto, lowered_onto},
    held_draws::{Contents, KINDS, SIZE, draw, farthest, reads_the_page},
    shown_contents::blurred,
    *,
};
use crate::{
    record::{
        budget::RecordingBudget,
        clip_chain::ClipOp,
        clip_table::MAX_SEGMENT_CLIPS,
        command_ir::{DrawItem, RecordError},
    },
    tests::support::Numbers,
};
use flui_foundation::geometry::{Point, RRect};
use flui_layer::BackdropGroupKey;
use flui_painting::{
    VertexMesh,
    paint::{
        BlendMode, Clip, ColorMatrix, FilterAmount, FilterLength, GlassLens, ImageFilter, Paint,
        Path, VertexBlendMode, VertexMode,
    },
    styling::Color,
};

/// Opens the clip `kind` names over `area`.
fn clip_to(painter: &mut FramePainter, kind: u32, area: Rect<f64>) {
    match kind {
        0 => {}
        1 => painter.clip_rect(area, Clip::AntiAlias),
        2 | 5 => {
            let mut path = Path::new();
            path.move_to(Point::new(area.left(), area.top()));
            path.line_to(Point::new(area.right(), area.center().y));
            path.line_to(Point::new(area.left(), area.bottom()));
            path.close();
            if kind == 2 {
                painter.clip_path(&path);
            } else {
                painter.clip_path_operation(&path, Clip::AntiAlias, ClipOp::Intersect);
            }
        }
        _ => painter.clip_rrect(RRect::from_rect_circular(area, 8.0), Clip::AntiAlias),
    }
}

/// Frames of panes of two groups and of none, under clips of every form and in layers, with draws of
/// every kind on them and between them.
///
/// Red-check: let a pane stand under an open segment that it meets (`DrawSegment::is_apart_from`).
/// ```diff
/// src/record/command_ir/parted.rs
/// -        !self.parted.boxes.iter().any(|drawn| drawn.meets(pane))
/// +        let _ = pane;
/// +        true
/// ```
/// Let panes go past one that captures (`FrameGraphBuilder::show_beneath`), and it fails too.
/// ```diff
/// src/graph/frame.rs
/// -            if reads_what_is_drawn {
/// +            if false && reads_what_is_drawn {
/// ```
#[test]
fn panes_in_the_pass_of_a_segment_look_as_in_their_own() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let groups = [BackdropGroupKey::new(), BackdropGroupKey::new()];
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=30 {
        let (mut reads, mut colours) = (false, false);
        let mut frame = |apart: bool| {
            let mut random = Numbers::new(seed);
            stage
                .frame(|painter| {
                    painter
                        .replay_resources
                        .frame_graph_mut()
                        .keeps_composites_apart = apart;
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
                            // Edges that are no whole pixels, and a pane that is turned.
                            match random.below(5) {
                                0 => painter.scale(1.03, 1.03),
                                1 => painter.rotate(0.02),
                                _ => {}
                            }
                            clip_to(painter, random.below(6), area);
                            let sigma = [1.0, 4.0][random.below(2) as usize];
                            let mut filter = ImageFilter::blur(FilterLength::new(sigma));
                            if random.below(3) == 0 {
                                colours = true;
                                let much = FilterAmount::new([0.2, 1.7][random.below(2) as usize]);
                                let coloring = ImageFilter::matrix(ColorMatrix::saturation(much));
                                filter = ImageFilter::Compose(vec![filter, coloring]);
                            }
                            let lens = (random.below(4) == 0)
                                .then(|| GlassLens::new(6.0).depth(FilterLength::new(5.0)));
                            let modes = [BlendMode::SrcOver, BlendMode::Multiply];
                            let mode = modes[usize::from(random.below(6) == 0)];
                            painter
                                .record_backdrop_filter(
                                    area,
                                    &filter,
                                    mode,
                                    groups.get(random.below(3) as usize),
                                    lens.as_ref(),
                                )
                                .expect("the backdrop records");
                            if random.below(4) != 0 {
                                let grown = [-4.0, -2.0, 3.0][random.below(3) as usize];
                                let alpha = [255, 140][random.below(2) as usize];
                                let color = Color::rgba(random.below(256) as u8, 90, 20, alpha);
                                let within = area.inflate(grown, grown);
                                let kind = random.below(KINDS);
                                reads |= reads_the_page(kind);
                                draw(painter, kind, within, color, &contents);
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
        // A layer that reads what is under it is cut by a mask where it is composited apart, which tells
        // the share of a cut pixel in steps of 1/64.
        // A pane that saturates what such a layer shows adds to what it is off by: 5 at worst in 80 frames.
        let most = match (reads, colours) {
            (true, true) => 6,
            (true, false) => 4,
            (false, _) => 1,
        };
        assert!(worst.0 <= most, "seed {seed}: {worst:?} levels off, x, y");
        assert!(
            shared.work.render_passes <= own.work.render_passes,
            "seed {seed}"
        );
        own_passes += own.work.render_passes;
        shared_passes += shared.work.render_passes;
    }
    assert!(
        shared_passes * 20 < own_passes * 19,
        "{shared_passes} passes where {own_passes} were"
    );
}

const WINDOW: (u32, u32) = (640, 480);

/// The items of a lowered frame in their order: a pane, a segment and the panes it draws beneath its
/// own draws, or another.
fn described(items: &[DrawItem]) -> Vec<String> {
    let describe = |item: &DrawItem| match item {
        DrawItem::Segment(segment) => format!("segment over {}", segment.shown_beneath),
        DrawItem::Backdrop(_) => "pane".to_owned(),
        _ => "other".to_owned(),
    };
    items.iter().map(describe).collect()
}

/// [`described`] of the frame `draw` records.
fn items_of(draw: impl FnOnce(&mut FramePainter)) -> Vec<String> {
    let (mut painter, items) = lowered_onto(WINDOW, draw);
    painter.release_frame_graph_for_test();
    described(&items)
}

fn pane(painter: &mut FramePainter, area: Rect<f64>, group: &BackdropGroupKey) {
    let blur = ImageFilter::blur(FilterLength::new(4.0));
    painter
        .record_backdrop_filter(area, &blur, BlendMode::SrcOver, Some(group), None)
        .expect("the backdrop records");
}

fn fill(painter: &mut FramePainter, area: Rect<f64>) {
    painter.draw_rect(area, &Paint::fill(Color::rgba(40, 120, 220, 120)));
}

/// Draws a shape no segment draws beneath its own draws: it is mixed with a copy of what is under it, in a pass of
/// its own.
fn mixed_apart(painter: &mut FramePainter) {
    let mut path = Path::new();
    path.move_to(Point::new(10.0, 10.0));
    path.line_to(Point::new(90.0, 20.0));
    path.line_to(Point::new(30.0, 80.0));
    path.close();
    let paint = Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Overlay);
    painter.draw_path(&path, &paint);
}

/// The card `at` of a page of rows of six.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
    Rect::from_xywh(4.0 + column * 100.0, 4.0 + row * 100.0, 90.0, 90.0)
}

/// What lies on the cards of a page is one segment after its panes; a mark that reaches under the next
/// card has that card drawn over it.
#[test]
fn a_page_of_cards_is_its_panes_and_one_segment() {
    let page = |count: u32, reach: f64| {
        let group = BackdropGroupKey::new();
        items_of(|painter| {
            fill(painter, Rect::from_xywh(0.0, 0.0, 640.0, 480.0));
            for card in (0..count).map(card) {
                pane(painter, card, &group);
                let (left, top) = (card.left() + 8.0, card.top() + 8.0);
                fill(painter, Rect::from_xywh(left, top, reach, 12.0));
            }
        })
    };
    let mut cards = vec!["segment over 0"];
    cards.extend(["pane"; 24]);
    cards.push("segment over 24");
    assert_eq!(page(24, 60.0), cards);
    let over_one = ["pane", "segment over 1"];
    let reaching = [&["segment over 0"], &over_one[..], &over_one, &over_one].concat();
    assert_eq!(page(3, 110.0), reaching);
}

/// Panes in no group read one backdrop where nothing drawn since the first touches what the later ones
/// read: a bar at the top and one at the bottom, each with a mark on it, are one pass. A pane that reads
/// what lies on another, or its glass, captures what is there then, and is what the next may read with.
///
/// Red-check: take the draws of the open segment out of `FramePainter::join_an_earlier_pane`.
/// ```diff
/// src/painter/backdrop.rs
/// -        if !self.current_segment.is_empty() && !self.current_segment.is_apart_from(read) {
/// +        if false && !self.current_segment.is_apart_from(read) {
/// ```
/// Take the panes between out of it, and a pane beside the first joins it.
/// ```diff
/// src/painter/backdrop.rs
/// -                    if pane.region_pass == op.region_pass && !pane.ends_a_rect && !meets(pane))
/// +                    if pane.region_pass == op.region_pass && !pane.ends_a_rect)
/// ```
#[test]
fn panes_in_no_group_that_read_nothing_drawn_since_share_a_pass() {
    let bar = |top: f64| Rect::from_xywh(0.0, top, 640.0, 50.0);
    let page = |tops: &[f64], mark: f64| {
        items_of(|painter| {
            fill(painter, Rect::from_xywh(0.0, 0.0, 640.0, 480.0));
            for &top in tops {
                let blur = ImageFilter::blur(FilterLength::new(4.0));
                painter
                    .record_backdrop_filter(bar(top), &blur, BlendMode::SrcOver, None, None)
                    .expect("the backdrop records");
                fill(painter, Rect::from_xywh(8.0, top + 8.0, 60.0, mark));
            }
        })
    };
    let together = ["segment over 0", "pane", "pane", "segment over 2"];
    assert_eq!(page(&[0.0, 430.0], 12.0), together);
    let apart = [
        "segment over 0",
        "pane",
        "segment over 1",
        "pane",
        "segment over 1",
    ];
    assert_eq!(
        page(&[0.0, 430.0], 415.0),
        apart,
        "a mark that reaches what the second reads"
    );
    assert_eq!(page(&[0.0, 54.0], 12.0), apart, "a pane beside the first");
    let third = [
        "segment over 0",
        "pane",
        "segment over 1",
        "pane",
        "pane",
        "segment over 2",
    ];
    assert_eq!(
        page(&[0.0, 54.0, 430.0], 12.0),
        third,
        "a third reads with the second"
    );
}

/// A pane in no group shows what lies under it when it is drawn, in a layer whose edge is past the
/// window's and in one that composites nothing after a pane of its group stood in the page.
///
/// Red-check: let `FramePainter::join_an_earlier_pane` go on under an image filter.
/// ```diff
/// src/painter/backdrop.rs
/// -            || (self.compositor.layers().iter()).any(|layer| layer.image_filter.is_some())
/// ```
/// Or take a group the application gave in any layer.
/// ```diff
/// src/painter/backdrop.rs
/// -                && !(is_in_a_layer && pane.is_group_given)
/// ```
#[test]
fn a_pane_in_no_group_shows_what_was_drawn_in_or_around_its_layer() {
    let mut stage = Stage::new(SIZE);
    let group = BackdropGroupKey::new();
    let blur = ImageFilter::blur(FilterLength::new(2.0));
    let glass = |painter: &mut FramePainter, area: Rect<f64>, group: Option<&BackdropGroupKey>| {
        painter
            .record_backdrop_filter(area, &blur, BlendMode::SrcOver, group, None)
            .expect("the backdrop records");
    };
    let red = Paint::fill(Color::RED);
    let ground = |painter: &mut FramePainter| {
        let page = Rect::from_xywh(-40.0, -40.0, 240.0, 200.0);
        painter.draw_rect(page, &Paint::fill(Color::rgb(40, 120, 220)));
    };
    let past_the_edge = |painter: &mut FramePainter| {
        blurred(painter, 6.0, |painter| {
            ground(painter);
            glass(painter, Rect::from_xywh(-14.0, 80.0, 40.0, 20.0), None);
            painter.draw_rect(Rect::from_xywh(-16.0, 20.0, 13.0, 30.0), &red);
            glass(painter, Rect::from_xywh(-16.0, 20.0, 40.0, 30.0), None);
        });
    };
    let around_the_layer = |painter: &mut FramePainter| {
        ground(painter);
        glass(painter, Rect::from_xywh(4.0, 4.0, 30.0, 20.0), Some(&group));
        painter.draw_rect(Rect::from_xywh(80.0, 60.0, 30.0, 30.0), &red);
        painter.save_layer_with_filter_stages(None, smallvec::SmallVec::new());
        glass(
            painter,
            Rect::from_xywh(4.0, 90.0, 30.0, 20.0),
            Some(&group),
        );
        glass(painter, Rect::from_xywh(80.0, 60.0, 50.0, 30.0), None);
        painter.restore_layer();
    };
    let mut looks_as_apart = |name: &str, page: &dyn Fn(&mut FramePainter)| {
        let mut frame = |apart: bool| {
            let drawn = stage.frame(|painter| {
                let graph = painter.replay_resources.frame_graph_mut();
                graph.keeps_composites_apart = apart;
                page(painter);
            });
            drawn.expect("the frame renders").pixels
        };
        let worst = farthest(&frame(true), &frame(false));
        assert!(worst.0 <= 1, "{name}: {worst:?} levels off, x, y");
    };
    looks_as_apart("past the edge", &past_the_edge);
    looks_as_apart("around the layer", &around_the_layer);
}

/// Panes that read one backdrop and lie too far apart to share a run of their filter blur in the passes
/// of one, as long as what they copy together is no more than the page.
///
/// Red-check: answer no run in `SharedRuns::put_first`.
/// ```diff
/// src/record/backdrop_share.rs
/// -                first += 1;
/// ```
/// Or let `FrameGraphBuilder::capture` share the passes of runs whatever they copy.
/// ```diff
/// src/graph/frame.rs
/// -            let joins = texels <= room
/// -                && shared_steps(&op_of(run.item).chain, &run.draw, max_extent).is_some();
/// +            let joins = shared_steps(&op_of(run.item).chain, &run.draw, max_extent).is_some();
/// ```
#[test]
fn panes_apart_blur_in_the_passes_of_one() {
    let mut stage = Stage::new((640, 1000));
    let mut passes = |height: f64, apart: f64, sigmas: &[f64]| {
        let group = BackdropGroupKey::new();
        let drawn = stage.frame(|painter| {
            fill(painter, Rect::from_xywh(0.0, 0.0, 640.0, 1000.0));
            for (at, &sigma) in (0..).zip(sigmas) {
                let bar = Rect::from_xywh(0.0, f64::from(at) * apart, 640.0, height);
                let blur = ImageFilter::blur(FilterLength::new(sigma));
                painter
                    .record_backdrop_filter(bar, &blur, BlendMode::SrcOver, Some(&group), None)
                    .expect("the backdrop records");
            }
        });
        drawn.expect("the frame renders").work.render_passes
    };
    let one = passes(50.0, 0.0, &[8.0]);
    assert_eq!(passes(50.0, 470.0, &[8.0, 8.0, 8.0]), one);
    assert_eq!(passes(50.0, 470.0, &[8.0, 1.0, 4.0]), one, "unlike blurs");
    let whole = passes(1000.0, 0.0, &[8.0, 1.0, 4.0]);
    assert!(
        whole > one,
        "{whole} passes of three panes of the whole page"
    );
}

/// A pane its clip leaves nothing of captures no backdrop, so the next of its group reads what is drawn
/// between them.
#[test]
fn a_pane_after_one_that_shows_nothing_reads_what_is_drawn_before_it() {
    let under = |clip: Rect<f64>, first: Rect<f64>| {
        let group = BackdropGroupKey::new();
        items_of(|painter| {
            painter.save();
            painter.clip_rect(clip, Clip::HardEdge);
            pane(painter, first, &group);
            painter.restore();
            fill(painter, card(1));
            pane(painter, card(2), &group);
            fill(painter, card(3));
        })
    };
    let read = ["pane", "segment over 0", "pane", "segment over 1"];
    assert_eq!(under(card(4), card(0)), read, "a clip apart from it");
    let beside = Rect::from_xywh(card(0).right(), 4.0, 90.0, 90.0);
    assert_eq!(under(beside, card(0)), read, "a clip that touches it");
    let thin = Rect::from_ltrb(10.6, 4.0, 11.4, 90.0);
    assert_eq!(under(thin, card(0)), read, "a clip that holds no centre");
}

/// The pass of a rect of a partial frame draws no pane of the rect before it.
#[test]
fn a_pane_stays_in_its_rect_of_a_partial_frame() {
    let group = BackdropGroupKey::new();
    let items = items_of(|painter| {
        for (pass, area) in [(1, card(0)), (2, card(3))] {
            painter.begin_region_pass(pass);
            let rect = flui_layer::DamageRect::try_enclosing(area, WINDOW);
            let rect = rect.expect("finite").expect("on the window");
            let clear =
                crate::device::clear::ClearColor::of(flui_layer::SceneBackground::default(), false);
            painter.begin_partial_rect(rect, clear);
            fill(painter, area);
            pane(painter, area, &group);
            painter.end_region_pass();
        }
    });
    assert_eq!(items, ["segment over 0", "pane", "segment over 0", "pane"]);
}

/// A segment whose table of clips is full leaves a pane whose clip cuts it to a pass of its own.
#[test]
fn a_pane_keeps_its_pass_where_the_table_of_clips_is_full() {
    let group = BackdropGroupKey::new();
    let under = |shapes: usize| {
        let items = items_of(|painter| {
            painter.save();
            painter.clip_rrect(RRect::from_rect_circular(card(0), 8.0), Clip::AntiAlias);
            pane(painter, card(0), &group);
            painter.restore();
            for at in 0..shapes {
                painter.save();
                let area = Rect::from_xywh(at as f64 * 3.0, 200.0, 40.0, 40.0);
                painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::AntiAlias);
                fill(painter, area);
                painter.restore();
            }
        });
        items[1].clone()
    };
    // The table holds the entry of no clip beside them.
    assert_eq!(under(MAX_SEGMENT_CLIPS - 2), "segment over 1");
    assert_eq!(under(MAX_SEGMENT_CLIPS - 1), "segment over 0");
}

/// A frame lowered again draws each pane once.
#[test]
fn a_frame_lowered_twice_draws_its_panes_once() {
    let group = BackdropGroupKey::new();
    let (mut painter, mut items) = lowered_onto(WINDOW, |painter| {
        pane(painter, card(0), &group);
        pane(painter, card(1), &group);
        fill(painter, card(1));
    });
    lower_onto(WINDOW, &mut painter, &mut items);
    painter.release_frame_graph_for_test();
    assert_eq!(described(&items), ["pane", "pane", "segment over 2"]);
    let Some(DrawItem::Segment(segment)) = items.last() else {
        panic!("the fill is recorded last");
    };
    assert_eq!((segment.runs.len(), segment.external_images.len()), (2, 2));
}

/// Panes that masks of their own cut are runs of their own beneath a segment, and a frame lowered again holds each
/// of them once.
///
/// Red-check: take one run back whatever stands beneath.
/// ```diff
/// src/record/command_ir/external.rs
/// -let runs = segment.runs.iter().take_while(of_panes).count();
/// +let runs = segment.runs.iter().take_while(of_panes).count().min(1);
/// ```
#[test]
fn a_frame_lowered_twice_draws_its_masked_panes_once() {
    let group = BackdropGroupKey::new();
    let (mut painter, mut items) = lowered_onto(WINDOW, |painter| {
        for at in 0..3 {
            painter.save();
            if at < 2 {
                clip_to(painter, 5, card(at));
            }
            pane(painter, card(at), &group);
            painter.restore();
        }
        fill(painter, card(1));
    });
    let runs = |items: &[DrawItem]| match items.last() {
        Some(DrawItem::Segment(segment)) => {
            let ranges = segment.runs.iter().map(|run| run.kind.range());
            (ranges.collect::<Vec<_>>(), segment.external_images.len())
        }
        _ => panic!("the fill is recorded last"),
    };
    let once = runs(&items);
    lower_onto(WINDOW, &mut painter, &mut items);
    painter.release_frame_graph_for_test();
    assert_eq!(
        described(&items).last().expect("a segment"),
        "segment over 3"
    );
    assert_eq!((once.0.len(), once.1), (4, 3));
    assert_eq!(once.0[..3], [0..1, 1..2, 2..3]);
    assert_eq!(runs(&items), once);
}

/// A list that is taken back takes its panes along, and the segment they stood under is told apart from
/// the next pane by what is left of it.
///
/// Red-check: leave `parted.clear()` out of the segment's `rewind`, and the last pane parts the segment.
/// ```diff
/// src/record/cache/capture.rs
/// -        parted.clear();
/// ```
#[test]
fn a_list_taken_back_leaves_the_segment_open_to_the_next_pane() {
    let group = BackdropGroupKey::new();
    let items = items_of(|painter| {
        pane(painter, card(0), &group);
        fill(painter, card(0));
        let scope = painter.begin_list();
        painter.draw_circle(card(1).center(), 9.0, &Paint::fill(Color::WHITE));
        pane(painter, card(2), &group);
        let fault = RecordError::Geometry(crate::error::GeometryError::InvalidExtent);
        painter.current_segment.budget.record_error(fault);
        assert!(scope.finish(painter, None).is_some(), "the list is refused");
        pane(painter, card(1), &group);
        fill(painter, card(1));
    });
    assert_eq!(items, ["pane", "pane", "segment over 2"]);
}

/// A pane that is turned, whose bounds are no whole pixels, covers in a pass of four samples the
/// pixels it covers in one of a single sample.
#[test]
fn a_turned_pane_is_no_softer_beside_a_mesh() {
    let mut stage = Stage::new(SIZE);
    let mut frame = |apart: bool| {
        stage
            .frame(|painter| {
                painter
                    .replay_resources
                    .frame_graph_mut()
                    .keeps_composites_apart = apart;
                // Its last pixels hold no ground, and the pane blurs some over them.
                fill(painter, Rect::from_xywh(0.0, 0.0, 40.0, 40.0));
                painter.save();
                painter.rotate(0.036);
                pane(
                    painter,
                    Rect::from_ltrb(11.0, 11.0, 41.0, 41.0),
                    &BackdropGroupKey::new(),
                );
                painter.restore();
                let corners = [(30.0, 45.0), (45.0, 30.0), (45.0, 45.0)];
                let mesh = VertexMesh::new(
                    VertexMode::TriangleFan,
                    corners.map(Point::from).to_vec(),
                    None,
                    None,
                    vec![0, 1, 2],
                );
                let paint = Paint::fill(Color::WHITE);
                painter.draw_vertices(&mesh, VertexBlendMode::Src, &paint);
            })
            .expect("the frame renders")
    };
    let (own, beneath) = (frame(true), frame(false));
    assert!(beneath.work.render_passes < own.work.render_passes);
    let worst = farthest(&own.pixels, &beneath.pixels);
    assert!(worst.0 <= 1, "{worst:?} levels off, x, y");
}

/// Cards with nothing on them are one pass too: at the end of a frame, before a shape mixed apart, and before a pane
/// of another group. One card keeps the pass it has.
#[test]
fn cards_with_nothing_on_them_share_a_pass() {
    let cards = |count: u32, after: fn(&mut FramePainter)| {
        let group = BackdropGroupKey::new();
        items_of(|painter| {
            (0..count).for_each(|at| pane(painter, card(at), &group));
            after(painter);
        })
    };
    let together = ["pane", "pane", "pane", "segment over 3"];
    assert_eq!(cards(3, |_| {}), together);
    assert_eq!(cards(1, |_| {}), ["pane"]);
    let before_a_shape = cards(3, |painter| {
        mixed_apart(painter);
    });
    // The layer of the shape is made first, and the segment that draws the panes shows it.
    assert_eq!(
        before_a_shape,
        ["pane", "pane", "pane", "other", "segment over 3"]
    );
    // A layer that fades nothing leaves its draws to the order, and they draw the panes.
    let before_draws = cards(3, |painter| {
        painter.save_layer(None, &Paint::fill(Color::BLACK));
        fill(painter, card(0));
        painter.restore_layer();
    });
    assert_eq!(before_draws, together);
    // The first thing in this one is mixed with a copy of the panes.
    let before_a_shape_in_a_layer = cards(3, |painter| {
        painter.save_layer(None, &Paint::fill(Color::BLACK));
        mixed_apart(painter);
        painter.restore_layer();
    });
    assert_eq!(before_a_shape_in_a_layer, before_a_shape);
    let before_a_pane = cards(3, |painter| {
        pane(painter, card(4), &BackdropGroupKey::new());
    });
    assert_eq!(before_a_pane, [&together[..], &["pane"]].concat());
}

/// The cards that end a run are one pass also where the last of them belongs to an earlier group than
/// the one before it, and where a layer that composites nothing goes on with them.
///
/// Red-check: let `RecordTarget::close` compare the last two panes alone.
/// ```diff
/// src/record/batches.rs
/// -            && !reads_what_is_drawn(last, &self.order[..=before.len()])
/// +            && !reads_what_is_drawn(last, &self.order[before.len()..=before.len()])
/// ```
/// Or let `RecordTarget::extend` add its items without a look at what follows the panes.
/// ```diff
/// src/record/batches.rs
/// -        if (items.peek()).is_some_and(|item| !matches!(item, DrawItem::Segment(_))) {
/// -            self.close();
/// -        }
/// ```
#[test]
fn cards_of_two_groups_and_of_a_layer_share_a_pass() {
    let groups = [BackdropGroupKey::new(), BackdropGroupKey::new()];
    let returns = items_of(|painter| {
        for (at, group) in [0, 1, 1, 1, 0].into_iter().enumerate() {
            pane(painter, card(at as u32), &groups[group]);
        }
    });
    assert_eq!(
        returns,
        ["pane", "pane", "pane", "pane", "pane", "segment over 4"]
    );

    let ends_in_a_layer = |in_the_layer: u32, first: usize| {
        items_of(|painter| {
            (0..2).for_each(|at| pane(painter, card(at), &groups[0]));
            painter.save_layer(None, &Paint::fill(Color::BLACK));
            for at in 0..in_the_layer {
                pane(painter, card(2 + at), &groups[first]);
            }
            mixed_apart(painter);
            painter.restore_layer();
        })
    };
    let one_run = ["pane", "pane", "pane", "other", "segment over 3"];
    assert_eq!(ends_in_a_layer(1, 0), one_run);
    let another_group = [
        "pane",
        "pane",
        "segment over 2",
        "pane",
        "other",
        "segment over 1",
    ];
    assert_eq!(ends_in_a_layer(1, 1), another_group);
}

/// A segment whose recording may hold no more still draws the panes beneath it, which were charged as
/// they were recorded: here the empty one that ends a layer.
#[test]
fn a_segment_with_no_budget_left_draws_its_panes() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        pane(painter, card(0), &BackdropGroupKey::new());
        painter.current_segment.budget = RecordingBudget::new(0, 0);
        painter.restore_layer();
    });
    painter.release_frame_graph_for_test();
    let [DrawItem::OpacityLayer(layer), DrawItem::Segment(_)] = &items[..] else {
        panic!("one layer is recorded");
    };
    let last = &layer.final_segment;
    assert_eq!((last.runs.len(), last.external_images.len()), (1, 1));
    assert!(last.recording_result().is_ok(), "the frame is not refused");
}

/// Two cards that end a rect of a partial frame share a pass inside that rect.
#[test]
fn cards_that_end_a_rect_share_its_pass() {
    let group = BackdropGroupKey::new();
    let items = items_of(|painter| {
        for (pass, first) in [(1, 0), (2, 3)] {
            painter.begin_region_pass(pass);
            let area = card(first).union(&card(first + 1));
            let rect = flui_layer::DamageRect::try_enclosing(area, WINDOW);
            let rect = rect.expect("finite").expect("on the window");
            let background = flui_layer::SceneBackground::default();
            let clear = crate::device::clear::ClearColor::of(background, false);
            painter.begin_partial_rect(rect, clear);
            pane(painter, card(first), &group);
            pane(painter, card(first + 1), &group);
            painter.end_region_pass();
        }
    });
    let rect = ["pane", "pane", "segment over 2"];
    assert_eq!(items, [rect, rect].concat());
}

/// Panes that keep a pass each leave the empty segment sealed behind them no pass.
#[test]
fn an_empty_segment_takes_no_pass() {
    let mut stage = Stage::new(SIZE);
    let mut passes_of = |count: u32| {
        let group = BackdropGroupKey::new();
        let frame = stage.frame(|painter| {
            for at in 0..count {
                let area = Rect::from_xywh(4.0 + f64::from(at) * 20.0, 4.0, 12.0, 12.0);
                let blur = ImageFilter::blur(FilterLength::new(1.0));
                painter
                    .record_backdrop_filter(area, &blur, BlendMode::Multiply, Some(&group), None)
                    .expect("the backdrop records");
            }
        });
        frame.expect("the frame renders").work.render_passes
    };
    let (two, three) = (passes_of(2), passes_of(3));
    assert_eq!(three, two + 1, "a pass a pane and none beside");
    assert_eq!(two, passes_of(1) + 1);
}
