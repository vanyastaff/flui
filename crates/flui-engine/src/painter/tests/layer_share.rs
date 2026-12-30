//! Layers that draw into one target look as layers that each have their own.

use super::{
    clip_frames::Stage,
    filter_sheets::turned,
    frame_graph::lowered_onto,
    held_draws::{Contents, KINDS, READING_LAYER, SIZE, draw, farthest, reads_the_page},
    shown_contents::blurred,
    *,
};
use crate::{
    record::{
        clip_table::MAX_SEGMENT_CLIPS,
        command_ir::{
            DrawItem, ExternalImage, ExternalSource, ImageFilterPass, ImageFilterSpec,
            PendingOpacityLayer, SharedTarget,
        },
        resample::ResampleFilter,
    },
    shaders::keys::BlendSources,
    tests::support::{Numbers, shaped_and_filled},
};
use flui_foundation::geometry::{Offset, Point, RRect, Size, Vec2};
use flui_layer::BackdropGroupKey;
use flui_painting::{
    FontCollection, VertexMesh,
    paint::{
        BlendMode, Clip, FilterLength, ImageFilter, Paint, Path, Shader, TileMode, VertexBlendMode,
        VertexMode,
    },
    styling::{Color, ColorRamp, LinearGradient, MeshGradient},
    typography::{TextSpan, TextStyle},
};

/// A layer over `area` that fades by `opacity`, with draws that lie on each other, so that it is not
/// taken apart into them.
fn fading(painter: &mut FramePainter, area: Rect<f64>, opacity: f64) {
    let paint = Paint::fill(Color::BLACK).with_opacity(opacity);
    painter.save_layer(Some(area), &paint);
    painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
    let inner = area.inflate(-6.0, -6.0);
    painter.draw_rrect(
        RRect::from_rect_circular(inner, 5.0),
        &Paint::fill(Color::rgb(30, 60, 220)),
    );
    painter.restore_layer();
}

/// Frames of layers and panes of glass on each other, under clips, with a draw of every kind in them and
/// between them, are drawn alike by both routes and in fewer passes.
///
/// Red-check: have `DrawSegment::append` leave the offset of the gradient stops as it was, let
/// layers that meet draw in one target (`layer_share::join`), leave what a layer draws past its
/// bounds to show in a neighbour (`layer_share::hold_target`), or leave the blur of a pane out of what is held until a
/// segment draws it (`FrameGraphBuilder::show_panes`).
/// ```diff
/// src/record/command_ir/append.rs
/// -let stops = self.current_gradient_stops.len() as u32;
/// +let stops = 0;
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -&& are_apart(parts, more_parts)
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -layer.final_segment.cut_to(pixels_of(*bounds), on.pixels);
/// +let _ = bounds;
/// ```
/// ```diff
/// src/graph/frame.rs
///  let texture = self.frame.filtered(run).texture;
///  if !held.contains(&texture) {
/// -held.push(texture);
/// +let _ = texture;
/// ```
#[test]
fn layers_in_one_target_look_as_in_their_own() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    let (mut own_passes, mut shared_passes) = (0, 0);
    for seed in 1..=60 {
        let mut reads = false;
        let mut frame = |apart: bool| {
            let mut random = Numbers::new(seed);
            let group = BackdropGroupKey::new();
            stage
                .frame(|painter| {
                    painter
                        .replay_resources
                        .frame_graph_mut()
                        .keeps_composites_apart = apart;
                    let ground = Rect::from_xywh(0.0, 0.0, 110.0, 70.0);
                    painter.draw_rect(ground, &Paint::fill(Color::rgb(40, 120, 220)));
                    for _ in 0..12 {
                        let mut place = |bound: u32| f64::from(random.below(bound * 2)) / 2.0;
                        let (left, top) = (place(140), place(100));
                        let (width, height) = (8.0 + place(28), 8.0 + place(28));
                        // Off the centres of pixels, where a sweep gradient could begin or end by how
                        // its target rounds.
                        let area = Rect::from_xywh(left + 0.1, top + 0.1, width, height);
                        painter.save();
                        match random.below(5) {
                            0 => painter.clip_rect(area.inflate(-1.5, -1.5), Clip::AntiAlias),
                            1 => painter
                                .clip_rrect(RRect::from_rect_circular(area, 6.0), Clip::AntiAlias),
                            2 => painter.rotate(0.02),
                            _ => {}
                        }
                        if random.below(6) == 0 {
                            let blur = ImageFilter::blur(FilterLength::new(3.0));
                            // Some panes lie past their clip, and capture nothing.
                            let aside = 45.0 * f64::from(random.below(3) / 2);
                            let pane =
                                Rect::from_xywh(area.left() + aside, area.top(), width, height);
                            painter
                                .record_backdrop_filter(
                                    pane,
                                    &blur,
                                    BlendMode::SrcOver,
                                    Some(&group),
                                    None,
                                )
                                .expect("the backdrop records");
                        }
                        let layered = random.below(5) != 0;
                        if layered {
                            // Of some the content is wider than the layer.
                            let cut = [0.0, 0.0, -2.5][random.below(3) as usize];
                            let opacity = [0.3, 0.7, 1.0][random.below(3) as usize];
                            let mode = match random.below(8) {
                                0 => BlendMode::Multiply,
                                1 => BlendMode::Overlay,
                                2 => BlendMode::Luminosity,
                                _ => BlendMode::SrcOver,
                            };
                            reads |= mode != BlendMode::SrcOver;
                            let paint = Paint::fill(Color::BLACK)
                                .with_opacity(opacity)
                                .with_blend_mode(mode);
                            painter.save_layer(Some(area.inflate(cut, cut)), &paint);
                        }
                        for at in 0..=1 + random.below(2) {
                            let within = area.inflate(-f64::from(at), -f64::from(at));
                            let byte = random.below(256) as u8;
                            let alpha = [255, 140][random.below(2) as usize];
                            let color = Color::rgba(byte, 90, 20, alpha);
                            let kind = random.below(KINDS);
                            reads |= reads_the_page(kind);
                            draw(painter, kind, within, color, &contents);
                        }
                        if layered {
                            painter.restore_layer();
                        }
                        painter.restore();
                    }
                })
                .expect("the frame renders")
        };
        let (own, shared) = (frame(true), frame(false));
        let worst = farthest(&own.pixels, &shared.pixels);
        // A layer that reads what is under it is cut by a mask where it is composited apart, which
        // tells its coverage in steps of 1/64, some 4 levels, and the colour under it rounds by one more.
        let most = if reads { 5 } else { 1 };
        assert!(worst.0 <= most, "seed {seed}: {worst:?} levels off, x, y");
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

const WINDOW: (u32, u32) = (640, 480);

/// The items of a lowered frame in their order: how many layers a target holds, and how many quads a
/// segment draws under its own draws.
fn items_of(draw: impl FnOnce(&mut FramePainter)) -> Vec<String> {
    let (mut painter, items) = lowered_onto(WINDOW, draw);
    painter.release_frame_graph_for_test();
    let describe = |item: &DrawItem| match item {
        DrawItem::Segment(segment) => {
            let is_a_layer =
                |image: &&ExternalImage| matches!(image.texture, ExternalSource::Content(..));
            let layers = segment.external_images.iter().filter(is_a_layer).count();
            format!("segment with {layers}")
        }
        DrawItem::OpacityLayer(layer) => {
            let count = match &layer.shared {
                Some(SharedTarget::Holds { parts, .. }) => parts.len(),
                _ => 1,
            };
            format!("target of {count}")
        }
        _ => "other".to_owned(),
    };
    items.iter().map(describe).collect()
}

/// The card `at` of a page of rows of six.
fn card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 6), f64::from(at / 6));
    Rect::from_xywh(4.0 + column * 100.0, 4.0 + row * 100.0, 90.0, 90.0)
}

fn label(painter: &mut FramePainter, area: Rect<f64>) {
    painter.draw_rect(area, &Paint::fill(Color::rgba(40, 120, 220, 120)));
}

/// A page of cards that fade is one target and one segment, with what is drawn between the cards in
/// that segment.
#[test]
fn a_page_of_fading_cards_is_one_target_and_one_segment() {
    let page = |labels: bool| {
        items_of(|painter| {
            for at in 0..24 {
                fading(painter, card(at), 0.2 + f64::from(at) / 40.0);
                if labels {
                    let area = card(at);
                    label(
                        painter,
                        Rect::from_xywh(area.left(), area.bottom() + 1.0, 60.0, 6.0),
                    );
                }
            }
        })
    };
    assert_eq!(page(false), ["target of 24", "segment with 24"]);
    assert_eq!(page(true), ["target of 24", "segment with 24"]);
}

/// A layer that lies on another keeps its own target, one that lies on what was drawn between them does
/// not, and one segment draws them and what is between, in their order.
#[test]
fn a_layer_over_another_has_its_own_target() {
    let on_a_layer = items_of(|painter| {
        fading(painter, card(0), 0.5);
        fading(painter, card(0).inflate(-20.0, -20.0), 0.5);
    });
    assert_eq!(on_a_layer, ["target of 1", "target of 1", "segment with 2"]);
    let on_a_draw = items_of(|painter| {
        fading(painter, card(0), 0.5);
        label(painter, card(1));
        fading(painter, card(1), 0.5);
    });
    assert_eq!(on_a_draw, ["target of 2", "segment with 2"]);
}

/// Records rect `pass` of a partial frame, which encloses `area`.
fn rect_of_a_partial_frame(
    painter: &mut FramePainter,
    pass: u32,
    area: Rect<f64>,
    draw: impl FnOnce(&mut FramePainter),
) {
    painter.begin_region_pass(pass);
    let rect = flui_layer::DamageRect::try_enclosing(area, WINDOW);
    let rect = rect.expect("finite").expect("on the window");
    let clear = crate::device::clear::ClearColor::of(flui_layer::SceneBackground::default(), false);
    painter.begin_partial_rect(rect, clear);
    draw(painter);
    painter.end_region_pass();
}

/// The layers of one rect of a partial frame join in it, and none goes to another rect.
#[test]
fn layers_stay_in_their_rect_of_a_partial_frame() {
    let items = items_of(|painter| {
        for (pass, from) in [(1, 0), (2, 3)] {
            let area = card(from).union(&card(from + 1));
            rect_of_a_partial_frame(painter, pass, area, |painter| {
                fading(painter, card(from), 0.5);
                fading(painter, card(from + 1), 0.5);
            });
        }
    });
    let rect = ["target of 2", "segment with 2"];
    assert_eq!(items, [rect, rect].concat());
}

/// Layers whose draws are cut by more shapes than one table holds are not joined, and both draw.
#[test]
fn layers_keep_their_targets_where_the_table_of_clips_is_full() {
    let with = |shapes: usize| {
        items_of(|painter| {
            for at in 0..2 {
                let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
                painter.save_layer(Some(card(at)), &paint);
                for shape in 0..shapes {
                    painter.save();
                    let (left, top) = ((shape % 10) as f64, (shape / 10) as f64);
                    let corner = card(at).top_left();
                    let area =
                        Rect::from_xywh(corner.x + 5.0 * left, corner.y + 5.0 * top, 40.0, 40.0);
                    painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::AntiAlias);
                    label(painter, area);
                    painter.restore();
                }
                painter.restore_layer();
            }
        })
    };
    // The table holds the entry of no clip beside them.
    let half = (MAX_SEGMENT_CLIPS - 1) / 2;
    assert_eq!(with(half)[0], "target of 2");
    assert_eq!(with(half + 1)[..2], ["target of 1", "target of 1"]);
}

/// Layers that all lie on each other are composited by one segment after the last of them.
#[test]
fn a_pile_of_layers_ends_in_one_segment() {
    let items = items_of(|painter| {
        for at in 0..4 {
            fading(painter, card(0).inflate(-8.0 * f64::from(at), 0.0), 0.5);
        }
    });
    let mut pile = vec!["target of 1"; 4];
    pile.push("segment with 4");
    assert_eq!(items, pile);
}

/// The layer a rect of a partial frame ends in is composited in that rect, not by the segment the next
/// rect begins with.
#[test]
fn a_layer_that_ends_a_rect_is_drawn_in_it() {
    let items = items_of(|painter| {
        rect_of_a_partial_frame(painter, 1, card(0), |painter| fading(painter, card(0), 0.5));
        rect_of_a_partial_frame(painter, 2, card(3), |painter| label(painter, card(3)));
    });
    assert_eq!(items, ["target of 1", "segment with 1", "segment with 0"]);
}

/// Cards that the edge of the window cuts join, and so does one whose draws go past its bounds. One that holds a pane
/// of glass keeps its target while its neighbours join past it.
#[test]
fn a_layer_that_cannot_share_leaves_its_neighbours_to() {
    let cut = Vec2::new(0.0, f64::from(WINDOW.1) - 40.0);
    let at_the_edge = items_of(|painter| {
        for at in 0..6 {
            fading(painter, card(at).translate(cut), 0.5);
        }
    });
    assert_eq!(at_the_edge, ["target of 6", "segment with 6"]);
    let of_three = |draw: fn(&mut FramePainter, Rect<f64>)| {
        items_of(|painter| {
            for at in 0..3 {
                let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
                painter.save_layer(Some(card(at)), &paint);
                label(painter, card(at));
                if at == 1 {
                    draw(painter, card(at));
                }
                label(painter, card(at).inflate(-9.0, -9.0));
                painter.restore_layer();
            }
        })
    };
    let one_is_wider = of_three(|painter, area| label(painter, area.inflate(4.0, 0.0)));
    assert_eq!(one_is_wider, ["target of 3", "segment with 3"]);
    let one_has_glass = of_three(|painter, area| {
        let blur = ImageFilter::blur(FilterLength::new(3.0));
        let pane = area.inflate(-20.0, -20.0);
        let recorded = painter.record_backdrop_filter(pane, &blur, BlendMode::SrcOver, None, None);
        recorded.expect("the backdrop records");
    });
    assert_eq!(
        one_has_glass,
        ["target of 2", "target of 1", "segment with 3"]
    );
}

/// Each target costs one pass and the attachment one more, with the ground under the layers and the
/// labels between them. Layers inside a group share a target like those outside.
#[test]
fn a_page_of_layers_and_its_ground_cost_two_passes() {
    let mut stage = Stage::new(WINDOW);
    let mut drawn = |apart: bool, draw: &dyn Fn(&mut FramePainter)| {
        let frame = stage.frame(|painter| {
            let graph = painter.replay_resources.frame_graph_mut();
            graph.keeps_composites_apart = apart;
            draw(painter);
        });
        frame.expect("the frame renders")
    };
    let page = |painter: &mut FramePainter| (0..24).for_each(|at| fading(painter, card(at), 0.5));
    let ground = Paint::fill(Color::rgb(240, 230, 220));
    assert_eq!(drawn(false, &page).work.render_passes, 2);
    let on_ground = |painter: &mut FramePainter| {
        painter.draw_rect(Rect::from_xywh(0.0, 0.0, 640.0, 480.0), &ground);
        page(painter);
        label(painter, Rect::from_xywh(0.0, 95.0, 640.0, 3.0));
    };
    assert_eq!(drawn(false, &on_ground).work.render_passes, 2);
    // A ground of its own under each, and more shapes than one segment's table of clips has room for.
    let on_grounds = |painter: &mut FramePainter| {
        for at in 0..24 {
            painter.draw_rect(card(at), &ground);
            fading(painter, card(at), 0.5);
        }
    };
    let cut = |painter: &mut FramePainter| {
        for at in 0..=MAX_SEGMENT_CLIPS as u32 {
            let area = small_card(at);
            painter.draw_rect(area, &ground);
            painter.save();
            painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::AntiAlias);
            fading(painter, area, 0.5);
            painter.restore();
        }
    };
    let mut costs = |page: &dyn Fn(&mut FramePainter), passes: u64| {
        let (own, shared) = (drawn(true, page), drawn(false, page));
        assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
        assert_eq!(shared.work.render_passes, passes);
    };
    // A picture that covers more than the rounded card it fades in under.
    let covered = |painter: &mut FramePainter| {
        for at in 0..24 {
            painter.draw_rect(card(at), &ground);
            painter.save();
            painter.clip_rrect(RRect::from_rect_circular(card(at), 9.0), Clip::AntiAlias);
            let picture = card(at).inflate(f64::from(at), f64::from(at % 5) * 7.0);
            fading(painter, picture, 0.5);
            painter.restore();
        }
    };
    costs(&on_grounds, 2);
    costs(&covered, 2);
    costs(&cut, 3);
    // A shape that mixes what is under it takes passes of its own, and the layers around it one target.
    let around_a_shape = |painter: &mut FramePainter| {
        painter.draw_rect(card(0).union(&card(2)), &ground);
        fading(painter, card(0), 0.5);
        let mixed = Rect::from_xywh(40.0, 20.0, 200.0, 50.0);
        let paint = Paint::fill(Color::rgb(200, 220, 60)).with_blend_mode(BlendMode::Overlay);
        painter.draw_rect(mixed, &paint);
        fading(painter, card(1), 0.5);
    };
    let (own, shared) = (drawn(true, &around_a_shape), drawn(false, &around_a_shape));
    assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
    assert_eq!(items_of(around_a_shape)[0], "target of 2");
    let in_a_group = |painter: &mut FramePainter| {
        let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
        painter.save_layer(Some(card(0).union(&card(5))), &paint);
        (0..6).for_each(|at| fading(painter, card(at), 0.7));
        painter.restore_layer();
    };
    let (own, shared) = (drawn(true, &in_a_group), drawn(false, &in_a_group));
    assert!(farthest(&own.pixels, &shared.pixels).0 <= 1);
    // The six cards, the group and the attachment.
    assert_eq!(shared.work.render_passes, 3);
}

/// The card `at` of a page of rows of sixteen.
fn small_card(at: u32) -> Rect<f64> {
    let (column, row) = (f64::from(at % 16), f64::from(at / 16));
    Rect::from_xywh(4.0 + column * 36.0, 4.0 + row * 36.0, 30.0, 30.0)
}

/// Records `count` small cards that fade, each cut by what `clip` adds for it.
fn clipped_cards(count: u32, clip: impl Fn(&mut FramePainter, Rect<f64>)) -> Vec<String> {
    items_of(|painter| {
        for at in 0..count {
            let area = small_card(at);
            painter.save();
            clip(painter, area);
            fading(painter, area, 0.5);
            painter.restore();
        }
    })
}

/// Layers cut by more shapes than a table of clips holds share a target, and as many segments show it as tables of
/// clips are filled. One that a mask cuts names no shape of the table and shares like the others.
#[test]
fn clipped_layers_share_past_the_table_of_clips() {
    let round = |painter: &mut FramePainter, area: Rect<f64>| {
        painter.clip_rrect(RRect::from_rect_circular(area, 9.0), Clip::AntiAlias);
    };
    // The table holds the entry of no clip beside them.
    let room = MAX_SEGMENT_CLIPS - 1;
    let few = clipped_cards(room as u32, round);
    let whole = [format!("target of {room}"), format!("segment with {room}")];
    assert_eq!(few, whole);
    let many = clipped_cards(room as u32 + 2, round);
    let target = format!("target of {}", room + 2);
    assert_eq!(many, [&target, &whole[1], "segment with 2"]);
    let masked = clipped_cards(room as u32 + 2, |painter, area| {
        painter.clip_path(&leaf(area));
    });
    assert_eq!(masked, [target, format!("segment with {}", room + 2)]);
}

/// One segment holds the textures of its layers up to the pixels of the attachment. The layer past
/// that is drawn by the segment after it.
#[test]
fn one_segment_holds_an_attachment_of_layers() {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(WINDOW.0), f64::from(WINDOW.1));
    let items = items_of(|painter| {
        label(painter, whole);
        fading(painter, whole, 0.5);
        fading(painter, card(0), 0.5);
        label(painter, card(1));
    });
    let parts = [
        "target of 1",
        "segment with 1",
        "target of 1",
        "segment with 1",
    ];
    assert_eq!(items, parts);
}

/// A target that an earlier segment shows counts among what a later one holds as well.
///
/// Red-check: leave `texels` as they are in `Order::sharer`.
/// ```diff
/// src/record/content_place.rs
/// -self.texels += target.texels;
/// +let _ = target.texels;
/// ```
#[test]
fn a_target_shown_by_two_segments_is_held_by_both() {
    let whole = Rect::from_xywh(0.0, 0.0, f64::from(WINDOW.0), f64::from(WINDOW.1));
    let items = items_of(|painter| {
        label(painter, whole);
        fading(painter, card(0), 0.5);
        let mut path = Path::new();
        path.add_oval(card(8));
        painter.draw_path(&path, &Paint::fill(Color::BLUE).with_shared_edges(true));
        fading(painter, card(1), 0.5);
        fading(painter, whole, 0.5);
    });
    let parts = [
        "target of 2",
        "segment with 1",
        "segment with 1",
        "target of 1",
        "segment with 1",
    ];
    assert_eq!(items, parts);
}

/// The targets that wait for a layer to join them hold no more pixels together than the attachment, so a
/// pile of large layers beside another keeps no canvas a layer until the last is drawn.
///
/// Red-check: leave `together` out of what `layer_share::share_in` asks.
/// ```diff
/// src/record/layer_share.rs
/// -while near.len() > 1 && (near.len() > MOST_NEAR || together > on.pixels.area()) {
/// +while near.len() > 1 && near.len() > MOST_NEAR {
/// ```
#[test]
fn targets_that_wait_for_a_layer_hold_an_attachment_together() {
    let (width, height) = (f64::from(WINDOW.0), f64::from(WINDOW.1));
    let items = items_of(|painter| {
        for top in [0.0, height / 2.0] {
            for _ in 0..8 {
                let half = Rect::from_xywh(0.0, top, width, height / 2.0);
                fading(painter, half, 0.5);
            }
        }
    });
    let count = |name: &str| items.iter().filter(|item| *item == name).count();
    // The first of the lower pile joins the last of the upper one, which then waits for no other.
    assert_eq!((count("target of 2"), count("target of 1")), (1, 14));
}

/// A layer is held against the latest targets alone.
///
/// Red-check: move `MOST_NEAR`, or take the latest target from `near` in place of the oldest.
/// ```diff
/// src/record/layer_share.rs
/// -const MOST_NEAR: usize = 8;
/// +const MOST_NEAR: usize = 9;
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -let oldest = usize::from(grown == 0);
/// +let oldest = near.len() - 1;
/// ```
#[test]
fn a_layer_joins_one_of_the_latest_targets() {
    let left = |area: Rect<f64>| Rect::from_xywh(area.left(), area.top(), 40.0, 90.0);
    let page = |piled: usize| {
        items_of(|painter| {
            fading(painter, left(card(0)), 0.5);
            for _ in 0..piled {
                fading(painter, card(0), 0.5);
            }
            fading(painter, left(card(0)).translate(Vec2::new(45.0, 0.0)), 0.5);
        })
    };
    let joins = |items: Vec<String>| items[0] == "target of 2";
    assert!(joins(page(7)));
    assert!(!joins(page(8)));
}

/// A target holds 256 layers at the most: each that comes is held against all of them.
///
/// Red-check: leave `MOST_PARTS` out of what `layer_share::join` asks.
/// ```diff
/// src/record/layer_share.rs
/// -if !(parts.len() + more_parts.len() <= MOST_PARTS
/// +if !(parts.len() + more_parts.len() <= usize::MAX
/// ```
#[test]
fn a_target_holds_so_many_layers() {
    let items = items_of(|painter| {
        for at in 0..257 {
            let (column, row) = (f64::from(at % 30), f64::from(at / 30));
            let area = Rect::from_xywh(2.0 + column * 18.0, 2.0 + row * 18.0, 16.0, 16.0);
            fading(painter, area, 0.5);
        }
    });
    assert_eq!(items, ["target of 256", "target of 1", "segment with 257"]);
}

/// Layers on both sides of a pane of glass share a target, and each is shown on its side.
#[test]
fn layers_share_a_target_past_a_pane_of_glass() {
    let items = items_of(|painter| {
        label(painter, card(0).union(&card(5)));
        fading(painter, card(0), 0.5);
        let blur = ImageFilter::blur(FilterLength::new(4.0));
        painter
            .record_backdrop_filter(card(1), &blur, BlendMode::SrcOver, None, None)
            .expect("the backdrop records");
        fading(painter, card(2), 0.5);
    });
    let sides = ["target of 2", "segment with 1", "other", "segment with 1"];
    assert_eq!(items, sides);
}

/// A layer on a pane of glass is drawn by the segment that draws the pane, past the panes of its group
/// that cover none of it.
#[test]
fn a_layer_on_glass_waits_for_the_segment_of_the_glass() {
    let badge = |at: u32| card(at).inflate(-30.0, -30.0);
    let glass = |painter: &mut FramePainter, area: Rect<f64>, group: &BackdropGroupKey| {
        let blur = ImageFilter::blur(FilterLength::new(4.0));
        painter
            .record_backdrop_filter(area, &blur, BlendMode::SrcOver, Some(group), None)
            .expect("the backdrop records");
    };
    let page = |second: Rect<f64>| {
        items_of(|painter| {
            let group = BackdropGroupKey::new();
            label(painter, card(0).union(&card(5)));
            glass(painter, card(0), &group);
            fading(painter, badge(0), 0.5);
            glass(painter, second, &group);
            label(painter, badge(1));
        })
    };
    let beside = [
        "segment with 0",
        "other",
        "target of 1",
        "other",
        "segment with 1",
    ];
    assert_eq!(page(card(1)), beside);
    let over = [
        "segment with 0",
        "other",
        "target of 1",
        "segment with 1",
        "other",
        "segment with 0",
    ];
    assert_eq!(page(card(0).union(&card(1))), over);
}

/// A segment whose edges four samples smooth keeps its pass to itself: the page beside it stays at one
/// sample, with its occluders told by depth.
#[test]
fn a_mesh_after_a_layer_has_a_pass_of_its_own() {
    let mesh = |painter: &mut FramePainter| {
        let mut path = Path::new();
        path.move_to(Point::new(20.0, 300.0));
        path.line_to(Point::new(90.0, 320.0));
        path.line_to(Point::new(30.0, 390.0));
        path.close();
        painter.draw_path(&path, &Paint::fill(Color::BLUE).with_shared_edges(true));
    };
    let page = |painter: &mut FramePainter| {
        painter.draw_rect(
            Rect::from_xywh(0.0, 0.0, 640.0, 480.0),
            &Paint::fill(Color::WHITE),
        );
    };
    let beside_a_page = items_of(|painter| {
        page(painter);
        fading(painter, card(0), 0.5);
        mesh(painter);
    });
    assert_eq!(
        beside_a_page,
        ["target of 1", "segment with 1", "segment with 0"]
    );
    let beside_a_layer = items_of(|painter| {
        fading(painter, card(0), 0.5);
        mesh(painter);
    });
    assert_eq!(beside_a_layer, ["target of 1", "segment with 1"]);
}

/// The draws of a group that fades without a target join the ones before it.
#[test]
fn draws_with_no_layer_between_them_are_one_segment() {
    let items = items_of(|painter| {
        label(painter, card(0));
        painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
        label(painter, card(1));
        painter.restore_layer();
        label(painter, card(2));
    });
    assert_eq!(items, ["segment with 0"]);
}

/// A group that fades without a target inside a card leaves the card's draws in one segment, so the
/// card shares its target like others.
#[test]
fn cards_with_a_group_in_them_share_a_target() {
    let items = items_of(|painter| {
        for at in 0..6 {
            let paint = Paint::fill(Color::BLACK).with_opacity(0.5);
            painter.save_layer(Some(card(at)), &paint);
            painter.draw_rect(card(at), &Paint::fill(Color::WHITE));
            painter.save_layer(None, &paint);
            label(painter, card(at).inflate(-8.0, -8.0));
            painter.restore_layer();
            painter.restore_layer();
        }
    });
    assert_eq!(items, ["target of 6", "segment with 6"]);
}

/// A pane its clip leaves nothing of captures no backdrop, so the next of its group does, and reads a
/// layer drawn between them.
#[test]
fn a_layer_is_under_the_pane_after_it_that_captures() {
    let items = items_of(|painter| {
        let group = BackdropGroupKey::new();
        let glass = |painter: &mut FramePainter, area: Rect<f64>| {
            let blur = ImageFilter::blur(FilterLength::new(4.0));
            painter
                .record_backdrop_filter(area, &blur, BlendMode::SrcOver, Some(&group), None)
                .expect("the backdrop records");
        };
        label(painter, card(0).union(&card(5)));
        painter.save();
        painter.clip_rect(card(4), Clip::HardEdge);
        glass(painter, card(0));
        painter.restore();
        fading(painter, card(1), 0.5);
        glass(painter, card(2));
        label(painter, card(3));
    });
    let read = [
        "segment with 0",
        "other",
        "target of 1",
        "segment with 1",
        "other",
        "segment with 0",
    ];
    assert_eq!(items, read);
}

/// A layer under any mode is drawn in the passes around it, whole, faded and cut to a
/// rounded box, on a device with one blend source and with two, and looks as one composited by a pass of
/// its own.
///
/// Red-check: draw the quad by the pipeline of `SrcOver`, leave its mode out of its read, or place a
/// smoothly cut one without asking `BlendSources::needs_portable`.
/// ```diff
/// src/record/command_ir/external.rs
/// -blend: quad.blend,
/// +blend: BlendMode::SrcOver,
/// ```
/// ```diff
/// src/record/command_ir/external.rs
/// -TexelRead::WHOLE.blended(quad.blend)
/// +TexelRead::WHOLE
/// ```
/// ```diff
/// src/record/command_ir/external.rs
/// -|| (is_cut_smoothly && !never_clamps && on.sources.needs_portable(blend));
/// +;
/// ```
#[test]
fn a_blended_layer_is_drawn_in_the_pass_around_it() {
    for (two, sources) in [(false, BlendSources::One), (true, BlendSources::Two)] {
        let Some(mut stage) = Stage::with_two_blend_sources(two, SIZE) else {
            continue;
        };
        let area = Rect::from_xywh(12.0, 10.0, 52.0, 44.0);
        for &mode in flui_painting::testing::EVERY_BLEND_MODE {
            for (opacity, is_round) in [(1.0, false), (0.6, false), (0.6, true)] {
                let mut frame = |apart: bool| {
                    let drawn = stage.frame(|painter| {
                        painter
                            .replay_resources
                            .frame_graph_mut()
                            .keeps_composites_apart = apart;
                        // Pixels of every kind under it: opaque, translucent and clear.
                        let ground = Rect::from_xywh(0.0, 0.0, 40.0, 40.0);
                        painter.draw_rect(ground, &Paint::fill(Color::rgb(90, 160, 220)));
                        let half = Rect::from_xywh(30.0, 20.0, 60.0, 14.0);
                        painter.draw_rect(half, &Paint::fill(Color::rgba(220, 180, 20, 120)));
                        painter.save();
                        if is_round {
                            let round = RRect::from_rect_circular(area.inflate(-2.5, -2.5), 11.0);
                            painter.clip_rrect(round, Clip::AntiAlias);
                        }
                        let paint = Paint::fill(Color::BLACK)
                            .with_opacity(opacity)
                            .with_blend_mode(mode);
                        painter.save_layer(Some(area), &paint);
                        let content = area.inflate(-6.0, -6.0);
                        painter.draw_rect(content, &Paint::fill(Color::rgb(200, 90, 40)));
                        let inner = RRect::from_rect_circular(content.inflate(-4.0, -4.0), 5.0);
                        painter.draw_rrect(inner, &Paint::fill(Color::rgba(30, 60, 220, 130)));
                        painter.restore_layer();
                        painter.restore();
                        label(painter, Rect::from_xywh(4.0, 40.0, 40.0, 6.0));
                    });
                    drawn.expect("the frame renders")
                };
                let (own, shared) = (frame(true), frame(false));
                let about = format!("{mode:?} at {opacity}, round {is_round}, {sources:?}");
                let worst = farthest(&own.pixels, &shared.pixels);
                // A pass of its own reads a mask then, which tells the share of a cut pixel in steps of 1/64.
                let is_masked_apart =
                    is_round && (!sources.draws_in_place(mode) || sources.needs_portable(mode));
                let tolerance = if is_masked_apart { 4 } else { 1 };
                assert!(worst.0 <= tolerance, "{about}: {worst:?} levels off, x, y");
                assert!(
                    shared.work.render_passes < own.work.render_passes,
                    "{about}"
                );
            }
        }
    }
}

/// A page of layers of other modes is one target and one pass over the page.
#[test]
fn a_page_of_blended_layers_takes_two_passes() {
    let Some(mut stage) = Stage::with_two_blend_sources(true, SIZE) else {
        return;
    };
    let modes = [
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::SrcOver,
        BlendMode::Plus,
        BlendMode::Xor,
        BlendMode::DstOut,
    ];
    let page = stage.frame(|painter| {
        let ground = Rect::from_xywh(0.0, 0.0, 80.0, 60.0);
        painter.draw_rect(ground, &Paint::fill(Color::rgb(90, 160, 220)));
        for (at, mode) in modes.into_iter().enumerate() {
            let (column, row) = ((at % 3) as f64, (at / 3) as f64);
            let area = Rect::from_xywh(2.0 + column * 26.0, 2.0 + row * 26.0, 22.0, 22.0);
            let paint = Paint::fill(Color::BLACK).with_blend_mode(mode);
            painter.save_layer(Some(area), &paint.with_opacity(0.8));
            painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
            label(painter, area.inflate(-4.0, -4.0));
            painter.restore_layer();
        }
    });
    let work = page.expect("the frame renders").work;
    assert_eq!((work.render_passes, work.texture_copies), (2, 0));
}

/// A gradient takes its noise from the pixel of the page: in a layer, whose texture begins at another
/// pixel than the window, it has the bytes it has without one.
///
/// Red-check: hand `interpolateGradientInSpace`, `gradientColorAt` or `ditherGradientColor` the place in the attachment
/// (`@builtin(position)`).
/// ```diff
/// src/shaders/gradients/linear.wgsl
///          gradientEncoding(flags),
/// -        in.world_pos,
/// +        in.clip_position.xy,
/// ```
/// ```diff
/// src/shaders/gradients/radial.wgsl
///          gradientEncoding(flags),
/// -        in.world_pos,
/// +        in.clip_position.xy,
/// ```
/// ```diff
/// src/shaders/path_fill_gradient.wgsl
/// -    return gradientColorAt(gradient, input.place, input.world_pos);
/// +    return gradientColorAt(gradient, input.place, input.clip_position.xy);
/// ```
/// ```diff
/// src/shaders/gradient_patches.wgsl
/// -    let straight = ditherGradientColor(vec4<f32>(bounded, in.light.a), in.world_pos);
/// +    let straight = ditherGradientColor(vec4<f32>(bounded, in.light.a), in.clip_position.xy);
/// ```
#[test]
fn a_gradient_in_a_layer_keeps_its_noise() {
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(13.0, 9.0, 90.0, 50.0);
    let ramp = ColorRamp::from([Color::rgb(20, 60, 90), Color::rgb(60, 80, 100)]);
    let middle = Offset::new(area.left() + 41.3, area.top() + 23.3);
    let [linear, radial, sweep] = [
        Shader::simple_linear(
            Offset::new(area.left(), 0.0),
            Offset::new(area.right(), 9.0),
            ramp.clone(),
        ),
        Shader::radial_gradient(middle, 60.0, ramp.clone(), TileMode::Clamp, None, None),
        Shader::sweep_gradient(middle, ramp, TileMode::Clamp, 0.0, std::f64::consts::TAU),
    ]
    .map(|shader| Paint::fill(Color::BLACK).with_shader(shader));
    let corners = [
        Point::new(area.left(), area.top()),
        Point::new(area.right(), area.top() + 20.0),
        Point::new(area.left() + 10.0, area.bottom()),
    ];
    let wedge = Path::polygon(&corners);
    let vertices = VertexMesh::new(
        VertexMode::Triangles,
        corners.to_vec(),
        None,
        None,
        vec![0, 1, 2],
    );
    let colors = [20, 60, 30, 50].map(|level| Color::rgb(level, 80, 90));
    let mesh = MeshGradient::try_even(2, colors.to_vec()).expect("two rows of two colours");
    let style = TextStyle::new()
        .with_font_size(64.0)
        .with_gradient(LinearGradient::horizontal(colors));
    let (text, fill) = shaped_and_filled(&FontCollection::new(), TextSpan::styled("HE", style));
    type Draw<'a> = &'a dyn Fn(&mut FramePainter);
    let draws: [(&str, Draw<'_>); 7] = [
        ("linear", &|painter| painter.draw_rect(area, &linear)),
        ("radial", &|painter| painter.draw_rect(area, &radial)),
        ("sweep", &|painter| painter.draw_rect(area, &sweep)),
        ("path", &|painter| painter.draw_path(&wedge, &linear)),
        ("text", &|painter| {
            painter.draw_paragraph(&text, area.min, fill.clone());
        }),
        ("vertices", &|painter| {
            painter.draw_vertices(&vertices, VertexBlendMode::Src, &linear);
        }),
        ("mesh", &|painter| {
            painter.draw_mesh_gradient(&mesh, area, &Paint::fill(Color::WHITE));
        }),
    ];
    let mut moved = Vec::new();
    for (kind, draw) in draws {
        let mut frame = |layered: bool| {
            stage
                .frame(|painter| {
                    if layered {
                        let same = ImageFilterPass::Resample {
                            map: glam::DAffine2::IDENTITY,
                            filter: ResampleFilter::Nearest,
                        };
                        let chain = ImageFilterSpec::Chain(smallvec::smallvec![same]);
                        painter.save_layer_with_image_filter(chain);
                    }
                    draw(painter);
                    if layered {
                        painter.restore_layer();
                    }
                })
                .expect("the gradient renders")
        };
        let (layered, direct) = (frame(true), frame(false));
        assert!(
            layered.work.render_passes > direct.work.render_passes,
            "{kind}: the layer has a target of its own"
        );
        let pairs = layered.pixels.as_chunks::<4>().0.iter();
        let pairs = pairs.zip(direct.pixels.as_chunks::<4>().0);
        let count = pairs.filter(|(a, b)| a != b).count();
        let worst = farthest(&layered.pixels, &direct.pixels);
        // The colour of a mesh is interpolated, and a tie may fall the other way in another target.
        let ties = if kind == "mesh" { 4 } else { 0 };
        if worst.0 > 1 || count > ties {
            moved.push((kind, count, worst));
        }
    }
    assert!(moved.is_empty(), "pixels, (levels off, x, y): {moved:?}");
}

/// The noise of a gradient leaves room for a card that rounds its own way: one of two equal colours is
/// written as that colour.
///
/// Only a real card tells, since lavapipe rounds exactly: with a noise of half a step in
/// `ditherGradientColor` an RTX 3070 Ti and a UHD 770 write some pixels a level lower.
#[test]
fn an_even_gradient_keeps_its_colour() {
    let mut stage = Stage::new(SIZE);
    let area = Rect::from_xywh(0.0, 0.0, f64::from(SIZE.0), f64::from(SIZE.1));
    let mut moved = Vec::new();
    for level in (0..=u8::MAX).step_by(17) {
        let color = Color::rgb(level, level, level);
        let even = Shader::simple_linear(
            Offset::new(area.left(), 0.0),
            Offset::new(area.right(), 0.0),
            ColorRamp::from([color, color]),
        );
        let paint = Paint::fill(Color::BLACK).with_shader(even);
        let frame = stage
            .frame(|painter| painter.draw_rect(area, &paint))
            .expect("the gradient renders");
        let pixels = frame.pixels.as_chunks::<4>().0;
        let others = pixels.iter().filter(|pixel| pixel[..3] != [level; 3]);
        let count = others.count();
        if count > 0 {
            moved.push((level, count));
        }
    }
    assert!(moved.is_empty(), "level, pixels of another: {moved:?}");
}

/// Cards that a gradient fades out towards an edge, as a list does its ends, share a target and the page's
/// pass on every device: the mask ends between pixels, so nothing of it is mixed apart.
///
/// Red-check: take a gradient without an edge for one that has some.
///
/// ```diff
/// src/replay/flush/coverage.rs
/// -.any(|(_, span)| span.covers_in_part(run) && needs_portable(device, span.blend)),
/// +.any(|(_, span)| needs_portable(device, span.blend)),
/// ```
#[test]
fn a_page_of_masked_cards_takes_two_passes() {
    let fade = |area: Rect<f64>| {
        Shader::simple_linear(
            Offset::new(area.left(), area.top()),
            Offset::new(area.right(), area.top()),
            ColorRamp::from([Color::BLACK, Color::TRANSPARENT]),
        )
    };
    let stages = [true, false].map(|two| Stage::with_two_blend_sources(two, WINDOW));
    for mut stage in stages.into_iter().flatten() {
        for inset in [0.0, 0.3] {
            let mut page = |apart: bool| {
                let frame = stage.frame(|painter| {
                    let graph = painter.replay_resources.frame_graph_mut();
                    graph.keeps_composites_apart = apart;
                    for at in 0..24 {
                        let area = card(at).inflate(-inset, -inset);
                        let mask = fade(area);
                        assert!(painter.begin_shader_mask(area, &mask).expect("a mask"));
                        painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
                        painter.draw_rect(area.inflate(-9.0, -9.0), &Paint::fill(Color::WHITE));
                        (painter.end_shader_mask(area, &mask, BlendMode::DstIn)).expect("masked");
                    }
                });
                frame.expect("the frame renders")
            };
            let (own, shared) = (page(true), page(false));
            assert!(farthest(&own.pixels, &shared.pixels).0 <= 1, "{inset}");
            let passes = (own.work.render_passes, shared.work.render_passes);
            assert_eq!(passes, (48, 2), "inset by {inset}");
        }
    }
}

/// A card that holds a layer inside a layer, `depth` of them, each under a mode the blender mixes.
fn nested(painter: &mut FramePainter, area: Rect<f64>, depth: u32) {
    fading_with(painter, area, |painter| {
        if depth > 1 {
            nested(painter, area.inflate(-7.0, -7.0), depth - 1);
        }
    });
}

/// [`fading`] with what `inner` draws on top of its own draws.
fn fading_with(painter: &mut FramePainter, area: Rect<f64>, inner: impl FnOnce(&mut FramePainter)) {
    painter.save_layer(Some(area), &Paint::fill(Color::BLACK).with_opacity(0.7));
    painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
    let within = area.inflate(-6.0, -6.0);
    painter.draw_rect(within, &Paint::fill(Color::rgb(30, 60, 220)));
    inner(painter);
    painter.restore_layer();
}

/// A page of cards that hold layers in layers takes a pass for each depth and one for the page, however
/// many cards it has.
///
/// Red-check: leave the layers inside those that share a target in targets of their own.
/// ```diff
/// src/record/layer_share.rs
/// -if !holds_others || layer.items.len() < 2 {
/// +if true || !holds_others || layer.items.len() < 2 {
/// ```
#[test]
fn a_page_of_layers_in_layers_takes_a_pass_for_each_depth() {
    let mut stage = Stage::new(WINDOW);
    for depth in 1..=4 {
        let mut page = |apart: bool| {
            let frame = stage.frame(|painter| {
                let graph = painter.replay_resources.frame_graph_mut();
                graph.keeps_composites_apart = apart;
                for at in 0..24 {
                    nested(painter, card(at), depth);
                }
            });
            frame.expect("the frame renders")
        };
        let (own, shared) = (page(true), page(false));
        assert!(farthest(&own.pixels, &shared.pixels).0 <= 1, "{depth}");
        assert_eq!(shared.work.render_passes, u64::from(depth) + 1);
    }
}

/// Layers in layers at random, under clips, modes and fades, whose draws go past them or not,
/// look alike whether they share targets or not.
///
/// Red-check: forget the numbers a target is shown by when it draws in an earlier one, or leave what a layer
/// draws past its bounds to show in a neighbour.
/// ```diff
/// src/record/layer_share.rs
/// -holder.shown_as.append(&mut drawn.shown_as);
/// +let _ = (&holder, &drawn);
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -layer.final_segment.cut_to(pixels_of(*bounds), on.pixels);
/// +let _ = bounds;
/// ```
#[test]
fn layers_in_layers_look_as_in_targets_of_their_own() {
    fn layer(
        painter: &mut FramePainter,
        random: &mut Numbers,
        area: Rect<f64>,
        depth: u32,
        contents: &Contents,
    ) {
        let mode = match random.below(8) {
            0 => BlendMode::Multiply,
            1 => BlendMode::Overlay,
            2 | 3 => BlendMode::DstIn,
            _ => BlendMode::SrcOver,
        };
        let opacity = [0.4, 0.8, 1.0][random.below(3) as usize];
        let cut = [0.0, 0.0, -2.5][random.below(3) as usize];
        let paint = Paint::fill(Color::BLACK)
            .with_opacity(opacity)
            .with_blend_mode(mode);
        painter.save();
        if random.below(3) == 0 {
            painter.clip_rrect(RRect::from_rect_circular(area, 5.0), Clip::AntiAlias);
        }
        painter.save_layer(Some(area.inflate(cut, cut)), &paint);
        for _ in 0..=random.below(2) {
            let color = Color::rgba(random.below(256) as u8, 90, random.below(256) as u8, 200);
            let mut side = |most: f64| f64::from(random.below(8)) / 7.0 * most / 3.0;
            let within = Rect::from_ltrb(
                area.left() + side(area.width()),
                area.top() + side(area.height()),
                area.right() - side(area.width()),
                area.bottom() - side(area.height()),
            );
            draw(painter, random.below(KINDS), within, color, contents);
            match random.below(7) {
                0 => blurred(painter, 1.0 + f64::from(random.below(4)), |painter| {
                    painter.draw_rect(within, &Paint::fill(color));
                }),
                1 => painter.draw_shadow(&leaf(within), color, 3.0),
                2 => turned(painter, within, [0.4, -0.3], |painter| {
                    let own = Rect::from_xywh(0.0, 0.0, within.width(), within.height());
                    painter.draw_rect(own, &Paint::fill(color));
                }),
                _ => {}
            }
            if depth > 0 && random.below(3) != 0 {
                // One half or the other, so that two in one card may lie apart, or all of it.
                let half = area.width() / 2.0;
                let inner = match random.below(3) {
                    side @ 0..2 if area.width() > 26.0 => {
                        let left = area.left() + f64::from(side) * half;
                        Rect::from_xywh(left, area.top(), half, area.height()).inflate(-1.0, -2.5)
                    }
                    _ => area.inflate(-2.5, -2.5),
                };
                layer(painter, random, inner, depth - 1, contents);
            }
        }
        painter.restore_layer();
        painter.restore();
    }

    // With one blend source a rounded clip is told in steps of 1/64 where a layer is composited apart, and
    // two clips lie on each other here. The reading layers take such a mask on both, and the colour under
    // one rounds by a level more.
    let stages = [(true, 5), (false, 8)];
    let stages = stages.map(|(two, most)| Some((Stage::with_two_blend_sources(two, SIZE)?, most)));
    for (mut stage, most) in stages.into_iter().flatten() {
        let contents = Contents::new(&mut stage);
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
                    for at in 0..12 {
                        let (column, row) = (f64::from(at % 4), f64::from(at / 4));
                        let (left, top) = (column * 36.0 + 0.1, row * 34.0 + 0.1);
                        let side = 24.0 + f64::from(random.below(16));
                        let area = Rect::from_xywh(left, top, side, side - 4.0);
                        layer(painter, &mut random, area, 2, &contents);
                    }
                });
                frame.expect("the frame renders")
            };
            let (own, shared) = (frame(true), frame(false));
            let worst = farthest(&own.pixels, &shared.pixels);
            assert!(worst.0 <= most, "seed {seed}: {worst:?} levels off, x, y");
            own_passes += own.work.render_passes;
            shared_passes += shared.work.render_passes;
        }
        assert!(
            shared_passes < own_passes,
            "{shared_passes} passes where {own_passes} were"
        );
    }
}

/// Small layers piled in each card share targets as long as all of those hold no more pixels than the target
/// around them, since one segment shows them all.
///
/// Red-check: let the targets inside grow like those of a page, which a segment holds a few of at a time.
/// ```diff
/// src/record/layer_share.rs
/// -share_in(items, all, on, Some(spare));
/// +let _ = spare;
/// +share_in(items, all, on, None);
/// ```
#[test]
fn piles_in_cards_hold_no_more_than_the_target_around_them() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        for at in 0..24 {
            fading_with(painter, card(at), |painter| {
                for step in 0..5 {
                    let from = card(at).top_left();
                    let aside = 8.0 + 8.0 * f64::from(step);
                    let area = Rect::from_xywh(from.x + aside, from.y + aside, 40.0, 40.0);
                    fading(painter, area, 0.5);
                }
            });
        }
    });
    painter.release_frame_graph_for_test();
    let Some(DrawItem::OpacityLayer(page)) = items.first() else {
        panic!("the cards are layers");
    };
    let area = |layer: &PendingOpacityLayer| layer.target().width() * layer.target().height();
    let held = page.items.iter().map(|item| match item {
        DrawItem::OpacityLayer(inner) => area(inner),
        _ => panic!("the cards hold layers alone"),
    });
    assert!(page.items.len() < 120, "some of them share");
    assert!(held.sum::<f64>() <= area(page));
}

/// A clip opened inside a card lets the layer in it be wider than the card. Such cards share a target, which holds of
/// the inner layers what each card did.
///
/// Red-check: let an inner layer hold what its card does not show.
/// ```diff
/// src/record/layer_share.rs
/// -let bounds = (seen.and_then(|seen| own.intersect(&seen))).unwrap_or(own);
/// +let bounds = own;
/// +let _ = seen;
/// ```
#[test]
fn a_card_shows_no_more_of_a_wider_layer_than_it_holds() {
    for wider in [-6.0, 5.0, 40.0] {
        let page = |painter: &mut FramePainter, at: u32| {
            fading_with(painter, card(at), |painter| {
                let around = card(at).inflate(wider, wider);
                painter.save();
                painter.clip_rrect(RRect::from_rect_circular(around, 9.0), Clip::AntiAlias);
                painter.save_layer(None, &Paint::fill(Color::BLACK).with_opacity(0.5));
                label(painter, around);
                label(painter, around.inflate(-9.0, -9.0));
                painter.restore_layer();
                painter.restore();
            });
        };
        let items = items_of(|painter| (0..2).for_each(|at| page(painter, at)));
        assert_eq!(items, ["target of 2", "segment with 2"], "{wider}");
        let (mut painter, items) = lowered_onto(WINDOW, |painter| {
            (0..2).for_each(|at| page(painter, at));
        });
        painter.release_frame_graph_for_test();
        let Some(DrawItem::OpacityLayer(cards)) = items.first() else {
            panic!("the cards are layers");
        };
        for item in &cards.items {
            if let DrawItem::OpacityLayer(inner) = item {
                let (inner, around) = (inner.target(), cards.target());
                let fits = inner.width() <= around.width() && inner.height() <= around.height();
                assert!(fits, "{wider}: {inner:?} in {around:?}");
            }
        }
        let mut stage = Stage::new(WINDOW);
        let mut drawn = |apart: bool| {
            let frame = stage.frame(|painter| {
                let graph = painter.replay_resources.frame_graph_mut();
                graph.keeps_composites_apart = apart;
                (0..24).for_each(|at| page(painter, at));
            });
            frame.expect("the frame renders")
        };
        let (own, shared) = (drawn(true), drawn(false));
        let worst = farthest(&own.pixels, &shared.pixels);
        assert!(worst.0 <= 1, "{wider}: {worst:?} apart");
        assert!(
            shared.work.render_passes * 3 < own.work.render_passes,
            "{wider}: {:?} passes where {:?} were",
            shared.work.render_passes,
            own.work.render_passes
        );
    }
}

/// A draw of any kind that goes past the bounds of its layer shows nothing in the neighbour whose target it shares.
///
/// Red-check: leave a kind of draw as wide as it is.
/// ```diff
/// src/record/command_ir/shared_scissors.rs
/// -DrawRun::Rect(range) => cut_spans(&mut self.rect_scissors, range, within),
/// +DrawRun::Rect(_) => {}
/// ```
/// ```diff
/// src/record/command_ir/shared_scissors.rs
/// -cut(&mut draw.scissor, within);
/// +let _ = (draw, within);
/// ```
#[test]
fn what_goes_past_a_layer_shows_in_no_neighbour() {
    let mut stage = Stage::new(SIZE);
    let contents = Contents::new(&mut stage);
    for kind in 0..KINDS {
        let mut frame = |apart: bool| {
            let page = stage.frame(|painter| {
                let graph = painter.replay_resources.frame_graph_mut();
                graph.keeps_composites_apart = apart;
                painter.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 160.0, 120.0),
                    &Paint::fill(Color::rgb(40, 120, 220)),
                );
                for at in 0..4 {
                    let (x, y) = (f64::from(at % 2) * 62.0, f64::from(at / 2) * 52.0);
                    let area = Rect::from_xywh(x + 20.0, y + 12.0, 50.0, 40.0);
                    painter.save_layer(Some(area), &Paint::fill(Color::BLACK).with_opacity(0.6));
                    painter.draw_rect(area, &Paint::fill(Color::rgb(200, 90, 40)));
                    let color = Color::rgba(30, 220, 90, 200);
                    // To one side of it and to the other.
                    let wide = area
                        .inflate(18.0, 14.0)
                        .translate(Vec2::new(at.into(), 2.0));
                    draw(painter, kind, wide, color, &contents);
                    painter.restore_layer();
                }
            });
            page.expect("the frame renders")
        };
        let (own, shared) = (frame(true), frame(false));
        let worst = farthest(&own.pixels, &shared.pixels);
        let most = if kind == READING_LAYER { 4 } else { 1 };
        assert!(worst.0 <= most, "kind {kind}: {worst:?} apart");
        assert!(
            shared.work.render_passes < own.work.render_passes,
            "kind {kind}: {:?} passes where {:?} were",
            shared.work.render_passes,
            own.work.render_passes
        );
    }
}

/// Two layers in each card draw past the card: nothing of them shows in the layers of the next card, whose targets
/// they share in the end.
///
/// Red-check: cut what a layer draws past its bounds the first time its list is shared alone, when its own card held
/// none of that.
/// ```diff
/// src/record/layer_share.rs
/// -let (own, seen) = (layer.bounds, on.pixels.rect());
/// +let is_first = layer.shared.is_none();
/// +let (own, seen) = (layer.bounds, on.pixels.rect());
/// @@
/// -layer.final_segment.cut_to(pixels_of(*bounds), on.pixels);
/// +if is_first {
/// +layer.final_segment.cut_to(pixels_of(*bounds), on.pixels);
/// +}
/// ```
#[test]
fn what_goes_past_a_card_shows_in_no_layer_of_the_next() {
    let mut stage = Stage::new(WINDOW);
    let mut frame = |apart: bool| {
        let page = stage.frame(|painter| {
            let graph = painter.replay_resources.frame_graph_mut();
            graph.keeps_composites_apart = apart;
            for at in 0..12 {
                let around = card(at);
                fading_with(painter, around, |painter| {
                    // Each lies at one side of the card and goes past it there alone.
                    for side in [-1.0, 1.0] {
                        let center = Point::new(around.center().x + side * 26.5, around.center().y);
                        let area = Rect::from_center_size(center, Size::new(37.0, 60.0));
                        painter
                            .save_layer(Some(area), &Paint::fill(Color::BLACK).with_opacity(0.5));
                        let color = Color::rgb(20 * at as u8, 200, 90);
                        let past = area.union(&area.translate(Vec2::new(side * 48.0, 0.0)));
                        painter.draw_rect(past, &Paint::fill(color));
                        painter.draw_circle(center, 14.0, &Paint::fill(Color::WHITE));
                        painter.restore_layer();
                    }
                });
            }
        });
        page.expect("the frame renders")
    };
    let (own, shared) = (frame(true), frame(false));
    let worst = farthest(&own.pixels, &shared.pixels);
    assert!(worst.0 <= 1, "{worst:?} apart");
    assert!(shared.work.render_passes * 6 < own.work.render_passes);
}

/// A path with no analytic shadow, in `area`.
fn leaf(area: Rect<f64>) -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(area.left(), area.top()));
    path.line_to(Point::new(area.right(), area.top() + 6.0));
    path.line_to(Point::new(area.center().x, area.bottom()));
    path.close();
    path
}

/// The passes of a page of 24 cards that fade, with what `inner` draws in each, apart and together.
fn passes_of_cards_with(inner: impl Fn(&mut FramePainter, Rect<f64>)) -> (u64, u64) {
    let mut stage = Stage::new(WINDOW);
    let mut page = |apart: bool| {
        let frame = stage.frame(|painter| {
            let graph = painter.replay_resources.frame_graph_mut();
            graph.keeps_composites_apart = apart;
            for at in 0..24 {
                let area = card(at).inflate(-18.0, -18.0);
                fading_with(painter, card(at), |painter| inner(painter, area));
            }
        });
        frame.expect("the frame renders")
    };
    let (own, shared) = (page(true), page(false));
    let worst = farthest(&own.pixels, &shared.pixels);
    assert!(worst.0 <= 2, "{worst:?} levels off, x, y");
    (own.work.render_passes, shared.work.render_passes)
}

/// A page of cards that each hold a path shadow, a blur or two apart costs the passes of one card: their tiles lie in
/// the sheets of one list. Where each holds two blurs on each other, or a picture turned under a camera, their inputs hold
/// more texels than the page has pixels, and what the first sheet has no room for begins another.
///
/// Red-check: leave each card's shadow, its blur, what the blur reads or its groups to itself.
/// ```diff
/// src/record/shadow_sheet.rs
/// -shown.sheet = *sheet.get_or_insert(shown.content);
/// +let _ = sheet.get_or_insert(shown.content);
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -filter_sheet::share_passes(items, around.size());
/// +let _ = around;
/// ```
/// ```diff
/// src/record/filter_sheet.rs
/// -parts.extend(others);
/// -Some(grown)
/// +let _ = others;
/// +None
/// ```
/// ```diff
/// src/record/filter_sheet.rs
/// -shared_of(before.iter_mut(), sheet).members += 1;
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -DrawItem::OpacityLayer(inner) => !inner.shown_as.is_empty(),
/// +DrawItem::OpacityLayer(inner) => inner.shared.is_none(),
/// ```
#[test]
fn cards_with_shadows_and_blurs_in_them_share_their_passes() {
    let shadow = |painter: &mut FramePainter, area: Rect<f64>| {
        painter.draw_shadow(&leaf(area), Color::BLACK, 6.0);
    };
    let glow = |painter: &mut FramePainter, area: Rect<f64>, sigma: f64| {
        blurred(painter, sigma, |painter| {
            painter.draw_rect(area, &Paint::fill(Color::rgb(230, 220, 60)));
        });
    };
    let blur = |painter: &mut FramePainter, area: Rect<f64>| glow(painter, area, 3.0);
    let turn = |painter: &mut FramePainter, area: Rect<f64>| {
        turned(painter, area, [0.4, -0.3], |painter| {
            label(painter, Rect::from_xywh(0.0, 0.0, 40.0, 40.0));
        });
    };
    let two_blurs = |painter: &mut FramePainter, area: Rect<f64>| {
        glow(painter, area.inflate(-14.0, 0.0), 2.0);
        glow(painter, area.inflate(-14.0, -9.0), 4.0);
    };
    // A half of each card is a group of its own, so the lists are joined within a card and then across the page.
    let halves = |painter: &mut FramePainter, area: Rect<f64>| {
        for left in [area.left() - 9.0, area.left() + 31.0] {
            let half = Rect::from_xywh(left, area.top(), 32.0, area.height());
            fading_with(painter, half, |painter| {
                glow(
                    painter,
                    Rect::from_xywh(left + 4.0, area.top() + 4.0, 8.0, 40.0),
                    1.0,
                );
                glow(
                    painter,
                    Rect::from_xywh(left + 20.0, area.top() + 4.0, 8.0, 40.0),
                    1.0,
                );
            });
        }
    };
    let apart = |painter: &mut FramePainter, area: Rect<f64>| {
        glow(
            painter,
            Rect::from_xywh(area.left(), area.top(), 12.0, 50.0),
            1.0,
        );
        glow(
            painter,
            Rect::from_xywh(area.right() - 12.0, area.top(), 12.0, 50.0),
            1.0,
        );
    };
    assert_eq!(passes_of_cards_with(shadow), (144, 5));
    assert_eq!(passes_of_cards_with(blur), (144, 5));
    assert_eq!(passes_of_cards_with(two_blurs), (264, 12));
    assert_eq!(passes_of_cards_with(turn), (120, 10));
    assert_eq!(passes_of_cards_with(apart), (240, 5));
    assert_eq!(passes_of_cards_with(halves), (528, 6));
    let groups = |painter: &mut FramePainter, area: Rect<f64>| {
        for left in [area.left() - 9.0, area.left() + 31.0] {
            let half = Rect::from_xywh(left, area.top(), 32.0, area.height());
            fading_with(painter, half, |painter| {
                fading(painter, half.inflate(-6.0, -6.0), 0.5);
            });
        }
    };
    assert_eq!(passes_of_cards_with(groups), (240, 4));
}

/// Cards whose shadows, with the layers in the cards beside them, make more texels together than the page has pixels take
/// a target after another, since one segment shows all that are in one.
///
/// Red-check: join them whatever they hold, or count the shadows alone.
/// ```diff
/// src/record/layer_share.rs
/// -&& *texels + more_texels <= on.pixels.area()
/// ```
/// ```diff
/// src/record/layer_share.rs
/// -DrawItem::OpacityLayer(inner) => pixels_of(inner.target()).cut_to(pixels).area(),
/// +DrawItem::OpacityLayer(inner) => 0.0 * pixels_of(inner.target()).cut_to(pixels).area(),
/// ```
#[test]
fn shadows_in_cards_hold_no_more_than_the_page() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        for at in 0..24 {
            fading_with(painter, card(at), |painter| {
                if at % 2 == 0 {
                    painter.draw_shadow(&leaf(card(at)), Color::BLACK, 8.0);
                } else {
                    fading_with(painter, card(at), |painter| label(painter, card(at)));
                }
            });
        }
    });
    painter.release_frame_graph_for_test();
    let mut targets = 0;
    for item in &items {
        let DrawItem::OpacityLayer(target) = item else {
            continue;
        };
        targets += 1;
        let made = target.items.iter().map(|item| match item {
            DrawItem::PathShadow(op) => op.shown_texels(),
            DrawItem::OpacityLayer(inner) => inner.target().width() * inner.target().height(),
            _ => panic!("the cards hold shadows and layers alone"),
        });
        assert!(made.sum::<f64>() <= f64::from(WINDOW.0) * f64::from(WINDOW.1));
    }
    assert_eq!(targets, 2);
}

fn layers(items: &[DrawItem]) -> impl Iterator<Item = &PendingOpacityLayer> {
    items.iter().filter_map(|item| match item {
        DrawItem::OpacityLayer(layer) => Some(layer),
        _ => None,
    })
}

/// Layers inside two halves of a card share a target that covers what lies between them as well, and it counts where
/// the halves of all cards are then held against the target around them.
///
/// Red-check: keep what was counted before the layers inside shared.
/// ```diff
/// src/record/layer_share.rs
/// -*texels = held;
/// +let _ = texels;
/// ```
#[test]
fn layers_that_came_to_share_count_as_they_are() {
    let (mut painter, items) = lowered_onto(WINDOW, |painter| {
        for at in 0..22 {
            fading_with(painter, card(at), |painter| {
                let area = card(at);
                if at < 10 {
                    fading_with(painter, area, |painter| {
                        painter.draw_shadow(&leaf(area), Color::BLACK, 8.0);
                    });
                    return;
                }
                for (half, edge) in [(0.0, 2.0), (46.0, 74.0)] {
                    let half = Rect::from_xywh(area.left() + half, area.top(), 44.0, 90.0);
                    let edge = Rect::from_xywh(area.left() + edge, area.top() + 5.0, 14.0, 80.0);
                    fading_with(painter, half, |painter| fading(painter, edge, 0.5));
                }
            });
        }
    });
    painter.release_frame_graph_for_test();
    let area = |layer: &PendingOpacityLayer| layer.target().width() * layer.target().height();
    for page in layers(&items) {
        for group in layers(&page.items) {
            let made = group.items.iter().map(|item| match item {
                DrawItem::PathShadow(op) => op.shown_texels(),
                DrawItem::OpacityLayer(inner) => area(inner),
                _ => panic!("the groups hold shadows and layers alone"),
            });
            let made = made.sum::<f64>();
            assert!(made <= area(page), "{made} texels in {}", area(page));
        }
    }
}
